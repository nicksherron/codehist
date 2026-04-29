use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::{
    chart::{self, ChartKind},
    db,
    render::{self, OutputFormat},
    report,
};

#[derive(Debug, Parser)]
#[command(name = "codehist")]
#[command(about = "Analyze local git repository history with DuckDB-backed reports")]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Ingest git history into the DuckDB cache.
    Ingest(IngestArgs),
    /// Run ad hoc SQL against the cached history tables and views.
    Sql(SqlArgs),
    /// Print a built-in repository report.
    Report(ReportArgs),
    /// Render a single built-in chart.
    Chart(ChartArgs),
}

#[derive(Debug, Args)]
struct IngestArgs {
    /// Path inside the local git repository to analyze.
    #[arg(long)]
    repo: PathBuf,
    /// Git revision to analyze.
    #[arg(long, default_value = "HEAD")]
    rev: String,
    /// DuckDB database path. Defaults to an OS cache path keyed by repo and rev.
    #[arg(long)]
    db: Option<PathBuf>,
    /// Rebuild the target repo/rev cache from scratch.
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Args)]
struct SqlArgs {
    /// Path inside the local git repository to analyze.
    #[arg(long)]
    repo: PathBuf,
    /// Git revision to analyze.
    #[arg(long, default_value = "HEAD")]
    rev: String,
    /// SQL query to run against repos, commits, file_changes, and views.
    #[arg(long)]
    query: String,
    /// Output format.
    #[arg(long, value_enum, default_value_t = OutputFormatArg::Table)]
    format: OutputFormatArg,
    /// DuckDB database path. Defaults to an OS cache path keyed by repo and rev.
    #[arg(long)]
    db: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct ReportArgs {
    /// Path inside the local git repository to analyze.
    #[arg(long)]
    repo: PathBuf,
    /// Git revision to analyze.
    #[arg(long, default_value = "HEAD")]
    rev: String,
    /// Time bucket for time-based report sections.
    #[arg(long, value_enum, default_value_t = BucketArg::Month)]
    bucket: BucketArg,
    /// Report output format.
    #[arg(long, value_enum, default_value_t = ReportFormatArg::Terminal)]
    format: ReportFormatArg,
    /// Write report text to a file instead of stdout.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Write SVG charts for the built-in report to this directory.
    #[arg(long)]
    svg_dir: Option<PathBuf>,
    /// DuckDB database path. Defaults to an OS cache path keyed by repo and rev.
    #[arg(long)]
    db: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct ChartArgs {
    /// Path inside the local git repository to analyze.
    #[arg(long)]
    repo: PathBuf,
    /// Git revision to analyze.
    #[arg(long, default_value = "HEAD")]
    rev: String,
    /// Chart to render.
    #[arg(value_enum)]
    chart: ChartKindArg,
    /// Time bucket for time-based charts.
    #[arg(long, value_enum, default_value_t = BucketArg::Month)]
    bucket: BucketArg,
    /// Number of rows to include for author charts.
    #[arg(long, default_value_t = 10)]
    top: usize,
    /// Write an SVG chart to this file instead of terminal output.
    #[arg(long)]
    svg: Option<PathBuf>,
    /// DuckDB database path. Defaults to an OS cache path keyed by repo and rev.
    #[arg(long)]
    db: Option<PathBuf>,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum OutputFormatArg {
    Table,
    Csv,
    Json,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum ReportFormatArg {
    Terminal,
    Markdown,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum BucketArg {
    Day,
    Week,
    Month,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum ChartKindArg {
    CommitsByAuthor,
    CommitFrequency,
    LocByAuthor,
    LocOverTime,
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Ingest(args) => {
            let cache = db::ensure_cache(&args.repo, &args.rev, args.db.as_deref(), args.force)?;
            println!(
                "ingested {} at {} into {}",
                cache.repo.root.display(),
                cache.repo.head_oid,
                cache.db_path.display()
            );
        }
        Command::Sql(args) => {
            let cache = db::ensure_cache(&args.repo, &args.rev, args.db.as_deref(), false)?;
            let result = render::query(&cache.conn, &args.query)?;
            print!(
                "{}",
                render::format_query_result(&result, args.format.into())?
            );
        }
        Command::Report(args) => {
            let cache = db::ensure_cache(&args.repo, &args.rev, args.db.as_deref(), false)?;
            let built = report::build(&cache.conn, &cache.repo.id, args.bucket.into())?;
            if let Some(svg_dir) = args.svg_dir {
                report::write_svgs(&built, &svg_dir)?;
            }
            let text = match args.format {
                ReportFormatArg::Terminal => report::format_terminal(&built),
                ReportFormatArg::Markdown => report::format_markdown(&built),
            };
            if let Some(output) = args.output {
                std::fs::write(output, text)?;
            } else {
                print!("{text}");
            }
        }
        Command::Chart(args) => {
            let cache = db::ensure_cache(&args.repo, &args.rev, args.db.as_deref(), false)?;
            let data = chart::load(
                &cache.conn,
                &cache.repo.id,
                args.chart.into(),
                args.bucket.into(),
                args.top,
            )?;
            if let Some(svg) = args.svg {
                chart::write_svg(&data, &svg)?;
                println!("wrote {}", svg.display());
            } else {
                print!("{}", chart::format_terminal(&data));
            }
        }
    }
    Ok(())
}

impl From<OutputFormatArg> for OutputFormat {
    fn from(value: OutputFormatArg) -> Self {
        match value {
            OutputFormatArg::Table => Self::Table,
            OutputFormatArg::Csv => Self::Csv,
            OutputFormatArg::Json => Self::Json,
        }
    }
}

impl From<BucketArg> for chart::Bucket {
    fn from(value: BucketArg) -> Self {
        match value {
            BucketArg::Day => Self::Day,
            BucketArg::Week => Self::Week,
            BucketArg::Month => Self::Month,
        }
    }
}

impl From<ChartKindArg> for ChartKind {
    fn from(value: ChartKindArg) -> Self {
        match value {
            ChartKindArg::CommitsByAuthor => Self::CommitsByAuthor,
            ChartKindArg::CommitFrequency => Self::CommitFrequency,
            ChartKindArg::LocByAuthor => Self::LocByAuthor,
            ChartKindArg::LocOverTime => Self::LocOverTime,
        }
    }
}
