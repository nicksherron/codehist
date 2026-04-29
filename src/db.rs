use std::{
    collections::hash_map::DefaultHasher,
    env, fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use chrono::Utc;
use duckdb::{Connection, OptionalExt, params};

use crate::git::{self, RepoInfo};

pub struct Cache {
    pub conn: Connection,
    pub repo: CachedRepo,
    pub db_path: PathBuf,
}

#[derive(Clone, Debug)]
pub struct CachedRepo {
    pub id: String,
    pub root: PathBuf,
    pub rev: String,
    pub head_oid: String,
}

pub fn ensure_cache(
    repo: &Path,
    rev: &str,
    db_override: Option<&Path>,
    force: bool,
) -> Result<Cache> {
    let info = git::repo_info(repo, rev)?;
    let db_path = match db_override {
        Some(path) => path.to_path_buf(),
        None => default_db_path(&info.root, rev)?,
    };
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }

    let mut conn = Connection::open(&db_path)
        .with_context(|| format!("failed to open DuckDB database {}", db_path.display()))?;
    ensure_schema(&conn)?;

    if force || !is_fresh(&conn, &info)? {
        ingest_repo(&mut conn, &info)?;
    }

    let repo_row = load_repo(&conn, &info)?
        .with_context(|| format!("repo cache was not created for {}", info.root.display()))?;
    Ok(Cache {
        conn,
        repo: repo_row,
        db_path,
    })
}

pub fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS repos (
            id TEXT PRIMARY KEY,
            root TEXT NOT NULL,
            git_dir TEXT NOT NULL,
            rev TEXT NOT NULL,
            head_oid TEXT NOT NULL,
            imported_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS commits (
            repo_id TEXT NOT NULL,
            oid TEXT NOT NULL,
            parent_count BIGINT NOT NULL,
            author_name TEXT NOT NULL,
            author_email TEXT NOT NULL,
            authored_at TEXT NOT NULL,
            subject TEXT NOT NULL,
            PRIMARY KEY (repo_id, oid)
        );

        CREATE TABLE IF NOT EXISTS file_changes (
            repo_id TEXT NOT NULL,
            commit_oid TEXT NOT NULL,
            path TEXT NOT NULL,
            additions BIGINT,
            deletions BIGINT,
            "binary" BOOLEAN NOT NULL
        );

        CREATE OR REPLACE VIEW commits_by_author AS
        SELECT
            repo_id,
            author_name,
            author_email,
            CAST(COUNT(*) AS BIGINT) AS commits
        FROM commits
        GROUP BY repo_id, author_name, author_email;

        CREATE OR REPLACE VIEW loc_by_author AS
        SELECT
            c.repo_id,
            c.author_name,
            c.author_email,
            CAST(COALESCE(SUM(f.additions), 0) AS BIGINT) AS additions,
            CAST(COALESCE(SUM(f.deletions), 0) AS BIGINT) AS deletions,
            CAST(COALESCE(SUM(f.additions + f.deletions), 0) AS BIGINT) AS changed
        FROM commits c
        LEFT JOIN file_changes f
            ON f.repo_id = c.repo_id
            AND f.commit_oid = c.oid
            AND f."binary" = FALSE
        WHERE c.parent_count <= 1
        GROUP BY c.repo_id, c.author_name, c.author_email;

        CREATE OR REPLACE VIEW commit_frequency_monthly AS
        SELECT
            repo_id,
            substr(authored_at, 1, 7) AS bucket,
            CAST(COUNT(*) AS BIGINT) AS commits
        FROM commits
        GROUP BY repo_id, bucket;

        CREATE OR REPLACE VIEW loc_activity_monthly AS
        SELECT
            c.repo_id,
            substr(c.authored_at, 1, 7) AS bucket,
            CAST(COALESCE(SUM(f.additions), 0) AS BIGINT) AS additions,
            CAST(COALESCE(SUM(f.deletions), 0) AS BIGINT) AS deletions
        FROM commits c
        JOIN file_changes f
            ON f.repo_id = c.repo_id
            AND f.commit_oid = c.oid
        WHERE c.parent_count <= 1
            AND f."binary" = FALSE
        GROUP BY c.repo_id, bucket;
        "#,
    )?;
    Ok(())
}

