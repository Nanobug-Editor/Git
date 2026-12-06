//! History and parent-relative changed files from real object IDs.

use super::{Git, failure};
mod delta;
pub(super) use delta::switch;
use crate::protocol::{ChangedFile, Commit, CommitDetail, Failure, Reply};

/// One streaming traversal finds immediate children even outside the loaded history pages.
pub(super) fn related(git:&Git,commit:&str,children:bool)->Result<Reply,Failure>{
    let oid=git.commit(commit)?;
    let targets=if children {
        let lines=git.matching_lines(&["rev-list","--all","--children"],format!("{oid} "))?;
        lines.split_whitespace().skip(1).map(str::to_owned).collect()
    }else {git.text(&["log","-1","--format=%P","--end-of-options",&oid,"--"] )?.split_whitespace().map(str::to_owned).collect()};
    Ok(Reply::Related{targets})
}

/// Return a topological page of `reference` after `skip`, checking one row beyond `limit`.
/// Reuse an immutable reference when appending pages so branch advances cannot shift the offsets.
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

/// Read `commit` against `parent`, then attempt the next `reference` page after `skip`.
/// A paging error preserves the complete detail; both reads are bounded and never modify Git state.
pub(super) fn expanded_detail(
    git: &Git,
    reference: &str,
    skip: usize,
    limit: usize,
    commit: &str,
    parent: usize,
) -> Result<Reply, Failure> {
    let detail = detail(git, commit, parent)?;
    let (commits, more, history_error) = match history(git, reference, skip, limit) {
        Ok(Reply::History { commits, more }) => (Some(commits), more, None),
        Err(error) => (None, false, Some(error.message)),
        Ok(_) => unreachable!("history returns only complete history pages"),
    };
    Ok(Reply::HistoryDetail { commits, more, history_error, detail })
}

/// Read metadata from one revision in descendant-before-parent order, independent of commit dates.
/// `skip` and `limit` bound the walk; `full_message` is enabled only for a selected detail row.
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
        "--topo-order",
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
    parse_commits(&output)
}

/// Decode the shared bounded log format for sequential pages and sparse object batches.
fn parse_commits(output: &str) -> Result<Vec<Commit>, Failure> {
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
    if let Some(range)=reference.strip_prefix("range:") {
        let (base,tip)=range.split_once(':').ok_or_else(||failure("无效的提交范围"))?;
        if [base,tip].iter().all(|id|matches!(id.len(),40|64)&&id.bytes().all(|byte|byte.is_ascii_hexdigit())) {
            return Ok(format!("{base}..{tip}"));
        }
        return Err(failure("比较范围必须固定为完整提交哈希"));
    }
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
