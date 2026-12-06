//! Explicit branch merges and IDEA-style per-file conflict completion.

use super::{Git, commit::git_path, diff, failure, pending, snapshot, updated};
use crate::conflict::parse as blocks;
use crate::protocol::{
    Failure, MergeAction, MergeFile, MergeState, Operation, Reply,
    TextVersion,
};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write};

/// Dispatch the explicitly authorized merge action.
pub(super) fn dispatch(git: &Git, operation: Operation) -> Result<Reply, Failure> {
    match operation {
        Operation::StartMerge {
            reference,
            expected_head,
        } => start(git, &reference, &expected_head),
        Operation::MergeFile { path } => Ok(Reply::MergeFile {
            file: read(git, &path)?,
        }),
        Operation::ResolveMergeFile{path,version,side}=>resolve_file(git,&path,&version,side),
        Operation::TransformMerge {
            path,
            version,
            result,
            action,
            block,
        } => transform(git, &path, &version, result, action, block),
        Operation::SaveMergeFile {
            path,
            version,
            result,
            advance,
        } => save(git, &path, &version, &result, advance),
        Operation::FinishMerge => finish(git),
        Operation::AbortMerge => {
            if owner(git).is_none(){return Err(failure("此合并不是当前插件操作，未中止外部操作"));}
            git.run(&["merge", "--abort"], &[], None)?;
            remove_owner(git)?;
            if let Some(reply)=super::preservation::after_operation(git)?{return Ok(reply);}
            updated(git, "已中止合并", None)
        }
        _ => Err(failure("不是合并操作")),
    }
}

/// Actual Git metadata, rather than an open panel, owns the operation lifecycle.
pub(super) fn in_progress(git:&Git)->bool{
    git_path(git,"MERGE_HEAD").is_ok_and(|path|path.exists())
        ||super::workflow::running(git).is_some()
}

/// Preserve externally initiated conflicts without treating them as plugin-owned merges.
pub(super) fn state(git: &Git, conflicts: Vec<String>) -> Result<Option<MergeState>, Failure> {
    if let Some(kind)=super::workflow::running(git){
        let owner=super::workflow::owned(git);
        return Ok(Some(MergeState{conflicts,plugin_started:owner.is_some(),source:owner.map(|record|record.source),operation:kind.into(),stopped:super::workflow::replay_stop(git)}));
    }
    let owner = owner(git);
    Ok(
        (!conflicts.is_empty() || git.text(&["rev-parse", "--verify", "MERGE_HEAD"]).is_ok())
            .then_some(MergeState {
                conflicts,
                plugin_started: owner.is_some(),
                source: owner.map(|value| value.source),
                operation:"merge".into(),
                stopped:None,
            }),
    )
}

/// A durable ownership stamp permits continuing only the branch merge the plugin started.
#[derive(Serialize, Deserialize)]
struct Owner {
    head: String,
    incoming: String,
    source: String,
}

/// Validate the stamp against both actual merge heads, rejecting external rebase/cherry-pick state.
fn owner(git: &Git) -> Option<Owner> {
    let value: Owner =
        serde_json::from_slice(&fs::read(git_path(git, "nanobug-merge.json").ok()?).ok()?).ok()?;
    (git.commit("HEAD").ok().as_deref() == Some(&value.head)
        && git
            .text(&["rev-parse", "--verify", "MERGE_HEAD"])
            .ok()
            .as_deref()
            == Some(&value.incoming))
    .then_some(value)
}

/// Remove only this plugin's own marker; actual Git metadata remains Git's responsibility.
fn remove_owner(git: &Git) -> Result<(), Failure> {
    match fs::remove_file(git_path(git, "nanobug-merge.json")?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(failure(error.to_string())),
    }
}

