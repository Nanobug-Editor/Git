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
    let limit = limit.clamp(1, 100);
    let commits = log(git, reference, skip, limit + 1, false)?;
    let more = commits.len() > limit;
    Ok(Reply::History {
        commits: commits.into_iter().take(limit).collect(),
        more,
    })
}

/// Resolve the reference and fetch metadata in one process; full messages belong to detail views.
fn log(
    git: &Git,
    reference: &str,
    skip: usize,
    limit: usize,
    full_message: bool,
) -> Result<Vec<Commit>, Failure> {
    let revision = single_revision(reference)?;
    let format = if full_message {
        "--format=%H%x00%s%x00%B%x00%an%x00%ad%x00%D%x00%P"
    } else {
        "--format=%H%x00%s%x00%x00%an%x00%ad%x00%D%x00%P"
    };
    let output = git.text(&[
        "log",
        "-z",
        "--no-show-signature",
        "--date=format:%Y-%m-%d %H:%M:%S",
        format,
        &format!("--skip={skip}"),
        &format!("--max-count={limit}"),
        "--end-of-options",
        &revision,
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
    let commit = log(git, reference, 0, 1, true)?
        .into_iter()
        .next()
        .ok_or_else(|| failure("提交不存在"))?;
    let oid = &commit.oid;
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

/// Resolve only immutable object IDs for a file comparison, without fetching messages or paths.
pub(super) fn pair(
    git: &Git,
    reference: &str,
    parent: usize,
) -> Result<(String, Option<String>), Failure> {
    let revision = single_revision(reference)?;
    let output = git.text(&[
        "log",
        "--no-show-signature",
        "--max-count=1",
        "--format=%H %P",
        "--end-of-options",
        &revision,
        "--",
    ])?;
    let mut objects = output.split_whitespace();
    let oid = objects.next().ok_or_else(|| failure("提交不存在"))?;
    let parents: Vec<_> = objects.collect();
    let baseline = if parents.is_empty() {
        if parent != 0 {
            return Err(failure("首提交没有父提交"));
        }
        None
    } else {
        Some(
            parents
                .get(parent)
                .ok_or_else(|| failure("所选父提交不存在"))?
                .to_string(),
        )
    };
    Ok((oid.into(), baseline))
}

/// Keep `log`'s range/exclusion syntax from broadening a single-reference request.
fn single_revision(reference: &str) -> Result<String, Failure> {
    if reference.starts_with('^') || reference.contains("..") {
        return Err(failure("历史来源必须是单个提交或分支"));
    }
    Ok(format!("{reference}^{{commit}}"))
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
