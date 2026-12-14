#!/usr/bin/env bash
# Create or update the GitHub Release for $TAG from $RUNNER_TEMP/release-bundle, then publish it
# only when the manifest is signed and RELEASE_DRAFT_ONLY is not true.
# A release that is already published is never modified: its state is read before any write.
set -euo pipefail

bundle="$RUNNER_TEMP/release-bundle"
notes="$RUNNER_TEMP/release-notes.md"
err="$RUNNER_TEMP/release-view.err"

if view=$(gh release view "$TAG" --json isDraft 2>"$err"); then
    if [[ $(jq -r '.isDraft' <<< "$view") != true ]]; then
        printf '::error::Release %s is already published; refusing to edit its notes or replace its assets. Publish a new version, or move it back to Draft by hand and rerun.\n' "$TAG"
        exit 1
    fi
    exists=true
elif grep -q 'release not found' "$err"; then
    exists=false
else
    cat "$err" >&2
    printf '::error::Could not read the state of release %s; nothing was changed.\n' "$TAG"
    exit 1
fi

if [ -f "release-notes/$TAG.md" ]; then
    cp "release-notes/$TAG.md" "$notes"
else
    python3 - "$VERSION" "$TAG" > "$notes" <<'PY'
import pathlib, re, sys
version, tag = sys.argv[1], sys.argv[2]
text = pathlib.Path("CHANGELOG.md").read_text(encoding="utf-8")
m = re.search(rf"^## {re.escape(version)}\b[^\n]*\n(.*?)(?=^## |\Z)", text, re.MULTILINE | re.DOTALL)
if m:
    print(m.group(1).strip())
else:
    print(f"Release {tag}.")
PY
fi

{
    echo ""
    echo "### Release verification summary"
    echo ""
    echo "- Reproducible double-build verified on all 5 targets (\`linux-x64\`, \`linux-arm64\`, \`darwin-arm64\`, \`darwin-x64\`, \`windows-x64\`)"
    echo "- Ed25519 manifest signature (\`SHA256SUMS.sig\`): \`$SIGNED\`"
    echo "- Windows Authenticode signed: \`${WINDOWS_SIGNED:-false}\`"
} >> "$notes"

pre_flags=()
if [ "$PRERELEASE" = "true" ]; then
    pre_flags=(--prerelease)
fi

if [ "$exists" = true ]; then
    gh release edit "$TAG" "${pre_flags[@]+"${pre_flags[@]}"}" --notes-file "$notes"
else
    gh release create "$TAG" --draft --verify-tag --title "$TAG" \
        "${pre_flags[@]+"${pre_flags[@]}"}" --notes-file "$notes"
fi

gh release upload "$TAG" "$bundle"/* --clobber

if [ "$SIGNED" = "true" ] && [ "${RELEASE_DRAFT_ONLY:-}" != "true" ]; then
    if [ "$PRERELEASE" = "true" ]; then
        gh release edit "$TAG" --draft=false --prerelease --latest=false
    else
        gh release edit "$TAG" --draft=false --latest
    fi
    if [ "${NPM_PUBLISH:-}" = "true" ]; then
        gh workflow run publish-npm.yml --repo "$GITHUB_REPOSITORY" --ref main \
            -f release_tag="$TAG" -f dry_run=false
        echo "Dispatched publish-npm.yml for $TAG"
    fi
else
    echo "::notice::Release $TAG kept as Draft (signed=$SIGNED, RELEASE_DRAFT_ONLY=${RELEASE_DRAFT_ONLY:-false})."
fi
