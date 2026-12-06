//! Exact-OID deletion and explicit recovery. Retained refs protect objects against garbage collection.
use super::{Git,failure,updated};
use crate::protocol::{Failure,Reply};

/// Remote names are resolved from configured remotes, preferring the longest matching prefix.
fn remote<'a>(git:&Git,reference:&'a str)->Result<(String,&'a str),Failure> {
    let short=reference.strip_prefix("refs/remotes/").ok_or_else(||failure("不是远程分支"))?;
    let names=git.text(&["remote"])?;
    let name=names.lines().filter(|name|short.starts_with(&format!("{name}/"))).max_by_key(|name|name.len())
        .ok_or_else(||failure("远程分支不属于已配置的远端"))?;
    let branch=&short[name.len()+1..];
    if branch=="HEAD" {return Err(failure("不能删除远端 HEAD 别名"));}
    Ok((name.into(),branch))
}

/// Literal names and trailing-star prefixes are configured locally, not inferred as server policy.
pub(super) fn check_protected(git:&Git,reference:&str)->Result<(),Failure> {
    let branch=if reference.starts_with("refs/remotes/"){remote(git,reference)?.1}
        else {reference.strip_prefix("refs/heads/").unwrap_or("")};
    if branch.is_empty(){return Ok(());}
    let patterns=git.text(&["config","--get-all","nanobug.protectedBranches"]).unwrap_or_else(|_|"main\nmaster".into());
    if patterns.split_whitespace().any(|pattern|pattern==branch || pattern.strip_suffix('*').is_some_and(|prefix|branch.starts_with(prefix))) {
        return Err(failure(format!("分支 {branch} 符合本地保护规则，未执行改写或删除")));
    }
    Ok(())
}

/// Encode the full ref losslessly in a bounded recovery name, avoiding path interpretation.
fn backup(reference:&str,oid:&str)->String {
    let name:String=reference.as_bytes().iter().map(|byte|format!("{byte:02x}")).collect();
    format!("refs/nanobug/deleted/{name}/{oid}")
}

pub(super) fn delete(git:&Git,reference:&str,oid:&str,force:bool)->Result<Reply,Failure> {
    if super::workflow::running(git).is_some() || super::commit::git_path(git,"MERGE_HEAD")?.exists() {
        return Err(failure("请先完成或中止当前 Git 操作，再删除引用"));
    }
    if reference.len()>512 || !(reference.starts_with("refs/heads/")||reference.starts_with("refs/remotes/")||reference.starts_with("refs/tags/")) {return Err(failure("无效的删除引用"));}
    git.text(&["check-ref-format",reference])?;
    check_protected(git,reference)?;
    let actual=git.text(&["rev-parse","--verify","--end-of-options",reference])?;
    if actual!=oid{return Err(failure("引用已移动，请重新打开菜单"));}
    if !git.text(&["for-each-ref","--format=%(symref)",reference])?.is_empty(){return Err(failure("不能删除符号引用"));}
    if reference.starts_with("refs/heads/") {
        let occupied=git.text(&["worktree","list","--porcelain"])?;
        if occupied.lines().any(|line|line==format!("branch {reference}")){return Err(failure("不能删除当前或其他工作树已签出的分支"));}
        if !force && git.text(&["merge-base","--is-ancestor",oid,"HEAD"]).is_err(){return Err(failure("分支包含未合并提交；可确认删除并保留恢复引用"));}
    }
    let saved=backup(reference,oid);
    git.text(&["update-ref",&saved,oid])?;
    if reference.starts_with("refs/remotes/") {
        let (remote,branch)=remote(git,reference)?;
        git.text(&["push","--porcelain",&format!("--force-with-lease=refs/heads/{branch}:{oid}"),"--",&remote,&format!(":refs/heads/{branch}")])?;
        // Fetch/push may already remove the tracking ref; remove only the captured value otherwise.
        if git.text(&["show-ref","--verify",reference]).is_ok(){git.text(&["update-ref","-d",reference,oid])?;}
    }else{git.text(&["update-ref","-d",reference,oid])?;}
    updated(git,format!("已删除 {reference}；可从菜单恢复上次删除"),None)
}

pub(super) fn restore(git:&Git,reference:&str,oid:&str)->Result<Reply,Failure> {
    if reference.len()>512 || !(reference.starts_with("refs/heads/")||reference.starts_with("refs/remotes/")||reference.starts_with("refs/tags/")){return Err(failure("无效的恢复引用"));}
    git.text(&["check-ref-format",reference])?;
    let saved=git.text(&["rev-parse","--verify","--end-of-options",&backup(reference,oid)])?;
    if saved!=oid{return Err(failure("恢复记录与提交不匹配"));}
    if reference.starts_with("refs/remotes/") {
        let (remote,branch)=remote(git,reference)?;
        if !git.text(&["ls-remote","--heads","--",&remote,&format!("refs/heads/{branch}")])?.is_empty() {
            return Err(failure("远程分支名称已被使用，未覆盖现有引用"));
        }
        git.text(&["push","--porcelain",&format!("--force-with-lease=refs/heads/{branch}:"),"--",&remote,&format!("{oid}:refs/heads/{branch}")])?;
    }else{git.text(&["update-ref",reference,oid,&"0".repeat(oid.len())])?;}
    updated(git,format!("已恢复 {reference}"),None)
}
