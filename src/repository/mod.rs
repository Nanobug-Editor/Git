//! Execute project-bound Git operations without a shell or changing the worktree implicitly.

mod branches;
mod browse;
mod commit;
mod diff;
mod history;
mod merge;
mod operation_lock;
mod pending;
mod process;

use crate::protocol::{
    Failure, Operation, Reference, ReferenceKind, Reply, Request, Response, Snapshot,
};
use process::Git;
use std::path::Path;

/// Execute one complete request rooted at the host-authorized project directory.
pub fn execute(root: &Path, request: Request) -> Response {
    let result = (|| {
        let mut git = Git::new(root, &request.git_path)?;
        if !matches!(request.operation, Operation::Probe) {
            git.enter_repository()?;
        }
        let _write_guard = match &request.operation {
            Operation::Probe
            | Operation::Snapshot
            | Operation::WorkPreview { .. }
            | Operation::Check { .. }
            | Operation::Browse { .. }
            | Operation::Refresh { .. }
            | Operation::History { .. }
            | Operation::HistoryDelta { .. }
            | Operation::HistoryDetail { .. }
            | Operation::CommitDetail { .. }
            | Operation::CommitPreview { .. }
            | Operation::HistoryPreview { .. }
            | Operation::Diff { .. }
            | Operation::MergeFile { .. }
            | Operation::TransformMerge { .. } => None,
            _ => Some(operation_lock::acquire(&git)?),
        };
        if _write_guard.is_some()
            && let Some(expected) = &request.expected
        {
            let branch = git
                .text(&["symbolic-ref", "--quiet", "--short", "HEAD"])
                .ok();
            if git.head()? != expected.head || branch != expected.branch {
                return Err(failure(
                    "当前分支或 HEAD 已变化，请刷新后重新选择操作；未执行写入",
                ));
            }
        }
        match request.operation {
            Operation::Probe => {
                let version = git.text(&["--version"])?;
                if !version.starts_with("git version ") {
                    return Err(failure("所选程序不是可用的 Git"));
                }
                Ok(Reply::Probe {
                    version,
                    path: git.path().to_string_lossy().into_owned(),
                })
            }
            Operation::Snapshot => Ok(Reply::Snapshot {
                snapshot: snapshot(&git)?,
            }),
            Operation::WorkPreview { source, path } => Ok(pending::preview(
                &git, snapshot(&git)?, source.as_ref(), path.as_deref(), String::new())),
            Operation::Browse { reference, limit } => browse::initial(&git, reference.as_deref(), limit),
            Operation::Check { snapshot_fingerprint, reference, tip, limit } =>
                browse::check(&git, &snapshot_fingerprint, reference.as_deref(), tip.as_deref(), limit),
            Operation::Refresh { source, path } => {
                let snapshot = snapshot(&git)?;
                let (diff, diff_error) = match diff::read(&git, source, &path) {
                    Ok(diff) => (Some(diff), None),
                    Err(error) => (None, Some(error.message)),
                };
                Ok(Reply::Refreshed {
                    snapshot,
                    diff,
                    diff_error,
                })
            }
            Operation::History {
                reference,
                skip,
                limit,
            } => history::history(&git, &reference, skip, limit),
            Operation::HistoryDelta { reference, known } => history::switch(&git, &reference, &known),
            Operation::HistoryDetail { reference, skip, limit, commit, parent } =>
                history::expanded_detail(&git, &reference, skip, limit, &commit, parent),
            Operation::CommitDetail { commit, parent } => Ok(Reply::CommitDetail {
                detail: history::detail(&git, &commit, parent)?,
            }),
            Operation::CommitPreview { commit, parent, path } =>
                browse::preview(&git, &commit, parent, path.as_deref()),
            Operation::HistoryPreview { reference, skip, limit, commit, parent, path } =>
                browse::expanded(&git, &reference, skip, limit, &commit, parent, path.as_deref()),
            Operation::Diff { source, path } => Ok(Reply::Diff {
                diff: diff::read(&git, source, &path)?,
            }),
            Operation::Stage { path, version } => pending::stage(&git, &path, &version, true),
            Operation::Unstage { path, version } => pending::stage(&git, &path, &version, false),
            Operation::Commit {
                message,
                selections,
                expected_head,
            } => commit::commit(&git, &message, &selections, expected_head.as_deref()),
            Operation::CommitAndPush {
                message,
                selections,
                expected_head,
                upstream,
            } => commit::commit_and_push(
                &git,
                &message,
                &selections,
                expected_head.as_deref(),
                upstream,
            ),
            Operation::PushTo { remote, branch } => {
                branches::dispatch(&git, Operation::SetUpstream { remote, branch })?;
                branches::dispatch(&git, Operation::Push)
            }
            operation @ (Operation::Checkout { .. }
            | Operation::CreateBranch { .. }
            | Operation::RenameBranch { .. }
            | Operation::DeleteBranch { .. }
            | Operation::Fetch { .. }
            | Operation::CheckoutRemote { .. }
            | Operation::SetUpstream { .. }
            | Operation::Push
            | Operation::PullFastForward) => branches::dispatch(&git, operation),
            operation @ (Operation::StartMerge { .. }
            | Operation::MergeFile { .. }
            | Operation::TransformMerge { .. }
            | Operation::SaveMergeFile { .. }
            | Operation::FinishMerge
            | Operation::AbortMerge) => merge::dispatch(&git, operation),
        }
    })();
    Response { result }
}

