//! Bundled read-only browsing keeps automatic previews inside the originating authorized request.

use super::{Git, diff, history, snapshot};
use crate::protocol::{Commit, CommitDetail, Failure, FileDiff, Reply};

/// Check mutable metadata; immutable historical files remain entirely in the local UI cache.
pub(super) fn check(git: &Git, previous: &str, reference: Option<&str>, tip: Option<&str>, limit: usize) -> Result<Reply, Failure> {
    let current = snapshot(git)?;
    let fingerprint = crate::protocol::snapshot_fingerprint(&current);
    let mut commits = None;
    let mut more = false;
    let mut history_error = None;
    if let Some(reference) = reference {
        match git.text(&["rev-parse", "--verify", "--end-of-options", &format!("{reference}^{{commit}}")]) {
            Ok(oid) if tip != Some(oid.as_str()) => {
                (commits, more, history_error) = page(git, &oid, 0, limit);
            }
            Ok(_) => {}
            Err(error) => { history_error = Some(error.message); }
        }
    }
    Ok(Reply::Checked {
        snapshot: (fingerprint != previous).then_some(current), fingerprint,
        commits, more, history_error,
    })
}

/// Read the snapshot and first bounded page for `requested`, falling back to the current branch.
/// Pin the page to the captured reference object so concurrent checkout/ref movement cannot mix it.
pub(super) fn initial(git: &Git, requested: Option<&str>, limit: usize) -> Result<Reply, Failure> {
    let snapshot = snapshot(git)?;
    let selected = requested.and_then(|name| snapshot.references.iter().find(|reference|
        reference.name == name && !reference.oid.is_empty()))
        .or_else(|| snapshot.references.iter().find(|reference| reference.current && !reference.oid.is_empty()));
    let (reference, oid) = selected.map(|reference| (Some(reference.name.clone()), Some(reference.oid.clone())))
        .unwrap_or_else(|| (snapshot.head.as_ref().map(|_| "HEAD".into()), snapshot.head.clone()));
    let (commits, more, history_error) = if let Some(oid) = oid {
        page(git, &oid, 0, limit)
    } else { (Some(Vec::new()), false, None) };
    Ok(Reply::Browse { snapshot, reference, commits, more, history_error })
}

/// Load `commit` against `parent`; preserve its details even if its selected preview fails.
pub(super) fn preview(git: &Git, commit: &str, parent: usize, path: Option<&str>) -> Result<Reply, Failure> {
    let detail = history::detail(git, commit, parent)?;
    let (diff, diff_error) = selected_diff(git, &detail, path);
    Ok(Reply::CommitPreview { detail, diff, diff_error })
}

/// Load the selected detail plus the next bounded history page and its first or preferred file.
/// The optional page overlaps detail/preview reads, with at most three concurrent Git commands.
pub(super) fn expanded(
    git: &Git, reference: &str, skip: usize, limit: usize, commit: &str, parent: usize, path: Option<&str>,
) -> Result<Reply, Failure> {
    std::thread::scope(|scope| {
        let next_page = std::thread::Builder::new().name("git-history-page".into())
            .spawn_scoped(scope, || page(git, reference, skip, limit));
        let preview = history::detail(git, commit, parent).map(|detail| {
            let (diff, diff_error) = selected_diff(git, &detail, path);
            (detail, diff, diff_error)
        });
        // Reap the page worker even when detail fails; optional page failures keep the preview usable.
        let (commits, more, history_error) = match next_page {
            Ok(worker) => worker.join().unwrap_or_else(|_| (None, false, Some("后续提交历史读取失败".into()))),
            Err(error) => (None, false, Some(format!("无法读取后续提交历史: {error}"))),
        };
        let (detail, diff, diff_error) = preview?;
        Ok(Reply::HistoryPreview { commits, more, history_error, detail, diff, diff_error })
    })
}

/// Keep a failed optional page distinct from an empty successful page.
fn page(git: &Git, reference: &str, skip: usize, limit: usize) -> (Option<Vec<Commit>>, bool, Option<String>) {
    match history::history(git, reference, skip, limit) {
        Ok(Reply::History { commits, more }) => (Some(commits), more, None),
        Err(error) => (None, false, Some(error.message)),
        Ok(_) => unreachable!("history returns one page"),
    }
}

