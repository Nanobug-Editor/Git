//! Explicit push reviews freeze both the local source OID and the remote lease.
use super::{Git,branches,failure,updated,reference_delete};
use crate::protocol::{Failure,Operation,Reply};

fn remote_oid(git:&Git,remote:&str,branch:&str)->Result<Option<String>,Failure>{
    branches::check_remote(git,remote)?;branches::local_name(git,branch)?;
    let reference=format!("refs/heads/{branch}");
    let output=git.text(&["ls-remote","--heads","--",remote,&reference])?;
    Ok(output.lines().find_map(|line|line.split_once('\t').filter(|(_,name)|*name==reference).map(|(oid,_)|oid.into())))
}

fn validate(git:&Git,source:&str,branch:&str,previous:Option<&str>,force:bool)->Result<(),Failure>{
    let head=git.commit("HEAD")?;
    git.text(&["merge-base","--is-ancestor",source,&head]).map_err(|_|failure("只允许推送当前分支及其祖先提交"))?;
    if force{reference_delete::check_protected(git,&format!("refs/heads/{branch}"))?;}
    if let Some(previous)=previous && !force {
        git.text(&["merge-base","--is-ancestor",previous,source]).map_err(|_|failure("该推送不是可验证的快进；请先获取远端，或明确审阅允许的强制推送"))?;
    }
    Ok(())
}

pub(super) fn review(git:&Git,source:&str,remote:Option<String>,branch:Option<String>,force:bool)->Result<Reply,Failure>{
    let source=git.commit(source)?;
    let (remote,branch)=match(remote,branch){(Some(remote),Some(branch))=>(remote,branch),(None,None)=>{let(_,remote,branch)=branches::destination(git)?;(remote,branch)},_=>return Err(failure("推送目的地不完整"))};
    let previous=remote_oid(git,&remote,&branch)?;
    validate(git,&source,&branch,None,force)?;
    let range=previous.as_ref().filter(|oid|git.commit(oid).is_ok()).map_or_else(||source.clone(),|oid|format!("{oid}..{source}"));
    let count=git.text(&["rev-list","--count",&range,"--"])?;
    let mut lines=vec![format!("源提交：{source}"),format!("目标：{remote} / refs/heads/{branch}"),format!("远端当前：{}",previous.as_deref().unwrap_or("尚不存在")),format!("发送提交数：{count}；只发送到此 OID，不包括更新的本地提交")];
    if force{lines.push("强制推送：将改写目标引用；仍要求远端与此计划一致。".into());}
    else if let Err(error)=validate(git,&source,&branch,previous.as_deref(),false){lines.push(error.message);}
    lines.extend(git.text(&["log","--max-count=200","--format=%h %s",&range,"--"])?.lines().map(str::to_owned));
    Ok(Reply::Review{title:if force{"审阅强制推送"}else{"审阅推送"}.into(),lines,operation:Box::new(Operation::PushExact{source,remote,branch,previous,force})})
}

pub(super) fn execute(git:&Git,source:&str,remote:&str,branch:&str,previous:Option<&str>,force:bool)->Result<Reply,Failure>{
    let source=git.commit(source)?;
    if remote_oid(git,remote,branch)?.as_deref()!=previous{return Err(failure("远端已变化，请重新审阅推送；本次未发送"));}
    validate(git,&source,branch,previous,force)?;
    let lease=format!("--force-with-lease=refs/heads/{branch}:{}",previous.unwrap_or(""));
    git.run(&["push","--porcelain","--no-follow-tags",&lease,"--",remote,&format!("{source}:refs/heads/{branch}")],&[],None)?;
    updated(git,format!("已将 {remote}/{branch} 推送到 {}",&source[..8]),None)
}
