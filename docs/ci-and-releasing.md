# CI/CD and Releasing Guide

This guide documents Cataly's GitHub Actions architecture, required checks, optional code-signing
and registry slots, and safe release runbook.

## Workflow Overview

All third-party actions are pinned to 40-character commit SHAs with `# vX` tag comments (kept up to
date by [`.github/dependabot.yml`](../.github/dependabot.yml) and enforced by
`tests/workflow_guards.rs`). Every workflow declares least-privilege `permissions` and explicit
`timeout-minutes` on every job.

| Workflow | Sidebar Name | Triggers | Purpose |
| --- | --- | --- | --- |
| [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) | `CI` | `push` / `pull_request` (`dev`, `main`), nightly `schedule`, `workflow_dispatch` | Path-classified multi-OS CI (`linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, `windows-x64`): `Changed Paths & Targets`, `Quality Guardrails`, `Extension (Bun)`, `Cargo Deny & Dependency Ceilings`, `Workflow Lint`, `PowerShell Syntax`, `Documentation Checks`, `Build & Test`, `Release Build & Budgets`, `Contract against OMP / latest OMP`, `Release Smoke`, and the single `CI Required` rollup gate. |
| [`.github/workflows/provenance.yml`](../.github/workflows/provenance.yml) | `Provenance` | `push` / `pull_request` (`dev`, `main`) | Runs `Provenance Check` (`scripts/provenance-check.sh`) per [`docs/provenance.md`](provenance.md). |
| [`.github/workflows/release.yml`](../.github/workflows/release.yml) | `Release` | `push` tag `v*`, `workflow_call`, `workflow_dispatch` | Runs `Validate Release Gate & Required CI`, byte-for-byte `Reproducible Build (<target>)` across all 5 targets, optional macOS & Windows signing, npm packing, Ed25519 signing, and `Finalize & Publish Release`. |
| [`.github/workflows/release-tag.yml`](../.github/workflows/release-tag.yml) | `Release Tag` | `workflow_run` (`CI` on `main`), `workflow_dispatch` | Evaluates `Cargo.toml` version and exact-commit CI (`Choose Release Tag`), atomically creates `v<version>` (`Create Release Tag`), and calls `Release`. Automatic tagging is off until `vars.RELEASE_AUTO == 'true'`. |
| [`.github/workflows/publish-npm.yml`](../.github/workflows/publish-npm.yml) | `Publish npm packages` | `pull_request` (`npm/**`, `scripts/npm-pack.sh`), `release` (`published`), `workflow_dispatch` | Validates the 6 npm tarballs (`Package & Dry-Run Publish`) on PRs and publishes in dependency order (`Publish to npm`) with `--provenance` when `vars.NPM_PUBLISH == 'true'`. |
| [`.github/workflows/omp-follow.yml`](../.github/workflows/omp-follow.yml) | `OMP Compatibility Follow` | `workflow_run` (`CI` on `main`, nightly/dispatch) | Tracks upstream stock OMP compatibility: opens/updates `omp/tested` PR (`Raise Tested OMP Version`) when all 5 targets pass, or opens/updates a break issue (`Report Stock OMP Compatibility Break`). |
| [`.github/workflows/ci-watch.yml`](../.github/workflows/ci-watch.yml) | `CI Auto-Retry Watch` | `workflow_dispatch`, optional `workflow_run` (`CI`) / `schedule` | Retries failed CI jobs up to attempt 3 when manually dispatched or when `vars.CI_AUTO_RETRY == 'on'`. Never checks out PR code. |
| [`.github/workflows/soak.yml`](../.github/workflows/soak.yml) | `Hub Soak` | Weekly Monday `schedule`, `workflow_dispatch` | Runs `Hub Soak (linux-x64)` memory/FD/task leak suite (`tests/soak.rs`) against `CATALY_SOAK_ANON_KIB`. |

Shared composite action and Linux runner hygiene:

- [`.github/actions/setup/action.yml`](../.github/actions/setup/action.yml) installs the toolchain
  pinned in `rust-toolchain.toml`, restores/saves `Swatinem/rust-cache` using `shared-key` groups
  (`build`, `voice-build`, `release`, `contract`) so `quality` shares `linux-x64-voice-build` and
  `smoke` shares `<target>-release` without duplicate saves, and writes Cargo caches only on
  first-attempt pushes to `main` so `main` and `dev` never exceed GitHub's 10 GB cache quota.
  Bun (`1.4.5`) is installed when requested (`bun: "true"`), and `~/.bun/install/cache` is restored
  only when a job actually runs `bun install` (`bun_packages: "true"`). Windows jobs rely on
  `rustc`, `cc`, and `cmake`'s native `vswhere.exe` MSVC discovery under Git Bash.
- [`scripts/ci-free-disk.sh`](../scripts/ci-free-disk.sh) reclaims unused pre-installed Linux SDK
  directories via O(1) same-filesystem renames and detached background deletion so build setup
  starts immediately without waiting for synchronous `rm -rf`.

## Branch Protection and Path Classification

1. **Integration branch (`dev`) and release branch (`main`):**
   - Day-to-day PRs and Dependabot updates target `dev`.
   - Release PRs merge `dev` into `main` with updated `Cargo.toml`, `CHANGELOG.md`, and
     `release-notes/v<version>.md`.
2. **Required status checks (GitHub Rulesets on `dev` and `main`):**
   - Require `CI Required` (from `CI`) and `Provenance Check` (from `Provenance`).
   - `Changed Paths & Targets` runs `python3 -m unittest -v scripts/test_ci_classify_changes.py`
     followed by `scripts/ci-classify-changes.py`. Pull requests are diffed with `base...head`;
     first-attempt pushes to `dev` are diffed with `--no-renames` against the head SHA of the last
     successful `CI` push run on `dev` so an unverified code commit can never hide behind a later
     documentation commit.
   - `CI Required` runs under `always()` and invokes `scripts/ci-classify-changes.py --verify-needs`.
     It treats intentionally skipped gates as passing while failing immediately on any `failure`,
     `cancelled`, or `timed_out` job, on a failed classifier, on an all-skipped empty pass, or when
     any job enabled by the classifier was unexpectedly skipped.
3. **Change classification matrix (PRs and first-attempt `dev` pushes):**

   | Change category | Example paths | Executed jobs | Skipped jobs |
   | --- | --- | --- | --- |
   | Documentation only | `README*.md`, `docs/**` (excluding `docs/config-example.toml`), `spec/**`, `release-notes/**`, `CHANGELOG.md`, `CONTRIBUTING.md`, `DESIGN.md`, `SECURITY.md`, `.github/*.md`, `.github/ISSUE_TEMPLATE/**` | `Changed Paths & Targets`, `Documentation Checks`, `CI Required` | Rust, Extension, Deny, Workflow Lint, PowerShell, and all OS matrix jobs |
   | Auxiliary workflows & guards | `.github/workflows/{ci-watch,omp-follow,provenance,publish-npm,release-tag,release,soak}.yml`, `.github/dependabot.yml`, `tests/{workflow_guards,release_ci,release_publish,ci_watch,omp_follow,publish}.rs`, `scripts/{ci-watch,omp-follow,release-ci,release-publish}.sh` | `Changed Paths & Targets`, `Workflow Lint`, `Documentation Checks`, `Quality Guardrails` (format + guard tests only), `CI Required` | `Extension (Bun)`, `Cargo Deny`, `PowerShell Syntax`, Clippy/Rustdoc, and all OS matrix jobs |
   | Dependency policy only | `deny.toml`, `scripts/dependency-ceilings`, `scripts/dependency-count.sh` | `Changed Paths & Targets`, `Cargo Deny & Dependency Ceilings` (+ `Workflow Lint` if `.sh`), `CI Required` | `Quality Guardrails`, `Extension (Bun)`, `Documentation Checks`, `PowerShell Syntax`, and all OS matrix jobs |
   | Lint / hook config only | `clippy.toml` -> `Quality Guardrails`; `.githooks/*` or `.gitignore` -> `Workflow Lint` | `Changed Paths & Targets`, matching tooling job, `CI Required` | All unrelated gates and OS matrix jobs |
   | Extension tests / config only | `extension/*.test.ts`, `extension/fakes.ts`, `extension/tsconfig.json`, `extension/package.json`, `extension/bun.lock` | `Changed Paths & Targets`, `Extension (Bun)`, `CI Required` | All Rust, Docs, Workflow Lint, PowerShell, Deny, and OS matrix jobs |
   | npm packaging only | `npm/**`, `scripts/npm-pack.sh` | `Changed Paths & Targets`, `Extension (Bun)`, `Quality Guardrails` (guard/package tests), `Workflow Lint` (if `.sh`), `CI Required` | `Cargo Deny`, `PowerShell Syntax`, `Documentation Checks`, and all OS matrix jobs |
   | Portable Rust / embedded assets | `src/**`, `tests/**`, `assets/**`, `docs/config-example.toml`, `extension/{cataly,worker-memory}.ts`, `scripts/ci-free-disk.sh` (non-platform, non-voice) | `Changed Paths & Targets`, `Quality Guardrails`, `Build & Test` (`linux-x64`, `linux-arm64`), `Build & Test with Voice` (`linux-x64`), `Contract against OMP` (`linux-x64`, `linux-arm64`), `CI Required` (+ `Extension (Bun)` and `Contract against latest OMP` for embedded extension or `src/omp/**`/`tests/contract*`; + `Workflow Lint` if `.sh`) | All macOS and Windows jobs, `Release Build & Budgets`, `Release Smoke`, `Documentation Checks`, `Cargo Deny` |
   | Voice code | `crates/voice/**`, `src/**/voice*`, `tests/*voice*` | Portable Rust set + `Build & Test with Voice` across every selected OS target | Unrelated Docs, Workflow Lint, PowerShell, Deny, Release Smoke |
   | macOS-specific paths | `*macos*`, `*darwin*`, `install.sh`, `scripts/macos-code-sign.sh`, `src/sys/{service,host,install,ancestry,notify,paths,release}.rs`, `src/cli/setup.rs`, `src/worker/{attempt,workspace}.rs`, `tests/{install,setup,worker_ack,workers}.rs` | Portable Rust set + `darwin-arm64` (`Build & Test`, `Contract against OMP`; plus `Release Smoke` for installer paths) | Windows jobs and unrelated gates |
   | Windows-specific paths | `*.ps1`, `install.ps1`, `crates/windows-setup/**`, `*windows*`, `src/host/voice/codex.rs`, `src/sys/{package,release}.rs` | Portable Rust set + `PowerShell Syntax` (for `*.ps1`) + `windows-x64` (`Build & Test`, `Contract against OMP`; plus `Release Smoke` for installer paths) | macOS jobs and unrelated gates |
   | Full safety-net triggers | `Cargo.toml`, `Cargo.lock`, `crates/*/Cargo.toml`, `rust-toolchain.toml`, `.cargo/**`, `.gitattributes`, `.github/workflows/ci.yml`, `.github/actions/**`, `scripts/ci-classify-changes.py`, any unrecognized path, `main` non-doc push, `v*` tag, `workflow_dispatch`, nightly `schedule`, `dev` rerun (`attempt > 1`), PR labels `ci:all`/`ci:full`, or any diff/API/classifier failure | Full release matrix (`linux-x64`, `linux-arm64`, `darwin-arm64`, `windows-x64`; plus `darwin-x64` on `os=all`, `ci:all`, and nightly `schedule`) | None |

   - **Manual PR labels:** add `macos` (`darwin-arm64`), `windows` (`windows-x64`), or `ci:all` /
     `ci:full` (all 5 targets including `darwin-x64`, release builds, and latest OMP contracts),
     then re-run all jobs.
4. **Concurrency policy:**
   - Stale pull request and non-protected branch runs cancel automatically on new pushes or PR
     closure (`ci.yml` and `provenance.yml`); non-`main` manual `soak.yml` dispatches cancel older
     dispatches on the same ref.
   - Push runs on `main` and `dev` are **never** cancelled in-flight so `main` retains exact-commit
     release evidence and `dev` maintains an intact `last_green_sha` baseline.

## Repository Variables and Secrets

All signing and auto-publishing slots are **optional by default**. Without signing secrets,
`release.yml` still verifies reproducible builds across all 5 targets, runs `package_only=true` dry
runs cleanly, and keeps tagged releases as Drafts rather than failing unexpectedly or publishing
unsigned assets.

### Repository Variables (`Settings -> Secrets and variables -> Actions -> Variables`)

| Variable | Default | Used by | Purpose |
| --- | --- | --- | --- |
| `CI_DISABLED` | unset | All workflows | Set to `true` to pause all CI/release workflows (useful in forks). |
| `OMP_FOLLOW_DISABLED` | unset | `omp-follow.yml` | Set to `true` to pause automated upstream OMP tracking PRs/issues. |
| `CI_AUTO_RETRY` | unset | `ci-watch.yml` | Set to `on` to automatically rerun failed CI jobs up to attempt 3. |
| `RELEASE_AUTO` | unset | `release-tag.yml` | Set to `true` to auto-tag `v<version>` after `ci.yml` passes on `main`. |
| `RELEASE_DRAFT_ONLY` | unset | `release.yml` | Set to `true` to keep signed GitHub Releases in Draft state for manual review. |
| `RELEASE_SIGNING_REQUIRED` | unset | `release.yml` | Set to `true` to fail hard if Ed25519 key material is missing on a real release. |
| `CATALY_RELEASE_KEY` | unset | `release.yml` | 64-char lowercase hex Ed25519 public key; verified against `install.sh` and `install.ps1`. |
| `MACOS_SIGNING_REQUIRED` | unset | `release.yml` | Set to `true` to fail hard if macOS Developer ID / Notary credentials are missing. |
| `CATALY_MACOS_TEAM_ID` | unset | `release.yml` | 10-character Apple Developer Team ID (`scripts/macos-code-sign.sh`). |
| `WINDOWS_SIGNING_REQUIRED` | unset | `release.yml` | Set to `true` to fail hard if Azure Artifact Signing config is missing. |
| `WINDOWS_SIGNING_ENDPOINT` | unset | `release.yml` | Azure Artifact Signing regional endpoint URL (e.g. `https://eus.codesigning.azure.net/`). |
| `WINDOWS_SIGNING_ACCOUNT` | unset | `release.yml` | Azure Artifact Signing account name. |
| `WINDOWS_SIGNING_CERTIFICATE_PROFILE` | unset | `release.yml` | Azure Artifact Signing certificate profile name. |
| `NPM_PUBLISH` | unset | `release.yml`, `publish-npm.yml` | Set to `true` to enable live publishing of the 6 npm packages on published releases. |

### Repository Secrets (`Settings -> Secrets and variables -> Actions -> Secrets`)

| Secret | Required when | Used by | Purpose |
| --- | --- | --- | --- |
| `CATALY_RELEASE_SIGNING_KEY` | `RELEASE_SIGNING_REQUIRED=true` or publishing live releases | `release.yml` | PEM-encoded Ed25519 private key matching `CATALY_RELEASE_KEY` to sign `SHA256SUMS.sig`. |
| `CATALY_MACOS_CERTIFICATE` | `MACOS_SIGNING_REQUIRED=true` or macOS signing enabled | `release.yml` | Base64-encoded Developer ID Application `.p12` certificate with private key. |
| `CATALY_MACOS_CERTIFICATE_PASSWORD` | With `CATALY_MACOS_CERTIFICATE` | `release.yml` | Password protecting the `.p12` bundle. |
| `CATALY_MACOS_NOTARY_KEY` | With `CATALY_MACOS_CERTIFICATE` | `release.yml` | Base64-encoded App Store Connect team API key (`.p8`). |
| `CATALY_MACOS_NOTARY_KEY_ID` | With `CATALY_MACOS_NOTARY_KEY` | `release.yml` | App Store Connect API Key ID. |
| `CATALY_MACOS_NOTARY_ISSUER_ID` | With `CATALY_MACOS_NOTARY_KEY` | `release.yml` | App Store Connect Issuer UUID. |
| `AZURE_CLIENT_ID` | `WINDOWS_SIGNING_REQUIRED=true` or Windows signing enabled | `release.yml` | Entra ID application (client) ID federated with GitHub OIDC. |
| `AZURE_TENANT_ID` | With `AZURE_CLIENT_ID` | `release.yml` | Microsoft Entra tenant ID. |
| `AZURE_SUBSCRIPTION_ID` | With `AZURE_CLIENT_ID` | `release.yml` | Azure subscription ID hosting the Artifact Signing account. |
| `NPM_TOKEN` | Only if npm Trusted Publishing (OIDC) is not configured | `publish-npm.yml` | Optional fallback granular npm automation token. Omit when using OIDC Trusted Publishing. |

## Configuring Optional Signing and Publishing Slots

### 1. Ed25519 Release Manifest Signing (`SHA256SUMS.sig`)

Generate a dedicated Ed25519 signing keypair offline:

```sh
openssl genpkey -algorithm ed25519 -out cataly-release.pem
chmod 600 cataly-release.pem
openssl pkey -in cataly-release.pem -pubout -outform DER \
  | tail -c 32 | od -An -v -tx1 | tr -d ' \n'
```

1. Commit the 64-character lowercase hex public key into `install.sh` (`RELEASE_KEY="..."`) and
   `install.ps1` (`$ReleaseKey = '...'`).
2. Save that same 64-character hex string in repository variable `CATALY_RELEASE_KEY`.
3. Paste the full contents of `cataly-release.pem` into Actions secret `CATALY_RELEASE_SIGNING_KEY`,
   then store an offline backup securely and delete the local temp file.
4. Set `RELEASE_SIGNING_REQUIRED=true` once ready to block unsigned releases.

### 2. macOS Developer ID Signing and Apple Notarization

1. Export your **Developer ID Application** certificate and private key as a password-protected
   `.p12` file and encode it: `base64 -i developer-id.p12 | tr -d '\n'`.
2. Create an App Store Connect API key with Developer access (`.p8`) and encode it:
   `base64 -i AuthKey_XXXXXXXXXX.p8 | tr -d '\n'`.
3. Set `CATALY_MACOS_TEAM_ID` (variable) and all five `CATALY_MACOS_*` secrets.
4. Set `MACOS_SIGNING_REQUIRED=true` to guarantee releases never ship ad-hoc signed macOS binaries.
   When unset (or in `package_only=true` dry runs), `scripts/macos-code-sign.sh` applies a stable
   ad-hoc identifier (`dev.cataly.hub`) and warns if credentials are only partially configured.

### 3. Windows Authenticode Signing (Azure Artifact Signing via OIDC)

1. Provision an Azure Artifact Signing account and Public Trust certificate profile.
2. Create a federated credential on your Entra ID app trusting this repository's `release` workflow
   subject (no long-lived Azure client secret required).
3. Populate `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_SUBSCRIPTION_ID` (secrets) and
   `WINDOWS_SIGNING_ENDPOINT`, `WINDOWS_SIGNING_ACCOUNT`, `WINDOWS_SIGNING_CERTIFICATE_PROFILE`
   (variables).
4. Set `WINDOWS_SIGNING_REQUIRED=true` when ready to require Authenticode verification on every
   release (`cataly-<version>-windows-x64.exe` and `cataly-windows-x64-setup.exe`).

### 4. npm Trusted Publishing (OIDC + Provenance)

1. On [npmjs.com](https://www.npmjs.com/), configure Trusted Publishing for all six packages
   (`cataly-linux-x64`, `cataly-linux-arm64`, `cataly-darwin-arm64`, `cataly-darwin-x64`,
   `cataly-windows-x64`, `cataly`) pointing to this repository and workflow filename
   `publish-npm.yml`.
2. Leave `NPM_TOKEN` unset to authenticate solely via GitHub OIDC (`id-token: write`) with
   `npm publish --access public --provenance`.
3. Set repository variable `NPM_PUBLISH=true` when ready for published GitHub Releases to trigger
   live npm publication.

## Safe Dry-Run Checks (Zero Side Effects)

All three release/publishing workflows default manual dispatches to safe dry runs:

- **Dry-run 5-platform reproducible build:** Actions -> `Release` -> Run workflow with
  `package_only: true` (default). Builds all 5 targets twice, compares byte-for-byte, packs npm
  tarballs, and uploads `release-bundle-<version>` without touching Git tags, Releases, or npm.
- **Dry-run tag evaluation:** Actions -> `Release Tag` -> Run workflow with `dry_run: true`
  (default). Verifies `Cargo.toml` version and `scripts/release-ci.sh` without creating a tag.
- **Dry-run npm packaging:** Actions -> `Publish npm packages` -> Run workflow with `dry_run: true`
  (default) and empty `release_tag` (uses fixtures) or an existing release tag.

## Production Release Runbook

1. Open a release PR from `dev` to `main` updating:
   - `Cargo.toml` (`version`) and `Cargo.lock`
   - `CHANGELOG.md` (promote `## Unreleased` items into `## <version> (YYYY-MM-DD)`)
   - `release-notes/v<version>.md`
2. Merge the PR into `main` after `CI Required` and `provenance` succeed.
3. Wait for the `push` CI run on `main` for the merge commit to finish cleanly across all release
   targets.
4. Trigger the release using one of:
   - **Automatic:** set `RELEASE_AUTO=true` so `release-tag.yml` tags `v<version>` automatically
     after `main` CI succeeds and invokes `release.yml`.
   - **Manual workflow:** run `release tag` with `dry_run=false`, or push annotated/lightweight tag
     `v<version>` on `main` (`git tag v<version> && git push origin v<version>`).
5. Inspect the `release` workflow summary and GitHub Release page. If `RELEASE_DRAFT_ONLY=true` or
   `CATALY_RELEASE_SIGNING_KEY` is stored offline, either publish after signing or use the local
   fallback `sh scripts/publish.sh <version>` described in [`CONTRIBUTING.md`](../CONTRIBUTING.md#releasing).
6. Rerunning `release.yml` for a tag whose GitHub Release is already published fails before any
   write: `scripts/release-publish.sh` reads the release state first and never edits the notes or
   replaces the assets of a published release, whether the rerun is signed, unsigned, or draft-only.
   Release a new version instead, or move the release back to Draft by hand before rerunning.
