//! 通过正式 JSON helper 对真实仓库和本地裸远端验证引用与工作区结果。

use nanobug_git_plugin::protocol::{Operation, Request, Response};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

/// 获取本机 Git；测试夹具和独立结果检查使用同一真实程序。
fn git_path() -> String {
    let output = Command::new(if cfg!(windows) { "where.exe" } else { "which" })
        .arg("git")
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .into()
}

/// 通过打包的 helper 进程入口发送一条完整操作。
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

/// 独立 Git 命令仅用于构造夹具和检查持久化事实。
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

/// 创建包含一个提交的真实工作区。
fn repo() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-b", "main"]);
    git(root.path(), &["config", "core.autocrlf", "false"]);
    git(root.path(), &["config", "user.name", "Test"]);
    git(
        root.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    fs::write(root.path().join("a.txt"), "base\n").unwrap();
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-m", "base"]);
    root
}

/// 创建、签出和重命名通过真正的引用验证；当前分支和名称冲突不会被覆盖。
#[test]
fn local_branch_menu_operations_preserve_protected_references() {
    let root = repo();
    let initial = git(root.path(), &["rev-parse", "HEAD"]);
    request(
        root.path(),
        Operation::CreateBranch {
            name: "feat/中文/v1".into(),
            start: "refs/heads/main".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(git(root.path(), &["branch", "--show-current"]), "main");
    request(
        root.path(),
        Operation::Checkout {
            branch: "refs/heads/feat/中文/v1".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(root.path(), &["branch", "--show-current"]),
        "feat/中文/v1"
    );
    assert!(
        request(
            root.path(),
            Operation::DeleteBranch {
                branch: "feat/中文/v1".into()
            }
        )
        .result
        .is_err()
    );
    assert!(
        request(
            root.path(),
            Operation::RenameBranch {
                branch: "feat/中文/v1".into(),
                name: "main".into()
            }
        )
        .result
        .is_err()
    );
    request(
        root.path(),
        Operation::RenameBranch {
            branch: "feat/中文/v1".into(),
            name: "feat/renamed".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(root.path(), &["branch", "--show-current"]),
        "feat/renamed"
    );
    assert!(
        request(
            root.path(),
            Operation::CreateBranch {
                name: "../invalid".into(),
                start: "HEAD".into()
            }
        )
        .result
        .is_err()
    );
    request(
        root.path(),
        Operation::Checkout {
            branch: "main".into(),
        },
    )
    .result
    .unwrap();
    request(
        root.path(),
        Operation::DeleteBranch {
            branch: "feat/renamed".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(
            root.path(),
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        "refs/heads/main"
    );
    assert_eq!(git(root.path(), &["rev-parse", "HEAD"]), initial);
}

/// Fetch 不触碰当前工作区；远程签出复用正确跟踪分支，同名非跟踪分支绝不改绑。
#[test]
fn fetch_and_remote_checkout_preserve_worktree_and_tracking_identity() {
    let producer = repo();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-b", "main"]);
    git(
        producer.path(),
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(
        producer.path(),
        &["push", "--set-upstream", "origin", "main"],
    );
    let client = tempfile::tempdir().unwrap();
    git(
        client.path(),
        &["clone", remote.path().to_str().unwrap(), "."],
    );
    git(producer.path(), &["branch", "feat/xiaoming/v1"]);
    git(producer.path(), &["push", "origin", "feat/xiaoming/v1"]);
    let before = git(client.path(), &["rev-parse", "HEAD"]);
    fs::write(client.path().join("untracked.txt"), "keep local\n").unwrap();
    request(
        client.path(),
        Operation::Fetch {
            remote: "origin".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(git(client.path(), &["rev-parse", "HEAD"]), before);
    assert_eq!(
        fs::read_to_string(client.path().join("untracked.txt")).unwrap(),
        "keep local\n"
    );
    git(client.path(), &["branch", "feat/xiaoming/v1"]);
    assert!(
        request(
            client.path(),
            Operation::CheckoutRemote {
                reference: "refs/remotes/origin/feat/xiaoming/v1".into(),
                local_name: None
            }
        )
        .result
        .is_err()
    );
    assert_eq!(git(client.path(), &["branch", "--show-current"]), "main");
    request(
        client.path(),
        Operation::CheckoutRemote {
            reference: "refs/remotes/origin/feat/xiaoming/v1".into(),
            local_name: Some("other-local".into()),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(client.path(), &["branch", "--show-current"]),
        "other-local"
    );
    assert_eq!(
        git(
            client.path(),
            &["rev-parse", "--symbolic-full-name", "@{upstream}"]
        ),
        "refs/remotes/origin/feat/xiaoming/v1"
    );
    let branches = git(
        client.path(),
        &["for-each-ref", "--format=%(refname)", "refs/heads"],
    );
    request(
        client.path(),
        Operation::Checkout {
            branch: "main".into(),
        },
    )
    .result
    .unwrap();
    request(
        client.path(),
        Operation::CheckoutRemote {
            reference: "refs/remotes/origin/feat/xiaoming/v1".into(),
            local_name: None,
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(client.path(), &["branch", "--show-current"]),
        "other-local"
    );
    assert_eq!(
        git(
            client.path(),
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        branches
    );
    let output = Command::new(git_path())
        .current_dir(client.path())
        .args(["config", "--get", "branch.feat/xiaoming/v1.remote"])
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "same-name non-tracking branch was rebound"
    );
}

/// 在目标远程分支尚不存在时先保存关联，推送和失败重试都只使用已有本地提交。
#[test]
fn explicit_upstream_push_and_retry_do_not_create_commits() {
    let root = repo();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-b", "main"]);
    git(
        root.path(),
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    let initial = git(root.path(), &["rev-parse", "HEAD"]);
    assert!(request(root.path(), Operation::Push).result.is_err());
    request(
        root.path(),
        Operation::SetUpstream {
            remote: "origin".into(),
            branch: "publish/new".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(root.path(), &["config", "--get", "branch.main.remote"]),
        "origin"
    );
    assert_eq!(
        git(root.path(), &["config", "--get", "branch.main.merge"]),
        "refs/heads/publish/new"
    );
    assert_eq!(
        git(
            remote.path(),
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        ""
    );
    request(root.path(), Operation::Push).result.unwrap();
    assert_eq!(
        git(remote.path(), &["rev-parse", "refs/heads/publish/new"]),
        initial
    );
    // 另一工作区推进远端，本地落后 push 必须拒绝；重试没有本地 commit 副作用。
    let other = tempfile::tempdir().unwrap();
    git(
        other.path(),
        &[
            "clone",
            "--branch",
            "publish/new",
            remote.path().to_str().unwrap(),
            ".",
        ],
    );
    git(other.path(), &["config", "user.name", "Test"]);
    git(
        other.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    fs::write(other.path().join("remote.txt"), "remote\n").unwrap();
    git(other.path(), &["add", "."]);
    git(other.path(), &["commit", "-m", "remote"]);
    git(other.path(), &["push"]);
    let remote_head = git(remote.path(), &["rev-parse", "refs/heads/publish/new"]);
    for _ in 0..2 {
        assert!(request(root.path(), Operation::Push).result.is_err());
    }
    assert_eq!(git(root.path(), &["rev-parse", "HEAD"]), initial);
    assert_eq!(git(root.path(), &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(
        git(remote.path(), &["rev-parse", "refs/heads/publish/new"]),
        remote_head
    );
    assert!(
        request(
            root.path(),
            Operation::SetUpstream {
                remote: "missing".into(),
                branch: "main".into()
            }
        )
        .result
        .is_err()
    );
    assert_eq!(
        git(root.path(), &["config", "--get", "branch.main.merge"]),
        "refs/heads/publish/new"
    );
}

/// 快进拉取保留本地阻碍内容，明确拒绝分叉，且覆盖用户配置的自动 rebase。
#[test]
fn pull_fast_forward_rejects_divergence_and_preserves_local_content() {
    let producer = repo();
    assert!(
        request(producer.path(), Operation::PullFastForward)
            .result
            .is_err()
    );
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-b", "main"]);
    git(
        producer.path(),
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(
        producer.path(),
        &["push", "--set-upstream", "origin", "main"],
    );
    let client = tempfile::tempdir().unwrap();
    git(
        client.path(),
        &["clone", remote.path().to_str().unwrap(), "."],
    );
    git(client.path(), &["config", "user.name", "Test"]);
    git(
        client.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    git(client.path(), &["config", "pull.rebase", "true"]);
    git(client.path(), &["config", "core.autocrlf", "false"]);
    fs::write(producer.path().join("a.txt"), "remote one\n").unwrap();
    git(producer.path(), &["commit", "-am", "remote one"]);
    git(producer.path(), &["push"]);
    let old = git(client.path(), &["rev-parse", "HEAD"]);
    fs::write(client.path().join("a.txt"), "unsaved local\n").unwrap();
    assert!(
        request(client.path(), Operation::PullFastForward)
            .result
            .is_err()
    );
    assert_eq!(git(client.path(), &["rev-parse", "HEAD"]), old);
    assert_eq!(
        fs::read_to_string(client.path().join("a.txt")).unwrap(),
        "unsaved local\n"
    );
    git(client.path(), &["restore", "a.txt"]);
    request(client.path(), Operation::PullFastForward)
        .result
        .unwrap();
    assert_eq!(
        git(client.path(), &["rev-parse", "HEAD"]),
        git(producer.path(), &["rev-parse", "HEAD"])
    );
    assert_eq!(
        fs::read_to_string(client.path().join("a.txt")).unwrap(),
        "remote one\n"
    );
    fs::write(client.path().join("local.txt"), "local commit\n").unwrap();
    git(client.path(), &["add", "."]);
    git(client.path(), &["commit", "-m", "local"]);
    fs::write(producer.path().join("remote.txt"), "another remote\n").unwrap();
    git(producer.path(), &["add", "."]);
    git(producer.path(), &["commit", "-m", "remote two"]);
    git(producer.path(), &["push"]);
    let before = git(client.path(), &["rev-parse", "HEAD"]);
    let index = fs::read(client.path().join(".git/index")).unwrap();
    let failure = request(client.path(), Operation::PullFastForward)
        .result
        .unwrap_err();
    assert!(
        failure.code.is_some(),
        "must preserve the actual Git failure"
    );
    assert_eq!(git(client.path(), &["rev-parse", "HEAD"]), before);
    assert_eq!(fs::read(client.path().join(".git/index")).unwrap(), index);
    assert!(!client.path().join(".git/MERGE_HEAD").exists());
    assert!(!client.path().join(".git/rebase-merge").exists());
    assert!(!client.path().join(".git/rebase-apply").exists());
}
