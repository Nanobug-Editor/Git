//! Real Git fixtures verify repository results through the production helper protocol.

use nanobug_git_plugin::protocol::{Operation, Reply, Request, Response};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

/// Run the same JSON executable shipped in the plugin ZIP.
fn request(root: &Path, operation: Operation) -> Response {
    let mut child = Command::new(env!("CARGO_BIN_EXE_nanobug-git-helper"))
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input = Request {
        git_path: git_path(),
        operation,
        expected: None,
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&input).unwrap())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Locate the installed Git used to construct and independently inspect test repositories.
fn git_path() -> String {
    let output = Command::new("where.exe").arg("git.exe").output().unwrap();
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .into()
}

#[test]
fn selected_local_git_reports_version_and_current_branch() {
    let folder = tempfile::tempdir().unwrap();
    let output = Command::new(git_path())
        .current_dir(folder.path())
        .args(["init", "-b", "feat/xiaoming/v1.0.8"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let Reply::Probe { version, path } = request(folder.path(), Operation::Probe).result.unwrap()
    else {
        panic!("version response")
    };
    assert!(version.starts_with("git version "));
    assert!(Path::new(&path).is_file());
    let Reply::Snapshot { snapshot } = request(folder.path(), Operation::Snapshot).result.unwrap()
    else {
        panic!("snapshot response")
    };
    assert_eq!(snapshot.branch.as_deref(), Some("feat/xiaoming/v1.0.8"));
    assert_eq!(snapshot.head, None);
}

/// Independent Git invocation used only for fixture setup and external results.
fn git(root: &Path, args: &[&str]) -> String {
    let result = Command::new(git_path())
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().into()
}

/// Initialize an actual repository with a deterministic local author.
#[test]
fn rename_history_stops_at_copy_and_rebirth_even_when_message_filter_hides_boundary() {
    use nanobug_git_plugin::protocol::{HistoryQuery,HistoryFilters,DiffSource};
    let folder=repo();let root=folder.path();
    std::fs::write(root.join("source.txt"),"one\ntwo\nthree\n").unwrap();
    git(root,&["add","."]);git(root,&["commit","-m","wanted source"]);
    std::fs::copy(root.join("source.txt"),root.join("copy.txt")).unwrap();
    git(root,&["add","."]);git(root,&["commit","-m","hidden copy"]);
    let copy=git(root,&["rev-parse","HEAD"]);
    git(root,&["mv","copy.txt","renamed 中文.txt"]);git(root,&["commit","-m","wanted rename"]);
    let renamed=git(root,&["rev-parse","HEAD"]);
    let query=HistoryQuery::References{references:vec!["HEAD".into()],filters:HistoryFilters{paths:vec!["renamed 中文.txt".into()],follow_renames:true,..Default::default()}};
    let Reply::QueryHistory{commits,file_paths,..}=request(root,Operation::QueryHistory{query:query.clone(),snapshot:None,skip:0,limit:100}).result.unwrap()else{panic!("history")};
    assert_eq!(commits.iter().map(|commit|commit.oid.as_str()).collect::<Vec<_>>(),[renamed.as_str(),copy.as_str()]);
    assert_eq!(file_paths[&copy],"copy.txt");
    let Reply::Diff{diff}=request(root,Operation::Diff{source:DiffSource::History{commit:renamed.clone(),parent:0},path:"renamed 中文.txt".into()}).result.unwrap()else{panic!("diff")};
    assert_eq!(diff.old_path.as_deref(),Some("copy.txt"));assert_eq!(diff.old.text,diff.new.text);assert!(diff.old.exists);
    let mut filtered=query.clone();filtered.filters_mut().message="wanted".into();
    let Reply::QueryHistory{commits,..}=request(root,Operation::QueryHistory{query:filtered,snapshot:None,skip:0,limit:100}).result.unwrap()else{panic!("filtered")};
    assert_eq!(commits.iter().map(|commit|commit.oid.as_str()).collect::<Vec<_>>(),[renamed.as_str()]);
    git(root,&["rm","renamed 中文.txt"]);git(root,&["commit","-m","deleted"]);
    let Reply::QueryHistory{commits,..}=request(root,Operation::QueryHistory{query:query.clone(),snapshot:None,skip:0,limit:100}).result.unwrap()else{panic!("deleted history")};
    assert_eq!(commits.len(),3);
    std::fs::write(root.join("renamed 中文.txt"),"unrelated new identity\n").unwrap();git(root,&["add","."]);git(root,&["commit","-m","rebirth"]);
    let Reply::QueryHistory{commits,..}=request(root,Operation::QueryHistory{query,snapshot:None,skip:0,limit:100}).result.unwrap()else{panic!("rebirth history")};
    assert_eq!(commits.len(),1);assert_eq!(commits[0].subject,"rebirth");
}

/// Initialize an actual repository with a deterministic local author.
fn repo() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    git(folder.path(), &["init", "-b", "main"]);
    git(folder.path(), &["config", "user.name", "Test"]);
    git(
        folder.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    folder
}

/// Repeated preview reads must honor clean filters without waking the repository watcher.
#[test]
fn working_preview_filters_without_writing_repository_objects() {
    use nanobug_git_plugin::protocol::DiffSource;
    let folder = repo();
    let root = folder.path();
    git(root, &["config", "filter.trim.clean", "git stripspace"]);
    git(root, &["config", "filter.policy.clean", "git show HEAD:policy && git stripspace"]);
    git(root, &["config", "filter.policy.required", "true"]);
    std::fs::write(root.join(".gitattributes"), "* text eol=lf\n*.filtered filter=trim\n*.policy filter=policy\n").unwrap();
    std::fs::write(root.join("policy"), "policy\n").unwrap();
    std::fs::write(root.join("a.txt"), "initial\n").unwrap();
    std::fs::write(root.join("existing.txt"), "existing\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial"]);
    std::fs::write(root.join("a.txt"), "changed\r\n").unwrap();
    std::fs::write(root.join("b.filtered"), "\r\nnew payload \t\r\n\r\n").unwrap();
    std::fs::write(root.join("c.policy"), "\r\nbody \t\r\n\r\n").unwrap();
    fn objects(dir: &Path) -> Vec<(std::path::PathBuf, u64, std::time::SystemTime)> {
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let metadata = entry.metadata().unwrap();
            entries.push((entry.path(), metadata.len(), metadata.modified().unwrap()));
            if metadata.is_dir() { entries.extend(objects(&entry.path())); }
        }
        entries.sort();
        entries
    }
    let before = objects(&root.join(".git/objects"));
    for _ in 0..2 {
        for (path, expected) in [("a.txt", "changed\n"), ("b.filtered", "new payload\n"), ("existing.txt", "existing\n"), ("c.policy", "policy\nbody\n")] {
            let Reply::Diff { diff } = request(root, Operation::Diff {
                source: DiffSource::Unstaged, path: path.into(),
            }).result.unwrap() else { panic!("working diff"); };
            assert_eq!(diff.new.text, expected, "clean policy for {path}");
            assert_eq!(objects(&root.join(".git/objects")), before,
                "preview must not add or touch repository objects");
        }
    }
    assert_eq!(std::fs::read(root.join("a.txt")).unwrap(), b"changed\r\n");
    assert_eq!(git(root, &["show", ":a.txt"]), "initial");
}

