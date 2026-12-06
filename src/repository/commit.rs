//! Selected commits use isolated trees and retain unchecked staging and worktree contents.

use super::{Git, branches, diff, failure, pending, snapshot};
use crate::protocol::{DiffSource, Failure, Operation, Reply, Selection, TextVersion, Upstream};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

/// Commit a fresh nonempty selection with a compare-and-swap branch update.
pub(super) fn commit(
    git: &Git,
    message: &str,
    selections: &[Selection],
    expected_head: Option<&str>,
) -> Result<Reply, Failure> {
    if super::workflow::running(git).is_some() {return Err(failure("请通过当前操作的继续流程确认冲突提交"));}
    commit_selected(git,message,selections,expected_head,false)
}

/// An owned replay uses Git's native commit so author metadata and sequencer markers stay valid.
pub(super) fn commit_replay(git:&Git,message:&str,selections:&[Selection],expected_head:Option<&str>)->Result<Reply,Failure>{
    commit_selected(git,message,selections,expected_head,true)
}

fn commit_selected(git:&Git,message:&str,selections:&[Selection],expected_head:Option<&str>,replay:bool)->Result<Reply,Failure>{
    if message.trim().is_empty() {
        return Err(failure("提交信息不能为空"));
    }
    if selections.is_empty() {
        return Err(failure("请先勾选文件或加入改动行"));
    }
    if git.text(&["rev-parse", "--verify", "MERGE_HEAD"]).is_ok() {
        return Err(failure("进行中的合并应通过接受并完成结束"));
    }
    let head = git.head()?;
    if head.as_deref() != expected_head {
        return Err(failure("HEAD 已变化，请刷新后重新提交"));
    }
    let branch = git.text(&["symbolic-ref", "--quiet", "HEAD"])?;
    let index_path = git_path(git, "index")?;
    let mut lock = IndexLock::acquire(&index_path)?;
    let old_index = read_index(&index_path)?;
    let folder = tempfile::Builder::new()
        .prefix("nanobug-commit-")
        .tempdir_in(
            index_path
                .parent()
                .ok_or_else(|| failure("暂存区位置无效"))?,
        )
        .map_err(io_error)?;
    let commit_index = folder.path().join("commit-index");
    let remaining_index = folder.path().join("remaining-index");
    match &head {
        Some(head) => {
            git.run(&["read-tree", head], &[], Some(&commit_index))?;
        }
        None => {
            git.run(&["read-tree", "--empty"], &[], Some(&commit_index))?;
        }
    }
    if old_index.is_empty() {
        git.run(&["read-tree", "--empty"], &[], Some(&remaining_index))?;
    } else {
        fs::write(&remaining_index, &old_index).map_err(io_error)?;
    }
    let mut files: BTreeMap<&str, Vec<&Selection>> = BTreeMap::new();
    for selection in selections {
        if matches!(selection.source, DiffSource::History { .. }|DiffSource::Local{..}|DiffSource::Trees{..}) {
            return Err(failure("历史差异不能加入待提交范围"));
        }
        pending::check(git, &selection.path, &selection.version)?;
        files.entry(&selection.path).or_default().push(selection);
    }
    for (path, selected) in &files {
        let staged: Vec<_> = selected
            .iter()
            .copied()
            .filter(|item| item.source == DiffSource::Staged)
            .collect();
        let unstaged: Vec<_> = selected
            .iter()
            .copied()
            .filter(|item| item.source == DiffSource::Unstaged)
            .collect();
        if whole_file(
            git,
            path,
            &staged,
            &unstaged,
            &commit_index,
            &remaining_index,
        )? {
            continue;
        }
        let head_file = diff::head(git, path)?;
        let index_file = diff::index(git, path)?;
        let work_file = diff::worktree(git, path)?;
        if [&head_file,&index_file,&work_file].iter().any(|version|version.binary.is_some()) {
            return Err(failure("二进制变化只能整文件选择；请同时选择关联的暂存变化"));
        }
        let staged_result = apply_selection(&head_file, &index_file, &staged)?;
        let unstaged_result = apply_selection(&index_file, &work_file, &unstaged)?;
        let chosen = if unstaged.is_empty() {
            staged_result
        } else if staged_result.text == index_file.text && staged_result.exists == index_file.exists
        {
            unstaged_result.clone()
        } else {
            transplant(
                git,
                folder.path(),
                path,
                &staged_result,
                &index_file,
                &unstaged_result,
            )?
        };
        write_entry(git, &commit_index, path, &chosen)?;
        if !unstaged.is_empty() {
            write_entry(git, &remaining_index, path, &unstaged_result)?;
        }
    }
    for selected in files.values().flatten() {
        pending::check(git, &selected.path, &selected.version)?;
    }
    if git.head()? != head
        || git.text(&["symbolic-ref", "--quiet", "HEAD"])? != branch
        || read_index(&index_path)? != old_index
    {
        return Err(failure("仓库在准备提交时变化，请刷新后重新选择"));
    }
    let tree = text(git.run(&["write-tree"], &[], Some(&commit_index))?)?;
    if let Some(head) = &head
        && git.text(&["rev-parse", &format!("{head}^{{tree}}")])? == tree
    {
        return Err(failure("所选范围没有可提交的改动"));
    }
    let mut args = vec!["commit-tree", tree.as_str()];
    if let Some(head) = &head {
        args.extend(["-p", head.as_str()]);
    }
    args.extend(["-F", "-"]);
    // Prepare the real index replacement before publishing the new commit.
    lock.write(&fs::read(&remaining_index).map_err(io_error)?)?;
    let oid = if replay {
        // Like the ordinary commit-tree path, an exact selection cannot run hooks that stage
        // additional files. Native commit is used here only to consume Git's sequencer marker.
        let hooks=folder.path().join("hooks");fs::create_dir(&hooks).map_err(io_error)?;
        let hooks=format!("core.hooksPath={}",hooks.to_string_lossy());
        git.run(&["-c","core.editor=true","-c",&hooks,"commit","-F","-"],message.as_bytes(),Some(&commit_index))?;
        git.commit("HEAD")?
    } else {text(git.run(&args, message.as_bytes(), None)?)?};
    let empty = "0".repeat(oid.len());
    if !replay {git.run(
        &[
            "update-ref",
            "-m",
            &format!("commit: {}", message.lines().next().unwrap_or_default()),
            &branch,
            &oid,
            head.as_deref().unwrap_or(&empty),
        ],
        &[],
        None,
    )?;}
    let published = lock.publish();
    let (message, recovery_required) = match published {
        Ok(()) => ("已提交所选改动".into(), false),
        Err(error) => (
            format!(
                "提交 {oid} 已创建，但暂存区更新未完成；已保留 index.lock，请检查并恢复暂存区，勿重复提交: {}",
                error.message
            ),
            true,
        ),
    };
    Ok(match snapshot(git) {
        Ok(snapshot) => Reply::Updated {
            snapshot,
            message,
            commit: Some(oid),
            rewritten: Default::default(),
            recovery_required,
        },
        Err(error) => Reply::Completed {
            message,
            commit: Some(oid),
            refresh_error: error.message,
            recovery_required,
            push_error: None,
        },
    })
}

