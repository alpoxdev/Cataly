//! Exercise the GitHub Release publish step with the repository's local GitHub CLI fixture.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output};

use support::TempRoot;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const TAG: &str = "v1.2.3";

struct Publish(TempRoot);

impl Publish {
    fn new() -> Self {
        let root = TempRoot::new("release-publish");
        let gh = root.join("gh");
        fs::copy(format!("{ROOT}/tests/support/fake-gh"), &gh).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(root.join("gh-data")).unwrap();
        fs::create_dir_all(root.join("runner/release-bundle")).unwrap();
        fs::write(root.join("runner/release-bundle/SHA256SUMS"), "").unwrap();
        Self(root)
    }

    fn existing(&self, draft: bool) {
        let release = format!(r#"{{"isDraft":{draft}}}"#);
        fs::write(self.0.join(format!("gh-data/release-{TAG}.json")), release).unwrap();
    }

    /// Runs the step and returns its output with the `gh` calls it made.
    fn run(&self, signed: bool, draft_only: bool) -> (Output, Vec<String>) {
        let log = self.0.join("gh-data/calls.log");
        let _ = fs::remove_file(&log);
        let out = Command::new("bash")
            .arg(format!("{ROOT}/scripts/release-publish.sh"))
            .current_dir(ROOT)
            .env(
                "PATH",
                format!("{}:{}", self.0.display(), std::env::var("PATH").unwrap()),
            )
            .env("GITHUB_REPOSITORY", "o/r")
            .env("RUNNER_TEMP", self.0.join("runner"))
            .env("TAG", TAG)
            .env("VERSION", "1.2.3")
            .env("PRERELEASE", "false")
            .env("SIGNED", signed.to_string())
            .env("RELEASE_DRAFT_ONLY", draft_only.to_string())
            .env_remove("NPM_PUBLISH")
            .output()
            .unwrap();
        let calls = fs::read_to_string(&log).unwrap_or_default();
        (out, calls.lines().map(str::to_owned).collect())
    }
}

#[test]
fn rerun_against_a_published_release_changes_nothing() {
    let publish = Publish::new();
    publish.existing(false);
    for (signed, draft_only) in [(false, false), (true, true), (true, false)] {
        let (out, calls) = publish.run(signed, draft_only);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !out.status.success(),
            "signed={signed} draft_only={draft_only}"
        );
        assert!(stdout.contains("already published"), "{stdout}");
        assert_eq!(calls, [format!("release view {TAG} --json isDraft")]);
    }
}

#[test]
fn draft_release_is_updated_and_published_only_when_signed() {
    let publish = Publish::new();
    let upload = format!("release upload {TAG} ");

    let (out, calls) = publish.run(true, false);
    assert!(out.status.success(), "{out:?}");
    let create = format!("release create {TAG} --draft ");
    let published = format!("release edit {TAG} --draft=false --latest");
    assert!(
        matches!(calls.as_slice(), [_, c, u, p]
            if c.starts_with(&create) && u.starts_with(&upload) && *p == published),
        "{calls:?}"
    );

    publish.existing(true);
    let edit = format!("release edit {TAG} --notes-file ");
    for (signed, draft_only) in [(false, false), (true, true)] {
        let (out, calls) = publish.run(signed, draft_only);
        assert!(out.status.success(), "{out:?}");
        assert!(
            matches!(calls.as_slice(), [_, e, u] if e.starts_with(&edit) && u.starts_with(&upload)),
            "kept as Draft: {calls:?}"
        );
    }
}