fn ingest_repo(conn: &mut Connection, info: &RepoInfo) -> Result<usize> {
    let repo_id = repo_id(info);
    let tx = conn.transaction()?;
    remove_repo(&tx, &info.root, &info.rev)?;

    tx.execute(
        "INSERT INTO repos (id, root, git_dir, rev, head_oid, imported_at) VALUES (?, ?, ?, ?, ?, ?)",
        params![
            repo_id,
            info.root.to_string_lossy(),
            info.git_dir.to_string_lossy(),
            info.rev,
            info.head_oid,
            Utc::now().to_rfc3339()
        ],
    )?;

    let inserted = {
        let mut commit_stmt = tx.prepare(
            "INSERT INTO commits
             (repo_id, oid, parent_count, author_name, author_email, authored_at, subject)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )?;
        let mut change_stmt = tx.prepare(
            "INSERT INTO file_changes
             (repo_id, commit_oid, path, additions, deletions, \"binary\")
             VALUES (?, ?, ?, ?, ?, ?)",
        )?;

        git::stream_log(&info.root, &info.rev, |commit| {
            commit_stmt.execute(params![
                repo_id,
                commit.oid,
                commit.parent_count,
                commit.author_name,
                commit.author_email,
                commit.authored_at,
                commit.subject
            ])?;
            for change in commit.changes {
                change_stmt.execute(params![
                    repo_id,
                    commit.oid,
                    change.path,
                    change.additions,
                    change.deletions,
                    change.binary
                ])?;
            }
            Ok(())
        })?
    };

    tx.commit()?;
    Ok(inserted)
}

fn remove_repo(conn: &Connection, root: &Path, rev: &str) -> Result<()> {
    let root = root.to_string_lossy();
    conn.execute(
        "DELETE FROM file_changes
         WHERE repo_id IN (SELECT id FROM repos WHERE root = ? AND rev = ?)",
        params![root, rev],
    )?;
    conn.execute(
        "DELETE FROM commits
         WHERE repo_id IN (SELECT id FROM repos WHERE root = ? AND rev = ?)",
        params![root, rev],
    )?;
    conn.execute(
        "DELETE FROM repos WHERE root = ? AND rev = ?",
        params![root, rev],
    )?;
    Ok(())
}

fn is_fresh(conn: &Connection, info: &RepoInfo) -> Result<bool> {
    let head_oid: Option<String> = conn
        .query_row(
            "SELECT head_oid FROM repos
             WHERE root = ? AND rev = ?
             ORDER BY imported_at DESC
             LIMIT 1",
            params![info.root.to_string_lossy(), info.rev],
            |row| row.get(0),
        )
        .optional()?;
    Ok(head_oid.as_deref() == Some(info.head_oid.as_str()))
}

fn load_repo(conn: &Connection, info: &RepoInfo) -> Result<Option<CachedRepo>> {
    conn.query_row(
        "SELECT id, root, rev, head_oid FROM repos
         WHERE root = ? AND rev = ? AND head_oid = ?
         ORDER BY imported_at DESC
         LIMIT 1",
        params![info.root.to_string_lossy(), info.rev, info.head_oid],
        |row| {
            Ok(CachedRepo {
                id: row.get(0)?,
                root: PathBuf::from(row.get::<_, String>(1)?),
                rev: row.get(2)?,
                head_oid: row.get(3)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

fn default_db_path(root: &Path, rev: &str) -> Result<PathBuf> {
    let base = cache_base_dir().context("could not determine a cache directory")?;
    Ok(base
        .join("codehist")
        .join(format!("{:016x}.duckdb", hash_key(&(root, rev)))))
}

fn cache_base_dir() -> Option<PathBuf> {
    if let Some(path) = env::var_os("XDG_CACHE_HOME") {
        return Some(PathBuf::from(path));
    }
    if cfg!(target_os = "macos") {
        return env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Library").join("Caches"));
    }
    if cfg!(target_os = "windows") {
        return env::var_os("LOCALAPPDATA").map(PathBuf::from);
    }
    env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".cache"))
}

fn repo_id(info: &RepoInfo) -> String {
    format!(
        "{:016x}",
        hash_key(&(
            info.root.to_string_lossy().as_ref(),
            info.rev.as_str(),
            info.head_oid.as_str()
        ))
    )
}

fn hash_key<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}
