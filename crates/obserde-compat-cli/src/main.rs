//! `obserde-compat` (binary): a repo-scanning wrapper around the
//! `obserde-compat` library.
//!
//! `obserde-compat`'s library API (`analyze(before: &Schema, after: &Schema)
//! -> CompatibilityReport`) only knows how to diff two already-loaded
//! `Schema` values — it has no notion of "a repository." This binary
//! supplies that: it finds files in a target repo that structurally
//! deserialize as an Obserde `Schema` (Obserde's own JSON wire format,
//! confirmed round-trippable via `#[derive(Serialize, Deserialize)]` on
//! `Schema` itself — see `fixtures/contract-example/schema.json` in this
//! workspace for the canonical shape), then diffs each one against its own
//! previous revision in the repo's git history.
//!
//! Deliberately static and read-only: this never builds or executes any
//! code belonging to the target repository, only inspects file content at
//! two git revisions via `git show`. Most target repositories do not use
//! Obserde at all — that is not an error, it is reported as a clean
//! "not applicable" result rather than a failure, matching how the other
//! per-repository analysis tools degrade honestly when their subject
//! matter isn't present (e.g. wilder/isopod's "no coverage detected").
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use obserde_compat::{analyze, CompatibilityLevel};
use obserde_schema::Schema;
use serde::Serialize;

const TOOL: &str = "obserde-compat";
const PURPOSE: &str =
    "Finds Obserde schema files and flags breaking changes against their previous git revision.";

/// Directories never worth descending into: version control internals,
/// dependency/build output that can be huge and never contains a
/// repository's own schema definitions.
const IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "vendor",
    "dist",
    "build",
    "out",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".nuxt",
];

#[derive(Serialize)]
struct ToolReport {
    tool: &'static str,
    status: &'static str,
    score: Option<u32>,
    grade: Option<String>,
    purpose: &'static str,
    summary: String,
    findings: Vec<String>,
}

impl ToolReport {
    fn not_applicable(summary: String) -> Self {
        ToolReport {
            tool: TOOL,
            status: "not_applicable",
            score: None,
            grade: None,
            purpose: PURPOSE,
            summary,
            findings: Vec::new(),
        }
    }

    fn failed(summary: String) -> Self {
        ToolReport {
            tool: TOOL,
            status: "failed",
            score: None,
            grade: None,
            purpose: PURPOSE,
            summary,
            findings: Vec::new(),
        }
    }

    fn passed(summary: String, findings: Vec<String>, score: u32) -> Self {
        ToolReport {
            tool: TOOL,
            status: "passed",
            score: Some(score),
            grade: Some(grade_for(score)),
            purpose: PURPOSE,
            summary,
            findings,
        }
    }
}

fn grade_for(score: u32) -> String {
    match score {
        90..=100 => "A",
        80..=89 => "B",
        70..=79 => "C",
        60..=69 => "D",
        _ => "F",
    }
    .to_string()
}

const USAGE: &str = "usage: obserde-compat <repo-path>";

