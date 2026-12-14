#!/usr/bin/env python3
"""Classify changed repository paths and build GitHub Actions job matrices.

Two modes are supported:
  1. Default classification mode: resolves changed files for pull requests and
     pushes to `dev`/`main`, emits boolean routing flags and matrix JSON to
     `$GITHUB_OUTPUT`, and prints a summary notice. Any lookup/diff error or
     unrecognized file path falls back to running the full release matrix.
  2. Rollup verification mode (`--verify-needs`): validates `$NEEDS` JSON in
     the `CI Required` job so skipped jobs pass only when classification
     disabled them, while any failure, cancellation, timeout, empty pass, or
     unexpectedly skipped required gate fails the rollup.
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import os
import re
import subprocess
import sys
import time
from typing import Any, Callable

HEX40 = re.compile(r"^[0-9a-f]{40}$")
ZERO_SHA = "0" * 40
DEV_REF = "refs/heads/dev"
MAIN_REF = "refs/heads/main"
FORCE_ALL_LABELS = frozenset({"ci:all", "ci:full"})
VALID_OS_CHOICES = frozenset({"release", "all", "linux", "macos", "windows"})

ALL_TARGETS: tuple[dict[str, Any], ...] = (
    {
        "target": "linux-x64",
        "family": "linux",
        "os": "ubuntu-24.04",
        "patience": 1,
        "test_jobs": "",
        "format": "ELF 64-bit LSB.*x86-64",
        "max_voice_bytes": 21990000,
        "max_bytes": 13120000,
        "max_idle_kb": 17720,
        "max_idle_anon_kb": 4700,
    },
    {
        "target": "linux-arm64",
        "family": "linux",
        "os": "ubuntu-24.04-arm",
        "patience": 1,
        "test_jobs": "",
        "format": "ELF 64-bit LSB.*ARM aarch64",
        "max_voice_bytes": 17940000,
        "max_bytes": 11260000,
        "max_idle_kb": 15900,
        "max_idle_anon_kb": 5200,
    },
    {
        "target": "darwin-arm64",
        "family": "macos",
        "os": "macos-latest",
        "patience": 3,
        "test_jobs": "1",
        "format": "Mach-O 64-bit.*arm64",
        "max_voice_bytes": 16770000,
        "max_bytes": 10130000,
        "max_idle_kb": 11300,
        "max_idle_anon_kb": 0,
    },
    {
        "target": "darwin-x64",
        "family": "macos",
        "os": "macos-15-intel",
        "patience": 3,
        "test_jobs": "1",
        "format": "Mach-O 64-bit.*x86_64",
        "max_voice_bytes": 20440000,
        "max_bytes": 11840000,
        "max_idle_kb": 7930,
        "max_idle_anon_kb": 0,
    },
    {
        "target": "windows-x64",
        "family": "windows",
        "os": "windows-latest",
        "patience": 3,
        "test_jobs": "1",
        "exe": ".exe",
    },
)

PLACEHOLDER_MATRIX: dict[str, Any] = {
    "include": [
        {
            "target": "none",
            "family": "linux",
            "os": "ubuntu-24.04",
            "runs_on": "ubuntu-24.04",
            "patience": 1,
            "test_jobs": "",
            "voice": False,
            "omp": "v19.1.1",
            "omp_name": "OMP",
        }
    ]
}

# Pure documentation and repository governance prose.
# Note: `docs/config-example.toml` is embedded in `src/config/mod.rs` via
# `include_str!` and is excluded explicitly by `is_doc_path`.
DOC_PATTERNS: tuple[str, ...] = (
    "README.md",
    "README.*.md",
    "CHANGELOG.md",
    "CONTRIBUTING.md",
    "CODE_OF_CONDUCT.md",
    "SECURITY.md",
    "DESIGN.md",
    "LICENSE",
    "LICENSE*",
    "NOTICE",
    "docs/*",
    "spec/*",
    "release-notes/*",
    ".github/*.md",
    ".github/ISSUE_TEMPLATE/*",
)

# Files that alter dependencies, toolchain, build configuration, or core CI
# runner mechanics; any change runs the full safety-net matrix.
CORE_CI_FULL_PATTERNS: tuple[str, ...] = (
    "Cargo.toml",
    "Cargo.lock",
    "crates/*/Cargo.toml",
    "crates/*/build.rs",
    "build.rs",
    "rust-toolchain.toml",
    ".cargo/*",
    ".gitattributes",
    ".github/workflows/ci.yml",
    ".github/actions/*",
    "scripts/ci-classify-changes.py",
)

# Auxiliary workflows and governance configs that do not alter product builds.
AUX_WORKFLOW_PATTERNS: tuple[str, ...] = (
    ".github/workflows/ci-watch.yml",
    ".github/workflows/omp-follow.yml",
    ".github/workflows/provenance.yml",
    ".github/workflows/publish-npm.yml",
    ".github/workflows/release-tag.yml",
    ".github/workflows/release.yml",
    ".github/workflows/soak.yml",
    ".github/dependabot.yml",
)

# Paths checked by `scripts/ci-docs-check.py` UTF-8 checks under `.github/`.
DOCS_UTF8_CHECKED_PATTERNS: tuple[str, ...] = (
    ".github/*.yml",
    ".github/*.yaml",
    ".github/*/*.yml",
    ".github/*/*.yaml",
)

DOCS_SCRIPT_PATTERNS: tuple[str, ...] = ("scripts/ci-docs-check.py",)

# Paths verified by Quality Guardrails' CI/packaging contract test suite
# without requiring full cross-platform product build & OMP contract matrices.
CI_GUARD_ONLY_PATTERNS: tuple[str, ...] = (
    *AUX_WORKFLOW_PATTERNS,
    "scripts/ci-classify-changes.py",
    "scripts/test_ci_classify_changes.py",
    "scripts/ci-watch.sh",
    "scripts/omp-follow.sh",
    "scripts/release-ci.sh",
    "scripts/release-publish.sh",
    "scripts/publish.sh",
    "scripts/release.sh",
    "scripts/npm-pack.sh",
    "scripts/provenance-check.sh",
    "tests/workflow_guards.rs",
    "tests/release_ci.rs",
    "tests/release_publish.rs",
    "tests/ci_watch.rs",
    "tests/omp_follow.rs",
    "tests/package.rs",
    "tests/package/manager.rs",
    "tests/publish.rs",
    "npm/*",
)

WORKFLOW_LINT_PATTERNS: tuple[str, ...] = (
    *AUX_WORKFLOW_PATTERNS,
    ".github/workflows/ci.yml",
    ".github/actions/*",
    ".githooks/*",
    ".gitignore",
    "install.sh",
    "scripts/*.sh",
    "scripts/cue/*",
    "scripts/ci-*.py",
    "scripts/test_ci_*.py",
    "tests/workflow_guards.rs",
)

DENY_ONLY_PATTERNS: tuple[str, ...] = (
    "deny.toml",
    "scripts/dependency-ceilings",
    "scripts/dependency-count.sh",
)

CLIPPY_CONFIG_PATTERNS: tuple[str, ...] = ("clippy.toml",)

# Non-embedded TypeScript bridge test/tooling files checked solely by Bun.
EXTENSION_ONLY_PATTERNS: tuple[str, ...] = (
    "extension/*.test.ts",
    "extension/fakes.ts",
    "extension/tsconfig.json",
    "extension/package.json",
    "extension/bun.lock",
)

# TypeScript bridge sources embedded into Rust via `include_str!` in
# `src/omp/extension.rs`.
EMBEDDED_EXTENSION_PATTERNS: tuple[str, ...] = (
    "extension/cataly.ts",
    "extension/worker-memory.ts",
)

NPM_ONLY_PATTERNS: tuple[str, ...] = (
    "npm/*",
    "scripts/npm-pack.sh",
)

POWERSHELL_PATTERNS: tuple[str, ...] = (
    "*.ps1",
    "scripts/*.ps1",
    "install.ps1",
)

VOICE_PATTERNS: tuple[str, ...] = (
    "crates/voice/*",
    "src/cli/setup_voice.rs",
    "src/config/voice.rs",
    "src/host/voice.rs",
    "src/host/voice/*",
    "src/hub/voice.rs",
    "src/jobs/ops/voice.rs",
    "tests/live_voice.rs",
    "tests/voice_hub.rs",
    "tests/support/*voice*",
)

# Files with `target_os = "macos"` code or macOS packaging/signing logic.
PLATFORM_MACOS_PATTERNS: tuple[str, ...] = (
    "*macos*",
    "*darwin*",
    "scripts/macos-code-sign.sh",
    "install.sh",
    "src/cli/setup.rs",
    "src/host/voice/codex.rs",
    "src/sys/ancestry.rs",
    "src/sys/host.rs",
    "src/sys/install.rs",
    "src/sys/notify.rs",
    "src/sys/paths.rs",
    "src/sys/release.rs",
    "src/sys/service.rs",
    "src/worker/attempt.rs",
    "src/worker/workspace.rs",
    "tests/install.rs",
    "tests/setup.rs",
    "tests/worker_ack.rs",
    "tests/workers.rs",
)

# Files with Windows-specific crates, scripts, or `cfg(windows)` paths.
PLATFORM_WINDOWS_PATTERNS: tuple[str, ...] = (
    *POWERSHELL_PATTERNS,
    "crates/windows-setup/*",
    "*windows*",
    "src/host/voice/codex.rs",
    "src/sys/package.rs",
    "src/sys/release.rs",
)

RELEASE_BUDGET_PATTERNS: tuple[str, ...] = (
    "src/sys/release.rs",
    "scripts/third-party-notices.sh",
)

SMOKE_PATTERNS: tuple[str, ...] = (
    "install.sh",
    "install.ps1",
    "scripts/windows-smoke.ps1",
    "scripts/build-windows-setup.ps1",
    "scripts/macos-code-sign.sh",
    "crates/windows-setup/*",
    "src/cli/install.rs",
    "src/sys/install.rs",
    "src/sys/install/*",
)

LATEST_OMP_PATTERNS: tuple[str, ...] = (
    "src/omp/*",
    *EMBEDDED_EXTENSION_PATTERNS,
    "tests/contract*",
)

KNOWN_RUST_PATTERNS: tuple[str, ...] = (
    "src/*",
    "crates/*",
    "tests/*",
    "assets/*",
    "docs/config-example.toml",
    "scripts/ci-free-disk.sh",
    "scripts/ci-test.sh",
    "scripts/ci-omp.sh",
    "scripts/third-party-notices.sh",
    "scripts/macos-code-sign.sh",
    *POWERSHELL_PATTERNS,
    *EMBEDDED_EXTENSION_PATTERNS,
    "install.sh",
)

REQUIRED_BOOLEAN_KEYS: tuple[str, ...] = (
    "code",
    "docs",
    "docs_only",
    "workflows",
    "powershell",
    "deny",
    "extension",
    "rust",
    "rust_lint",
    "ci_guards",
    "voice",
    "platform_macos",
    "platform_windows",
    "full_matrix",
    "essentials",
    "has_build",
    "has_release",
    "has_contract",
    "has_smoke",
)


class OmpReleaseError(RuntimeError):
    """Raised when latest stock OMP tag lookup fails for a run that requires it."""


def matches(path: str, patterns: tuple[str, ...]) -> bool:
    return any(fnmatch.fnmatchcase(path, pattern) for pattern in patterns)


def is_doc_path(path: str) -> bool:
    if path == "docs/config-example.toml":
        return False
    return matches(path, DOC_PATTERNS)


def is_known_path(path: str) -> bool:
    return (
        is_doc_path(path)
        or matches(path, CORE_CI_FULL_PATTERNS)
        or matches(path, CI_GUARD_ONLY_PATTERNS)
        or matches(path, DOCS_SCRIPT_PATTERNS)
        or matches(path, WORKFLOW_LINT_PATTERNS)
        or matches(path, DENY_ONLY_PATTERNS)
        or matches(path, CLIPPY_CONFIG_PATTERNS)
        or matches(path, EXTENSION_ONLY_PATTERNS)
        or matches(path, NPM_ONLY_PATTERNS)
        or matches(path, KNOWN_RUST_PATTERNS)
    )


def parse_attempt(value: str | None) -> int:
    try:
        num = int(value or "")
    except ValueError:
        return 0
    return num if num > 0 else 0


def parse_labels(raw: str | None) -> set[str]:
    if not raw or not raw.strip():
        return set()
    stripped = raw.strip()
    if stripped.startswith("["):
        try:
            loaded = json.loads(stripped)
            if isinstance(loaded, list):
                return {str(item).strip() for item in loaded if str(item).strip()}
        except json.JSONDecodeError:
            return set()
    return {item.strip() for item in stripped.split(",") if item.strip()}


def full_flags(*, all_five_targets: bool = False) -> dict[str, Any]:
    return {
        "category": "full",
        "code": True,
        "docs": True,
        "docs_only": False,
        "workflows": True,
        "powershell": True,
        "deny": True,
        "extension": True,
        "rust": True,
        "rust_lint": True,
        "ci_guards": True,
        "voice": True,
        "platform_macos": True,
        "platform_windows": True,
        "full_matrix": True,
        "essentials": False,
        "latest_omp": True,
        "release_gates": True,
        "smoke_gates": True,
        "all_five_targets": all_five_targets,
    }


def docs_only_flags() -> dict[str, Any]:
    return {
        "category": "docs_only",
        "code": False,
        "docs": True,
        "docs_only": True,
        "workflows": False,
        "powershell": False,
        "deny": False,
        "extension": False,
        "rust": False,
        "rust_lint": False,
        "ci_guards": False,
        "voice": False,
        "platform_macos": False,
        "platform_windows": False,
        "full_matrix": False,
        "essentials": False,
        "latest_omp": False,
        "release_gates": False,
        "smoke_gates": False,
        "all_five_targets": False,
    }


def classify(
    event: str,
    files: list[str] | None,
    *,
    ref: str = "",
    attempt: int = 1,
    labels: set[str] | list[str] | None = None,
) -> dict[str, Any]:
    """Classify changed *files* into CI lane flags.

    Returns a dictionary of routing flags. Unknown events, non-dev/main pushes,
    release tags, dev reruns, empty/failed diffs, core CI/lock edits, PR
    `ci:all`/`ci:full` labels, and unrecognized paths resolve to `full_flags()`.
    """
    label_set = set(labels or ())
    if event == "pull_request" and (label_set & FORCE_ALL_LABELS):
        return full_flags(all_five_targets=True)

    is_pr = event == "pull_request"
    is_dev_push = event == "push" and ref == DEV_REF and attempt == 1
    is_main_push = event == "push" and ref == MAIN_REF

    if not (is_pr or is_dev_push or is_main_push):
        return full_flags(all_five_targets=(event == "schedule"))

    if not files:
        return full_flags()

    unknown = [p for p in files if not is_known_path(p)]
    if unknown:
        return full_flags()

    all_docs = all(is_doc_path(p) for p in files)
    if all_docs:
        return docs_only_flags()

    # Main branch pushes with any non-doc change always run the full release matrix
    # so `scripts/release-ci.sh` has complete exact-commit release evidence.
    if is_main_push:
        return full_flags()

    if any(matches(p, CORE_CI_FULL_PATTERNS) for p in files):
        return full_flags()

    docs = any(
        is_doc_path(p)
        or matches(p, DOCS_SCRIPT_PATTERNS)
        or matches(p, DOCS_UTF8_CHECKED_PATTERNS)
        for p in files
    )
    workflows = any(matches(p, WORKFLOW_LINT_PATTERNS) for p in files)
    powershell = any(matches(p, POWERSHELL_PATTERNS) for p in files)
    deny = any(matches(p, DENY_ONLY_PATTERNS) for p in files)
    extension = any(
        matches(p, EXTENSION_ONLY_PATTERNS)
        or matches(p, EMBEDDED_EXTENSION_PATTERNS)
        or matches(p, NPM_ONLY_PATTERNS)
        for p in files
    )
    rust = any(
        matches(p, KNOWN_RUST_PATTERNS) and not matches(p, CI_GUARD_ONLY_PATTERNS)
        for p in files
    )
    rust_lint = rust or any(matches(p, CLIPPY_CONFIG_PATTERNS) for p in files)
    ci_guards = rust or any(matches(p, CI_GUARD_ONLY_PATTERNS) for p in files)
    voice = any(matches(p, VOICE_PATTERNS) for p in files)
    platform_macos = (is_pr and "macos" in label_set) or any(
        matches(p, PLATFORM_MACOS_PATTERNS) for p in files
    )
    platform_windows = (is_pr and "windows" in label_set) or any(
        matches(p, PLATFORM_WINDOWS_PATTERNS) for p in files
    )
    release_gates = any(matches(p, RELEASE_BUDGET_PATTERNS) for p in files)
    smoke_gates = any(matches(p, SMOKE_PATTERNS) for p in files)
    latest_omp = any(matches(p, LATEST_OMP_PATTERNS) for p in files)

    if rust:
        category = "code"
    elif all(
        matches(p, EXTENSION_ONLY_PATTERNS) or is_doc_path(p) for p in files
    ):
        category = "extension_only"
    elif all(matches(p, NPM_ONLY_PATTERNS) or is_doc_path(p) for p in files):
        category = "npm_only"
    elif all(
        matches(p, DENY_ONLY_PATTERNS)
        or matches(p, CLIPPY_CONFIG_PATTERNS)
        or matches(p, (".githooks/*", ".gitignore"))
        or is_doc_path(p)
        for p in files
    ):
        category = "tooling_only"
    elif workflows or ci_guards:
        category = "workflows_only"
    else:
        return full_flags()

    return {
        "category": category,
        "code": True,
        "docs": docs,
        "docs_only": False,
        "workflows": workflows,
        "powershell": powershell,
        "deny": deny,
        "extension": extension,
        "rust": rust,
        "rust_lint": rust_lint,
        "ci_guards": ci_guards,
        "voice": voice,
        "platform_macos": platform_macos,
        "platform_windows": platform_windows,
        "full_matrix": False,
        "essentials": rust and not platform_macos and not platform_windows,
        "latest_omp": latest_omp,
        "release_gates": release_gates,
        "smoke_gates": smoke_gates,
        "all_five_targets": False,
    }


def fetch_dev_runs(repo: str, workflow: str) -> str | None:
    url = (
        f"repos/{repo}/actions/workflows/{workflow}/runs"
        "?branch=dev&event=push&status=success&per_page=20"
    )
    try:
        out = subprocess.run(
            ["gh", "api", url], capture_output=True, text=True, timeout=30
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    return out.stdout if out.returncode == 0 else None


def fetch_pr_labels(repo: str, pr: str) -> set[str]:
    if not repo or not pr:
        return set()
    try:
        out = subprocess.run(
            ["gh", "api", f"repos/{repo}/issues/{pr}/labels", "--jq", ".[].name"],
            capture_output=True,
            text=True,
            timeout=30,
        )
    except (OSError, subprocess.TimeoutExpired):
        return set()
    if out.returncode != 0:
        return set()
    return {line.strip() for line in out.stdout.splitlines() if line.strip()}


def fetch_latest_omp_tag() -> str:
    for attempt in range(1, 4):
        try:
            out = subprocess.run(
                [
                    "gh",
                    "release",
                    "view",
                    "--repo",
                    "can1357/oh-my-pi",
                    "--json",
                    "tagName",
                    "--jq",
                    ".tagName",
                ],
                capture_output=True,
                text=True,
                timeout=30,
            )
            tag = out.stdout.strip()
            if out.returncode == 0 and tag:
                return tag
        except (OSError, subprocess.TimeoutExpired):
            pass
        print(
            f"Transient OMP release lookup failure (attempt {attempt}/3); retrying",
            file=sys.stderr,
        )
        if attempt < 3:
            time.sleep(attempt * 3)
    raise OmpReleaseError("Failed to resolve latest stock OMP release")


def last_green_sha(
    repo: str,
    workflow: str,
    *,
    exclude_head: str = "",
    fetch: Callable[[str, str], str | None] = fetch_dev_runs,
) -> str | None:
    if not repo or not workflow:
        return None
    try:
        raw = fetch(repo, workflow)
        if not raw:
            return None
        runs = json.loads(raw)["workflow_runs"]
    except Exception:
        return None
    if not isinstance(runs, list):
        return None
    for run in runs:
        if not isinstance(run, dict):
            continue
        sha = run.get("head_sha")
        if (
            isinstance(sha, str)
            and HEX40.fullmatch(sha)
            and sha != exclude_head
        ):
            return sha
    return None


def head_in_origin_main(head: str, cwd: str | None = None) -> bool | None:
    try:
        res = subprocess.run(
            ["git", "merge-base", "--is-ancestor", head, "origin/main"],
            capture_output=True,
            text=True,
            timeout=30,
            cwd=cwd,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    return {0: True, 1: False}.get(res.returncode)


def changed_files(
    base: str,
    head: str,
    *,
    three_dot: bool = True,
    cwd: str | None = None,
) -> list[str] | None:
    spec = f"{base}{'...' if three_dot else '..'}{head}"
    try:
        out = subprocess.run(
            ["git", "diff", "--name-only", "-z", "--no-renames", spec],
            check=True,
            capture_output=True,
            timeout=30,
            cwd=cwd,
            encoding="utf-8",
            errors="surrogateescape",
        ).stdout
    except (subprocess.CalledProcessError, OSError, subprocess.TimeoutExpired):
        return None
    return [path for path in out.split("\0") if path]


def resolve_files(
    args: argparse.Namespace,
    attempt: int,
    *,
    fetch: Callable[[str, str], str | None] = fetch_dev_runs,
    cwd: str | None = None,
) -> tuple[list[str] | None, str]:
    where = (
        f"{args.event or 'unknown event'} on {args.ref or 'unknown ref'}, "
        f"attempt {attempt}"
    )
    if args.files_from:
        with open(args.files_from, encoding="utf-8") as handle:
            files = [line.strip() for line in handle if line.strip()]
        return files, f"{where}: {len(files)} file(s) from {args.files_from}"

    if args.event == "pull_request":
        if not (args.base and args.head):
            return None, f"{where}: missing base or head SHA; running full matrix"
        files = changed_files(args.base, args.head, three_dot=True, cwd=cwd)
        if files is None:
            return None, (
                f"{where}: cannot diff {args.base}...{args.head}; running full matrix"
            )
        return files, f"{where}: {len(files)} changed file(s) in {args.base}...{args.head}"

    if args.event == "push" and args.ref == MAIN_REF:
        base = args.base or args.before
        if not (base and base != ZERO_SHA and HEX40.fullmatch(base) and args.head):
            return None, f"{where}: no valid before SHA on main; running full matrix"
        files = changed_files(base, args.head, three_dot=False, cwd=cwd)
        if files is None:
            return None, f"{where}: cannot diff {base}..{args.head}; running full matrix"
        return files, f"{where}: {len(files)} changed file(s) in {base}..{args.head}"

    if args.event == "push" and args.ref == DEV_REF and attempt == 1:
        if not args.head:
            return None, f"{where}: missing head SHA; running full matrix"
        in_main = head_in_origin_main(args.head, cwd=cwd)
        if in_main is not False:
            state = (
                "is already in origin/main"
                if in_main
                else "could not be checked against origin/main"
            )
            return None, f"{where}: {args.head} {state}; running full matrix"
        if args.base:
            base, source = args.base, "--base"
        else:
            base = last_green_sha(
                args.repo, args.workflow, exclude_head=args.head, fetch=fetch
            )
            source = (
                f"last successful push run of {args.workflow or '(no workflow)'} on dev"
            )
            if base is None:
                return None, f"{where}: no {source}; running full matrix"
        files = changed_files(base, args.head, three_dot=False, cwd=cwd)
        if files is None:
            return None, f"{where}: cannot diff {base}..{args.head}; running full matrix"
        return files, (
            f"{where}: compared with {base} ({source}): {len(files)} changed file(s)"
        )

    return None, f"{where} always runs full matrix"


def build_matrices(
    flags: dict[str, Any],
    *,
    event: str,
    os_choice: str,
    resolve_latest_omp: Callable[[], str] = fetch_latest_omp_tag,
) -> tuple[dict[str, Any], str]:
    """Build workflow matrices and `has_*` flags from classification *flags*."""
    if os_choice not in VALID_OS_CHOICES:
        raise ValueError(f"unsupported --os value: {os_choice!r}")

    if not flags["rust"] and event != "schedule":
        return (
            {
                "has_build": False,
                "has_release": False,
                "has_contract": False,
                "has_smoke": False,
                "matrix": PLACEHOLDER_MATRIX,
                "build_matrix": PLACEHOLDER_MATRIX,
                "contract_matrix": PLACEHOLDER_MATRIX,
                "smoke_matrix": PLACEHOLDER_MATRIX,
            },
            "",
        )

    if event == "schedule":
        selected_raw = list(ALL_TARGETS)
    elif event == "workflow_dispatch":
        if os_choice == "all":
            selected_raw = list(ALL_TARGETS)
        elif os_choice == "release":
            selected_raw = [t for t in ALL_TARGETS if t["target"] != "darwin-x64"]
        else:
            selected_raw = [t for t in ALL_TARGETS if t["family"] == os_choice]
    elif flags["full_matrix"]:
        if flags.get("all_five_targets") or os_choice == "all":
            selected_raw = list(ALL_TARGETS)
        else:
            selected_raw = [t for t in ALL_TARGETS if t["target"] != "darwin-x64"]
    else:
        selected_raw = [
            t
            for t in ALL_TARGETS
            if t["family"] == "linux"
            or (t["target"] == "darwin-arm64" and flags["platform_macos"])
            or (t["family"] == "windows" and flags["platform_windows"])
        ]

    selected = [{**t, "runs_on": t["os"]} for t in selected_raw]
    matrix = {"include": selected}

    build_include: list[dict[str, Any]] = []
    for entry in selected:
        build_include.append({**entry, "voice": False})
        if flags["full_matrix"] or flags["voice"] or entry["target"] == "linux-x64":
            build_include.append({**entry, "voice": True})
    build_matrix = {"include": build_include}

    has_release = bool(flags["full_matrix"] or flags["release_gates"])
    has_smoke = bool(flags["full_matrix"] or flags["smoke_gates"])
    smoke_matrix = matrix if has_smoke else PLACEHOLDER_MATRIX

    darwin_voice = any(e["target"] == "darwin-arm64" for e in selected) and bool(
        flags["full_matrix"] or flags["voice"] or event == "workflow_dispatch"
    )
    need_latest_omp = bool(
        event == "schedule" or flags["full_matrix"] or flags["latest_omp"]
    )
    latest_tag = resolve_latest_omp() if (need_latest_omp or darwin_voice) else ""

    contract_include: list[dict[str, Any]] = []
    for entry in selected:
        contract_include.append(
            {**entry, "omp": "v19.1.1", "omp_name": "OMP", "voice": False}
        )
        if latest_tag and (need_latest_omp or entry["target"] == "darwin-arm64"):
            contract_include.append(
                {
                    **entry,
                    "omp": latest_tag,
                    "omp_name": "latest OMP",
                    "voice": True,
                }
            )
    contract_matrix = {"include": contract_include}

    return (
        {
            "has_build": True,
            "has_release": has_release,
            "has_contract": True,
            "has_smoke": has_smoke,
            "matrix": matrix,
            "build_matrix": build_matrix,
            "contract_matrix": contract_matrix,
            "smoke_matrix": smoke_matrix,
        },
        latest_tag,
    )


def verify_needs(needs: dict[str, Any]) -> tuple[bool, list[str]]:
    """Validate GitHub Actions `needs` JSON for the `CI Required` rollup job."""
    errors: list[str] = []
    if not isinstance(needs, dict) or not needs:
        return False, ["needs payload is empty or invalid"]

    targets = needs.get("targets")
    if not isinstance(targets, dict) or targets.get("result") != "success":
        actual = targets.get("result") if isinstance(targets, dict) else "missing"
        errors.append(f"targets job did not succeed (result={actual})")
        return False, errors

    outputs = targets.get("outputs")
    if not isinstance(outputs, dict):
        errors.append("targets job produced no outputs")
        return False, errors

    for key in REQUIRED_BOOLEAN_KEYS:
        val = outputs.get(key)
        if val not in ("true", "false"):
            errors.append(f"targets produced invalid {key}={val!r}; expected 'true' or 'false'")

    bad = [
        f"{job}:{info.get('result')}"
        for job, info in sorted(needs.items())
        if isinstance(info, dict) and info.get("result") not in ("success", "skipped")
    ]
    if bad:
        errors.append(f"downstream gate failure(s): {', '.join(bad)}")

    succeeded = [
        job
        for job, info in sorted(needs.items())
        if job != "targets" and isinstance(info, dict) and info.get("result") == "success"
    ]
    if not succeeded:
        errors.append("every downstream gate was skipped; refusing empty pass")

    expected_jobs: list[tuple[str, bool]] = [
        ("docs", outputs.get("docs") == "true"),
        ("workflow-lint", outputs.get("workflows") == "true"),
        ("powershell-syntax", outputs.get("powershell") == "true"),
        ("deny", outputs.get("deny") == "true"),
        ("extension", outputs.get("extension") == "true"),
        (
            "quality",
            outputs.get("rust") == "true"
            or outputs.get("rust_lint") == "true"
            or outputs.get("ci_guards") == "true",
        ),
        ("build", outputs.get("has_build") == "true"),
        ("release", outputs.get("has_release") == "true"),
        ("contract", outputs.get("has_contract") == "true"),
        ("smoke", outputs.get("has_smoke") == "true"),
    ]
    for job_id, must_run in expected_jobs:
        if not must_run:
            continue
        info = needs.get(job_id)
        result = info.get("result") if isinstance(info, dict) else "missing"
        if result != "success":
            errors.append(
                f"expected active gate '{job_id}' to succeed, got result={result!r}"
            )

    return len(errors) == 0, errors


def build_parser() -> argparse.ArgumentParser:
    env = os.environ.get
    p = argparse.ArgumentParser()
    p.add_argument("--verify-needs", action="store_true")
    p.add_argument("--event", default=env("GITHUB_EVENT_NAME", ""))
    p.add_argument("--ref", default=env("GITHUB_REF", ""))
    p.add_argument("--attempt", default=env("GITHUB_RUN_ATTEMPT", ""))
    p.add_argument("--workflow", default="ci.yml")
    p.add_argument("--repo", default=env("GITHUB_REPOSITORY", ""))
    p.add_argument("--pr", default="")
    p.add_argument("--base", default="")
    p.add_argument("--before", default="")
    p.add_argument("--head", default="")
    p.add_argument("--os", dest="os_choice", default="release")
    p.add_argument("--labels", default=env("PR_LABELS", ""))
    p.add_argument("--files-from", default="")
    return p


def emit_outputs(
    flags: dict[str, Any],
    matrices: dict[str, Any],
    *,
    notice: str,
    latest_tag: str,
    github_output: str | None,
) -> None:
    ordered_pairs: list[tuple[str, str]] = [("category", str(flags["category"]))]
    for key in REQUIRED_BOOLEAN_KEYS:
        source = matrices if key in matrices else flags
        ordered_pairs.append((key, "true" if source[key] else "false"))
    for key in ("matrix", "build_matrix", "contract_matrix", "smoke_matrix"):
        ordered_pairs.append(
            (key, json.dumps(matrices[key], separators=(",", ":")))
        )

    lines = [f"{k}={v}" for k, v in ordered_pairs]
    if latest_tag:
        print(f"OMP latest release: {latest_tag}")
    print("\n".join(lines))
    print(
        f"::notice::{notice}; category={flags['category']} "
        f"rust={str(flags['rust']).lower()} "
        f"macos={str(flags['platform_macos']).lower()} "
        f"windows={str(flags['platform_windows']).lower()} "
        f"full_matrix={str(flags['full_matrix']).lower()}"
    )
    if github_output:
        with open(github_output, "a", encoding="utf-8") as handle:
            handle.write("\n".join(lines) + "\n")


def run_verify_needs() -> int:
    raw = os.environ.get("NEEDS", "")
    try:
        needs = json.loads(raw) if raw.strip() else {}
    except json.JSONDecodeError as exc:
        print(f"::error::failed to parse NEEDS JSON: {exc}", file=sys.stderr)
        return 1

    if isinstance(needs, dict):
        for job, info in sorted(needs.items()):
            res = info.get("result") if isinstance(info, dict) else "unknown"
            print(f"{res}\t{job}")

    ok, errors = verify_needs(needs)
    if not ok:
        for err in errors:
            print(f"::error::{err}", file=sys.stderr)
        return 1
    return 0


def main(
    argv: list[str] | None = None,
    *,
    fetch: Callable[[str, str], str | None] = fetch_dev_runs,
    resolve_latest_omp: Callable[[], str] = fetch_latest_omp_tag,
    resolve_pr_labels: Callable[[str, str], set[str]] = fetch_pr_labels,
) -> int:
    args = build_parser().parse_args(argv)
    if args.verify_needs:
        return run_verify_needs()

    if args.os_choice not in VALID_OS_CHOICES:
        print(f"::error::invalid --os value: {args.os_choice}", file=sys.stderr)
        return 2

    github_output = os.environ.get("GITHUB_OUTPUT")
    try:
        attempt = parse_attempt(args.attempt)
        labels = parse_labels(args.labels)
        if args.event == "pull_request" and args.pr and args.repo:
            labels |= resolve_pr_labels(args.repo, args.pr)
        files, notice = resolve_files(args, attempt, fetch=fetch)
        flags = classify(
            args.event, files, ref=args.ref, attempt=attempt, labels=labels
        )
        if files is not None and not files:
            notice += "; empty diff, running full matrix"
        matrices, latest_tag = build_matrices(
            flags,
            event=args.event,
            os_choice=args.os_choice,
            resolve_latest_omp=resolve_latest_omp,
        )
    except OmpReleaseError as exc:
        print(f"::error::{exc}", file=sys.stderr)
        return 1
    except Exception as exc:
        print(
            f"::warning::path classification failed ({exc}); falling back to full matrix",
            file=sys.stderr,
        )
        flags = full_flags(all_five_targets=(args.event == "schedule"))
        matrices, latest_tag = build_matrices(
            flags,
            event=args.event,
            os_choice=args.os_choice,
            resolve_latest_omp=resolve_latest_omp,
        )
        notice = f"fallback to full matrix after error: {exc}"

    emit_outputs(
        flags,
        matrices,
        notice=notice,
        latest_tag=latest_tag,
        github_output=github_output,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