/// Select only an actual changed file; invalid/removed preferences fall back to lexical tree order.
fn selected_diff(git: &Git, detail: &CommitDetail, preferred: Option<&str>) -> (Option<FileDiff>, Option<String>) {
    let selected = preferred.and_then(|path| detail.files.iter().find(|file| file.path == path))
        .or_else(|| detail.files.iter().min_by(|left, right| left.path.cmp(&right.path)));
    let Some(file) = selected else { return (None, None); };
    match diff::read_detail(git, detail, &file.path) {
        Ok(diff) => (Some(diff), None),
        Err(error) => (None, Some(error.message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::Path, process::Command};

    /// Fixture setup bypasses request accounting so only production reads enter the query budget.
    fn setup(root: &Path, args: &[&str]) -> String {
        let output = Command::new("git").current_dir(root).args(args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// Use one immutable executable/root scope across all workers, just like the shipped helper.
    fn repository(root: &Path) -> Git {
        setup(root, &["init", "-b", "main"]);
        setup(root, &["config", "user.name", "Preview Test"]);
        setup(root, &["config", "user.email", "preview@example.invalid"]);
        setup(root, &["config", "core.autocrlf", "false"]);
        let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|path| path.join(if cfg!(windows) { "git.exe" } else { "git" }))
            .find(|path| path.is_file()).unwrap();
        Git::new(root, &executable.to_string_lossy()).unwrap()
    }

    /// Background page/blob reads must preserve exact immutable versions without repeating metadata.
    #[test]
    fn expanded_preview_preserves_versions_and_counts_background_queries() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let git = repository(root);
        std::fs::write(root.join("file.txt"), "before\r\nunchanged\r\n").unwrap();
        setup(root, &["add", "."]);
        setup(root, &["commit", "-m", "first"]);
        let baseline = setup(root, &["rev-parse", "HEAD"]);
        std::fs::write(root.join("file.txt"), "after\r\nunchanged\r\n").unwrap();
        setup(root, &["add", "."]);
        setup(root, &["commit", "-m", "second", "-m", "Complete detail message"]);
        let commit = setup(root, &["rev-parse", "HEAD"]);
        std::fs::write(root.join("file.txt"), "uncommitted text").unwrap();

        let before = git.command_count();
        let Reply::HistoryPreview { commits, more, history_error, detail, diff, diff_error } =
            expanded(&git, &commit, 1, 3, &commit, 0, None).unwrap() else { panic!("history preview"); };
        assert_eq!(git.command_count() - before, 8, "only the page root needs parent repair; ordinary detail reuses log headers");
        assert_eq!(commits.unwrap()[0].oid, baseline);
        assert!(!more);
        assert!(history_error.is_none() && diff_error.is_none());
        assert_eq!(detail.commit.oid, commit);
        assert!(detail.commit.message.contains("Complete detail message"));
        let actual = diff.unwrap();
        assert_eq!(actual.old.text, "before\r\nunchanged\r\n");
        assert_eq!(actual.new.text, "after\r\nunchanged\r\n");
        let expected = diff::read_detail(&git, &detail, "file.txt").unwrap();
        assert_eq!(serde_json::to_value(actual).unwrap(), serde_json::to_value(expected).unwrap());
        assert_eq!(std::fs::read_to_string(root.join("file.txt")).unwrap(), "uncommitted text");

        let before = git.command_count();
        let Reply::CommitPreview { diff, .. } = preview(&git, &baseline, 0, None).unwrap() else { panic!("root preview"); };
        assert_eq!(git.command_count() - before, 5, "root metadata includes true parent headers but never queries an absent old version");
        assert!(!diff.unwrap().old.exists);
    }

    /// A failed old blob and an invalid optional page cannot discard valid commit details or leak workers.
    #[test]
    fn expanded_preview_joins_failed_reads_and_preserves_detail() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let git = repository(root);
        std::fs::write(root.join("file.txt"), vec![b'x';64*1024*1024+1]).unwrap();
        setup(root, &["add", "."]);
        setup(root, &["commit", "-m", "binary"]);
        std::fs::write(root.join("file.txt"), "now text\n").unwrap();
        setup(root, &["add", "."]);
        setup(root, &["commit", "-m", "text"]);
        let commit = setup(root, &["rev-parse", "HEAD"]);

        let before = git.command_count();
        let Reply::HistoryPreview { commits, history_error, detail, diff, diff_error, .. } =
            expanded(&git, "missing-reference", 0, 3, &commit, 0, None).unwrap() else { panic!("history preview"); };
        assert_eq!(git.command_count() - before, 7, "neither failed page nor ordinary detail needs a parent batch; both version workers finish even on errors");
        assert!(commits.is_none() && history_error.is_some());
        assert_eq!(detail.commit.oid, commit);
        assert!(diff.is_none() && diff_error.is_some());

        let before = git.command_count();
        assert!(expanded(&git, &commit, 0, 3, "missing-commit", 0, None).is_err());
        assert_eq!(git.command_count() - before, 3, "valid page includes its parent batch and is joined before returning the detail error");
    }
}
