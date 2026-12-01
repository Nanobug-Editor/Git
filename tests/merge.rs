//! Real branch merge fixtures exercise the shipped helper protocol.

use nanobug_git_plugin::protocol::*;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn git_path() -> String {
    String::from_utf8(
        Command::new("where.exe")
            .arg("git.exe")
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .lines()
    .next()
    .unwrap()
    .into()
}
fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new(git_path())
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}
fn request(root: &Path, operation: Operation) -> Response {
    let mut child = Command::new(env!("CARGO_BIN_EXE_nanobug-git-helper"))
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            &serde_json::to_vec(&Request {
                git_path: git_path(),
                operation,
                expected: None,
            })
            .unwrap(),
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn resolving_each_file_finishes_one_merge_commit_without_pushing() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.invalid"]);
    for path in ["a.txt", "b.txt"] {
        std::fs::write(root.join(path), "base\n").unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    git(root, &["switch", "-c", "incoming"]);
    for path in ["a.txt", "b.txt"] {
        std::fs::write(root.join(path), "incoming\n").unwrap();
    }
    git(root, &["commit", "-am", "incoming"]);
    let incoming = git(root, &["rev-parse", "HEAD"]);
    git(root, &["switch", "main"]);
    for path in ["a.txt", "b.txt"] {
        std::fs::write(root.join(path), "current\n").unwrap();
    }
    git(root, &["commit", "-am", "current"]);
    let current = git(root, &["rev-parse", "HEAD"]);
    let Reply::Updated { snapshot, .. } = request(
        root,
        Operation::StartMerge {
            reference: "incoming".into(),
            expected_head: current.clone(),
        },
    )
    .result
    .unwrap() else {
        panic!("start")
    };
    assert!(snapshot.merge.as_ref().unwrap().plugin_started);
    assert_eq!(snapshot.merge.unwrap().conflicts.len(), 2);
    assert!(request(root, Operation::FinishMerge).result.is_err());
    let Reply::MergeFile { file } = request(
        root,
        Operation::MergeFile {
            path: "a.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("file")
    };
    assert_eq!(file.current.text, "current\n");
    assert_eq!(file.incoming.text, "incoming\n");
    let Reply::MergeSaved { next, .. } = request(
        root,
        Operation::SaveMergeFile {
            path: file.path,
            version: file.version,
            result: "manual result\n".into(),
            advance: true,
        },
    )
    .result
    .unwrap() else {
        panic!("save")
    };
    let file = next.unwrap();
    assert_eq!(file.path, "b.txt");
    assert_eq!(git(root, &["rev-parse", "HEAD"]), current);
    request(
        root,
        Operation::SaveMergeFile {
            path: file.path,
            version: file.version,
            result: "resolved second\n".into(),
            advance: false,
        },
    )
    .result
    .unwrap();
    let Reply::Updated {
        commit, snapshot, ..
    } = request(root, Operation::FinishMerge).result.unwrap()
    else {
        panic!("finish")
    };
    assert!(snapshot.merge.is_none());
    assert_eq!(
        git(
            root,
            &["show", "-s", "--format=%P", commit.as_deref().unwrap()]
        ),
        format!("{current} {incoming}")
    );
    assert_eq!(git(root, &["show", "HEAD:a.txt"]), "manual result");
    assert_eq!(git(root, &["show", "HEAD:b.txt"]), "resolved second");
}

#[test]
fn automatic_actions_keep_complex_choices_and_external_merges_do_not_auto_commit() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.invalid"]);
    std::fs::write(root.join("a.txt"), "base\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    git(root, &["switch", "-c", "incoming"]);
    std::fs::write(root.join("a.txt"), "incoming\n").unwrap();
    git(root, &["commit", "-am", "incoming"]);
    git(root, &["switch", "main"]);
    std::fs::write(root.join("a.txt"), "current\n").unwrap();
    git(root, &["commit", "-am", "current"]);
    let status = Command::new(git_path())
        .current_dir(root)
        .args(["-c", "merge.conflictstyle=diff3", "merge", "incoming"])
        .output()
        .unwrap();
    assert!(!status.status.success());
    let Reply::MergeFile { file } = request(
        root,
        Operation::MergeFile {
            path: "a.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("file")
    };
    let Reply::MergeFile { file: unchanged } = request(
        root,
        Operation::TransformMerge {
            path: file.path.clone(),
            version: file.version.clone(),
            result: file.result.clone(),
            action: MergeAction::ResolveSimple,
            block: None,
        },
    )
    .result
    .unwrap() else {
        panic!("simple")
    };
    assert_eq!(unchanged.result, file.result);
    assert_eq!(unchanged.blocks.len(), 1);
    let input = "prefix\n<<<<<<< current\nsame\n||||||| base\nbase\n=======\nsame\n>>>>>>> incoming\nsuffix\n";
    let Reply::MergeFile { file: simple } = request(
        root,
        Operation::TransformMerge {
            path: file.path.clone(),
            version: file.version.clone(),
            result: input.into(),
            action: MergeAction::ResolveSimple,
            block: None,
        },
    )
    .result
    .unwrap() else {
        panic!("simple")
    };
    assert_eq!(simple.result, "prefix\nsame\nsuffix\n");
    assert!(simple.blocks.is_empty());
    request(
        root,
        Operation::SaveMergeFile {
            path: file.path,
            version: file.version,
            result: "manual\n".into(),
            advance: false,
        },
    )
    .result
    .unwrap();
    let error = request(root, Operation::FinishMerge).result.unwrap_err();
    assert!(error.message.contains("不是插件"));
    assert_eq!(git(root, &["show", "-s", "--format=%s", "HEAD"]), "current");
    assert!(!git(root, &["rev-parse", "--verify", "MERGE_HEAD"]).is_empty());
}

/// Build a genuine Git line conflict from three complete file versions.
fn conflict_fixture(base: &str, current: &str, incoming: &str) -> (tempfile::TempDir, MergeFile) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.invalid"]);
    git(root, &["config", "core.autocrlf", "false"]);
    std::fs::write(root.join("a.txt"), base).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    git(root, &["switch", "-c", "incoming"]);
    std::fs::write(root.join("a.txt"), incoming).unwrap();
    git(root, &["commit", "-am", "incoming"]);
    git(root, &["switch", "main"]);
    std::fs::write(root.join("a.txt"), current).unwrap();
    git(root, &["commit", "-am", "current"]);
    request(
        root,
        Operation::StartMerge {
            reference: "incoming".into(),
            expected_head: git(root, &["rev-parse", "HEAD"]),
        },
    )
    .result
    .unwrap();
    let Reply::MergeFile { file } = request(
        root,
        Operation::MergeFile {
            path: "a.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("file")
    };
    (folder, file)
}

#[test]
fn simple_conflicts_combine_disjoint_unicode_character_edits_on_one_line() {
    let (folder, file) = conflict_fixture(
        "左边=base; 右边=base\n",
        "左边=local; 右边=base\n",
        "左边=base; 右边=incoming\n",
    );
    assert_eq!(file.blocks.len(), 1);
    let Reply::MergeFile { file } = request(
        folder.path(),
        Operation::TransformMerge {
            path: file.path,
            version: file.version,
            result: file.result,
            action: MergeAction::ResolveSimple,
            block: None,
        },
    )
    .result
    .unwrap() else {
        panic!("simple result")
    };
    assert_eq!(file.result, "左边=local; 右边=incoming\n");
    assert!(file.blocks.is_empty());
}

#[test]
fn apply_non_conflicting_restores_only_uncontested_changes_and_keeps_manual_context() {
    let (folder, file) = conflict_fixture(
        "header=base\nkeep1\nconflict=base\nkeep2\nfooter=base\n",
        "header=local\nkeep1\nconflict=current\nkeep2\nfooter=base\n",
        "header=base\nkeep1\nconflict=incoming\nkeep2\nfooter=remote\n",
    );
    let edited = file
        .result
        .replace("header=local", "header=base")
        .replace("footer=remote", "footer=base")
        .replace("keep1", "custom context");
    let Reply::MergeFile { file: applied } = request(
        folder.path(),
        Operation::TransformMerge {
            path: file.path,
            version: file.version,
            result: edited,
            action: MergeAction::ApplyNonConflicting,
            block: None,
        },
    )
    .result
    .unwrap() else {
        panic!("nonconflicting result")
    };
    assert!(applied.result.starts_with("header=local\ncustom context\n"));
    assert!(applied.result.ends_with("footer=remote\n"));
    assert_eq!(applied.blocks.len(), 1);
    assert!(applied.result.contains("conflict=current"));
    assert!(applied.result.contains("conflict=incoming"));
}

#[test]
fn apply_non_conflicting_rejects_overwriting_manual_text_beside_a_source_insertion() {
    let (folder, file) = conflict_fixture(
        "a\nb\nkeep1\nkeep2\nconflict=base\n",
        "a\nsource\nb\nkeep1\nkeep2\nconflict=current\n",
        "a\nb\nkeep1\nkeep2\nconflict=incoming\n",
    );
    let edited = file.result.replace("source\n", "source\nmanual\n");
    assert!(edited.contains("source\nmanual\n"));
    let error = request(
        folder.path(),
        Operation::TransformMerge {
            path: file.path.clone(),
            version: file.version,
            result: edited,
            action: MergeAction::ApplyNonConflicting,
            block: None,
        },
    )
    .result
    .expect_err("automatic application must not erase the adjacent manual insertion");
    assert!(error.message.contains("手改"));
    assert_eq!(
        std::fs::read_to_string(folder.path().join(file.path)).unwrap(),
        file.result,
        "a rejected automatic action must leave the saved conflict untouched"
    );
}