/// Reject a filter that changes its result between hashing and the isolated write.
#[test]
fn unstable_clean_filter_is_rejected_instead_of_publishing_wrong_diff() {
    use nanobug_git_plugin::protocol::DiffSource;
    let folder=repo();let root=folder.path();let state=tempfile::tempdir().unwrap();
    std::fs::write(root.join("a.txt"),"existing\n").unwrap();git(root,&["add","."]);git(root,&["commit","-m","base"]);
    let marker=state.path().join("marker").to_string_lossy().replace('\\',"/").replace('\'',"'\\''");
    git(root,&["config","filter.unstable.clean",&format!("if [ -f '{marker}' ]; then git show HEAD:a.txt; else touch '{marker}'; git stripspace; fi")]);
    git(root,&["config","filter.unstable.required","true"]);
    std::fs::write(root.join(".gitattributes"),"a.txt filter=unstable\n").unwrap();
    std::fs::write(root.join("a.txt"),"new content\n").unwrap();
    let error=request(root,Operation::Diff{source:DiffSource::Unstaged,path:"a.txt".into()}).result.unwrap_err();
    assert!(error.message.contains("不同结果"));
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(),"new content\n");
    assert_eq!(git(root,&["show",":a.txt"]),"existing");
}

/// A single initial read returns current or selected history and handles an unborn branch quietly.
#[test]
fn bundled_browse_returns_snapshot_and_selected_history_without_checkout() {
    let folder = repo();
    let Reply::Browse { snapshot, reference, commits, history_error, more } = request(folder.path(),
        Operation::Browse { reference: None, limit: 1 }).result.unwrap() else { panic!("browse"); };
    assert!(snapshot.head.is_none());
    assert!(reference.is_none());
    assert!(commits.unwrap().is_empty());
    assert!(!more);
    assert!(history_error.is_none());
    git(folder.path(), &["commit", "--allow-empty", "-m", "first"]);
    git(folder.path(), &["branch", "topic"]);
    git(folder.path(), &["commit", "--allow-empty", "-m", "second"]);
    let Reply::Browse { snapshot, reference, commits, more, history_error } = request(folder.path(),
        Operation::Browse { reference: None, limit: 1 }).result.unwrap() else { panic!("browse"); };
    assert_eq!(reference.as_deref(), Some("refs/heads/main"));
    assert_eq!(commits.unwrap()[0].subject, "second");
    assert!(more);
    assert!(history_error.is_none());
    assert_eq!(snapshot.branch.as_deref(), Some("main"));
    let Reply::Browse { reference, commits, .. } = request(folder.path(),
        Operation::Browse { reference: Some("refs/heads/topic".into()), limit: 1 }).result.unwrap() else { panic!("browse"); };
    assert_eq!(reference.as_deref(), Some("refs/heads/topic"));
    assert_eq!(commits.unwrap()[0].subject, "first");
    assert_eq!(git(folder.path(), &["branch", "--show-current"]), "main");
}

