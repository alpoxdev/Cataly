# Security Policy

## Supported Versions

Cataly maintains security fixes for the latest release and supports clean upgrades and rollbacks
across the two preceding releases (`CONTRIBUTING.md` -> Supported range).

| Release | Security Support |
| --- | --- |
| Latest `v0.x` release | Actively supported |
| Previous two `v0.x` releases | Upgrade / rollback compatibility window |
| Older releases | Unsupported; upgrade to the latest release |

## Reporting a Vulnerability

Do **not** open a public GitHub issue or pull request for security vulnerabilities.

Instead, use GitHub's **Private Vulnerability Reporting** flow:

1. Open the **Security** tab of this repository.
2. Select **Advisories** -> **Report a vulnerability**.
3. Provide a clear description of the issue, affected Cataly version (`cataly version --json`),
   platform/target, reproduction steps or proof of concept, and suggested mitigation if known.

### What to Expect

- **Acknowledgement:** within 48 hours of receipt.
- **Initial assessment:** within 5 business days, including severity triage and next steps.
- **Coordinated disclosure:** we work with reporters to ship a verified fix and release before
  publishing an advisory.

## Security Scope and Boundaries

### In Scope

- Signature and digest verification in `install.sh`, `install.ps1`, `cataly update`, and
  `SHA256SUMS` / `SHA256SUMS.sig` Ed25519 validation
- Owner identity checks and approval gating across Discord, Telegram, Slack, and phone bridges
- Local IPC authorization (Unix domain socket permissions, Windows named pipe ACLs and peer PID checks)
- SSH worker host-key pinning and remote execution dispatch
- Credential handling, redaction in logs/events, and accidental secret leakage
- Supply-chain integrity across Rust crates (`deny.toml`), npm packages, and GitHub Actions workflows

### Documented Non-Sandbox Boundaries

As documented in [`DESIGN.md` §9.2](DESIGN.md#92-accidental-spend-guards-fallback-allowed) and
[`CONTRIBUTING.md`](CONTRIBUTING.md#hosted-tool-safety):

- Owner-installed OMP extensions, MCP servers, language servers, and debug adapters run as trusted
  owner code rather than isolated sandboxes.
- Cataly's shell veto is an accidental-command guard, not an OS-level containment boundary.
- Provider billing ceilings (`NO_REDEEM` and usage limits) are accidental-spend guards rather than a
  cryptographic or network billing firewall.
