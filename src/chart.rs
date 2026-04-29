use std::path::Path;

use anyhow::{Result, anyhow};
use duckdb::params;
use plotters::prelude::*;
use plotters_svg::SVGBackend;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Bucket {
    Day,
    Week,
    Month,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ChartKind {
    CommitsByAuthor,
    CommitFrequency,
    LocByAuthor,
    LocOverTime,
}

#[derive(Clone, Debug)]
pub enum ChartData {
    Single {
        kind: ChartKind,
        title: String,
        unit: String,
        points: Vec<Point>,
    },
    LocOverTime {
        title: String,
        bucket: Bucket,
        points: Vec<LocPoint>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    pub label: String,
    pub value: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocPoint {
    pub bucket: String,
    pub additions: i64,
    pub deletions: i64,
}

pub fn load(
    conn: &duckdb::Connection,
    repo_id: &str,
    kind: ChartKind,
    bucket: Bucket,
    top: usize,
) -> Result<ChartData> {
    match kind {
        ChartKind::CommitsByAuthor => load_single(
            conn,
            repo_id,
            kind,
            "Commits by Author",
            "commits",
            "SELECT author_name, commits
             FROM commits_by_author
             WHERE repo_id = ?
             ORDER BY commits DESC, author_name
             LIMIT ?",
            top,
        ),
        ChartKind::LocByAuthor => load_single(
            conn,
            repo_id,
            kind,
            "LOC by Author",
            "changed lines",
            "SELECT author_name, changed
             FROM loc_by_author
             WHERE repo_id = ?
             ORDER BY changed DESC, author_name
             LIMIT ?",
            top,
        ),
        ChartKind::CommitFrequency => load_commit_frequency(conn, repo_id, bucket),
        ChartKind::LocOverTime => load_loc_over_time(conn, repo_id, bucket),
    }
}

pub fn format_terminal(data: &ChartData) -> String {
    match data {
        ChartData::Single {
            title,
            unit,
            points,
            ..
        } => format_single_terminal(title, unit, points),
        ChartData::LocOverTime { title, points, .. } => format_loc_terminal(title, points),
    }
}

pub fn write_svg(data: &ChartData, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match data {
        ChartData::Single {
            title,
            unit,
            points,
            ..
        } => write_single_svg(title, unit, points, path),
        ChartData::LocOverTime { title, points, .. } => write_loc_svg(title, points, path),
    }
}

fn load_single(
    conn: &duckdb::Connection,
    repo_id: &str,
    kind: ChartKind,
    title: &str,
    unit: &str,
    sql: &str,
    top: usize,
) -> Result<ChartData> {
    let mut stmt = conn.prepare(sql)?;
    let points = stmt
        .query_map(params![repo_id, top as i64], |row| {
            Ok(Point {
                label: row.get(0)?,
                value: row.get(1)?,
            })
        })?
        .collect::<duckdb::Result<Vec<_>>>()?;
    Ok(ChartData::Single {
        kind,
        title: title.to_string(),
        unit: unit.to_string(),
        points,
    })
}

fn load_commit_frequency(
    conn: &duckdb::Connection,
    repo_id: &str,
    bucket: Bucket,
) -> Result<ChartData> {
    let sql = format!(
        "SELECT {bucket} AS bucket, CAST(COUNT(*) AS BIGINT) AS commits
         FROM commits c
         WHERE c.repo_id = ?
         GROUP BY bucket
         ORDER BY bucket",
        bucket = bucket_expr("c", bucket)
    );
    let mut stmt = conn.prepare(&sql)?;
    let points = stmt
        .query_map(params![repo_id], |row| {
            Ok(Point {
                label: row.get(0)?,
                value: row.get(1)?,
            })
        })?
        .collect::<duckdb::Result<Vec<_>>>()?;
    Ok(ChartData::Single {
        kind: ChartKind::CommitFrequency,
        title: format!("Commit Frequency by {}", bucket.label()),
        unit: "commits".to_string(),
        points,
    })
}

fn load_loc_over_time(
    conn: &duckdb::Connection,
    repo_id: &str,
    bucket: Bucket,
) -> Result<ChartData> {
    let sql = format!(
        "SELECT
             {bucket} AS bucket,
             CAST(COALESCE(SUM(f.additions), 0) AS BIGINT) AS additions,
             CAST(COALESCE(SUM(f.deletions), 0) AS BIGINT) AS deletions
         FROM commits c
         JOIN file_changes f
             ON f.repo_id = c.repo_id
             AND f.commit_oid = c.oid
         WHERE c.repo_id = ?
             AND c.parent_count <= 1
             AND f.\"binary\" = FALSE
         GROUP BY bucket
         ORDER BY bucket",
        bucket = bucket_expr("c", bucket)
    );
    let mut stmt = conn.prepare(&sql)?;
    let points = stmt
        .query_map(params![repo_id], |row| {
            Ok(LocPoint {
                bucket: row.get(0)?,
                additions: row.get(1)?,
                deletions: row.get(2)?,
            })
        })?
        .collect::<duckdb::Result<Vec<_>>>()?;
    Ok(ChartData::LocOverTime {
        title: format!("LOC Over Time by {}", bucket.label()),
        bucket,
        points,
    })
}

fn bucket_expr(alias: &str, bucket: Bucket) -> String {
    match bucket {
        Bucket::Day => format!("substr({alias}.authored_at, 1, 10)"),
        Bucket::Week => {
            format!(
                "strftime(date_trunc('week', CAST(substr({alias}.authored_at, 1, 19) AS TIMESTAMP)), '%Y-%m-%d')"
            )
        }
        Bucket::Month => format!("substr({alias}.authored_at, 1, 7)"),
    }
}

impl Bucket {
    fn label(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }
}

fn format_single_terminal(title: &str, unit: &str, points: &[Point]) -> String {
    let mut out = format!("{title}\n");
    if points.is_empty() {
        out.push_str("(no data)\n");
        return out;
    }
    let label_width = points
        .iter()
        .map(|point| point.label.len())
        .max()
        .unwrap_or(0)
        .min(32);
    let max = points
        .iter()
        .map(|point| point.value)
        .max()
        .unwrap_or(1)
        .max(1);
    for point in points {
        let width = scaled_width(point.value, max, 40);
        out.push_str(&format!(
            "{:<label_width$} | {:<40} {} {}\n",
            truncate(&point.label, label_width),
            "#".repeat(width),
            point.value,
            unit,
            label_width = label_width
        ));
    }
    out
}

fn format_loc_terminal(title: &str, points: &[LocPoint]) -> String {
    let mut out = format!("{title}\n");
    if points.is_empty() {
        out.push_str("(no data)\n");
        return out;
    }
    let max = points
        .iter()
        .map(|point| point.additions.max(point.deletions))
        .max()
        .unwrap_or(1)
        .max(1);
    for point in points {
        let added = scaled_width(point.additions, max, 30);
        let removed = scaled_width(point.deletions, max, 30);
        out.push_str(&format!(
            "{} +{:<30} {:>6}  -{:<30} {:>6}\n",
            point.bucket,
            "#".repeat(added),
            point.additions,
            "#".repeat(removed),
            point.deletions
        ));
    }
    out
}

fn scaled_width(value: i64, max: i64, width: usize) -> usize {
    if value <= 0 || max <= 0 {
        return 0;
    }
    ((value as f64 / max as f64) * width as f64).ceil() as usize
}

fn truncate(value: &str, width: usize) -> String {
    if value.len() <= width {
        return value.to_string();
    }
    value
        .chars()
        .take(width.saturating_sub(1))
        .collect::<String>()
        + "."
}

fn write_single_svg(title: &str, unit: &str, points: &[Point], path: &Path) -> Result<()> {
    let root = SVGBackend::new(path, (900, 520)).into_drawing_area();
    root.fill(&WHITE).map_err(plot_err)?;
    let max = points
        .iter()
        .map(|point| point.value)
        .max()
        .unwrap_or(1)
        .max(1);
    let count = points.len().max(1);
    let mut chart = ChartBuilder::on(&root)
        .caption(title, ("sans-serif", 28).into_font())
        .margin(20)
        .x_label_area_size(90)
        .y_label_area_size(70)
        .build_cartesian_2d(0..count, 0i64..(max + (max / 10).max(1)))
        .map_err(plot_err)?;
    chart
        .configure_mesh()
        .disable_mesh()
        .y_desc(unit)
        .x_labels(points.len().min(12))
        .x_label_formatter(&|index| {
            points
                .get(*index)
                .map(|point| truncate(&point.label, 14))
                .unwrap_or_default()
        })
        .draw()
        .map_err(plot_err)?;
    chart
        .draw_series(points.iter().enumerate().map(|(index, point)| {
            Rectangle::new(
                [(index, 0), (index + 1, point.value)],
                BLUE.mix(0.75).filled(),
            )
        }))
        .map_err(plot_err)?;
    root.present().map_err(plot_err)?;
    Ok(())
}

fn write_loc_svg(title: &str, points: &[LocPoint], path: &Path) -> Result<()> {
    let root = SVGBackend::new(path, (980, 540)).into_drawing_area();
    root.fill(&WHITE).map_err(plot_err)?;
    let max = points
        .iter()
        .map(|point| point.additions.max(point.deletions))
        .max()
        .unwrap_or(1)
        .max(1);
    let count = points.len().max(1);
    let mut chart = ChartBuilder::on(&root)
        .caption(title, ("sans-serif", 28).into_font())
        .margin(20)
        .x_label_area_size(80)
        .y_label_area_size(70)
        .build_cartesian_2d(0..count, -max - (max / 10).max(1)..max + (max / 10).max(1))
        .map_err(plot_err)?;
    chart
        .configure_mesh()
        .disable_mesh()
        .y_desc("lines added / removed")
        .x_labels(points.len().min(12))
        .x_label_formatter(&|index| {
            points
                .get(*index)
                .map(|point| point.bucket.clone())
                .unwrap_or_default()
        })
        .draw()
        .map_err(plot_err)?;
    chart
        .draw_series(points.iter().enumerate().map(|(index, point)| {
            Rectangle::new(
                [(index, 0), (index + 1, point.additions)],
                GREEN.mix(0.75).filled(),
            )
        }))
        .map_err(plot_err)?;
    chart
        .draw_series(points.iter().enumerate().map(|(index, point)| {
            Rectangle::new(
                [(index, -point.deletions), (index + 1, 0)],
                RED.mix(0.75).filled(),
            )
        }))
        .map_err(plot_err)?;
    root.present().map_err(plot_err)?;
    Ok(())
}

fn plot_err<E: std::fmt::Debug>(error: E) -> anyhow::Error {
    anyhow!("{error:?}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_loc_histogram_snapshot() {
        let data = ChartData::LocOverTime {
            title: "LOC Over Time by month".into(),
            bucket: Bucket::Month,
            points: vec![LocPoint {
                bucket: "2024-01".into(),
                additions: 10,
                deletions: 5,
            }],
        };

        let output = format_terminal(&data);
        assert!(output.contains("2024-01 +"));
        assert!(output.contains("-###############"));
    }
}
