//! Worktree/index classification and explicit staging operations.

use super::{Git, diff, failure, history, updated};
use crate::protocol::{DiffSource, Failure, PendingFile, Reply};
use std::collections::BTreeSet;

/// Read both change layers and keep untracked files in the unstaged layer.
pub(super) fn files(git: &Git) -> Result<(Vec<PendingFile>, Vec<String>), Failure> {
    let conflicts: Vec<String> = git
        .text(&["diff", "--name-only", "--diff-filter=U", "-z"])?
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();
    let mut files = Vec::new();
    for (source, args) in [
        (
            DiffSource::Staged,
            vec!["diff", "--cached", "--name-status", "--no-renames", "-z"],
        ),
        (
            DiffSource::Unstaged,
            vec!["diff", "--name-status", "--no-renames", "-z"],
        ),
    ] {
        for item in history::changed_files(&git.text(&args)?)? {
            if conflicts.contains(&item.path) {
                continue;
            }
            files.push(PendingFile {
                version: diff::fingerprint(git, &item.path)?,
                path: item.path,
                status: item.status,
                source: source.clone(),
            });
        }
    }
    let mut paths: BTreeSet<_> = files
        .iter()
        .filter(|item| item.source == DiffSource::Unstaged)
        .map(|item| item.path.clone())
        .collect();
    for path in git
        .text(&["ls-files", "--others", "--exclude-standard", "-z"])?
        .split('\0')
        .filter(|path| !path.is_empty())
    {
        if paths.insert(path.to_owned()) {
            files.push(PendingFile {
                path: path.into(),
                status: "A".into(),
                source: DiffSource::Unstaged,
                version: diff::fingerprint(git, path)?,
            });
        }
    }
    Ok((files, conflicts))
}

/// Fail before any write if the visible file changed in either Git layer or on disk.
pub(super) fn check(git: &Git, path: &str, version: &str) -> Result<(), Failure> {
    diff::checked_path(git, path)?;
    if diff::fingerprint(git, path)? != version {
        return Err(failure(format!(
            "{path} 已变化，请刷新后重新选择；其他文件选择仍保留"
        )));
    }
    Ok(())
}

/// Staging is independent from persistent commit selection.
pub(super) fn stage(git: &Git, path: &str, version: &str, stage: bool) -> Result<Reply, Failure> {
    check(git, path, version)?;
    if stage {
        git.run(&["add", "--", path], &[], None)?;
    } else if git.head()?.is_some() {
        git.run(&["reset", "--quiet", "HEAD", "--", path], &[], None)?;
    } else {
        git.run(
            &["rm", "--cached", "--force", "--quiet", "--", path],
            &[],
            None,
        )?;
    }
    updated(
        git,
        if stage {
            "已暂存"
        } else {
            "已取消暂存"
        },
        None,
    )
}
