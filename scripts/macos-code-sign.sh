#!/usr/bin/env bash
# Sign and notarize the reproducible macOS build before the job records its final digest.
# When signing credentials are absent and MACOS_SIGNING_REQUIRED is not "true" (or during a
# package_only dry run), applies a stable ad-hoc identifier so macOS TCC privacy grants stay
# consistent and emits a clear notice pointing to docs/ci-and-releasing.md.
set -euo pipefail

fail() { printf 'macOS release: %s\n' "$*" >&2; exit 1; }
[[ $# == 1 && -f $1 ]] || fail 'expected one Mach-O executable'
[[ $(uname -s) == Darwin ]] || fail 'requires macOS'

identifier=dev.cataly.hub
package_only=${PACKAGE_ONLY:-false}
signing_required=${MACOS_SIGNING_REQUIRED:-false}

team=${CATALY_MACOS_TEAM_ID:-}
certificate=${CATALY_MACOS_CERTIFICATE:-}
password=${CATALY_MACOS_CERTIFICATE_PASSWORD:-}
notary_key=${CATALY_MACOS_NOTARY_KEY:-}
notary_key_id=${CATALY_MACOS_NOTARY_KEY_ID:-}
notary_issuer=${CATALY_MACOS_NOTARY_ISSUER_ID:-}
unset CATALY_MACOS_CERTIFICATE CATALY_MACOS_CERTIFICATE_PASSWORD CATALY_MACOS_NOTARY_KEY

apply_adhoc_identity() {
    /usr/bin/codesign --force --sign - --identifier "$identifier" -- "$1"
    /usr/bin/codesign --verify --strict -- "$1"
}

if [[ $package_only == true ]]; then
    echo '::notice::macOS Developer ID signing and notarization skipped (package_only dry run); applied stable ad-hoc identifier.'
    apply_adhoc_identity "$1"
    exit 0
fi

# Fully unconfigured: fail loudly if MACOS_SIGNING_REQUIRED=true, otherwise apply ad-hoc identifier.
# Partial configuration is always an error so a typoed secret name never silently ships unsigned.
if [[ -z $team && -z $certificate && -z $password &&
    -z $notary_key && -z $notary_key_id && -z $notary_issuer ]]; then
    if [[ $signing_required == true ]]; then
        fail 'MACOS_SIGNING_REQUIRED is true, but Apple Developer ID / Notary credentials are not configured. See docs/ci-and-releasing.md.'
    fi
    echo '::notice::macOS Developer ID signing and Apple notarization skipped: credentials are not configured and MACOS_SIGNING_REQUIRED is not true. Applied stable ad-hoc identifier. See docs/ci-and-releasing.md.'
    apply_adhoc_identity "$1"
    exit 0
fi

[[ $team =~ ^[A-Z0-9]{10}$ && -n $certificate ]] || fail 'configure the 10-character team ID and PKCS#12 certificate together'
[[ -n $notary_key && -n $notary_key_id && -n $notary_issuer ]] ||
    fail 'configure the App Store Connect team API key, its key ID and its issuer ID'

umask 077
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/cataly-codesign.XXXXXX")
keychain="$work/signing.keychain-db"
cleanup() {
    local failed=0
    if [[ -e $keychain ]]; then
        /usr/bin/security delete-keychain "$keychain" || failed=$?
    fi
    rm -rf -- "$work" || failed=$?
    return "$failed"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

key_password=$(/usr/bin/openssl rand -hex 32)
printf '%s' "$certificate" | /usr/bin/base64 -D -o "$work/signing.p12"
/usr/bin/security create-keychain -p "$key_password" "$keychain"
/usr/bin/security unlock-keychain -p "$key_password" "$keychain"
/usr/bin/security import "$work/signing.p12" -f pkcs12 -P "$password" -k "$keychain" -T /usr/bin/codesign
rm -f -- "$work/signing.p12"
/usr/bin/security set-key-partition-list -S apple-tool:,apple: -s -k "$key_password" "$keychain" >/dev/null
identity=$(/usr/bin/security find-identity -v -p codesigning "$keychain" | awk '/"Developer ID Application: / {print $2}')
[[ $identity =~ ^[A-Fa-f0-9]{40}$ ]] || fail 'expected exactly one valid Developer ID Application identity'

requirement="identifier \"$identifier\" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"$team\""
/usr/bin/codesign --force --sign "$identity" --keychain "$keychain" --identifier "$identifier" \
    --options runtime --timestamp --requirements "=designated => $requirement" -- "$1"
/usr/bin/codesign --verify --strict --test-requirement "=$requirement" -- "$1"

# The ZIP is only the submission carrier. Older installers and the npm package still get
# the same Mach-O bytes. Standalone executables cannot be stapled; Gatekeeper looks up the
# accepted ticket online by the executable's code-directory hash.
printf '%s' "$notary_key" | /usr/bin/base64 -D -o "$work/AuthKey.p8"
/usr/bin/ditto -c -k --keepParent "$1" "$work/cataly.zip"
if ! /usr/bin/xcrun notarytool submit "$work/cataly.zip" --wait --output-format json \
    --key "$work/AuthKey.p8" --key-id "$notary_key_id" --issuer "$notary_issuer" >"$work/notary.json"; then
    cat "$work/notary.json"
    fail 'notarytool submit failed'
fi
cat "$work/notary.json"
[[ $(/usr/bin/plutil -extract status raw -o - "$work/notary.json") == Accepted ]] ||
    fail 'Apple did not accept the notarization submission'
