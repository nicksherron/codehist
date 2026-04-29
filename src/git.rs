use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, anyhow, bail};

const RECORD_SEP: char = '\x1e';
const FIELD_SEP: char = '\x1f';

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoInfo {
    pub root: PathBuf,
    pub git_dir: PathBuf,
    pub rev: String,
    pub head_oid: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitRecord {
    pub oid: String,
    pub parent_count: i64,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: String,
    pub subject: String,
    pub changes: Vec<FileChange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub binary: bool,
}

pub fn repo_info(repo: &Path, rev: &str) -> Result<RepoInfo> {
    let root = git_output(repo, ["rev-parse", "--show-toplevel"])?;
    let git_dir = git_output(repo, ["rev-parse", "--absolute-git-dir"])?;
    let commit_rev = format!("{rev}^{{commit}}");
    let head_oid = git_output(repo, ["rev-parse", commit_rev.as_str()])?;
    Ok(RepoInfo {
        root: PathBuf::from(root),
        git_dir: PathBuf::from(git_dir),
        rev: rev.to_string(),
        head_oid,
    })
}

pub fn stream_log<F>(repo: &Path, rev: &str, mut on_commit: F) -> Result<usize>
where
    F: FnMut(CommitRecord) -> Result<()>,
{
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "log",
            "--use-mailmap",
            "--numstat",
            "--find-renames",
            "--date=iso-strict",
            "--format=format:%x1e%H%x1f%P%x1f%aN%x1f%aE%x1f%aI%x1f%s",
            rev,
            "--",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to run git log in {}", repo.display()))?;

    let stdout = child
        .stdout
        .take()
        .context("git log stdout was unavailable")?;
    let count = parse_git_log(BufReader::new(stdout), &mut on_commit)?;
    let output = child
        .wait_with_output()
        .context("failed while waiting for git log")?;
    if !output.status.success() {
        bail!(
            "git log failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(count)
}

pub fn parse_git_log<R, F>(reader: R, on_commit: &mut F) -> Result<usize>
where
    R: BufRead,
    F: FnMut(CommitRecord) -> Result<()>,
{
    let mut current: Option<CommitRecord> = None;
    let mut count = 0;

    for line in reader.lines() {
        let line = line?;
        if let Some(header) = line.strip_prefix(RECORD_SEP) {
            if let Some(commit) = current.take() {
                on_commit(commit)?;
                count += 1;
            }
            current = Some(parse_header(header)?);
            continue;
        }

        if line.trim().is_empty() {
            continue;
        }

        if let Some(commit) = current.as_mut()
            && let Some(change) = parse_numstat(&line)?
        {
            commit.changes.push(change);
        }
    }

    if let Some(commit) = current {
        on_commit(commit)?;
        count += 1;
    }

    Ok(count)
}

fn parse_header(header: &str) -> Result<CommitRecord> {
    let mut parts = header.splitn(6, FIELD_SEP);
    let oid = parts.next().context("missing commit oid")?;
    let parents = parts.next().context("missing parent list")?;
    let author_name = parts.next().context("missing author name")?;
    let author_email = parts.next().context("missing author email")?;
    let authored_at = parts.next().context("missing author date")?;
    let subject = parts.next().unwrap_or_default();

    Ok(CommitRecord {
        oid: oid.to_string(),
        parent_count: parents.split_whitespace().count() as i64,
        author_name: author_name.to_string(),
        author_email: author_email.to_string(),
        authored_at: authored_at.to_string(),
        subject: subject.to_string(),
        changes: Vec::new(),
    })
}

fn parse_numstat(line: &str) -> Result<Option<FileChange>> {
    let mut parts = line.splitn(3, '\t');
    let additions = match parts.next() {
        Some(value) => value,
        None => return Ok(None),
    };
    let deletions = parts
        .next()
        .ok_or_else(|| anyhow!("invalid numstat line: {line}"))?;
    let path = parts
        .next()
        .ok_or_else(|| anyhow!("invalid numstat line: {line}"))?;

    if additions == "-" && deletions == "-" {
        return Ok(Some(FileChange {
            path: path.to_string(),
            additions: None,
            deletions: None,
            binary: true,
        }));
    }

    Ok(Some(FileChange {
        path: path.to_string(),
        additions: Some(additions.parse()?),
        deletions: Some(deletions.parse()?),
        binary: false,
    }))
}

fn git_output<const N: usize>(repo: &Path, args: [&str; N]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .with_context(|| format!("failed to run git in {}", repo.display()))?;
    if !output.status.success() {
        bail!(
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> Vec<CommitRecord> {
        let mut commits = Vec::new();
        parse_git_log(input.as_bytes(), &mut |commit| {
            commits.push(commit);
            Ok(())
        })
        .unwrap();
        commits
    }

    #[test]
    fn parses_normal_commit_and_path_with_spaces() {
        let commits = parse(
            "\x1eabc\x1fparent\x1fJane Doe\x1fjane@example.com\x1f2024-01-02T03:04:05+00:00\x1fAdd file\n\
             3\t1\tsrc/file with spaces.rs\n",
        );

        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].parent_count, 1);
        assert_eq!(commits[0].changes[0].additions, Some(3));
        assert_eq!(commits[0].changes[0].path, "src/file with spaces.rs");
    }

    #[test]
    fn parses_binary_files() {
        let commits = parse(
            "\x1eabc\x1f\x1fJane Doe\x1fjane@example.com\x1f2024-01-02T03:04:05+00:00\x1fBinary\n\
             -\t-\timage.png\n",
        );

        assert_eq!(commits[0].parent_count, 0);
        assert_eq!(commits[0].changes[0].additions, None);
        assert!(commits[0].changes[0].binary);
    }

    #[test]
    fn parses_merge_commit_parent_count_and_rename_text() {
        let commits = parse(
            "\x1emerge\x1fp1 p2\x1fJane Doe\x1fjane@example.com\x1f2024-01-03T03:04:05+00:00\x1fMerge\n\
             1\t0\tsrc/{old.rs => new.rs}\n",
        );

        assert_eq!(commits[0].parent_count, 2);
        assert_eq!(commits[0].changes[0].path, "src/{old.rs => new.rs}");
    }
}
