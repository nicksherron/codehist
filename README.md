# codehist

Analyze local git repository history with a DuckDB-backed CLI. `codehist` streams
`git log` into a DuckDB cache, then exposes that data through ad-hoc SQL,
pre-built reports, and charts (terminal or SVG).

## Install

Requires Rust (edition 2024) and a working `git` on `PATH`.

```sh
cargo install --path .
```

Or run from a checkout:

```sh
cargo run --release -- <subcommand> [options]
```

## Quick start

```sh
# Ingest history into the DuckDB cache (cache path is derived from repo + rev)
codehist ingest --repo /path/to/repo

# Print a built-in repository report
codehist report --repo /path/to/repo

# Render an author-commits chart and write it to SVG
codehist chart --repo /path/to/repo commits-by-author --svg authors.svg

# Run ad hoc SQL against the cached tables and views
codehist sql --repo /path/to/repo \
  --query "SELECT author_name, commits FROM commits_by_author ORDER BY commits DESC LIMIT 10"
```

The cache is stored under the OS cache directory (`$XDG_CACHE_HOME`,
`~/Library/Caches`, or `%LOCALAPPDATA%`) keyed by repo path and revision. Override
with `--db <path>` or rebuild with `--force`.

## Subcommands

### `ingest`
Streams `git log --numstat --find-renames` into DuckDB. Re-running is a no-op
when the cached HEAD oid still matches; pass `--force` to rebuild.

### `sql`
Runs a query against the cache. Output formats: `--format table` (default),
`csv`, or `json`.

### `report`
Builds a repository summary plus the four built-in charts. Use
`--format markdown` for a Markdown report and `--svg-dir <dir>` to also write
each chart as SVG. `--bucket day|week|month` controls time-based sections.

### `chart`
Renders a single chart. Available chart kinds:

- `commits-by-author`
- `loc-by-author`
- `commit-frequency`
- `loc-over-time`

Output goes to the terminal as ASCII bars unless `--svg <path>` is given.
`--bucket` and `--top` shape the data.

## Schema

The cache exposes these tables and views for SQL queries:

| Object | Description |
| --- | --- |
| `repos` | One row per `(root, rev)` cache entry. |
| `commits` | `oid`, `parent_count`, author, `authored_at`, `subject`. |
| `file_changes` | Per-commit numstat rows with `additions`, `deletions`, `binary`. |
| `commits_by_author` | View: commit counts grouped by author. |
| `loc_by_author` | View: additions/deletions/changed lines per author (excludes merges and binaries). |
| `commit_frequency_monthly` | View: commits per `YYYY-MM` bucket. |
| `loc_activity_monthly` | View: additions/deletions per `YYYY-MM` bucket. |

`mailmap` is honored during ingest, and rename detection (`--find-renames`) is
applied to `file_changes`.

## Development

```sh
cargo test
```

Tests cover git-log parsing, query rendering, chart formatting, and an
end-to-end CLI fixture that ingests a synthetic repository and exercises every
subcommand.

## License

MIT