fn main() -> ExitCode {
    let repo_arg = match env::args().nth(1) {
        // Answer --version/--help before treating the argument as a path, so
        // tools that record versions get a version, not a failed report.
        Some(flag) if flag == "--version" || flag == "-V" => {
            println!("obserde-compat {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(flag) if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(path) => path,
        None => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let repo_root = PathBuf::from(repo_arg);
    if !repo_root.is_dir() {
        print_report(&ToolReport::failed(format!(
            "{} is not a directory.",
            repo_root.display()
        )));
        return ExitCode::from(1);
    }

    let schema_files = find_schema_files(&repo_root);
    if schema_files.is_empty() {
        print_report(&ToolReport::not_applicable(
            "No Obserde schema files were found in this repository.".to_string(),
        ));
        return ExitCode::SUCCESS;
    }

    let mut findings: Vec<String> = Vec::new();
    let mut compared = 0u32;
    let mut new_files = 0u32;
    let mut unreadable_history = 0u32;
    let mut worst = CompatibilityLevel::Identical;

    for file in &schema_files {
        let rel = match file.strip_prefix(&repo_root) {
            Ok(rel) => rel,
            Err(_) => continue,
        };
        match diff_against_history(&repo_root, rel) {
            HistoryOutcome::NoPriorRevision => new_files += 1,
            HistoryOutcome::HistoryUnavailable => unreadable_history += 1,
            HistoryOutcome::Compared(report) => {
                compared += 1;
                if severity_rank(report.level) > severity_rank(worst) {
                    worst = report.level;
                }
                for finding in report.findings() {
                    if finding.level == CompatibilityLevel::Compatible
                        || finding.level == CompatibilityLevel::Identical
                    {
                        continue;
                    }
                    findings.push(format!(
                        "{:?} {}{}: {}",
                        finding.level,
                        rel.display(),
                        finding.path,
                        finding.reason,
                    ));
                }
            }
        }
    }

    let summary = format!(
        "{} schema file(s) found · {} compared against their previous revision · {} new (nothing to compare) · {} with unreadable git history.",
        schema_files.len(), compared, new_files, unreadable_history,
    );
    let score = score_for(worst, compared, findings.len() as u32);
    print_report(&ToolReport::passed(summary, findings, score));
    ExitCode::SUCCESS
}

fn severity_rank(level: CompatibilityLevel) -> u8 {
    match level {
        CompatibilityLevel::Identical => 0,
        CompatibilityLevel::Compatible => 0,
        CompatibilityLevel::ConditionallyCompatible => 1,
        CompatibilityLevel::Unknown => 2,
        CompatibilityLevel::Breaking => 3,
    }
}

/// A schema-diffing tool has one job: did anything break? A clean pass
/// (no schema files changed, or every change stayed compatible) scores
/// 100 regardless of how many files were scanned — scanning more files
/// isn't itself a merit. Each breaking finding costs more than a merely
/// unknown/conditional one, floored at 0 rather than going negative.
fn score_for(worst: CompatibilityLevel, compared: u32, finding_count: u32) -> u32 {
    if compared == 0 || finding_count == 0 {
        return 100;
    }
    let per_finding_cost = match worst {
        CompatibilityLevel::Breaking => 20,
        CompatibilityLevel::Unknown => 10,
        CompatibilityLevel::ConditionallyCompatible => 5,
        CompatibilityLevel::Compatible | CompatibilityLevel::Identical => 0,
    };
    100u32.saturating_sub(per_finding_cost * finding_count.min(5))
}

enum HistoryOutcome {
    Compared(obserde_compat::CompatibilityReport),
    NoPriorRevision,
    HistoryUnavailable,
}

/// Diffs one schema file's current content against its content as of the
/// previous commit that touched it (not a flat `HEAD~1`, which might not
/// have changed this file at all). `--follow` keeps the history intact
/// across a rename.
fn diff_against_history(repo_root: &Path, rel_path: &Path) -> HistoryOutcome {
    let history = match run_git(
        repo_root,
        &[
            "log",
            "--follow",
            "--format=%H",
            "-n",
            "2",
            "--",
            &rel_path.to_string_lossy(),
        ],
    ) {
        Some(output) => output.lines().map(str::to_string).collect::<Vec<_>>(),
        None => return HistoryOutcome::HistoryUnavailable,
    };
    if history.len() < 2 {
        return HistoryOutcome::NoPriorRevision;
    }

    let after_text = match fs::read_to_string(repo_root.join(rel_path)) {
        Ok(text) => text,
        Err(_) => return HistoryOutcome::HistoryUnavailable,
    };
    let before_text = match run_git(
        repo_root,
        &[
            "show",
            &format!("{}:{}", history[1], rel_path.to_string_lossy()),
        ],
    ) {
        Some(text) => text,
        None => return HistoryOutcome::HistoryUnavailable,
    };

    let (after, before) = match (
        serde_json::from_str::<Schema>(&after_text),
        serde_json::from_str::<Schema>(&before_text),
    ) {
        (Ok(after), Ok(before)) => (after, before),
        // The file matched Obserde's schema shape now but its previous
        // revision didn't (or vice versa) — not this tool's job to
        // diagnose a non-schema history, so treat it the same as "no
        // comparable prior revision" rather than guessing.
        _ => return HistoryOutcome::NoPriorRevision,
    };

    HistoryOutcome::Compared(analyze(&before, &after))
}

fn run_git(repo_root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn find_schema_files(repo_root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk(repo_root, &mut found);
    found.sort();
    found
}

fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !IGNORED_DIRS.contains(&name.as_ref()) {
                walk(&path, found);
            }
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if serde_json::from_str::<Schema>(&text).is_ok() {
            found.push(path);
        }
    }
}

fn print_report(report: &ToolReport) {
    println!(
        "{}",
        serde_json::to_string(report).expect("ToolReport always serializes")
    );
}