/// Read actual checkout and named references; unborn branches remain selectable.
fn snapshot(git: &Git) -> Result<Snapshot, Failure> {
    let root = git.text(&["rev-parse", "--show-toplevel"])?;
    let head = git.head()?;
    let branch = git
        .text(&["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok();
    let mut references = Vec::new();
    for row in git
        .text(&[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(upstream)%00%(symref)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ])?
        .lines()
    {
        let fields: Vec<_> = row.split('\0').collect();
        if fields.len() != 4 || !fields[3].is_empty() {
            continue;
        }
        let (kind, display) = if let Some(name) = fields[0].strip_prefix("refs/heads/") {
            (ReferenceKind::Local, name)
        } else if let Some(name) = fields[0].strip_prefix("refs/remotes/") {
            (ReferenceKind::Remote, name)
        } else if let Some(name) = fields[0].strip_prefix("refs/tags/") {
            (ReferenceKind::Tag, name)
        } else {
            continue;
        };
        references.push(Reference {
            name: fields[0].into(),
            display: display.into(),
            kind,
            oid: fields[1].into(),
            upstream: (!fields[2].is_empty()).then(|| fields[2].into()),
            current: kind == ReferenceKind::Local && branch.as_deref() == Some(display),
        });
    }
    if head.is_none()
        && let Some(name) = &branch
    {
        references.push(Reference {
            name: format!("refs/heads/{name}"),
            display: name.clone(),
            kind: ReferenceKind::Local,
            oid: String::new(),
            upstream: None,
            current: true,
        });
    }
    let (files, conflicts) = pending::files(git)?;
    let remotes = git.text(&["remote"])?.lines().map(str::to_owned).collect();
    let upstream = branch.as_ref().and_then(|branch| {
        let remote = git
            .text(&["config", "--get", &format!("branch.{branch}.remote")])
            .ok()?;
        let reference = git
            .text(&["config", "--get", &format!("branch.{branch}.merge")])
            .ok()?;
        Some(crate::protocol::Upstream {
            remote,
            branch: reference.strip_prefix("refs/heads/")?.into(),
        })
    });
    let merge = merge::state(git, conflicts)?;
    Ok(Snapshot {
        root,
        head,
        branch,
        references,
        files,
        remotes,
        upstream,
        merge,
    })
}

/// Return freshly observed state after a successful write.
fn updated(
    git: &Git,
    message: impl Into<String>,
    commit: Option<String>,
) -> Result<Reply, Failure> {
    let message = message.into();
    Ok(match snapshot(git) {
        Ok(snapshot) => Reply::Updated {
            snapshot,
            message,
            commit,
            recovery_required: false,
        },
        Err(error) => Reply::Completed {
            message,
            commit,
            refresh_error: error.message,
            recovery_required: false,
            push_error: None,
        },
    })
}

/// Convert local I/O and protocol violations into ordinary visible failures.
fn failure(message: impl Into<String>) -> Failure {
    Failure {
        message: message.into(),
        code: None,
        stderr: String::new(),
        dependencies: Vec::new(),
    }
}