/// Cache checks avoid history regeneration unless the selected tip actually changed.
#[test]
fn cache_check_returns_only_changed_repository_data() {
    use nanobug_git_plugin::protocol::snapshot_fingerprint;
    let folder = repo();
    git(folder.path(), &["commit", "--allow-empty", "-m", "first"]);
    let Reply::Browse { snapshot, reference, commits, .. } = request(folder.path(),
        Operation::Browse { reference: None, limit: 100 }).result.unwrap() else { panic!("browse"); };
    let fingerprint = snapshot_fingerprint(&snapshot);
    let tip = Some(commits.unwrap()[0].oid.clone());
    let check = || Operation::Check { snapshot_fingerprint: fingerprint.clone(), reference: reference.clone(), tip: tip.clone(), limit: 100 };
    let Reply::Checked { snapshot, commits, history_error, .. } = request(folder.path(), check()).result.unwrap() else { panic!("check"); };
    assert!(snapshot.is_none() && commits.is_none() && history_error.is_none());
    std::fs::write(folder.path().join("new.txt"), "worktree change").unwrap();
    let Reply::Checked { snapshot, commits, .. } = request(folder.path(), check()).result.unwrap() else { panic!("check"); };
    assert!(snapshot.is_some() && commits.is_none(), "worktree changes do not regenerate history");
    git(folder.path(), &["add", "new.txt"]);
    git(folder.path(), &["commit", "-m", "second"]);
    let Reply::Checked { snapshot, commits, history_error, .. } = request(folder.path(), check()).result.unwrap() else { panic!("check"); };
    assert!(snapshot.is_some() && history_error.is_none());
    assert_eq!(commits.unwrap()[0].subject, "second");
}

/// Preview reads select the first tree file or an existing preference in the same helper reply.
#[test]
fn bundled_commit_preview_loads_first_or_preferred_changed_file() {
    let folder = repo();
    std::fs::create_dir_all(folder.path().join("src/nested")).unwrap();
    std::fs::write(folder.path().join("src/nested/a.rs"), "first file\n").unwrap();
    std::fs::write(folder.path().join("z.rs"), "last file\n").unwrap();
    git(folder.path(), &["add", "."]);
    git(folder.path(), &["commit", "-m", "files", "-m", "Complete message body"]);
    let commit = git(folder.path(), &["rev-parse", "HEAD"]);
    for (preferred, expected) in [(None, "src/nested/a.rs"), (Some("z.rs"), "z.rs"), (Some("removed.rs"), "src/nested/a.rs")] {
        let Reply::CommitPreview { detail, diff, diff_error } = request(folder.path(),
            Operation::CommitPreview { commit: commit.clone(), parent: 0, path: preferred.map(str::to_owned) }).result.unwrap()
            else { panic!("preview"); };
        assert_eq!(detail.commit.oid, commit);
        assert!(detail.commit.message.contains("Complete message body"));
        assert_eq!(detail.files.len(), 2);
        let diff = diff.unwrap();
        assert_eq!(diff.path, expected);
        assert!(diff.old.text.is_empty());
        assert!(!diff.new.text.is_empty());
        assert!(diff_error.is_none());
    }
    assert!(git(folder.path(), &["status", "--porcelain"]).is_empty());
}

/// History failure leaves binary metadata available; empty commits need no automatic comparison.
#[test]
fn bundled_history_preview_preserves_detail_on_independent_read_failures() {
    let folder = repo();
    std::fs::write(folder.path().join("binary.bin"), [0u8, 1, 2, 3]).unwrap();
    git(folder.path(), &["add", "."]);
    git(folder.path(), &["commit", "-m", "binary"]);
    let commit = git(folder.path(), &["rev-parse", "HEAD"]);
    let Reply::HistoryPreview { commits, history_error, detail, diff, diff_error, .. } = request(folder.path(),
        Operation::HistoryPreview { reference: "missing-ref".into(), skip: 1, limit: 10,
            commit: commit.clone(), parent: 0, path: None }).result.unwrap() else { panic!("history preview"); };
    assert!(commits.is_none());
    assert!(history_error.is_some());
    assert_eq!(detail.files[0].path, "binary.bin");
    assert!(diff.unwrap().new.binary.is_some());
    assert!(diff_error.is_none());
    let Reply::HistoryPreview { commits, more, history_error, detail, .. } = request(folder.path(),
        Operation::HistoryPreview { reference: commit.clone(), skip: 0, limit: 10,
            commit, parent: 0, path: None }).result.unwrap() else { panic!("history preview"); };
    assert_eq!(commits.unwrap().len(), 1);
    assert!(!more);
    assert!(history_error.is_none());
    assert_eq!(detail.commit.subject, "binary");
    git(folder.path(), &["commit", "--allow-empty", "-m", "empty"]);
    let Reply::CommitPreview { detail, diff, diff_error } = request(folder.path(),
        Operation::CommitPreview { commit: "HEAD".into(), parent: 0, path: None }).result.unwrap() else { panic!("preview"); };
    assert!(detail.files.is_empty());
    assert!(diff.is_none());
    assert!(diff_error.is_none());
}

