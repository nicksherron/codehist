use std::path::Path;

use anyhow::Result;
use duckdb::params;

use crate::chart::{self, Bucket, ChartData, ChartKind};

pub struct Report {
    pub summary: Summary,
    pub commits_by_author: ChartData,
    pub loc_by_author: ChartData,
    pub commit_frequency: ChartData,
    pub loc_over_time: ChartData,
}

#[derive(Clone, Debug)]
pub struct Summary {
    pub commits: i64,
    pub authors: i64,
    pub files: i64,
    pub additions: i64,
    pub deletions: i64,
}

pub fn build(conn: &duckdb::Connection, repo_id: &str, bucket: Bucket) -> Result<Report> {
    let summary = load_summary(conn, repo_id)?;
    Ok(Report {
        summary,
        commits_by_author: chart::load(conn, repo_id, ChartKind::CommitsByAuthor, bucket, 10)?,
        loc_by_author: chart::load(conn, repo_id, ChartKind::LocByAuthor, bucket, 10)?,
        commit_frequency: chart::load(conn, repo_id, ChartKind::CommitFrequency, bucket, 10)?,
        loc_over_time: chart::load(conn, repo_id, ChartKind::LocOverTime, bucket, 10)?,
    })
}

pub fn format_terminal(report: &Report) -> String {
    let mut out = String::new();
    out.push_str("Repository Summary\n");
    out.push_str(&format!("commits   {}\n", report.summary.commits));
    out.push_str(&format!("authors   {}\n", report.summary.authors));
    out.push_str(&format!("files     {}\n", report.summary.files));
    out.push_str(&format!("additions {}\n", report.summary.additions));
    out.push_str(&format!("deletions {}\n\n", report.summary.deletions));
    out.push_str(&chart::format_terminal(&report.commits_by_author));
    out.push('\n');
    out.push_str(&chart::format_terminal(&report.loc_by_author));
    out.push('\n');
    out.push_str(&chart::format_terminal(&report.commit_frequency));
    out.push('\n');
    out.push_str(&chart::format_terminal(&report.loc_over_time));
    out
}

pub fn format_markdown(report: &Report) -> String {
    let mut out = String::new();
    out.push_str("# Repository Summary\n\n");
    out.push_str("| Metric | Value |\n| --- | ---: |\n");
    out.push_str(&format!("| Commits | {} |\n", report.summary.commits));
    out.push_str(&format!("| Authors | {} |\n", report.summary.authors));
    out.push_str(&format!("| Files | {} |\n", report.summary.files));
    out.push_str(&format!("| Additions | {} |\n", report.summary.additions));
    out.push_str(&format!("| Deletions | {} |\n\n", report.summary.deletions));
    write_chart_markdown(&mut out, &report.commits_by_author);
    write_chart_markdown(&mut out, &report.loc_by_author);
    write_chart_markdown(&mut out, &report.commit_frequency);
    write_chart_markdown(&mut out, &report.loc_over_time);
    out
}

pub fn write_svgs(report: &Report, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    chart::write_svg(
        &report.commits_by_author,
        &dir.join("commits-by-author.svg"),
    )?;
    chart::write_svg(&report.loc_by_author, &dir.join("loc-by-author.svg"))?;
    chart::write_svg(&report.commit_frequency, &dir.join("commit-frequency.svg"))?;
    chart::write_svg(&report.loc_over_time, &dir.join("loc-over-time.svg"))?;
    Ok(())
}

fn load_summary(conn: &duckdb::Connection, repo_id: &str) -> Result<Summary> {
    conn.query_row(
        r#"SELECT
             CAST(COUNT(DISTINCT c.oid) AS BIGINT) AS commits,
             CAST(COUNT(DISTINCT c.author_email) AS BIGINT) AS authors,
             CAST(COUNT(DISTINCT f.path) AS BIGINT) AS files,
             CAST(COALESCE(SUM(CASE WHEN c.parent_count <= 1 AND f."binary" = FALSE THEN f.additions ELSE 0 END), 0) AS BIGINT) AS additions,
             CAST(COALESCE(SUM(CASE WHEN c.parent_count <= 1 AND f."binary" = FALSE THEN f.deletions ELSE 0 END), 0) AS BIGINT) AS deletions
         FROM commits c
         LEFT JOIN file_changes f
             ON f.repo_id = c.repo_id
             AND f.commit_oid = c.oid
         WHERE c.repo_id = ?"#,
        params![repo_id],
        |row| {
            Ok(Summary {
                commits: row.get(0)?,
                authors: row.get(1)?,
                files: row.get(2)?,
                additions: row.get(3)?,
                deletions: row.get(4)?,
            })
        },
    )
    .map_err(Into::into)
}

fn write_chart_markdown(out: &mut String, chart: &ChartData) {
    match chart {
        ChartData::Single {
            title,
            unit,
            points,
            ..
        } => {
            out.push_str(&format!("## {title}\n\n"));
            out.push_str(&format!("| Label | {unit} |\n| --- | ---: |\n"));
            for point in points {
                out.push_str(&format!("| {} | {} |\n", point.label, point.value));
            }
            out.push('\n');
        }
        ChartData::LocOverTime { title, points, .. } => {
            out.push_str(&format!("## {title}\n\n"));
            out.push_str("| Bucket | Additions | Deletions |\n| --- | ---: | ---: |\n");
            for point in points {
                out.push_str(&format!(
                    "| {} | {} | {} |\n",
                    point.bucket, point.additions, point.deletions
                ));
            }
            out.push('\n');
        }
    }
}
