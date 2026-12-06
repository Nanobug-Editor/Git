//! Fetch an explicit source, then integrate its new OID using the ordinary merge/rebase workflow.
use super::{Git,branches,failure,merge,workflow};
use crate::protocol::{Failure,Operation,Reply};

pub(super) fn update(git:&Git,remote:Option<String>,branch:Option<String>,rebase:bool,set_upstream:bool)->Result<Reply,Failure>{
    if merge::in_progress(git){return Err(failure("已有 Git 操作，未开始获取或更新"));}
    let head=git.commit("HEAD")?;
    let current_branch=git.text(&["symbolic-ref","--quiet","HEAD"])
        .map_err(|_|failure("更新需要当前本地分支"))?;
    let (remote,branch)=match(remote,branch){(Some(remote),Some(branch))=>(remote,branch),(None,None)=>{let (_,remote,branch)=branches::destination(git)?;(remote,branch)},_=>return Err(failure("远端和分支必须同时指定"))};
    branches::check_remote(git,&remote)?;branches::local_name(git,&branch)?;
    let tracking=format!("refs/remotes/{remote}/{branch}");
    let spec=format!("+refs/heads/{branch}:{tracking}");
    // A failed fetch exits before reading a stale tracking ref or starting integration.
    git.run(&["fetch","--no-tags","--no-recurse-submodules","--",&remote,&spec],&[],None)?;
    let incoming=git.commit(&tracking)?;
    if git.commit("HEAD")?!=head || git.text(&["symbolic-ref","--quiet","HEAD"]).ok().as_deref()!=Some(&current_branch){
        return Err(failure("获取期间当前分支或提交变化，已停止整合"));
    }
    if set_upstream{branches::set_upstream(git,&remote,&branch)?;}
    if rebase{workflow::dispatch(git,Operation::Rebase{reference:incoming})}
    else{merge::dispatch(git,Operation::StartMerge{reference:incoming,expected_head:head})}
}