/// Whole-file selections use object IDs, so binary and large files need no text rendering.
fn whole_file(
    git: &Git,
    path: &str,
    staged: &[&Selection],
    unstaged: &[&Selection],
    commit_index: &Path,
    remaining_index: &Path,
) -> Result<bool, Failure> {
    let full =
        |items: &[&Selection]| items.is_empty() || items.iter().any(|item| item.changes.is_none());
    if !full(staged) || !full(unstaged) {
        return Ok(false);
    }
    let head = object(git, path, false)?;
    let index = object(git, path, true)?;
    let chosen_staged = if staged.is_empty() { &head } else { &index };
    if unstaged.is_empty() {
        write_object(git, commit_index, path, chosen_staged)?;
        return Ok(true);
    }
    let work = working_object(git, path, index.as_ref().or(head.as_ref()))?;
    let chosen = if chosen_staged == &index {
        &work
    } else if work == index {
        chosen_staged
    } else {
        return Ok(false);
    };
    write_object(git, commit_index, path, chosen)?;
    write_object(git, remaining_index, path, &work)?;
    Ok(true)
}

/// A Git entry is sufficient for whole-file content and mode preservation.
#[derive(PartialEq, Eq)]
struct Object {
    oid: String,
    mode: String,
}

/// Read index/HEAD metadata without decoding the blob.
fn object(git: &Git, path: &str, index: bool) -> Result<Option<Object>, Failure> {
    let output = if index {
        git.text(&["ls-files", "--stage", "-z", "--", path])?
    } else if let Some(head) = git.head()? {
        git.text(&["ls-tree", "-z", &head, "--", path])?
    } else {
        return Ok(None);
    };
    if output.is_empty() {
        return Ok(None);
    }
    let fields: Vec<_> = output
        .split_once('\t')
        .ok_or_else(|| failure("文件对象条目无效"))?
        .0
        .split_whitespace()
        .collect();
    if fields.len() != 3 || (index && fields[2] != "0") || (!index && fields[1] != "blob") {
        return Err(failure("文件存在冲突或不是普通对象"));
    }
    Ok(Some(Object {
        oid: fields[if index { 1 } else { 2 }].into(),
        mode: fields[0].into(),
    }))
}

