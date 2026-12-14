# Contributing

This repository holds Cataly's source, its releases and its front page (`README.md`).

## Build from source

You need the Rust toolchain from `rust-toolchain.toml` and [Bun](https://bun.sh) for the OMP
extension in `extension/`.

```sh
cargo build --release                    # add --features voice for Discord voice
```

The binary lands in `target/release/cataly`. `sh scripts/third-party-notices.sh` writes the
third-party licences, `THIRD-PARTY-NOTICES.txt`, that every release ships per target as
`THIRD-PARTY-NOTICES-<target>.txt`.

## Build and test

You need the Rust toolchain from `rust-toolchain.toml` and [Bun](https://bun.sh) for the OMP
extension.

```sh
cargo build
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --no-fail-fast
cargo test --locked --no-fail-fast --workspace --features voice   # the voice build
cd extension && bun install --frozen-lockfile && bun run typecheck && bun test
```

Every test works in its own temporary directory: `/tmp/cy-<pid>-<n>` for a hub sandbox from
`tests/support`, `cataly-unit-<tag>-<pid>-<n>` in the temp folder for a unit test's `scratch`. A
guard removes it when the test ends, after stopping the processes it started, read-only install
folders included; a directory it cannot remove fails the test. To keep a failed test's directory
for debugging, set `CATALY_TEST_KEEP=1`: the test prints the kept path. New tests take their
directory from `TestHub`, `support::TempRoot` or `scratch`, never from `std::env::temp_dir()`
directly.

`cargo deny check` checks advisories and dependency licences against `deny.toml`. Every new
dependency is recorded in `docs/third-party.md` with its licence and source. Read
`docs/provenance.md` ("How new code stays clean") and `docs/principles.md` before you write code.

An optional pre-commit hook runs the format check and both clippy builds before each commit:

```sh
git config core.hooksPath .githooks
```

## Continuous integration

See [`docs/ci-and-releasing.md`](docs/ci-and-releasing.md) for the full workflow map, branch
ruleset setup, and secrets/variables reference.

`.github/workflows/ci.yml` runs on every push and pull request targeting `dev` or `main`, nightly,
and on manual dispatch, across the five release targets: `linux-x64` (`ubuntu-24.04`), `linux-arm64`
(`ubuntu-24.04-arm`), `darwin-arm64` (`macos-latest`), `darwin-x64` (`macos-15-intel`), and
`windows-x64` (`windows-latest`).

- Docs-only pull requests run `Changed Paths & Targets`, `Documentation Checks`
  (`scripts/ci-docs-check.py`), and `CI Required`, skipping Rust and platform build jobs while still
  satisfying required branch checks.
- Code pull requests default to `Changed Paths & Targets`, `Quality Guardrails`,
  `Cargo Deny & Dependency Ceilings`, `Workflow Lint`, `PowerShell Syntax`, `Documentation Checks`,
  `Build & Test` on both Linux architectures, `Build & Test with Voice` on `linux-x64`, and minimum
  OMP contracts on Linux. `Provenance Check` runs separately in `.github/workflows/provenance.yml`.
  Touching macOS or Windows files expands the PR matrix automatically; you can also add the `macos`,
  `windows`, or `ci:all` labels and re-run all jobs.
- Pushes to `dev` or `main` and manual dispatches with `os=release` (the default) run all checks on
  both Linux architectures, Apple Silicon, and Windows. `os=all` also runs Intel Mac. A dispatch can
  instead select one family: `linux`, `macos` (both architectures), or `windows`.
- Nightly runs check the minimum and latest stock OMP contracts on all five targets.
- `CI Required` is the single rollup status check for branch protection on `dev` and `main`.

Every Rust/Bun job sets up through `.github/actions/setup`: the toolchain from `rust-toolchain.toml`,
`Swatinem/rust-cache` (writing caches on first-attempt pushes to `main` and `dev`), and Bun (`1.4.5`)
with its cache per `extension/bun.lock`. Windows jobs also initialize the MSVC toolchain via
`.github/actions/msvc-dev-cmd`.

- `Quality Guardrails`: `cargo fmt --all -- --check`, `cargo metadata --locked`, `cargo clippy`
  (default and `--workspace --features voice`), `cargo doc` with `RUSTDOCFLAGS=-D warnings`, Bun
  extension install/typecheck/tests/`bun audit --audit-level=critical`,
  `node --check npm/cataly/bin/cataly.js`, and the CI/packaging Rust tests (`workflow_guards`,
  `package`, `release_ci`, `ci_watch`, `omp_follow`).
- `Cargo Deny & Dependency Ceilings`: advisories, bans, licences and sources (cargo-deny 0.22.1,
  verified by SHA-256), then `scripts/dependency-count.sh` against `scripts/dependency-ceilings`. A
  pull request that changes a count updates `scripts/dependency-ceilings` and `docs/third-party.md`
  and explains why.
- `Workflow Lint`: `actionlint` across `.github/workflows/*.yml` and `shellcheck` across
  `install.sh`, `.githooks/pre-commit`, and `scripts/*.sh`.
- `PowerShell Syntax`: AST syntax validation of `install.ps1`, `scripts/build-windows-setup.ps1`,
  and `scripts/windows-smoke.ps1` under both Windows PowerShell 5.1 and PowerShell 7.
- `Documentation Checks`: `scripts/ci-docs-check.py` (UTF-8 encoding, relative Markdown/HTML links,
  `CHANGELOG.md`, and `release-notes/v<version>.md`).
- `Build & Test (<target>)` and `Build & Test with Voice (<target>)`: format check, clippy, full
  test suite via `scripts/ci-test.sh` (Unix) or native `cargo test` (Windows), and Bun extension
  checks.
- `Release Build & Budgets (<target>)`: both release builds, binary size limits, and idle memory
  budgets (or `scripts/windows-smoke.ps1` on Windows).
- `Contract against OMP (<target>)` and `Contract against latest OMP (<target>)`: every `contract*`
  test against stock OMP `v19.1.1` (minimum supported) and the latest upstream release, verified
  against `SHA256SUMS.txt`.
- `Release Smoke (<target>)`: builds a release binary with a throwaway Ed25519 key, signs local
  assets, installs via `install.sh` or `scripts/windows-smoke.ps1 -SignedInstall`, and checks
  `cataly version` and `cataly health`.

A newer push to a pull request cancels its older run, and closing or merging cancels in-flight PR
checks. Push runs on `main` and `dev` are never cancelled so `main` keeps exact-commit release
evidence and `dev` keeps warm caches. On macOS test waits scale by `CATALY_TEST_PATIENCE=3`; Windows
runs native executable, named pipe, and stock OMP tests on GitHub-hosted `windows-latest`
(`x86_64-pc-windows-msvc`). Debug and test builds keep line tables only
(`CARGO_PROFILE_DEV_DEBUG=line-tables-only`). To pause all workflows in a fork, set the repository
variable `CI_DISABLED` to `true`.

### Reruns

By default failures stay visible without automatic retries. Re-run a specific job on GitHub, or
dispatch `CI Auto-Retry Watch` to sweep open pull requests and the latest push to `main` once. Set
the repository variable `CI_AUTO_RETRY` to `on` to also run the sweep after `CI` and every 15
minutes. `.github/workflows/ci-watch.yml` runs `scripts/ci-watch.sh` on `ubuntu-24.04`, retrying
failed jobs up to attempt 3 and opening or updating "main CI fails after 3 attempts" when `main`
fails three times. It never merges and never checks out pull request code.

### Following OMP releases

`.github/workflows/omp-follow.yml` (`OMP Compatibility Follow`) runs after each nightly or manually
dispatched `CI` run on `main` (pause with `OMP_FOLLOW_DISABLED=true`) and reads that run's
`Contract against latest OMP` jobs. `TESTED` in `src/omp/mod.rs` names the newest OMP the contract
suite passed on.

- Passed on all five targets: opens or updates the pull request "Mark OMP vX.Y.Z as tested" from
  `omp/tested` and closes the matching break issue on merge.
- Failed on any target: opens or updates the issue "OMP vX.Y.Z breaks the contract suite" with
  job links and log excerpts. Cataly adapts to stock OMP rather than patching it.

The logic lives in `scripts/omp-follow.sh` (`--dry-run` prints changes without making them, and
`cargo test --test omp_follow` verifies it against a fake `gh`).

### Weekly soak

`.github/workflows/soak.yml` runs `hub_soak` (`tests/soak.rs`, release build) on `ubuntu-24.04`
every Monday and on manual dispatch, never on pull requests, with the allocator settings the
service unit gives the hub and `CATALY_SOAK_ANON_KIB=3000` (`docs/measurements.md`). Failure logs
are uploaded as the `soak-failure-log` artifact for 14 days. To run locally, export the workflow's
`env` variables and run `cargo test --locked --release --test soak -- --ignored --nocapture --test-threads=1 hub_soak`.

## Releasing

Cataly supports both fully automated CI releases (with optional signing and npm OIDC slots) and
local offline-key publishing. Full credential tables and dry-run instructions live in
[`docs/ci-and-releasing.md`](docs/ci-and-releasing.md).

1. Merge the release pull request (`dev` -> `main`) updating `Cargo.toml`, `Cargo.lock`,
   `CHANGELOG.md`, and `release-notes/v<version>.md`, and wait for the `push` `ci` run on `main` to
   pass on that exact commit.
2. Tag that commit `v<version>` (manually via `git tag` + `git push`, via manual `release-tag.yml`
   dispatch, or automatically when `RELEASE_AUTO=true`). `.github/workflows/release.yml` verifies
   exact-commit CI via `scripts/release-ci.sh`, performs byte-for-byte reproducible double builds
   across all five targets, runs optional macOS Developer ID / Notary and Windows Azure Artifact
   Signing steps, packs all six npm tarballs, and signs `SHA256SUMS.sig` when
   `CATALY_RELEASE_SIGNING_KEY` is configured (otherwise keeping the GitHub Release as a Draft).
3. When a signed GitHub Release is published and `NPM_PUBLISH=true`,
   `.github/workflows/publish-npm.yml` publishes all six npm packages in dependency order using npm
   Trusted Publishing (GitHub OIDC + `--provenance`).
4. For offline-key signing from a local Linux x64 workstation instead of CI secrets, keep
   `CATALY_RELEASE_SIGNING_KEY` unset and run `sh scripts/publish.sh <version>` against the
   verified `release.yml` workflow artifacts (`--dry-run` previews all changes;
   `cargo test --test publish` tests it against fake `gh` and `npm`).

### Supported range

A release supports `cataly update` straight from the two releases before it, and `cataly rollback`
to them: it reads what they wrote (the store, the config file, session records), and what it writes
they can read. Code that only an older release needs may be removed; the changelog says so when it
is.

## Community and Security

- Security vulnerabilities must be reported privately as described in [`SECURITY.md`](SECURITY.md).
- Participation in issues, pull requests, and reviews is governed by
  [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md).

## Hosted-tool safety

Cataly's hosted-tool policy table controls availability and denial together. In chat and work
sessions, `eval = "on"` (the default) offers `eval` with the owner's OMP approvals; `"ask"`
requires approval for each call and `"deny"` hides the tool and its helper guidance. Look-only work
sessions always deny it. Debug and LSP remain offered when enabled by the owner, with the owner's
approvals intact. Owner-installed MCP servers and extensions are trusted
code, not sandboxed plugins; the startup report identifies their live non-stock tools.

The shell veto is an accidental-command guard, not a sandbox. It examines submitted commands, not
arbitrary scripts, subprocesses, debug adapters or language servers. `NO_REDEEM` disables only OMP's
automatic reset redemption; explicit CLI/API redemption, metered fallback, auxiliary model tools and
already-enabled overage are separate paths. A hard no-spend guarantee needs credential isolation,
an endpoint-restricted inference gateway with server-side budgets, and protection of owner state and
hub controls. That isolation is not built. Do not describe tool denial or a cost ceiling as a billing
firewall. See [`DESIGN.md` 9.2](DESIGN.md#92-accidental-spend-guards-fallback-allowed).

## Licence

Cataly is licensed under the MIT License (see `LICENSE` and `NOTICE`), and so is every
contribution: by opening a pull request you license your change under MIT. Bring in only code you
wrote or may license under MIT. The `provenance` check (`scripts/provenance-check.sh`) refuses
history or names from projects Cataly takes nothing from
([`docs/provenance.md`](docs/provenance.md)).
