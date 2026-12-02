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
    assert!(read(&root, 0, "binary.bin").is_err());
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
    assert_eq!(commits[0].time, "2026-12-02 01:02:03");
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
    assert_eq!(detail.commit.time, "2026-12-02 01:02:03");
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
    let Reply::Updated { snapshot, .. } = request(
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
fn oversized_refresh_retains_the_successful_commit_identity() {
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
    assert!(
        request(root, Operation::Snapshot)
            .result
            .unwrap_err()
            .message
            .contains("传输上限")
    );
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
    let Reply::Completed {
        commit: Some(commit),
        refresh_error,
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
        panic!("known completed write")
    };
    assert!(!recovery_required);
    assert!(refresh_error.contains("传输上限"));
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
