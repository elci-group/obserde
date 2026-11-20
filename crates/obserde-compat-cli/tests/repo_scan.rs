//! End-to-end tests against the real built binary and a real, disposable
//! git repository — this crate's whole job is git/filesystem interaction,
//! which a unit test over pure functions wouldn't actually exercise.

use std::fs;
use std::path::Path;
use std::process::Command;

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .status()
        .expect("git must be on PATH for this test");
    assert!(
        status.success(),
        "git {args:?} failed in {}",
        repo.display()
    );
}

fn init_repo(repo: &Path) {
    fs::create_dir_all(repo).unwrap();
    git(repo, &["init", "-q"]);
    git(repo, &["config", "user.email", "test@test.com"]);
    git(repo, &["config", "user.name", "test"]);
}

fn commit_all(repo: &Path, message: &str) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", message]);
}

fn run_tool(repo: &Path) -> serde_json::Value {
    let exe = env!("CARGO_BIN_EXE_obserde-compat");
    let output = Command::new(exe)
        .arg(repo)
        .output()
        .expect("binary must run");
    assert!(
        output.status.success(),
        "tool exited non-zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("tool must print one JSON object")
}

fn schema(fields_json: &str) -> String {
    format!(
        r#"{{"contract":{{"namespace":"example","name":"widget","version":{{"major":1,"minor":0,"patch":0}},"revision":0}},"fields":[{fields_json}]}}"#
    )
}

#[test]
fn repo_with_no_schema_files_is_not_applicable() {
    let dir = tempfile_dir();
    init_repo(&dir);
    fs::write(dir.join("README.md"), "hello").unwrap();
    commit_all(&dir, "init");

    let report = run_tool(&dir);
    assert_eq!(report["status"], "not_applicable");
    assert_eq!(report["score"], serde_json::Value::Null);
}

#[test]
fn removing_a_required_field_is_reported_breaking() {
    let dir = tempfile_dir();
    init_repo(&dir);
    fs::write(dir.join("schema.json"), schema(r#"{"name":"id","ty":"String","required":true,"constraints":[],"description":null},{"name":"count","ty":"Integer","required":true,"constraints":[],"description":null}"#)).unwrap();
    commit_all(&dir, "v1");
    fs::write(
        dir.join("schema.json"),
        schema(
            r#"{"name":"id","ty":"String","required":true,"constraints":[],"description":null}"#,
        ),
    )
    .unwrap();
    commit_all(&dir, "drop count (breaking)");

    let report = run_tool(&dir);
    assert_eq!(report["status"], "passed");
    assert!(
        report["score"].as_u64().unwrap() < 100,
        "a breaking change must cost score: {report}"
    );
    let findings = report["findings"].as_array().unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f.as_str().unwrap().contains("Breaking")
                && f.as_str().unwrap().contains("count")),
        "expected a Breaking finding about `count`: {findings:#?}"
    );
}

#[test]
fn adding_an_optional_field_stays_compatible() {
    let dir = tempfile_dir();
    init_repo(&dir);
    fs::write(
        dir.join("schema.json"),
        schema(
            r#"{"name":"id","ty":"String","required":true,"constraints":[],"description":null}"#,
        ),
    )
    .unwrap();
    commit_all(&dir, "v1");
    fs::write(dir.join("schema.json"), schema(r#"{"name":"id","ty":"String","required":true,"constraints":[],"description":null},{"name":"note","ty":"String","required":false,"constraints":[],"description":null}"#)).unwrap();
    commit_all(&dir, "add optional note");

    let report = run_tool(&dir);
    assert_eq!(report["status"], "passed");
    assert_eq!(report["score"], 100);
    assert!(report["findings"].as_array().unwrap().is_empty());
}

#[test]
fn a_freshly_added_schema_file_has_nothing_to_compare_against() {
    let dir = tempfile_dir();
    init_repo(&dir);
    fs::write(
        dir.join("schema.json"),
        schema(
            r#"{"name":"id","ty":"String","required":true,"constraints":[],"description":null}"#,
        ),
    )
    .unwrap();
    commit_all(&dir, "add schema for the first time");

    let report = run_tool(&dir);
    assert_eq!(report["status"], "passed");
    assert_eq!(report["score"], 100);
    assert!(report["summary"].as_str().unwrap().contains("1 new"));
}

fn tempfile_dir() -> std::path::PathBuf {
    let mut dir = std::env::temp_dir();
    dir.push(format!(
        "obserde-compat-cli-test-{}-{}",
        std::process::id(),
        fastrand_like()
    ));
    dir
}

// A dependency-free stand-in for a random suffix: unique enough within one
// test binary's lifetime via a monotonically increasing counter, avoiding
// pulling in a `rand` crate for what's purely a temp-directory-name
// collision-avoidance concern.
fn fastrand_like() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

#[test]
fn version_and_help_flags_are_answered_not_scanned() {
    let exe = env!("CARGO_BIN_EXE_obserde-compat");
    for flag in ["--version", "-V"] {
        let output = Command::new(exe)
            .arg(flag)
            .output()
            .expect("binary must run");
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(
            stdout.trim(),
            format!("obserde-compat {}", env!("CARGO_PKG_VERSION"))
        );
    }
    let help = Command::new(exe)
        .arg("--help")
        .output()
        .expect("binary must run");
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("usage: obserde-compat"));
}