#[test]
fn history_page_keeps_large_commit_bodies_in_the_detail_request() {
    let folder = repo();
    let body = "Detailed explanation.\n".repeat(7_000);
    let message_path = folder.path().join("message.txt");
    for subject in ["first", "second"] {
        std::fs::write(&message_path, format!("{subject}\n\n{body}")).unwrap();
        git(
            folder.path(),
            &["commit", "--allow-empty", "-F", "message.txt"],
        );
    }
    let Reply::History { commits, more } = request(
        folder.path(),
        Operation::History {
            reference: "main".into(),
            skip: 0,
            limit: 2,
        },
    )
    .result
    .expect("large commit bodies must not crowd out the history page") else {
        panic!("history page");
    };
    assert!(!more);
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].subject, "second");
    assert_eq!(commits[1].subject, "first");
    assert!(commits.iter().all(|commit| commit.message.is_empty()));
    let Reply::CommitDetail { detail } = request(
        folder.path(),
        Operation::CommitDetail {
            commit: commits[0].oid.clone(),
            parent: 0,
        },
    )
    .result
    .unwrap() else {
        panic!("commit detail");
    };
    assert_eq!(
        detail.commit.message,
        format!("second\n\n{}", body.trim_end())
    );
}

#[test]
fn historical_diff_versions_ignore_the_current_worktree_and_index() {
    use nanobug_git_plugin::protocol::DiffSource;
    let folder = repo();
    std::fs::write(folder.path().join("example.txt"), "first\n").unwrap();
    git(folder.path(), &["add", "."]);
    git(folder.path(), &["commit", "-m", "initial"]);
    std::fs::write(folder.path().join("example.txt"), "second\n").unwrap();
    git(folder.path(), &["commit", "-am", "second"]);
    let oid = git(folder.path(), &["rev-parse", "HEAD"]);
    let operation = Operation::Diff {
        source: DiffSource::History {
            commit: oid,
            parent: 0,
        },
        path: "example.txt".into(),
    };
    let Reply::Diff { diff: before } = request(folder.path(), operation.clone()).result.unwrap()
    else {
        panic!("historical diff");
    };
    std::fs::write(
        folder.path().join("example.txt"),
        "unrelated pending edit\n",
    )
    .unwrap();
    git(folder.path(), &["add", "."]);
    let Reply::Diff { diff: after } = request(folder.path(), operation).result.unwrap() else {
        panic!("historical diff");
    };
    assert_eq!(before.old.text, "first\n");
    assert_eq!(before.new.text, "second\n");
    assert_eq!(before.old.text, after.old.text);
    assert_eq!(before.new.text, after.new.text);
    assert_eq!(
        before.version, after.version,
        "immutable history does not expire with pending edits"
    );
}

#[test]
fn historical_diffs_keep_root_and_selected_merge_parent_semantics() {
    use nanobug_git_plugin::protocol::DiffSource;
    let folder = repo();
    std::fs::write(folder.path().join("example.txt"), "root\n").unwrap();
    std::fs::write(folder.path().join("binary.bin"), [0, 1, 2]).unwrap();
    git(folder.path(), &["add", "."]);
    git(folder.path(), &["commit", "-m", "initial"]);
    let root = git(folder.path(), &["rev-parse", "HEAD"]);
    git(folder.path(), &["checkout", "-b", "topic"]);
    std::fs::write(folder.path().join("example.txt"), "topic\n").unwrap();
    git(folder.path(), &["commit", "-am", "topic"]);
    git(folder.path(), &["checkout", "main"]);
    git(folder.path(), &["commit", "--allow-empty", "-m", "main"]);
    git(folder.path(), &["merge", "--no-ff", "topic", "-m", "merge"]);
    let read = |commit: &str, parent, path: &str| {
        request(
            folder.path(),
            Operation::Diff {
                source: DiffSource::History {
                    commit: commit.into(),
                    parent,
                },
                path: path.into(),
            },
        )
        .result
    };
    let Reply::Diff { diff } = read(&root, 0, "example.txt").unwrap() else {
        panic!("root diff");
    };
    assert!(!diff.old.exists);
    assert_eq!(diff.new.text, "root\n");
    assert_eq!(diff.new.mode, "100644");
    assert!(read(&root, 1, "example.txt").is_err());
    let Reply::Diff { diff: first } = read("HEAD", 0, "example.txt").unwrap() else {
        panic!("first parent");
    };
    let Reply::Diff { diff: second } = read("HEAD", 1, "example.txt").unwrap() else {
        panic!("second parent");
    };
    assert_eq!(first.old.text, "root\n");
    assert_eq!(first.new.text, "topic\n");
    assert_eq!(second.old.text, "topic\n");
    assert_eq!(second.new.text, "topic\n");
    assert_ne!(first.version, second.version);
    assert!(read("HEAD", 2, "example.txt").is_err());
    assert!(read("missing-reference", 0, "example.txt").is_err());
    let Reply::Diff { diff: binary } = read(&root, 0, "binary.bin").unwrap() else { panic!("binary metadata"); };
    assert!(binary.new.binary.is_some());
    assert!(binary.new.text.is_empty());
    for reference in ["main..main", "^main"] {
        assert!(
            request(
                folder.path(),
                Operation::History {
                    reference: reference.into(),
                    skip: 0,
                    limit: 2,
                }
            )
            .result
            .is_err(),
            "a history source must resolve to one commit"
        );
    }
}

