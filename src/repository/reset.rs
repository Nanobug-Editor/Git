//! Reset changes HEAD/index/worktree according to one reviewed mode; Undo has separate state.
use super::{Git,commit::git_path,failure,snapshot,updated,workflow};
use crate::protocol::{Failure,Operation,Reply};

/// Only the removed/replayed range matters; an unpublished tip can still contain protected ancestors.
pub(super) fn protect_range(git:&Git,base:Option<&str>,head:&str)->Result<(),Failure>{
    let patterns=git.text(&["config","--get-all","nanobug.protectedBranches"]).unwrap_or_else(|_|"main\nmaster".into());
    let mut remotes=git.text(&["remote"])?.lines().map(str::to_owned).collect::<Vec<_>>();remotes.sort_by_key(|name|std::cmp::Reverse(name.len()));
    for reference in git.text(&["for-each-ref","--format=%(refname)","refs/remotes/"])?.lines(){
        let tail=reference.trim_start_matches("refs/remotes/");let branch=remotes.iter().find_map(|remote|tail.strip_prefix(&format!("{remote}/"))).unwrap_or(tail);
        if !patterns.split_whitespace().any(|p|p==branch||p.strip_suffix('*').is_some_and(|prefix|branch.starts_with(prefix))){continue;}
        let common=match git.text(&["merge-base","--all",head,reference]){Ok(value)=>value,Err(error)if error.code==Some(1)=>continue,Err(error)=>return Err(error)};
        for oid in common.lines(){if !base.is_some_and(|base|git.run(&["merge-base","--is-ancestor",oid,base],&[],None).is_ok()){return Err(failure(format!("改写范围包含已发布到受保护分支 {reference} 的提交")));}}
    }Ok(())
}

/// Reject rewrites of commits published on locally configured protected remote branches.
pub(super) fn protect(git:&Git,commits:&[String])->Result<(),Failure>{
    let patterns=git.text(&["config","--get-all","nanobug.protectedBranches"]).unwrap_or_else(|_|"main\nmaster".into());
    let mut remotes=git.text(&["remote"])?.lines().map(str::to_owned).collect::<Vec<_>>();remotes.sort_by_key(|remote|std::cmp::Reverse(remote.len()));
    for commit in commits {
        for name in git.text(&["for-each-ref","--format=%(refname)","--contains",commit,"refs/remotes/"])?.lines(){
            let tail=name.strip_prefix("refs/remotes/").unwrap_or(name);
            let branch=remotes.iter().find_map(|remote|tail.strip_prefix(&format!("{remote}/"))).unwrap_or(tail);
            if patterns.split_whitespace().any(|pattern|pattern==branch||pattern.strip_suffix('*').is_some_and(|prefix|branch.starts_with(prefix))){return Err(failure(format!("提交 {} 已发布到受保护的 {name}，不能改写",&commit[..8])));}
        }
    }
    Ok(())
}

fn validate(git:&Git,target:&str,mode:&str)->Result<(String,String),Failure>{
    if !matches!(mode,"soft"|"mixed"|"hard"|"keep"){return Err(failure("未知的重置模式"));}
    if workflow::running(git).is_some()||git_path(git,"MERGE_HEAD")?.exists()||!git.text(&["ls-files","--unmerged"])?.is_empty(){return Err(failure("进行中的 Git 操作必须先结束"));}
    git.text(&["symbolic-ref","--quiet","HEAD"]).map_err(|_|failure("重置需要当前本地分支"))?;
    let head=git.commit("HEAD")?;let target=git.commit(target)?;
    protect_range(git,Some(&target),&head)?;
    Ok((head,target))
}

pub(super) fn review(git:&Git,target:&str,mode:&str)->Result<Reply,Failure>{
    let (head,target)=validate(git,target,mode)?;
    let effect=match mode{"soft"=>"只移动分支；保留暂存区和工作区。","mixed"=>"移动分支并重置暂存区；保留工作区文件。","hard"=>"移动分支并替换暂存区和工作区；会丢弃本地文件改动。",_=>"移动分支并保留本地改动；如有覆盖冲突则拒绝。"};
    let fingerprint=crate::protocol::snapshot_fingerprint(&snapshot(git)?);
    Ok(Reply::Review{title:format!("确认 {mode} 重置"),lines:vec![format!("原提交：{head}"),format!("目标提交：{target}"),effect.into()],operation:Box::new(Operation::Reset{target,mode:mode.into(),fingerprint})})
}

pub(super) fn execute(git:&Git,target:&str,mode:&str,fingerprint:&str)->Result<Reply,Failure>{
    let (_,target)=validate(git,target,mode)?;
    if fingerprint!=crate::protocol::snapshot_fingerprint(&snapshot(git)?){return Err(failure("仓库文件或暂存区在审阅后发生变化，请重新审阅重置操作"));}
    let record=workflow::prepare(git,"reset",&target)?;
    git.run(&["reset",&format!("--{mode}"),&target,"--"],&[],None)?;
    updated(git,format!("已 {mode} 重置；原提交恢复引用：{}",record.backup),None)
}