/// Let Git identify the exact overwritten paths; unrelated working edits may remain in place.
fn start(git: &Git, reference: &str, expected_head: &str) -> Result<Reply, Failure> {
    if git.commit("HEAD")? != expected_head {
        return Err(failure("当前分支已变化，请刷新后重新合并"));
    }
    if git.text(&["rev-parse", "--verify", "MERGE_HEAD"]).is_ok() {
        return Err(failure("已有未完成的合并"));
    }
    let incoming = git.commit(reference)?;
    let marker = Owner {
        head: expected_head.into(),
        incoming: incoming.clone(),
        source: reference.into(),
    };
    fs::write(
        git_path(git, "nanobug-merge.json")?,
        serde_json::to_vec(&marker).map_err(|error| failure(error.to_string()))?,
    )
    .map_err(|error| failure(error.to_string()))?;
    let result = git.run(
        &[
            "-c",
            "merge.conflictstyle=diff3",
            "merge",
            "--no-edit",
            &incoming,
        ],
        &[],
        None,
    );
    if git.text(&["rev-parse", "--verify", "MERGE_HEAD"]).is_ok() {
        return updated(git, "合并存在冲突，请逐文件解决", None);
    }
    remove_owner(git)?;
    if let Err(error)=result {
        if error.stderr.contains("would be overwritten")||error.stderr.contains("Your local changes") {
            let paths=error.stderr.lines().filter_map(|line|line.strip_prefix('\t')).map(str::to_owned).collect();
            return Ok(Reply::Blocked{operation:Box::new(Operation::StartMerge{reference:reference.into(),expected_head:expected_head.into()}),paths,untracked:error.stderr.contains("untracked"),force_allowed:false});
        }
        return Err(error);
    }
    updated(
        git,
        "分支合并完成",
        git.commit("HEAD").ok().filter(|oid| oid != expected_head),
    )
}

/// Read a specific unmerged stage without confusing an absent side with empty text.
fn stage(git: &Git, path: &str, number: usize) -> Result<TextVersion, Failure> {
    let entries = git.text(&["ls-files", "--stage", "-z", "--", path])?;
    for entry in entries.split('\0').filter(|entry| !entry.is_empty()) {
        let metadata = entry
            .split_once('\t')
            .ok_or_else(|| failure("冲突暂存条目无效"))?
            .0;
        let fields: Vec<_> = metadata.split_whitespace().collect();
        if fields.len() == 3 && fields[2] == number.to_string() {
            return diff::version(
                git.run(&["cat-file", "blob", fields[1]], &[], None)?,
                fields[0],
            );
        }
    }
    Ok(diff::absent())
}

/// Let Git materialize the selected index entry, preserving modes and non-text bytes.
fn resolve_file(git:&Git,path:&str,version:&str,side:u8)->Result<Reply,Failure>{
    if !matches!(side,2|3){return Err(failure("只能选择当前或合入文件"));}
    pending::check(git,path,version)?;
    let file=read(git,path)?;
    let source=if side==2 {&file.current}else{&file.incoming};
    if source.exists {
        git.run(&["checkout",if side==2{"--ours"}else{"--theirs"},"--",path],&[],None)?;
        git.run(&["add","--",path],&[],None)?;
    }else{git.run(&["rm","--force","--",path],&[],None)?;}
    updated(git,"已应用完整文件版本；Git 操作尚未继续",None)
}

/// Sources stay immutable while the middle result reflects saved working content.
fn read(git: &Git, path: &str) -> Result<MergeFile, Failure> {
    diff::checked_path(git, path)?;
    let conflicts = pending::files(git)?.1;
    if !conflicts.iter().any(|item| item == path) {
        return Err(failure("此文件已没有未解决的暂存冲突"));
    }
    let current = stage(git, path, 2)?;
    let base = stage(git, path, 1)?;
    let incoming = stage(git, path, 3)?;
    let result = diff::worktree(git, path)?.text;
    let parsed = blocks(&result);
    let marker_error = parsed.as_ref().err().map(|error| error.message.clone());
    let blocks = parsed.unwrap_or_default();
    Ok(MergeFile {
        path: path.into(),
        version: diff::fingerprint(git, path)?,
        current,
        base,
        incoming,
        result,
        blocks,
        marker_error,
    })
}