#[test]
fn history_and_diff_use_the_selected_commits_true_parent() {
    use nanobug_git_plugin::protocol::{ChangeKind, DiffSource};
    let folder = repo();
    std::fs::write(folder.path().join("中文 file.txt"), "one\ntwo\nthree\n").unwrap();
    git(folder.path(), &["add", "."]);
    git(folder.path(), &["commit", "-m", "initial"]);
    let parent = git(folder.path(), &["rev-parse", "HEAD"]);
    std::fs::write(
        folder.path().join("中文 file.txt"),
        "one\nchanged\nthree\nadded\n",
    )
    .unwrap();
    git(
        folder.path(),
        &[
            "commit",
            "--date=2026-12-02T01:02:03-07:00",
            "-am",
            "second\n\ncomplete message",
        ],
    );
    git(folder.path(), &["config", "log.date", "relative"]);
    let oid = git(folder.path(), &["rev-parse", "HEAD"]);
    let Reply::History { commits, more } = request(
        folder.path(),
        Operation::History {
            reference: "main".into(),
            skip: 0,
            limit: 1,
        },
    )
    .result
    .unwrap() else {
        panic!("history")
    };
    assert!(more);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].parents, vec![parent]);
    let date_output = Command::new(git_path()).current_dir(folder.path()).env("TZ", "UTC")
        .args(["-c", "log.showSignature=false", "show", "-s", "--format=%cd", "--date=format-local:%Y-%m-%d %H:%M:%S", "HEAD"]).output().unwrap();
    assert!(date_output.status.success());
    let committed_at = String::from_utf8(date_output.stdout).unwrap().trim().to_owned();
    assert_eq!(commits[0].time, committed_at, "display the committer date, independently of --date (author date)");
    let Reply::CommitDetail { detail } = request(
        folder.path(),
        Operation::CommitDetail {
            commit: oid.clone(),
            parent: 0,
        },
    )
    .result
    .unwrap() else {
        panic!("detail")
    };
    assert!(detail.commit.message.contains("complete message"));
    assert_eq!(detail.commit.time, committed_at);
    assert_eq!(detail.files[0].path, "中文 file.txt");
    let Reply::Diff { diff } = request(
        folder.path(),
        Operation::Diff {
            source: DiffSource::History {
                commit: oid,
                parent: 0,
            },
            path: "中文 file.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("diff")
    };
    assert_eq!(diff.old.text, "one\ntwo\nthree\n");
    assert_eq!(diff.new.text, "one\nchanged\nthree\nadded\n");
    assert_eq!(diff.rows.last().unwrap().old, None);
    assert!(
        diff.changes
            .iter()
            .any(|change| change.kind == ChangeKind::Modification)
    );
}

