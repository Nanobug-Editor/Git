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
                version: String::new(),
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
                version: String::new(),
            });
        }
    }
    let versions = diff::fingerprints(git, files.iter().map(|file| file.path.as_str()))?;
    for file in &mut files {
        file.version = versions[&file.path].clone();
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path, process::Command};

    /// Run setup commands against the disposable worktree, independent of the measured helper.
    fn setup(root: &Path, args: &[&str]) {
        let result = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    /// Snapshot freshness must scale by query batches while retaining both changed layers.
    #[test]
    fn many_pending_files_share_git_queries() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        setup(root, &["init", "-b", "main"]);
        setup(root, &["config", "user.name", "Snapshot Test"]);
        setup(root, &["config", "user.email", "snapshot@example.invalid"]);
        for file in 0..144 {
            fs::write(root.join(format!("file-{file:03}.txt")), "initial\n").unwrap();
        }
        setup(root, &["add", "."]);
        setup(root, &["commit", "-m", "initial"]);
        for file in 0..144 {
            fs::write(root.join(format!("file-{file:03}.txt")), "changed\n").unwrap();
        }
        let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|path| path.join(if cfg!(windows) { "git.exe" } else { "git" }))
            .find(|path| path.is_file())
            .unwrap();
        let git = Git::new(root, &executable.to_string_lossy()).unwrap();
        let before = git.command_count();
        let started = std::time::Instant::now();
        let (files, conflicts) = files(&git).unwrap();
        let calls = git.command_count() - before;
        eprintln!(
            "144 pending files: {calls} Git commands, {:?}",
            started.elapsed()
        );
        assert_eq!(files.len(), 144);
        assert!(conflicts.is_empty());
        assert!(files.iter().all(|file| file.version.len() == 64));
        assert!(
            calls <= 16,
            "snapshot dispatched {calls} Git commands for 144 files"
        );
    }
}