/// Validate Git freshness, then let the shared model transform only the supplied unsaved result.
fn transform(
    git: &Git, path: &str, version: &str, result: String,
    action: MergeAction, selected: Option<usize>,
) -> Result<Reply, Failure> {
    pending::check(git, path, version)?;
    let mut file = read(git, path)?;
    file.result = nanobug_comparison::transform_result(
        &file.base.text, &file.current.text, &file.incoming.text, &result, action, selected,
    ).map_err(|error| failure(error.message))?;
    file.blocks = blocks(&file.result)?;
    file.marker_error = None;
    Ok(Reply::MergeFile { file })
}
/// Persist one result, marking the index resolved only when all its conflict markers are gone.
fn save(
    git: &Git,
    path: &str,
    version: &str,
    result: &str,
    advance: bool,
) -> Result<Reply, Failure> {
    pending::check(git, path, version)?;
    let file = read(git, path)?;
    if file.current.binary.is_some()||file.incoming.binary.is_some()||file.current.mode=="120000"||file.incoming.mode=="120000"{
        return Err(failure("二进制或链接冲突必须选择完整文件版本，不能保存为空文本"));
    }
    let resolved = blocks(result).is_ok_and(|blocks| blocks.is_empty());
    if advance && !resolved {
        return Err(failure("请先解决当前文件的冲突，再应用并进入下一文件"));
    }
    let target = diff::checked_path(git, path)?;
    let parent = target.parent().ok_or_else(|| failure("结果文件目录无效"))?;
    fs::create_dir_all(parent).map_err(|error| failure(error.to_string()))?;
    if fs::symlink_metadata(&target).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err(failure("符号链接冲突需要选择文件版本，不能以普通文本覆盖"));
    }
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| failure(error.to_string()))?;
    temporary
        .write_all(result.as_bytes())
        .map_err(|error| failure(error.to_string()))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| failure(error.to_string()))?;
    pending::check(git, path, &file.version)?;
    temporary
        .persist(&target)
        .map_err(|error| failure(error.to_string()))?;
    let saved_with_warning = |error: Failure| Reply::Completed {
        message: format!("{path} 的结果已保存，请刷新后继续"),
        commit: None,
        refresh_error: error.message,
        recovery_required: false,
        push_error: None,
    };
    if resolved {
        if let Err(error) = git.run(&["add", "--", path], &[], None) {
            return Ok(saved_with_warning(error));
        }
    }
    let snapshot = match snapshot(git) {
        Ok(snapshot) => snapshot,
        Err(error) => return Ok(saved_with_warning(error)),
    };
    let next = if advance {
        snapshot
            .merge
            .as_ref()
            .and_then(|merge| merge.conflicts.first())
            .map(|path| read(git, path))
            .transpose()
    } else {
        Ok(None)
    };
    let next = match next {
        Ok(next) => next,
        Err(error) => return Ok(saved_with_warning(error)),
    };
    Ok(Reply::MergeSaved {
        snapshot,
        next,
        message: if resolved {
            "文件结果已保存"
        } else {
            "已保存当前结果，尚有冲突待处理"
        }
        .into(),
    })
}

/// Finish only the tracked branch-merge workflow after every unmerged index entry is resolved.
fn finish(git: &Git) -> Result<Reply, Failure> {
    if owner(git).is_none() {
        return Err(failure(
            "此冲突不是插件发起的分支合并，请按实际 Git 操作继续",
        ));
    }
    if !git.text(&["ls-files", "--unmerged", "-z"])?.is_empty() {
        return Err(failure("仍有未解决文件，不能接受并完成"));
    }
    let message = git_path(git, "MERGE_MSG")?;
    git.run(
        &[
            "commit",
            "-F",
            message
                .to_str()
                .ok_or_else(|| failure("合并说明路径无法编码"))?,
        ],
        &[],
        None,
    )?;
    let commit = git.commit("HEAD")?;
    if let Err(error) = remove_owner(git) {
        return Ok(Reply::Completed {
            message: "合并提交已创建，推送需单独执行".into(),
            commit: Some(commit),
            refresh_error: error.message,
            recovery_required: false,
            push_error: None,
        });
    }
    if let Some(reply)=super::preservation::after_operation(git)?{return Ok(reply);}
    updated(git, "合并已完成；推送需单独执行", Some(commit))
}
