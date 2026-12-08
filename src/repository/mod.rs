//! Execute project-bound Git operations without a shell or changing the worktree implicitly.

mod branches;
mod patch;
mod file_plan;
mod reference_delete;
mod revision_tree;
mod browse;
mod commit;
mod diff;
mod history;
mod merge;
mod operation_lock;
mod operation_plan;
mod pending;
mod process;
mod preservation;
mod shelf;
mod workflow;
mod sync;
mod push;
mod reset;
mod local_changes;
mod replay;
mod rewrite;
mod fixup;
mod worktree;
mod menu_state;
pub use rewrite::editor as rewrite_editor;
pub use replay::editor as replay_editor;

use crate::protocol::{
    Failure, Operation, Reference, ReferenceKind, Reply, Request, Response, Snapshot,
};
use process::Git;
use std::path::Path;

/// Execute one complete request rooted at the host-authorized project directory.
pub fn execute(root: &Path, request: Request) -> Response { execute_mode(root,request,false) }

/// Complete source capture for the editor's public comparison service; no preview diff runs in the helper.
pub fn execute_comparison(root: &Path, request: Request) -> Response { execute_mode(root,request,true) }

fn execute_mode(root: &Path, mut request: Request, host_comparison: bool) -> Response {
    let plan_id=if let Operation::ExecutePlan{plan}=&request.operation {
        let plan=plan.clone();
        request.operation=plan.operation;
        request.expected=Some(plan.expected);
        Some(plan.id)
    } else {None};
    let mut record=None;
    let result = (|| {
        let mut git = Git::new(root, &request.git_path)?;
        git.host_comparison=host_comparison;
        if !matches!(request.operation, Operation::Probe) {
            git.enter_repository()?;
        }
        if matches!(request.operation,Operation::ExecutePlan{..}) {return Err(failure("操作计划不能嵌套"));}
        let _write_guard = match &request.operation {
            Operation::Probe
            | Operation::MenuEligibility{..}
            | Operation::PrepareWorktree{..}
            | Operation::PrepareFixup{..}
            | Operation::PrepareRewrite{..}
            | Operation::ReplayReview{..}
            | Operation::PushReview{..}
            | Operation::Preservations
            | Operation::FilePlan{..}
            | Operation::CompareLocal{..}
            | Operation::CompareTrees{..}
            | Operation::HistoryMergeReview{..}
            | Operation::PrepareLineHistory{..}
            | Operation::Blame{..}
            | Operation::BlamePrevious{..} | Operation::BlameAt{..}
            | Operation::ExportPatch{..}
            | Operation::RevisionTree{..}
            | Operation::RevisionBlob{..}
            | Operation::Related{..}
            | Operation::Snapshot
            | Operation::WorkPreview { .. }
            | Operation::Check { .. }
            | Operation::Browse { .. }
            | Operation::Refresh { .. }
            | Operation::History { .. }
            | Operation::QueryHistory { .. }
            | Operation::LocateHistory { .. }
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
            if let Some(target) = &expected.target {
                let same_root = std::fs::canonicalize(&target.root).ok() == std::fs::canonicalize(git.root()).ok();
                let common = common_directory(&git)?;
                let same_reference = match &target.reference {
                    Some(reference) if reference.name.starts_with("refs/") =>
                        git.text(&["rev-parse", "--verify", "--end-of-options", &reference.name]).ok().as_deref() == Some(reference.oid.as_str()),
                    Some(_) => false, None => true,
                };
                if !same_root || common != target.common_dir || !same_reference {
                    return Err(failure("菜单目标的仓库或引用已变化，请重新选择操作；未执行写入"));
                }
            }
            let branch = git
                .text(&["symbolic-ref", "--quiet", "--short", "HEAD"])
                .ok();
            if git.head()? != expected.head || branch != expected.branch {
                return Err(failure(
                    "当前分支或 HEAD 已变化，请刷新后重新选择操作；未执行写入",
                ));
            }
        }
        if let Some(id)=plan_id {
            if _write_guard.is_none() {return Err(failure("操作计划必须包含写入动作"));}
            record=Some(operation_plan::Record::begin(&git,&id,&request.operation)?);
        }
        match request.operation {
            operation @ (Operation::PrepareWorktree{..}|Operation::CreateWorktree{..})=>worktree::dispatch(&git,operation),
            Operation::PrepareFixup{target,selections,message,squash,strategy}=>fixup::prepare(&git,&target,selections,message,squash,strategy),
            Operation::Fixup{plan,selections,message,squash,strategy}=>fixup::execute(&git,plan,selections,message,squash,strategy),
            Operation::ResumeFixup=>fixup::resume(&git),
            Operation::PrepareRewrite{commits,action}=>rewrite::prepare(&git,commits,&action),
            Operation::Rewrite{plan}=>rewrite::execute(&git,plan),
            Operation::ReplayReview{items,revert}=>replay::review(&git,items,revert),
            Operation::Replay{items,revert}=>replay::execute(&git,items,revert),
            Operation::CommitReplay{stopped,message,selections,expected_head}=>replay::commit(&git,&stopped,&message,&selections,expected_head.as_deref()),
            Operation::UndoCommit{commit,name,previous_draft}=>local_changes::undo(&git,&commit,&name,&previous_draft),
            Operation::SelectChangeSet{id,previous_draft}=>local_changes::select(&git,&id,&previous_draft),
            Operation::MenuEligibility{head,commits,references}=>menu_state::read(&git,&head,&commits,&references),
            Operation::AmendPausedReview=>rewrite::amend_review(&git),
            Operation::AmendPaused{head,message,fingerprint}=>rewrite::amend(&git,&head,&message,&fingerprint),
            Operation::ResetReview{target,mode}=>reset::review(&git,&target,&mode),
            Operation::Reset{target,mode,fingerprint}=>reset::execute(&git,&target,&mode,&fingerprint),
            Operation::Update{remote,branch,rebase,set_upstream}=>sync::update(&git,remote,branch,rebase,set_upstream),
            Operation::PushReview{source,remote,branch,force}=>push::review(&git,&source,remote,branch,force),
            Operation::PushExact{source,remote,branch,previous,force}=>push::execute(&git,&source,&remote,&branch,previous.as_deref(),force),
            operation @ (Operation::Rebase{..}|Operation::CheckoutRebase{..}|Operation::ContinueOperation{..})=>workflow::dispatch(&git,operation),
            Operation::Smart{operation,strategy,force}=>preservation::smart(&git,*operation,&strategy,force),
            Operation::Preservations=>Ok(Reply::Preservations{records:preservation::list(&git)?}),
            Operation::RestorePreserved{id,action}=>preservation::restore(&git,&id,&action),
            Operation::FilePlan{source,path,version,delete}=>file_plan::prepare(&git,source,&path,&version,delete),
            Operation::ExecutePlan{..} => unreachable!("nested plans rejected before dispatch"),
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
            Operation::CompareLocal{revision,path,historical_path,documents} => {
                let revision=git.commit(&revision)?;
                if let Some(path)=path {
                    let full=diff::checked_path(&git,&path)?;
                    let previous=historical_path.as_deref().unwrap_or(&path);diff::checked_path(&git,previous)?;
                    let metadata=git.text(&["ls-tree","-z",&revision,"--",previous])?;
                    if full.is_dir()||metadata.starts_with("040000 "){
                        let literal=format!(":(literal){path}");
                        let files=history::changed_files(&git.text(&["diff","--name-status","--no-renames","-z",&revision,"--",&literal])?)?;
                        return Ok(Reply::LocalFiles{revision,files});
                    }
                    let exists=!metadata.is_empty();
                    let local=std::fs::symlink_metadata(&full).is_ok();
                    if !exists&&!local{return Err(failure("该文件在历史版本和本地都不存在"));}
                    let status=match (exists,local){(true,true)=>"M",(true,false)=>"D",_=>"A"};
                    return Ok(Reply::LocalFiles{revision,files:vec![crate::protocol::ChangedFile{path,old_path:historical_path,status:status.into()}]});
                }
                let mut files=history::changed_files(&git.text(&["diff","--name-status","--no-renames","-z",&revision,"--"])?)?;
                if documents.len()>128{return Err(failure("打开文档超过比较预算"));}
                for (captured,stamp) in documents {
                    let Ok(path)=history::captured_path(&git,&captured)else{continue;};
                    if files.iter().any(|file|file.path==path){continue;}
                    let full=diff::checked_path(&git,&path)?;
                    let equal=std::fs::metadata(&full).is_ok_and(|metadata|metadata.len()<=1024*1024)
                        &&std::fs::read_to_string(&full).is_ok_and(|text|crate::protocol::text_stamp(&text)==stamp);
                    if !equal {files.push(crate::protocol::ChangedFile{path,old_path:None,status:"M".into()});}
                }
                Ok(Reply::LocalFiles{revision,files})
            },
            Operation::CompareTrees{base,tip}=>{
                let base=git.commit(&base)?;let tip=git.commit(&tip)?;
                let files=history::changed_files(&git.text(&["diff-tree","--no-commit-id","--name-status","--find-renames=50%","-l1000","-r","-z",&base,&tip,"--"])?)?;
                Ok(Reply::TreeFiles{base,tip,files})
            }
            Operation::HistoryMergeReview{commit,left,right,path}=>history::review_merge(&git,&commit,left,right,&path),
            Operation::PrepareLineHistory{revision,path,lines,text}=>history::prepare_lines(&git,&revision,&path,lines,text.as_deref()),
            Operation::Blame{revision,path,text}=>history::blame(&git,&revision,&path,text.as_deref()),
            Operation::BlamePrevious{commit,path,line,parent}=>history::blame_previous(&git,&commit,&path,line,parent),
            Operation::BlameAt{revision,path,line}=>history::blame_at(&git,&revision,&path,line),
            Operation::ExportPatch{commits,base,reverse,encoding,destination,overwrite} => patch::export(&git,&commits,&base,reverse,&encoding,destination.as_deref(),overwrite),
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
            Operation::QueryHistory { query, snapshot, skip, limit } => history::page(&git,query,snapshot,skip,limit),
            Operation::LocateHistory {value,query,snapshot}=>history::locate(&git,&value,query,snapshot),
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
            Operation::RevisionTree{revision,path,skip} => revision_tree::directory(&git,&revision,&path,skip),
            Operation::RevisionBlob{revision,path} => revision_tree::blob(&git,&revision,&path),
            Operation::Related{commit,children} => history::related(&git,&commit,children),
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
            Operation::DeleteReference{reference,oid,force} => reference_delete::delete(&git,&reference,&oid,force),
            Operation::RestoreReference{reference,oid} => reference_delete::restore(&git,&reference,&oid),
            operation @ (Operation::Checkout { .. }| Operation::CheckoutRemote { .. }
            | Operation::CheckoutRevision { .. })=>preservation::checkout(&git,operation),
            operation @ (
            Operation::CreateBranch { .. }
            | Operation::CreateReference { .. }
            | Operation::RenameReference { .. }
            | Operation::RenameBranch { .. }
            | Operation::DeleteBranch { .. }
            | Operation::Fetch { .. }
            | Operation::SetUpstream { .. }
            | Operation::Push
            | Operation::PullFastForward) => branches::dispatch(&git, operation),
            operation @ (Operation::StartMerge { .. }
            | Operation::MergeFile { .. }
            | Operation::TransformMerge { .. }
            | Operation::ResolveMergeFile {..}
            | Operation::SaveMergeFile { .. }
            | Operation::FinishMerge
            | Operation::AbortMerge) => merge::dispatch(&git, operation),
        }
    })();
    if let Some(record)=record {record.finish(&result);}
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
    let remote_urls=git.text(&["config","--null","--get-regexp",r"^remote\..*\.url$"]).unwrap_or_default()
        .split('\0').filter_map(|record| {let(key,url)=record.split_once('\n')?;Some((key.strip_prefix("remote.")?.strip_suffix(".url")?.to_owned(),url.to_owned()))}).collect();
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
    let (change_sets,active_change_set)=local_changes::read(git)?;
    Ok(Snapshot {
        change_sets,active_change_set,
        root,
        common_dir: common_directory(git)?,
        head,
        branch,
        references,
        files,
        remotes,
        remote_urls,
        upstream,
        merge,
    })
}

/// Canonical common-dir identity is shared by the snapshot guard and linked-worktree write lock.
fn common_directory(git: &Git) -> Result<String, Failure> {
    std::fs::canonicalize(git.root().join(git.text(&["rev-parse", "--git-common-dir"])?))
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|error| failure(format!("无法解析仓库目录: {error}")))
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
            rewritten: Default::default(),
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