/// Let the configured Git clean filters hash the real file while keeping its disk bytes intact.
fn working_object(
    git: &Git,
    path: &str,
    previous: Option<&Object>,
) -> Result<Option<Object>, Failure> {
    let full = diff::checked_path(git, path)?;
    let metadata = match fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error(error)),
    };
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(full).map_err(io_error)?;
        let oid = text(git.run(
            &["hash-object", "-w", "--stdin"],
            target.to_string_lossy().as_bytes(),
            None,
        )?)?;
        return Ok(Some(Object {
            oid,
            mode: "120000".into(),
        }));
    }
    if !metadata.is_file() {
        return Err(failure("所选路径不是普通文件"));
    }
    let mode = previous
        .map(|entry| entry.mode.as_str())
        .unwrap_or("100644");
    let oid = git.text(&["hash-object", "-w", "--", path])?;
    Ok(Some(Object {
        oid,
        mode: mode.into(),
    }))
}

/// Apply one object ID to an isolated index, preserving every other entry.
fn write_object(
    git: &Git,
    index: &Path,
    path: &str,
    entry: &Option<Object>,
) -> Result<(), Failure> {
    if let Some(entry) = entry {
        git.run(
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &entry.mode,
                &entry.oid,
                path,
            ],
            &[],
            Some(index),
        )?;
    } else {
        git.run(
            &["update-index", "--force-remove", "--", path],
            &[],
            Some(index),
        )?;
    }
    Ok(())
}

/// Apply only chosen indivisible changes to their actual base.
fn apply_selection(
    old: &TextVersion,
    new: &TextVersion,
    selections: &[&Selection],
) -> Result<TextVersion, Failure> {
    if selections.is_empty() {
        return Ok(old.clone());
    }
    if selections.iter().any(|item| item.changes.is_none()) {
        return Ok(new.clone());
    }
    let old_source = nanobug_comparison::TextSnapshot { text: &old.text, exists: old.exists };
    let new_source = nanobug_comparison::TextSnapshot { text: &new.text, exists: new.exists };
    let comparison = nanobug_comparison::compare_versions(old_source, new_source);
    let wanted: BTreeSet<_> = selections
        .iter()
        .flat_map(|item| item.changes.as_ref().into_iter().flatten().copied())
        .collect();
    if wanted.is_empty() || wanted.iter().any(|&id| id >= comparison.changes.len()) {
        return Err(failure("所选改动行已经失效"));
    }
    let selected = nanobug_comparison::apply_selected(old_source, new_source,
        &comparison.fingerprint, &wanted.into_iter().collect::<Vec<_>>())
        .map_err(|error| failure(error.message))?;
    let all = selected.complete;
    Ok(TextVersion { binary: None,
        text: selected.text,
        exists: if all {
            new.exists
        } else {
            old.exists || new.exists
        },
        mode: if all {
            new.mode.clone()
        } else {
            old.mode.clone()
        },
    })
}

/// Transplant an unstaged delta while treating unchecked staged changes as explicitly reverted.
fn transplant(
    git: &Git,
    folder: &Path,
    path: &str,
    chosen_staged: &TextVersion,
    index: &TextVersion,
    chosen_unstaged: &TextVersion,
) -> Result<TextVersion, Failure> {
    let current = folder.join("chosen");
    let base = folder.join("base");
    let incoming = folder.join("incoming");
    fs::write(&current, &chosen_staged.text).map_err(io_error)?;
    fs::write(&base, &index.text).map_err(io_error)?;
    fs::write(&incoming, &chosen_unstaged.text).map_err(io_error)?;
    let result = git.run(
        &[
            "merge-file",
            "--stdout",
            current
                .to_str()
                .ok_or_else(|| failure("临时路径无法编码"))?,
            base.to_str().ok_or_else(|| failure("临时路径无法编码"))?,
            incoming
                .to_str()
                .ok_or_else(|| failure("临时路径无法编码"))?,
        ],
        &[],
        None,
    );
    match result {
        Ok(bytes) => Ok(TextVersion { binary: None,
            text: String::from_utf8(bytes).map_err(|_| failure("合并后的文本无法编码"))?,
            exists: chosen_unstaged.exists || chosen_staged.exists,
            mode: chosen_staged.mode.clone(),
        }),
        Err(mut error) => {
            error.message =
                format!("{path} 的所选未暂存改动依赖未选择的暂存改动，请明确补选关联改动");
            error.dependencies = vec![format!("{path}: 已暂存改动")];
            Err(error)
        }
    }
}

