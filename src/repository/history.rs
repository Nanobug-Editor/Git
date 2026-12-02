//! History and parent-relative changed files from real object IDs.

use super::{Git, failure};
use crate::protocol::{ChangedFile, Commit, CommitDetail, Failure, Reply};

/// Return a bounded page, checking one extra commit to advertise further history.
pub(super) fn history(
    git: &Git,
    reference: &str,
    skip: usize,
    limit: usize,
) -> Result<Reply, Failure> {
    let commit = git.commit(reference)?;
    let limit = limit.clamp(1, 100);
    let commits = log(git, &commit, skip, limit + 1)?;
    let more = commits.len() > limit;
    Ok(Reply::History {
        commits: commits.into_iter().take(limit).collect(),
        more,
    })
}

/// Parse NUL-separated fields rather than splitting paths or messages on whitespace.
fn log(git: &Git, commit: &str, skip: usize, limit: usize) -> Result<Vec<Commit>, Failure> {
    let output = git.text(&[
        "log",
        "-z",
        "--no-show-signature",
        "--date=format:%Y-%m-%d %H:%M:%S",
        "--format=%H%x00%s%x00%B%x00%an%x00%ad%x00%D%x00%P",
        &format!("--skip={skip}"),
        &format!("--max-count={limit}"),
        commit,
        "--",
    ])?;
    let fields: Vec<_> = output.split('\0').collect();
    let mut commits = Vec::new();
    for row in fields.chunks(7) {
        if row.len() == 1 && row[0].is_empty() {
            break;
        }
        if row.len() != 7 {
            return Err(failure("Git 提交记录不完整"));
        }
        commits.push(Commit {
            oid: row[0].into(),
            subject: row[1].into(),
            message: row[2].trim_end().into(),
            author: row[3].into(),
            time: row[4].into(),
            references: row[5].into(),
            parents: row[6].split_whitespace().map(str::to_owned).collect(),
        });
    }
    Ok(commits)
}

/// Fetch full commit metadata and compare with its selected true parent.
pub(super) fn detail(git: &Git, reference: &str, parent: usize) -> Result<CommitDetail, Failure> {
    let oid = git.commit(reference)?;
    let commit = log(git, &oid, 0, 1)?
        .into_iter()
        .next()
        .ok_or_else(|| failure("提交不存在"))?;
    let mut args = vec![
        "diff-tree",
        "--no-commit-id",
        "--name-status",
        "--no-renames",
        "-r",
        "-z",
    ];
    if commit.parents.is_empty() {
        if parent != 0 {
            return Err(failure("首提交没有父提交"));
        }
        args.extend(["--root", &oid]);
    } else {
        let baseline = commit
            .parents
            .get(parent)
            .ok_or_else(|| failure("所选父提交不存在"))?;
        args.extend([baseline.as_str(), oid.as_str()]);
    }
    args.push("--");
    let files = changed_files(&git.text(&args)?)?;
    Ok(CommitDetail {
        commit,
        parent,
        files,
    })
}

/// Consume NUL-separated status/path pairs, preserving spaces and line breaks in paths.
pub(super) fn changed_files(output: &str) -> Result<Vec<ChangedFile>, Failure> {
    let mut fields = output.split('\0');
    let mut files = Vec::new();
    while let Some(status) = fields.next().filter(|value| !value.is_empty()) {
        let path = fields.next().ok_or_else(|| failure("Git 文件列表不完整"))?;
        files.push(ChangedFile {
            path: path.into(),
            status: status.into(),
        });
    }
    Ok(files)
}
