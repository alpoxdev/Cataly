"""Unit tests for Cataly's CI path classifier and rollup gate verifier."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

MODULE_PATH = Path(__file__).resolve().with_name("ci-classify-changes.py")
SPEC = importlib.util.spec_from_file_location("ci_classify_changes", MODULE_PATH)
assert SPEC is not None and SPEC.loader is not None
MOD = importlib.util.module_from_spec(SPEC)
sys.modules["ci_classify_changes"] = MOD
SPEC.loader.exec_module(MOD)


def pr(*files: str, labels: set[str] | None = None) -> dict:
    return MOD.classify("pull_request", list(files), labels=labels)


def dev_push(*files: str, attempt: int = 1) -> dict:
    return MOD.classify("push", list(files), ref="refs/heads/dev", attempt=attempt)


def main_push(*files: str) -> dict:
    return MOD.classify("push", list(files), ref="refs/heads/main", attempt=1)


def runs_payload(*shas: str) -> str:
    return json.dumps({"workflow_runs": [{"head_sha": sha} for sha in shas]})


def make_needs(outputs: dict[str, str], job_results: dict[str, str]) -> dict:
    needs: dict = {"targets": {"result": "success", "outputs": outputs}}
    for job_id, result in job_results.items():
        needs[job_id] = {"result": result}
    return needs


def outputs_for(flags: dict, *, event: str = "push", os_choice: str = "release") -> dict[str, str]:
    matrices, _ = MOD.build_matrices(
        flags,
        event=event,
        os_choice=os_choice,
        resolve_latest_omp=lambda: "v19.6.1",
    )
    out = {"category": str(flags["category"])}
    for key in MOD.REQUIRED_BOOLEAN_KEYS:
        src = matrices if key in matrices else flags
        out[key] = "true" if src[key] else "false"
    return out


class ClassificationContractTests(unittest.TestCase):
    def test_docs_only_skips_code_and_embedded_config_example_forces_rust(self) -> None:
        docs_files = (
            "README.md",
            "README.ko.md",
            "docs/ci-and-releasing.md",
            "docs/flow-light.svg",
            "spec/lane-lifecycle.md",
            "release-notes/v0.2.19.md",
            ".github/ISSUE_TEMPLATE/bug_report.yml",
        )
        for result in (pr(*docs_files), dev_push(*docs_files), main_push(*docs_files)):
            self.assertEqual(result["category"], "docs_only")
            self.assertTrue(result["docs"])
            self.assertTrue(result["docs_only"])
            self.assertFalse(result["code"])
            self.assertFalse(result["rust"])
            self.assertFalse(result["workflows"])
            self.assertFalse(result["extension"])

        embedded_cfg = dev_push("docs/config-example.toml")
        self.assertEqual(embedded_cfg["category"], "code")
        self.assertTrue(embedded_cfg["rust"])
        self.assertFalse(embedded_cfg["docs_only"])

    def test_auxiliary_workflows_run_fast_guards_while_core_ci_runs_full_matrix(self) -> None:
        aux = dev_push(
            ".github/workflows/soak.yml",
            ".github/dependabot.yml",
            "scripts/release-publish.sh",
            "tests/release_publish.rs",
        )
        self.assertEqual(aux["category"], "workflows_only")
        self.assertTrue(aux["workflows"])
        self.assertTrue(aux["ci_guards"])
        self.assertTrue(aux["docs"])
        self.assertFalse(aux["rust"])
        self.assertFalse(aux["extension"])
        self.assertFalse(aux["deny"])
        self.assertFalse(aux["powershell"])

        for core_file in (
            ".github/workflows/ci.yml",
            ".github/actions/setup/action.yml",
            "scripts/ci-classify-changes.py",
        ):
            with self.subTest(core_file=core_file):
                res = dev_push(core_file)
                self.assertEqual(res["category"], "full")
                self.assertTrue(res["full_matrix"])
                self.assertTrue(res["platform_macos"])
                self.assertTrue(res["platform_windows"])

    def test_tooling_only_configs_trigger_only_matching_gate(self) -> None:
        deny = dev_push("deny.toml", "scripts/dependency-ceilings")
        self.assertEqual(deny["category"], "tooling_only")
        self.assertTrue(deny["deny"])
        self.assertFalse(deny["rust"])
        self.assertFalse(deny["workflows"])

        clippy = dev_push("clippy.toml")
        self.assertEqual(clippy["category"], "tooling_only")
        self.assertTrue(clippy["rust_lint"])
        self.assertFalse(clippy["rust"])
        self.assertFalse(clippy["deny"])

        hook = dev_push(".githooks/pre-commit")
        self.assertEqual(hook["category"], "tooling_only")
        self.assertTrue(hook["workflows"])
        self.assertFalse(hook["rust"])
        self.assertFalse(hook["ci_guards"])

    def test_extension_only_vs_embedded_bridge_and_npm_packaging(self) -> None:
        ext_only = dev_push("extension/cataly.test.ts", "extension/tsconfig.json", "extension/bun.lock")
        self.assertEqual(ext_only["category"], "extension_only")
        self.assertTrue(ext_only["extension"])
        self.assertFalse(ext_only["rust"])
        self.assertFalse(ext_only["ci_guards"])

        embedded = dev_push("extension/cataly.ts")
        self.assertEqual(embedded["category"], "code")
        self.assertTrue(embedded["extension"])
        self.assertTrue(embedded["rust"])
        self.assertTrue(embedded["latest_omp"])
        self.assertFalse(embedded["platform_macos"])
        self.assertFalse(embedded["platform_windows"])

        npm_only = dev_push("npm/cataly/package.json", "scripts/npm-pack.sh")
        self.assertEqual(npm_only["category"], "npm_only")
        self.assertTrue(npm_only["extension"])
        self.assertTrue(npm_only["ci_guards"])
        self.assertTrue(npm_only["workflows"])
        self.assertFalse(npm_only["rust"])

    def test_portable_rust_vs_voice_macos_and_windows_matrix_expansion(self) -> None:
        portable = dev_push("src/lanes/life.rs")
        self.assertEqual(portable["category"], "code")
        self.assertTrue(portable["rust"])
        self.assertFalse(portable["platform_macos"])
        self.assertFalse(portable["platform_windows"])
        self.assertFalse(portable["voice"])
        self.assertFalse(portable["docs"])
        self.assertFalse(portable["workflows"])
        self.assertFalse(portable["powershell"])
        self.assertFalse(portable["deny"])
        self.assertFalse(portable["extension"])

        matrices, latest = MOD.build_matrices(
            portable,
            event="push",
            os_choice="release",
            resolve_latest_omp=lambda: self.fail("latest OMP lookup should be skipped"),
        )
        self.assertEqual(latest, "")
        self.assertFalse(matrices["has_release"])
        self.assertFalse(matrices["has_smoke"])
        self.assertEqual(
            [e["target"] for e in matrices["matrix"]["include"]],
            ["linux-x64", "linux-arm64"],
        )
        self.assertEqual(
            [(e["target"], e["voice"]) for e in matrices["build_matrix"]["include"]],
            [("linux-x64", False), ("linux-x64", True), ("linux-arm64", False)],
        )
        self.assertEqual(
            [
                (e["target"], e["omp_name"], e["voice"])
                for e in matrices["contract_matrix"]["include"]
            ],
            [("linux-x64", "OMP", False), ("linux-arm64", "OMP", False)],
        )

        voice_res = dev_push("crates/voice/src/lib.rs")
        voice_mat, _ = MOD.build_matrices(voice_res, event="push", os_choice="release")
        self.assertEqual(
            [(e["target"], e["voice"]) for e in voice_mat["build_matrix"]["include"]],
            [
                ("linux-x64", False),
                ("linux-x64", True),
                ("linux-arm64", False),
                ("linux-arm64", True),
            ],
        )

        mac_res = dev_push("src/sys/service.rs")
        self.assertTrue(mac_res["platform_macos"])
        self.assertFalse(mac_res["platform_windows"])
        mac_mat, _ = MOD.build_matrices(mac_res, event="push", os_choice="release")
        self.assertEqual(
            [e["target"] for e in mac_mat["matrix"]["include"]],
            ["linux-x64", "linux-arm64", "darwin-arm64"],
        )
        self.assertEqual(
            [
                (e["target"], e["omp_name"], e["voice"])
                for e in mac_mat["contract_matrix"]["include"]
            ],
            [
                ("linux-x64", "OMP", False),
                ("linux-arm64", "OMP", False),
                ("darwin-arm64", "OMP", False),
            ],
        )

        mac_voice_res = dev_push("src/sys/service.rs", "crates/voice/src/lib.rs")
        mac_voice_mat, _ = MOD.build_matrices(
            mac_voice_res,
            event="push",
            os_choice="release",
            resolve_latest_omp=lambda: "v19.6.1",
        )
        self.assertEqual(
            [
                (e["target"], e["omp_name"], e["voice"])
                for e in mac_voice_mat["contract_matrix"]["include"]
            ],
            [
                ("linux-x64", "OMP", False),
                ("linux-arm64", "OMP", False),
                ("darwin-arm64", "OMP", False),
                ("darwin-arm64", "latest OMP", True),
            ],
        )

        win_res = dev_push("crates/windows-setup/src/main.rs", "install.ps1")
        self.assertTrue(win_res["platform_windows"])
        self.assertTrue(win_res["powershell"])
        self.assertFalse(win_res["platform_macos"])
        win_mat, _ = MOD.build_matrices(win_res, event="push", os_choice="release")
        self.assertTrue(win_mat["has_smoke"])
        self.assertEqual(
            [e["target"] for e in win_mat["matrix"]["include"]],
            ["linux-x64", "linux-arm64", "windows-x64"],
        )

    def test_safety_fallbacks_trigger_full_matrix(self) -> None:
        cases = (
            ("Cargo.lock", dev_push("Cargo.lock")),
            ("Cargo.toml", dev_push("Cargo.toml")),
            ("crate Cargo.toml", dev_push("crates/voice/Cargo.toml")),
            ("rust-toolchain.toml", dev_push("rust-toolchain.toml")),
            (".cargo/config.toml", dev_push(".cargo/config.toml")),
            ("unrecognized path", dev_push("brand-new-dir/unknown.bin")),
            ("empty diff", MOD.classify("pull_request", [])),
            ("missing diff", MOD.classify("pull_request", None)),
            ("main non-doc push", main_push("src/lanes/life.rs")),
            ("dev rerun", dev_push("README.md", attempt=2)),
            ("release tag", MOD.classify("push", ["README.md"], ref="refs/tags/v0.2.20")),
            ("manual dispatch", MOD.classify("workflow_dispatch", ["README.md"], ref="refs/heads/dev")),
            ("schedule", MOD.classify("schedule", ["README.md"], ref="refs/heads/main")),
            ("ci:all label", pr("README.md", labels={"ci:all"})),
        )
        for label, result in cases:
            with self.subTest(case=label):
                self.assertEqual(result["category"], "full")
                self.assertTrue(result["full_matrix"])
                self.assertTrue(result["platform_macos"])
                self.assertTrue(result["platform_windows"])

        all_mat, tag = MOD.build_matrices(
            pr("README.md", labels={"ci:all"}),
            event="pull_request",
            os_choice="release",
            resolve_latest_omp=lambda: "v19.6.1",
        )
        self.assertEqual(tag, "v19.6.1")
        self.assertEqual(
            [e["target"] for e in all_mat["matrix"]["include"]],
            ["linux-x64", "linux-arm64", "darwin-arm64", "darwin-x64", "windows-x64"],
        )


class GitRepoFixture:
    def __init__(self, root: str) -> None:
        self.root = root
        for args in (
            ["init", "-q"],
            ["config", "user.email", "ci@example.com"],
            ["config", "user.name", "CI"],
            ["config", "commit.gpgsign", "false"],
        ):
            self.git(*args)

    def git(self, *args: str) -> str:
        return subprocess.run(
            ["git", *args],
            cwd=self.root,
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()

    def commit(self, path: str, text: str = "x\n") -> str:
        target = Path(self.root, path)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", path)
        return self.git("rev-parse", "HEAD")


class DevPushResolutionTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = GitRepoFixture(self.tmp.name)
        self.main_sha = self.repo.commit("src/lib.rs", "pub fn a() {}\n")
        self.repo.git("update-ref", "refs/remotes/origin/main", self.main_sha)
        self.green_sha = self.repo.commit("src/lanes/life.rs", "pub fn b() {}\n")

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def resolve_dev(self, head: str, fetch=None) -> tuple[list[str] | None, str]:
        args = MOD.build_parser().parse_args(
            [
                "--event",
                "push",
                "--ref",
                "refs/heads/dev",
                "--workflow",
                "ci.yml",
                "--repo",
                "o/r",
                "--head",
                head,
            ]
        )
        fn = fetch or (lambda _r, _w: runs_payload(self.green_sha))
        return MOD.resolve_files(args, attempt=1, fetch=fn, cwd=self.tmp.name)

    def test_dev_push_compares_against_last_green_and_catches_untested_code_and_renames(self) -> None:
        doc_tip = self.repo.commit("docs/guide.md", "# guide\n")
        files, _ = self.resolve_dev(doc_tip)
        self.assertEqual(files, ["docs/guide.md"])
        self.assertEqual(dev_push(*files)["category"], "docs_only")

        # An unverified Rust commit followed by a docs commit must still classify as code.
        self.repo.commit("src/lanes/life.rs", "pub fn b() { let _ = 1; }\n")
        second_doc = self.repo.commit("docs/guide.md", "# updated\n")
        files2, _ = self.resolve_dev(second_doc)
        self.assertIsNotNone(files2)
        self.assertIn("src/lanes/life.rs", files2)
        self.assertTrue(dev_push(*files2)["rust"])

    def test_rename_from_code_to_docs_is_still_classified_as_code(self) -> None:
        src = Path(self.tmp.name, "src/lanes/life.rs")
        dst = Path(self.tmp.name, "docs/moved.md")
        dst.parent.mkdir(parents=True, exist_ok=True)
        src.rename(dst)
        self.repo.git("add", "-A")
        self.repo.git("commit", "-q", "-m", "move file")
        moved_head = self.repo.git("rev-parse", "HEAD")

        files, _ = self.resolve_dev(moved_head)
        self.assertIsNotNone(files)
        self.assertIn("src/lanes/life.rs", files)
        self.assertTrue(dev_push(*files)["rust"])

    def test_origin_main_ancestor_or_api_failure_falls_back_to_full(self) -> None:
        files_main, _ = self.resolve_dev(self.main_sha)
        self.assertIsNone(files_main)

        doc_tip = self.repo.commit("docs/guide.md", "# guide\n")
        files_err, _ = self.resolve_dev(doc_tip, fetch=lambda _r, _w: None)
        self.assertIsNone(files_err)
        self.assertEqual(
            MOD.classify("push", files_err, ref="refs/heads/dev", attempt=1)["category"],
            "full",
        )


class VerifyNeedsTests(unittest.TestCase):
    def test_allows_partial_skips_when_active_gates_succeed(self) -> None:
        docs_outputs = outputs_for(dev_push("README.md"))
        needs = make_needs(
            docs_outputs,
            {
                "quality": "skipped",
                "extension": "skipped",
                "deny": "skipped",
                "workflow-lint": "skipped",
                "powershell-syntax": "skipped",
                "docs": "success",
                "build": "skipped",
                "release": "skipped",
                "contract": "skipped",
                "smoke": "skipped",
            },
        )
        ok, errors = MOD.verify_needs(needs)
        self.assertTrue(ok, errors)

    def test_rejects_failures_cancellations_empty_passes_and_missing_active_gates(self) -> None:
        code_outputs = outputs_for(dev_push("src/lanes/life.rs"))
        all_skipped = make_needs(
            code_outputs,
            {
                job: "skipped"
                for job in (
                    "quality",
                    "extension",
                    "deny",
                    "workflow-lint",
                    "powershell-syntax",
                    "docs",
                    "build",
                    "release",
                    "contract",
                    "smoke",
                )
            },
        )
        ok_empty, _ = MOD.verify_needs(all_skipped)
        self.assertFalse(ok_empty)

        cancelled = make_needs(
            code_outputs,
            {
                "quality": "success",
                "extension": "skipped",
                "deny": "skipped",
                "workflow-lint": "skipped",
                "powershell-syntax": "skipped",
                "docs": "skipped",
                "build": "cancelled",
                "release": "skipped",
                "contract": "success",
                "smoke": "skipped",
            },
        )
        ok_cancel, errs_cancel = MOD.verify_needs(cancelled)
        self.assertFalse(ok_cancel)
        self.assertTrue(any("build:cancelled" in e for e in errs_cancel))

        unexpected_skip = make_needs(
            code_outputs,
            {
                "quality": "success",
                "extension": "skipped",
                "deny": "skipped",
                "workflow-lint": "skipped",
                "powershell-syntax": "skipped",
                "docs": "skipped",
                "build": "skipped",
                "release": "skipped",
                "contract": "success",
                "smoke": "skipped",
            },
        )
        ok_skip, errs_skip = MOD.verify_needs(unexpected_skip)
        self.assertFalse(ok_skip)
        self.assertTrue(any("build" in e for e in errs_skip))


if __name__ == "__main__":
    unittest.main()
