use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::Value;
use tempfile::TempDir;

#[test]
fn cli_ingests_queries_reports_and_writes_svg() {
    let repo = fixture_repo();
    let db = repo.temp.path().join("history.duckdb");

    let ingest = codehist_cmd()
        .args([
            "ingest",
            "--repo",
            path(repo.path()),
            "--db",
            path(&db),
            "--force",
        ])
        .output()
        .expect("run codehist ingest");
    assert_success(ingest);

    let json = codehist_cmd()
        .args([
            "sql",
            "--repo",
            path(repo.path()),
            "--db",
            path(&db),
            "--query",
            "SELECT author_name, author_email, commits FROM commits_by_author ORDER BY author_email",
            "--format",
            "json",
        ])
        .output()
        .expect("run codehist sql json");
    assert_success_ref(&json);
    let rows: Value = serde_json::from_slice(&json.stdout).expect("json sql output");
    assert!(rows.to_string().contains("jane@example.com"));
    assert!(rows.to_string().contains("Jane Doe"));

    let csv = codehist_cmd()
        .args([
            "sql",
            "--repo",
            path(repo.path()),
            "--db",
            path(&db),
            "--query",
            "SELECT COUNT(*) AS commits FROM commits",
            "--format",
            "csv",
        ])
        .output()
        .expect("run codehist sql csv");
    assert_success_ref(&csv);
    assert_eq!(String::from_utf8(csv.stdout).unwrap(), "commits\n5\n");

    let table = codehist_cmd()
        .args([
            "sql",
            "--repo",
            path(repo.path()),
            "--db",
            path(&db),
            "--query",
            "SELECT COUNT(*) AS binary_files FROM file_changes WHERE \"binary\" = TRUE",
        ])
        .output()
        .expect("run codehist sql table");
    assert_success_ref(&table);
    assert!(
        String::from_utf8(table.stdout)
            .unwrap()
            .contains("binary_files")
    );

    let report_path = repo.temp.path().join("report.md");
    let svg_dir = repo.temp.path().join("svgs");
    let report = codehist_cmd()
        .args([
            "report",
            "--repo",
            path(repo.path()),
            "--db",
            path(&db),
            "--format",
            "markdown",
            "--output",
            path(&report_path),
            "--svg-dir",
            path(&svg_dir),
        ])
        .output()
        .expect("run codehist report");
    assert_success(report);
    assert!(
        fs::read_to_string(&report_path)
            .unwrap()
            .contains("# Repository Summary")
    );
    assert_svg(svg_dir.join("loc-over-time.svg"));

    let chart_svg = repo.temp.path().join("author.svg");
    let chart = codehist_cmd()
        .args([
            "chart",
            "--repo",
            path(repo.path()),
            "--db",
            path(&db),
            "commits-by-author",
            "--svg",
            path(&chart_svg),
        ])
        .output()
        .expect("run codehist chart svg");
    assert_success(chart);
    assert_svg(chart_svg);

    let terminal_chart = codehist_cmd()
        .args([
            "chart",
            "--repo",
            path(repo.path()),
            "--db",
            path(&db),
            "loc-over-time",
            "--bucket",
            "month",
        ])
        .output()
        .expect("run codehist chart terminal");
    assert_success_ref(&terminal_chart);
    assert!(
        String::from_utf8(terminal_chart.stdout)
            .unwrap()
            .contains("LOC Over Time by month")
    );
}

struct FixtureRepo {
    temp: TempDir,
    root: PathBuf,
}

impl FixtureRepo {
    fn path(&self) -> &Path {
        &self.root
    }
}

fn fixture_repo() -> FixtureRepo {
    let temp = tempfile::tempdir().expect("temp repo dir");
    let root = temp.path().join("repo");
    fs::create_dir(&root).unwrap();

    git(&root, ["init", "-b", "main"]);
    git(&root, ["config", "user.name", "Merge Bot"]);
    git(&root, ["config", "user.email", "merge@example.com"]);
    git(&root, ["config", "commit.gpgsign", "false"]);

    fs::write(
        root.join(".mailmap"),
        "Jane Doe <jane@example.com> Alias <alias@example.com>\n",
    )
    .unwrap();
    fs::write(root.join("file with spaces.txt"), "one\ntwo\n").unwrap();
    git(&root, ["add", "."]);
    git_commit(
        &root,
        "initial",
        "Alias",
        "alias@example.com",
        "2024-01-10T12:00:00+0000",
    );

    git(&root, ["checkout", "-b", "feature"]);
    fs::write(root.join("feature.txt"), "feature\n").unwrap();
    git(&root, ["add", "."]);
    git_commit(
        &root,
        "feature",
        "Alias",
        "alias@example.com",
        "2024-02-10T12:00:00+0000",
    );

    git(&root, ["checkout", "main"]);
    fs::write(root.join("main.txt"), "main\n").unwrap();
    git(&root, ["add", "."]);
    git_commit(
        &root,
        "main work",
        "Bob",
        "bob@example.com",
        "2024-02-11T12:00:00+0000",
    );

    git_with_env(
        &root,
        ["merge", "--no-ff", "feature", "-m", "Merge feature"],
        "Merge Bot",
        "merge@example.com",
        "2024-02-12T12:00:00+0000",
    );

    fs::write(root.join("image.bin"), [0_u8, 1, 2, 0, 3]).unwrap();
    git(&root, ["add", "."]);
    git_commit(
        &root,
        "binary",
        "Bob",
        "bob@example.com",
        "2024-03-10T12:00:00+0000",
    );

    FixtureRepo { temp, root }
}

fn codehist_cmd() -> Command {
    Command::new(env!("CARGO_BIN_EXE_codehist"))
}

fn git<const N: usize>(repo: &Path, args: [&str; N]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("run git");
    assert_success(output);
}

fn git_commit(repo: &Path, message: &str, name: &str, email: &str, date: &str) {
    git_with_env(repo, ["commit", "-m", message], name, email, date);
}

fn git_with_env<const N: usize>(repo: &Path, args: [&str; N], name: &str, email: &str, date: &str) {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_AUTHOR_NAME", name)
        .env("GIT_AUTHOR_EMAIL", email)
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_NAME", name)
        .env("GIT_COMMITTER_EMAIL", email)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .expect("run git with env");
    assert_success(output);
}

fn assert_success(output: Output) {
    assert_success_ref(&output);
}

fn assert_success_ref(output: &Output) {
    assert!(
        output.status.success(),
        "status: {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_svg(path: impl AsRef<Path>) {
    let text = fs::read_to_string(path).expect("read svg");
    assert!(text.contains("<svg"));
    assert!(text.contains("</svg>"));
}

fn path(path: &Path) -> &str {
    path.to_str().expect("utf-8 test path")
}
