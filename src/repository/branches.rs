//! Explicit branch and remote operations; owned by the branch workflow.

use super::{Git, failure, updated};
use crate::protocol::{Failure, Operation, Reply};
use std::{fs, io::Write, path::PathBuf};

/// Dispatch one explicit branch or synchronization operation.
pub(super) fn dispatch(git: &Git, operation: Operation) -> Result<Reply, Failure> {
    dispatch_with_force(git,operation,false)
}

/// Force is admitted only by the separate, explicit Smart Checkout overwrite choice.
pub(super) fn dispatch_with_force(git:&Git,operation:Operation,force:bool)->Result<Reply,Failure>{
    let message = match operation {
        Operation::CreateReference {name,start,tag,checkout,message} => {
            let commit=git.commit(&start)?;
            if tag {
                if name.starts_with('-') || name.len()>1024 {return Err(failure("无效的标签名称"));}
                git.text(&["check-ref-format",&format!("refs/tags/{name}")])?;
                if let Some(message)=message.filter(|text| !text.trim().is_empty()) {
                    git.text(&["tag","--annotate","--message",&message,"--",&name,&commit])?;
                }else {git.text(&["tag","--",&name,&commit])?;}
            }else {
                let name=local_name(git,&name)?;
                if checkout {git.text(&["switch","--create",name,"--",&commit])?;}
                else {git.text(&["branch","--",name,&commit])?;}
            }
            format!("已创建 {} {name}",if tag {"标签"}else{"分支"})
        }
        Operation::RenameReference {branch,name,unset_upstream} => {
            let branch=local_name(git,&branch)?; let name=local_name(git,&name)?;
            ensure_not_other_worktree(git,branch)?;
            git.text(&["branch","--move","--",branch,name])?;
            if unset_upstream && git.text(&["config","--get",&format!("branch.{name}.remote")]).is_ok() {
                git.text(&["branch","--unset-upstream","--",name])?;
            }
            format!("已将 {branch} 重命名为 {name}")
        }
        Operation::CheckoutRevision { revision } => {
            let revision=git.commit(&revision)?;
            switch(git,&["--detach","--",&revision],force)?;
            format!("已签出修订 {}（分离 HEAD）",&revision[..8])
        }
        Operation::Checkout { branch } => {
            let branch = local_name(git, &branch)?;
            git.text(&["show-ref", "--verify", &format!("refs/heads/{branch}")])?;
            switch(git,&["--",branch],force)?;
            format!("已签出 {branch}")
        }
        Operation::CreateBranch { name, start } => {
            let name = local_name(git, &name)?;
            let commit = git.commit(&start)?;
            git.text(&["branch", "--", name, &commit])?;
            format!("已从 {start} 创建 {name}")
        }
        Operation::RenameBranch { branch, name } => {
            let branch = local_name(git, &branch)?;
            let name = local_name(git, &name)?;
            git.text(&["branch", "--move", "--", branch, name])?;
            format!("已将 {branch} 重命名为 {name}")
        }
        Operation::DeleteBranch { branch } => {
            let branch = local_name(git, &branch)?;
            if current(git).is_ok_and(|current| current == branch) {
                return Err(failure("不能删除当前检出的分支"));
            }
            git.text(&["branch", "--delete", "--", branch])?;
            format!("已删除 {branch}")
        }
        Operation::Fetch { remote } => {
            check_remote(git, &remote)?;
            git.text(&["fetch", "--no-recurse-submodules", "--", &remote])?;
            format!("已从 {remote} 获取引用")
        }
        Operation::CheckoutRemote {
            reference,
            local_name,
        } => checkout_remote(git, &reference, local_name.as_deref(),force)?,
        Operation::SetUpstream { remote, branch } => {
            set_upstream(git, &remote, &branch)?;
            format!("已将 {} 关联到 {remote}/{branch}", current(git)?)
        }
        Operation::Push => {
            push(git)?;
            "推送完成".into()
        }
        Operation::PullFastForward => {
            let (_, remote, branch) = destination(git)?;
            git.text(&[
                "pull",
                "--ff-only",
                "--no-rebase",
                "--no-autostash",
                "--no-recurse-submodules",
                "--",
                &remote,
                &format!("refs/heads/{branch}"),
            ])?;
            format!("已从 {remote}/{branch} 快进拉取")
        }
        _ => return Err(failure("不是分支或远端操作")),
    };
    updated(git, message, None)
}