#[test]
fn staging_is_explicit_and_rejects_stale_file_versions() {
    use nanobug_git_plugin::protocol::DiffSource;
    let folder = repo();
    std::fs::write(folder.path().join("a.txt"), "initial\n").unwrap();
    let Reply::Snapshot { snapshot } = request(folder.path(), Operation::Snapshot).result.unwrap()
    else {
        panic!("snapshot")
    };
    assert_eq!(snapshot.files[0].source, DiffSource::Unstaged);
    let version = snapshot.files[0].version.clone();
    let Reply::WorkPreview { snapshot, .. } = request(
        folder.path(),
        Operation::Stage {
            path: "a.txt".into(),
            version,
        },
    )
    .result
    .unwrap() else {
        panic!("stage")
    };
    assert_eq!(snapshot.files[0].source, DiffSource::Staged);
    let version = snapshot.files[0].version.clone();
    std::fs::write(folder.path().join("a.txt"), "external\n").unwrap();
    assert!(
        request(
            folder.path(),
            Operation::Unstage {
                path: "a.txt".into(),
                version
            }
        )
        .result
        .is_err()
    );
    assert_eq!(git(folder.path(), &["show", ":a.txt"]), "initial");
    let Reply::Snapshot { snapshot } = request(folder.path(), Operation::Snapshot).result.unwrap()
    else {
        panic!("refresh")
    };
    request(
        folder.path(),
        Operation::Unstage {
            path: "a.txt".into(),
            version: snapshot.files[0].version.clone(),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(folder.path().join("a.txt")).unwrap(),
        "external\n"
    );
    assert_eq!(git(folder.path(), &["ls-files"]), "");
}

#[test]
fn selected_unstaged_lines_commit_without_consuming_unchecked_staged_changes() {
    use nanobug_git_plugin::protocol::{DiffSource, Selection};
    let folder = repo();
    std::fs::write(folder.path().join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
    std::fs::write(folder.path().join("other.txt"), "keep\n").unwrap();
    git(folder.path(), &["add", "."]);
    git(folder.path(), &["commit", "-m", "base"]);
    let expected_head = Some(git(folder.path(), &["rev-parse", "HEAD"]));
    std::fs::write(folder.path().join("a.txt"), "staged\ntwo\nthree\nfour\n").unwrap();
    git(folder.path(), &["add", "a.txt"]);
    std::fs::write(
        folder.path().join("a.txt"),
        "staged\ntwo\nthree\nselected\nextra\n",
    )
    .unwrap();
    std::fs::write(folder.path().join("other.txt"), "untouched staged\n").unwrap();
    git(folder.path(), &["add", "other.txt"]);
    let Reply::Diff { diff } = request(
        folder.path(),
        Operation::Diff {
            source: DiffSource::Unstaged,
            path: "a.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("diff")
    };
    let selected = diff
        .changes
        .iter()
        .find(|change| change.old_start == 3)
        .unwrap()
        .id;
    let selections = vec![Selection {
        path: "a.txt".into(),
        source: DiffSource::Unstaged,
        version: diff.version,
        changes: Some(vec![selected]),
    }];
    let response = request(
        folder.path(),
        Operation::Commit {
            message: "selected only".into(),
            selections,
            expected_head,
        },
    );
    let Reply::Updated { commit, .. } = response.result.unwrap() else {
        panic!("commit")
    };
    assert_eq!(commit.unwrap(), git(folder.path(), &["rev-parse", "HEAD"]));
    // The replacement is atomic, including its added second line.
    assert_eq!(
        git(folder.path(), &["show", "HEAD:a.txt"]),
        "one\ntwo\nthree\nselected\nextra"
    );
    assert_eq!(
        git(folder.path(), &["show", ":a.txt"]),
        "staged\ntwo\nthree\nselected\nextra"
    );
    assert_eq!(git(folder.path(), &["show", "HEAD:other.txt"]), "keep");
    assert_eq!(
        git(folder.path(), &["show", ":other.txt"]),
        "untouched staged"
    );
    assert_eq!(
        std::fs::read_to_string(folder.path().join("a.txt")).unwrap(),
        "staged\ntwo\nthree\nselected\nextra\n"
    );
}

#[test]
fn dependent_unstaged_selection_fails_without_creating_a_commit() {
    use nanobug_git_plugin::protocol::{DiffSource, Selection};
    let folder = repo();
    std::fs::write(folder.path().join("a.txt"), "original\n").unwrap();
    git(folder.path(), &["add", "."]);
    git(folder.path(), &["commit", "-m", "base"]);
    let head = git(folder.path(), &["rev-parse", "HEAD"]);
    std::fs::write(folder.path().join("a.txt"), "intermediate\n").unwrap();
    git(folder.path(), &["add", "."]);
    std::fs::write(folder.path().join("a.txt"), "dependent\n").unwrap();
    let Reply::Diff { diff } = request(
        folder.path(),
        Operation::Diff {
            source: DiffSource::Unstaged,
            path: "a.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("diff")
    };
    let error = request(
        folder.path(),
        Operation::Commit {
            message: "must fail".into(),
            selections: vec![Selection {
                path: "a.txt".into(),
                source: DiffSource::Unstaged,
                version: diff.version,
                changes: None,
            }],
            expected_head: Some(head.clone()),
        },
    )
    .result
    .unwrap_err();
    assert!(!error.dependencies.is_empty());
    assert_eq!(git(folder.path(), &["rev-parse", "HEAD"]), head);
    assert_eq!(git(folder.path(), &["show", ":a.txt"]), "intermediate");
    assert!(!folder.path().join(".git/index.lock").exists());
}

#[test]
fn repository_write_lock_rejects_another_helper_without_replaying() {
    let folder = repo();
    std::fs::write(folder.path().join("a.txt"), "content\n").unwrap();
    let Reply::Snapshot { snapshot } = request(folder.path(), Operation::Snapshot).result.unwrap()
    else {
        panic!("snapshot")
    };
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(folder.path().join(".git/nanobug.operations"))
        .unwrap();
    lock.lock().unwrap();
    let operation = Operation::Stage {
        path: "a.txt".into(),
        version: snapshot.files[0].version.clone(),
    };
    assert!(
        request(folder.path(), operation.clone())
            .result
            .unwrap_err()
            .message
            .contains("另一个")
    );
    assert_eq!(git(folder.path(), &["ls-files"]), "");
    drop(lock);
    request(folder.path(), operation).result.unwrap();
    assert_eq!(git(folder.path(), &["ls-files"]), "a.txt");
}

#[test]
fn commit_and_push_decides_destination_first_and_push_retry_keeps_one_commit() {
    use nanobug_git_plugin::protocol::{DiffSource, Selection, Upstream};
    let folder = repo();
    let root = folder.path();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare"]);
    git(
        root,
        &[
            "remote",
            "add",
            "origin",
            &root.join("missing.git").to_string_lossy(),
        ],
    );
    std::fs::write(root.join("a.txt"), "base\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    std::fs::write(root.join("a.txt"), "selected\n").unwrap();
    let Reply::Snapshot { snapshot } = request(root, Operation::Snapshot).result.unwrap() else {
        panic!("snapshot")
    };
    let selections = vec![Selection {
        path: "a.txt".into(),
        source: DiffSource::Unstaged,
        version: snapshot.files[0].version.clone(),
        changes: None,
    }];
    assert!(
        request(
            root,
            Operation::CommitAndPush {
                message: "once".into(),
                selections: selections.clone(),
                expected_head: Some(head.clone()),
                upstream: None
            }
        )
        .result
        .is_err()
    );
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    let Reply::CommitAndPush {
        commit, push_error, ..
    } = request(
        root,
        Operation::CommitAndPush {
            message: "once".into(),
            selections,
            expected_head: Some(head),
            upstream: Some(Upstream {
                remote: "origin".into(),
                branch: "published".into(),
            }),
        },
    )
    .result
    .unwrap()
    else {
        panic!("commit and push")
    };
    assert!(push_error.is_some());
    assert_eq!(git(root, &["rev-list", "--count", "HEAD"]), "2");
    git(
        root,
        &[
            "remote",
            "set-url",
            "origin",
            &remote.path().to_string_lossy(),
        ],
    );
    request(root, Operation::Push).result.unwrap();
    assert_eq!(git(root, &["rev-parse", "HEAD"]), commit);
    assert_eq!(git(root, &["rev-list", "--count", "HEAD"]), "2");
    assert_eq!(
        git(remote.path(), &["rev-parse", "refs/heads/published"]),
        commit
    );
}

#[test]
fn whole_binary_files_commit_without_requiring_a_text_diff() {
    use nanobug_git_plugin::protocol::{DiffSource, Selection};
    let folder = repo();
    let root = folder.path();
    let bytes = vec![0, 1, 255, 10, 0, 128];
    std::fs::write(root.join("image.bin"), &bytes).unwrap();
    let Reply::Snapshot { snapshot } = request(root, Operation::Snapshot).result.unwrap() else {
        panic!("snapshot")
    };
    request(
        root,
        Operation::Commit {
            message: "binary".into(),
            expected_head: None,
            selections: vec![Selection {
                path: "image.bin".into(),
                source: DiffSource::Unstaged,
                version: snapshot.files[0].version.clone(),
                changes: None,
            }],
        },
    )
    .result
    .unwrap();
    let output = Command::new(git_path())
        .current_dir(root)
        .args(["show", "HEAD:image.bin"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, bytes);
    assert_eq!(std::fs::read(root.join("image.bin")).unwrap(), bytes);
    assert_eq!(git(root, &["status", "--porcelain"]), "");
}

#[test]
fn large_refresh_retains_the_snapshot_and_successful_commit_identity() {
    use nanobug_git_plugin::protocol::{DiffSource, Selection};
    let folder = repo();
    let root = folder.path();
    std::fs::write(root.join("a.txt"), "base\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    let mut child = Command::new(git_path())
        .current_dir(root)
        .args(["update-ref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = String::new();
    for index in 0..1000 {
        input.push_str(&format!(
            "create refs/heads/group/{index:04}-{} {head}\n",
            "x".repeat(128)
        ));
    }
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
    let Reply::Snapshot { snapshot } = request(root, Operation::Snapshot).result.unwrap() else { panic!("full snapshot"); };
    assert_eq!(snapshot.references.len(), 1001);
    std::fs::write(root.join("a.txt"), "selected\n").unwrap();
    let Reply::Diff { diff } = request(
        root,
        Operation::Diff {
            source: DiffSource::Unstaged,
            path: "a.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("diff")
    };
    let Reply::Updated {
        commit: Some(commit),
        snapshot,
        recovery_required,
        ..
    } = request(
        root,
        Operation::Commit {
            message: "known success".into(),
            selections: vec![Selection {
                path: "a.txt".into(),
                source: DiffSource::Unstaged,
                version: diff.version,
                changes: None,
            }],
            expected_head: Some(head),
        },
    )
    .result
    .unwrap()
    else {
        panic!("known completed write with full refresh")
    };
    assert!(!recovery_required);
    assert_eq!(snapshot.references.len(), 1001);
    assert_eq!(git(root, &["rev-parse", "HEAD"]), commit);
    assert_eq!(git(root, &["rev-list", "--count", "HEAD"]), "2");
    assert_eq!(git(root, &["show", "HEAD:a.txt"]), "selected");
}

#[test]
fn a_same_commit_external_checkout_cannot_redirect_the_pending_merge() {
    use nanobug_git_plugin::protocol::RepositoryVersion;
    let folder = repo();
    let root = folder.path();
    std::fs::write(root.join("a.txt"), "base\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    git(root, &["branch", "other"]);
    git(root, &["switch", "-c", "incoming"]);
    std::fs::write(root.join("a.txt"), "incoming\n").unwrap();
    git(root, &["commit", "-am", "incoming"]);
    git(root, &["switch", "other"]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_nanobug-git-helper"))
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input = Request {
        git_path: git_path(),
        operation: Operation::StartMerge {
            reference: "incoming".into(),
            expected_head: head.clone(),
        },
        expected: Some(RepositoryVersion {
            target: None,
            head: Some(head.clone()),
            branch: Some("main".into()),
        }),
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&input).unwrap())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let response: Response = serde_json::from_slice(&output.stdout).unwrap();
    assert!(response.result.unwrap_err().message.contains("未执行写入"));
    assert_eq!(git(root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(root, &["symbolic-ref", "--short", "HEAD"]), "other");
    assert!(!root.join(".git/MERGE_HEAD").exists());
}

/// Full 20k-line comparisons survive the helper transport and selected commits retain unchecked edits.
#[test]
fn large_diff_keeps_complete_documents_and_partial_commit_selection() {
    use nanobug_git_plugin::protocol::{DiffSource, MAX_DIFF_REPLY_BYTES, Selection};
    let folder = repo();
    let root = folder.path();
    let lines: Vec<_> = (0..20_000)
        .map(|line| format!("let value_{line} = {line}; // 完整文本\n"))
        .collect();
    let before = lines.concat();
    assert!(before.len() > 700 * 1024);
    std::fs::write(root.join("large.rs"), &before).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "large base"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    let mut changed = lines.clone();
    changed[40] = "let selected_change = 40;\n".into();
    changed[19_000] = "let unchecked_change = 19000;\n".into();
    let after = changed.concat();
    std::fs::write(root.join("large.rs"), &after).unwrap();
    let started = std::time::Instant::now();
    let response = request(
        root,
        Operation::Diff {
            source: DiffSource::Unstaged,
            path: "large.rs".into(),
        },
    );
    let bytes = response.clone().encode_bounded().unwrap().len();
    if let Some(path) = std::env::var_os("NANOBUG_GIT_DIFF_CAPTURE") {
        std::fs::write(path, response.clone().encode_bounded().unwrap()).unwrap();
    }
    eprintln!(
        "large diff: source={}+{} bytes, reply={bytes} bytes, helper={:?}",
        before.len(),
        after.len(),
        started.elapsed()
    );
    assert!(bytes > 256 * 1024 && bytes <= MAX_DIFF_REPLY_BYTES);
    let Reply::Diff { diff } = response.result.unwrap() else {
        panic!("full diff")
    };
    assert_eq!(diff.old.text, before);
    assert_eq!(diff.new.text, after);
    assert_eq!(diff.rows.len(), 20_000);
    assert_eq!(diff.rows.last().unwrap().new, Some(19_999));
    assert_eq!(diff.rows.last().unwrap().old, Some(19_999));
    let selected = diff
        .changes
        .iter()
        .find(|change| change.new_start == 40)
        .unwrap()
        .id;
    request(
        root,
        Operation::Commit {
            message: "selected large-file change".into(),
            selections: vec![Selection {
                path: diff.path,
                source: diff.source,
                version: diff.version,
                changes: Some(vec![selected]),
            }],
            expected_head: Some(head),
        },
    )
    .result
    .unwrap();
    let committed = git(root, &["show", "HEAD:large.rs"]);
    changed[19_000] = lines[19_000].clone();
    assert_eq!(committed, changed.concat().trim_end_matches('\n'));
    assert_eq!(
        std::fs::read_to_string(root.join("large.rs")).unwrap(),
        after
    );
}

/// A near-complete 50k-line insertion stays within the unchanged control channel and leaves one line uncommitted.
#[test]
fn fifty_thousand_line_partial_commit_keeps_the_unchecked_line() {
    use nanobug_git_plugin::protocol::{DiffSource, MAX_CONTROL_BYTES, Selection};
    let folder = repo();
    let root = folder.path();
    let text = (0..50_000)
        .map(|line| format!("line {line}\n"))
        .collect::<String>();
    std::fs::write(root.join("large.txt"), &text).unwrap();
    let response = request(
        root,
        Operation::Diff {
            source: DiffSource::Unstaged,
            path: "large.txt".into(),
        },
    );
    if let Some(path) = std::env::var_os("NANOBUG_GIT_SELECTION_CAPTURE") {
        std::fs::write(path, response.clone().encode_bounded().unwrap()).unwrap();
    }
    let Reply::Diff { diff } = response.result.unwrap() else {
        panic!("large insertion diff")
    };
    assert_eq!(diff.changes.len(), 50_000);
    let operation = Operation::Commit {
        message: "all but the last line".into(),
        expected_head: None,
        selections: vec![Selection {
            path: diff.path,
            source: diff.source,
            version: diff.version,
            changes: Some((0..49_999).collect()),
        }],
    };
    let size = serde_json::to_vec(&operation).unwrap().len();
    eprintln!("49,999 line selection commit operation: {size} bytes");
    assert!(size < MAX_CONTROL_BYTES);
    request(root, operation).result.unwrap();
    let committed = git(root, &["show", "HEAD:large.txt"]);
    assert_eq!(committed.lines().count(), 49_999);
    assert!(committed.ends_with("line 49998"));
    assert_eq!(
        std::fs::read_to_string(root.join("large.txt")).unwrap(),
        text
    );
}