/// Store a blob and update only one entry in an isolated index.
fn write_entry(git: &Git, index: &Path, path: &str, version: &TextVersion) -> Result<(), Failure> {
    if !version.exists {
        git.run(
            &["update-index", "--force-remove", "--", path],
            &[],
            Some(index),
        )?;
    } else {
        let oid = text(git.run(
            &["hash-object", "-w", "--stdin"],
            version.text.as_bytes(),
            None,
        )?)?;
        git.run(
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &version.mode,
                &oid,
                path,
            ],
            &[],
            Some(index),
        )?;
    }
    Ok(())
}

/// Resolve Git metadata through Git itself, including linked worktrees.
pub(super) fn git_path(git: &Git, name: &str) -> Result<PathBuf, Failure> {
    Ok(git
        .root()
        .join(git.text(&["rev-parse", "--git-path", name])?))
}

/// Trim only Git's object-id line ending.
fn text(bytes: Vec<u8>) -> Result<String, Failure> {
    String::from_utf8(bytes)
        .map(|value| value.trim().into())
        .map_err(|_| failure("Git 对象ID无效"))
}
fn io_error(error: std::io::Error) -> Failure {
    failure(error.to_string())
}

/// Missing unborn indexes are empty; access and corruption errors must never become empty indexes.
fn read_index(path: &Path) -> Result<Vec<u8>, Failure> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(io_error(error)),
    }
}

/// Own the standard Git index lock until the new tree and retained index are ready.
struct IndexLock {
    path: PathBuf,
    target: PathBuf,
    file: Option<File>,
    preserve: bool,
}
impl IndexLock {
    fn acquire(index: &Path) -> Result<Self, Failure> {
        let path = PathBuf::from(format!("{}.lock", index.display()));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| failure(format!("暂存区被其他操作占用: {error}")))?;
        Ok(Self {
            path,
            target: index.into(),
            file: Some(file),
            preserve: false,
        })
    }
    fn write(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        let file = self.file.as_mut().expect("owned lock");
        file.write_all(bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)
    }
    fn publish(&mut self) -> Result<(), Failure> {
        self.preserve = true;
        self.file.take();
        fs::rename(&self.path, &self.target).map_err(io_error)?;
        self.preserve = false;
        Ok(())
    }
}
impl Drop for IndexLock {
    fn drop(&mut self) {
        self.file.take();
        if !self.preserve {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Commit and push are separate outcomes; retrying a failed push never repeats the commit.
pub(super) fn commit_and_push(
    git: &Git,
    message: &str,
    selections: &[Selection],
    expected_head: Option<&str>,
    upstream: Option<Upstream>,
) -> Result<Reply, Failure> {
    if let Some(destination) = upstream {
        branches::dispatch(
            git,
            Operation::SetUpstream {
                remote: destination.remote,
                branch: destination.branch,
            },
        )?;
    }
    let initial = snapshot(git)?;
    let destination = initial
        .upstream
        .as_ref()
        .ok_or_else(|| failure("请先选择远端和目标分支，再提交并推送"))?;
    if !initial.remotes.contains(&destination.remote) {
        return Err(failure("上游远端不可用，请先重新选择推送目标"));
    }
    let reply = commit(git, message, selections, expected_head)?;
    let (commit, recovery_required, commit_message, refresh_error) = match reply {
        Reply::Updated {
            commit: Some(commit),
            recovery_required,
            message,
            ..
        } => (commit, recovery_required, message, None),
        Reply::Completed {
            commit: Some(commit),
            recovery_required,
            message,
            refresh_error,
            ..
        } => (commit, recovery_required, message, Some(refresh_error)),
        _ => return Err(failure("未取得本地提交结果，不执行推送")),
    };
    let push_error = if recovery_required {
        Some(failure(commit_message))
    } else if git
        .text(&["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok()
        != initial.branch
    {
        Some(failure(
            "本地提交已成功，但当前分支随后改变；请在原分支上单独重试推送",
        ))
    } else {
        branches::dispatch(git, Operation::Push).err()
    };
    let message = if push_error.is_some() {
        "本地提交成功，推送失败；请仅重试推送"
    } else {
        "提交并推送成功"
    }
    .into();
    if recovery_required {
        return Ok(Reply::Completed {
            message,
            commit: Some(commit),
            refresh_error: refresh_error.unwrap_or_else(|| "请先恢复已保留的暂存区锁文件".into()),
            recovery_required,
            push_error,
        });
    }
    Ok(match snapshot(git) {
        Ok(snapshot) => Reply::CommitAndPush {
            snapshot,
            message,
            commit,
            push_error,
        },
        Err(error) => Reply::Completed {
            message,
            commit: Some(commit),
            refresh_error: error.message,
            recovery_required: false,
            push_error,
        },
    })
}