/// 校验字面本地分支名；完整引用来自树节点，其他字符串不当作 Git 选项。
pub(super) fn local_name<'a>(git: &Git, value: &'a str) -> Result<&'a str, Failure> {
    let name = value.strip_prefix("refs/heads/").unwrap_or(value);
    if name.is_empty() || name.starts_with('-') || name.len() > 1024 || name == "HEAD" {
        return Err(failure("无效的本地分支名称"));
    }
    git.text(&["check-ref-format", &format!("refs/heads/{name}")])?;
    Ok(name)
}

/// 只读取实际检出分支；分离 HEAD 不猜测一个写入目标。
fn current(git: &Git) -> Result<String, Failure> {
    git.text(&["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map_err(|_| failure("当前是分离 HEAD，请先签出本地分支"))
}

/// A branch occupied by a different worktree is never mutated through this workspace.
fn ensure_not_other_worktree(git:&Git, branch:&str)->Result<(),Failure> {
    if current(git).is_ok_and(|name|name==branch) {return Ok(());}
    let refs=git.text(&["worktree","list","--porcelain"])?;
    if refs.lines().any(|line|line==format!("branch refs/heads/{branch}")) {
        return Err(failure("此分支已被其他工作树占用"));
    }
    Ok(())
}

/// 远端只能来自仓库已配置名称，防止把选项或临时 URL 当作目标。
pub(super) fn check_remote(git: &Git, remote: &str) -> Result<(), Failure> {
    if remote.starts_with('-') || !git.text(&["remote"])?.lines().any(|name| name == remote) {
        return Err(failure("请选择仓库中已配置的远端"));
    }
    Ok(())
}

/// 先复用跟踪同一完整远程引用的本地分支；不存在时才创建新跟踪分支。
fn checkout_remote(git: &Git, reference: &str, requested: Option<&str>,force:bool) -> Result<String, Failure> {
    let short = reference.strip_prefix("refs/remotes/").unwrap_or(reference);
    let full = format!("refs/remotes/{short}");
    git.text(&["check-ref-format", &full])?;
    git.text(&["show-ref", "--verify", &full])?;
    if !git
        .text(&["for-each-ref", "--format=%(symref)", &full])?
        .is_empty()
    {
        return Err(failure("请选择具体远程分支，不能签出远端 HEAD 别名"));
    }
    let locals = git.text(&[
        "for-each-ref",
        "--format=%(refname:strip=2)%00%(upstream)",
        "refs/heads",
    ])?;
    let tracked: Vec<_> = locals
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .filter_map(|(name, upstream)| (upstream == full).then_some(name))
        .collect();
    if !tracked.is_empty() {
        let current = current(git).ok();
        let target = current
            .as_deref()
            .filter(|name| tracked.contains(name))
            .unwrap_or(tracked[0]);
        switch(git,&["--",target],force)?;
        return Ok(format!("已复用跟踪 {short} 的本地分支 {target}"));
    }
    let remotes = git.text(&["remote"])?;
    let remote = remotes
        .lines()
        .filter(|remote| short.starts_with(&format!("{remote}/")))
        .max_by_key(|name| name.len())
        .ok_or_else(|| failure("远程分支没有对应的已配置远端"))?;
    let default = &short[remote.len() + 1..];
    let name = local_name(git, requested.unwrap_or(default))?;
    if git
        .text(&["show-ref", "--verify", &format!("refs/heads/{name}")])
        .is_ok()
    {
        return Err(failure(format!(
            "本地分支 {name} 已存在但未跟踪 {short}，请指定其他本地名称"
        )));
    }
    switch(git,&["--track", "-c", name, "--", &full],force)?;
    Ok(format!("已创建并签出 {name}，跟踪 {short}"))
}

fn switch(git:&Git,arguments:&[&str],force:bool)->Result<String,Failure>{
    let mut args=vec!["switch"];if force{args.push("--discard-changes");}args.extend_from_slice(arguments);git.text(&args)
}

/// 获取实际检出分支的单个明确关联，不采用 push.default 或浏览中的引用。
pub(super) fn destination(git: &Git) -> Result<(String, String, String), Failure> {
    let local = current(git)?;
    let remote = git
        .text(&["config", "--get-all", &format!("branch.{local}.remote")])
        .map_err(|_| failure("当前分支没有 upstream，请先选择远端和分支"))?;
    let merge = git
        .text(&["config", "--get-all", &format!("branch.{local}.merge")])
        .map_err(|_| failure("当前分支没有 upstream，请先选择远端和分支"))?;
    if remote.lines().count() != 1 || merge.lines().count() != 1 {
        return Err(failure("当前分支的 upstream 不唯一，请先明确一个远端分支"));
    }
    check_remote(git, &remote)?;
    let target = merge
        .strip_prefix("refs/heads/")
        .ok_or_else(|| failure("upstream 必须指向远端分支"))?;
    local_name(git, target)?;
    Ok((local, remote, target.to_owned()))
}

/// 只推送已存在的当前本地分支；任何失败或重试均不创建本地提交。
pub(super) fn push(git: &Git) -> Result<(), Failure> {
    let (local, remote, target) = destination(git)?;
    git.text(&[
        "push",
        "--porcelain",
        "--no-follow-tags",
        "--",
        &remote,
        &format!("refs/heads/{local}:refs/heads/{target}"),
    ])?;
    Ok(())
}

/// 将两个 upstream 配置作为一次 Git config 锁写入，允许远端目标尚不存在。
pub(super) fn set_upstream(git: &Git, remote: &str, branch: &str) -> Result<(), Failure> {
    check_remote(git, remote)?;
    let target = local_name(git, branch)?;
    let local = current(git)?;
    let common = PathBuf::from(git.text(&["rev-parse", "--git-common-dir"])?);
    let config = if common.is_absolute() {
        common
    } else {
        git.root().join(common)
    }
    .join("config");
    let lock = config.with_file_name("config.lock");
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock)
        .map_err(|error| failure(format!("无法锁定仓库配置，关联未更改: {error}")))?;
    let mut owned = ConfigLock(Some(lock.clone()));
    let before = fs::read(&config).map_err(|error| failure(error.to_string()))?;
    output
        .write_all(&before)
        .and_then(|()| output.sync_all())
        .map_err(|error| failure(error.to_string()))?;
    drop(output);
    let path = lock
        .to_str()
        .ok_or_else(|| failure("配置路径无法表示为 UTF-8"))?;
    git.text(&[
        "config",
        "--file",
        path,
        "--replace-all",
        &format!("branch.{local}.remote"),
        remote,
    ])?;
    git.text(&[
        "config",
        "--file",
        path,
        "--replace-all",
        &format!("branch.{local}.merge"),
        &format!("refs/heads/{target}"),
    ])?;
    if fs::read(&config).map_err(|error| failure(error.to_string()))? != before {
        return Err(failure("仓库配置被外部修改，请刷新后重新选择关联"));
    }
    fs::rename(&lock, &config).map_err(|error| failure(format!("无法保存关联: {error}")))?;
    owned.0 = None;
    Ok(())
}

/// 失败只清理由本次操作创建的配置锁；不触碰其他进程的锁文件。
struct ConfigLock(Option<PathBuf>);

impl Drop for ConfigLock {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}
