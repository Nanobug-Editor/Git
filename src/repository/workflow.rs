//! Durable Git sequencer ownership. A new helper resumes Git metadata, never replays the start.
use super::{Git,commit::git_path,failure,updated};
use crate::protocol::{Failure,Operation,Reply};
use serde::{Deserialize,Serialize};
use std::{fs,io::Write,time::{SystemTime,UNIX_EPOCH}};

/// Pre-operation identity and recovery ref survive closing the panel or restarting the helper.
#[derive(Clone,Serialize,Deserialize)]
pub(super) struct Record {
    pub kind:String,
    pub head:String,
    pub branch:Option<String>,
    pub source:String,
    pub backup:String,
    #[serde(default)] pub commits:Vec<String>,
    #[serde(default)] pub targets:Vec<String>,
    #[serde(default)] pub interactive:bool,
    /// Clean revert editor stops have no REVERT_HEAD; bind the form to the exact pre-commit HEAD.
    #[serde(default)] pub review:Option<(String,String)>,
}

pub(super) fn running(git:&Git)->Option<&'static str>{
    for (path,kind) in [("rebase-merge","rebase"),("rebase-apply","rebase"),("CHERRY_PICK_HEAD","cherry-pick"),("REVERT_HEAD","revert")] {
        if git_path(git,path).is_ok_and(|path|path.exists()){return Some(kind);}
    }
    if git_path(git,"sequencer/todo").is_ok_and(|path|path.exists()) {
        let todo=fs::read_to_string(git_path(git,"sequencer/todo").ok()?).ok()?;
        return Some(if todo.lines().next().is_some_and(|line|line.starts_with("revert ")){"revert"}else{"cherry-pick"});
    }
    review_stop(git).map(|_|"revert")
}

/// Validate recorded start against Git's own original head before offering continuation.
pub(super) fn owned(git:&Git)->Option<Record>{
    let kind=running(git)?;
    let bytes=fs::read(git_path(git,"nanobug-workflow.json").ok()?).ok()?;
    if bytes.len()>256*1024{return None;}
    let record:Record=serde_json::from_slice(&bytes).ok()?;
    if record.kind!=kind{return None;}
    if matches!(kind,"cherry-pick"|"revert") && git.text(&["symbolic-ref","--quiet","HEAD"]).ok()!=record.branch {return None;}
    if kind=="rebase" {
        let original=["rebase-merge/orig-head","rebase-apply/orig-head"].iter().find_map(|path|fs::read_to_string(git_path(git,path).ok()?).ok())?;
        if original.trim()!=record.head{return None;}
    }else{
        let state=if kind=="revert"{"REVERT_HEAD"}else{"CHERRY_PICK_HEAD"};
        if let Ok(current)=fs::read_to_string(git_path(git,state).ok()?) && !record.targets.iter().any(|target|target==current.trim()){return None;}
        if let Ok(original)=fs::read_to_string(git_path(git,"sequencer/head").ok()?) && original.trim()!=record.head{return None;}
    }
    Some(record)
}

/// Git removes these markers itself after a successful native commit; never infer from UI state.
pub(super) fn replay_stop(git:&Git)->Option<String>{
    ["CHERRY_PICK_HEAD","REVERT_HEAD"].iter().find_map(|name|
        fs::read_to_string(git_path(git,name).ok()?).ok().map(|oid|oid.trim().to_owned()))
        .or_else(||review_stop(git))
}

fn review_stop(git:&Git)->Option<String>{
    let bytes=fs::read(git_path(git,"nanobug-workflow.json").ok()?).ok()?;
    if bytes.len()>256*1024{return None;}
    let record:Record=serde_json::from_slice(&bytes).ok()?;
    let (oid,head)=record.review?;
    (record.kind=="revert" && record.targets.contains(&oid) && git.head().ok().flatten().as_deref()==Some(head.as_str())).then_some(oid)
}

pub(super) fn prepare(git:&Git,kind:&str,source:&str)->Result<Record,Failure>{
    if running(git).is_some()||git_path(git,"MERGE_HEAD")?.exists()||!git.text(&["ls-files","--unmerged"])?.is_empty(){return Err(failure("已有 Git 操作或未解决冲突，请先继续或中止"));}
    let head=git.commit("HEAD")?;
    let backup=format!("refs/nanobug/operations/{}-{}",SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos(),std::process::id());
    git.text(&["update-ref",&backup,&head])?;
    let record=Record{kind:kind.into(),head,branch:git.text(&["symbolic-ref","--quiet","HEAD"]).ok(),source:source.into(),backup,commits:vec![],targets:vec![],interactive:false,review:None};
    save(git,&record)?;Ok(record)
}

pub(super) fn save(git:&Git,record:&Record)->Result<(),Failure>{
    let path=git_path(git,"nanobug-workflow.json")?;
    save_path(&path,record)
}

pub(super) fn save_path(path:&std::path::Path,record:&Record)->Result<(),Failure>{
    let mut temporary=tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|error|failure(error.to_string()))?;
    serde_json::to_writer(temporary.as_file_mut(),record).map_err(|error|failure(error.to_string()))?;
    temporary.flush().and_then(|_|temporary.as_file().sync_all()).map_err(|error|failure(error.to_string()))?;
    temporary.persist(path).map_err(|error|failure(error.to_string()))?;Ok(())
}

pub(super) fn dispatch(git:&Git,operation:Operation)->Result<Reply,Failure>{
    match operation{
        Operation::Rebase{reference}=>rebase(git,&reference),
        operation @ Operation::CheckoutRebase{..}=>checkout_rebase(git,operation),
        Operation::ContinueOperation{action}=>resume(git,&action),
        _=>Err(failure("未知的 Git 序列操作")),
    }
}

fn checkout_rebase(git:&Git,operation:Operation)->Result<Reply,Failure>{
    let Operation::CheckoutRebase{reference,base,base_ref,local_name}=&operation else{unreachable!()};
    if !reference.starts_with("refs/heads/")&&!reference.starts_with("refs/remotes/"){return Err(failure("签出并变基需要本地或远程分支"));}
    let target=git.commit(reference)?;
    let base=git.commit(base)?;
    let verify=|| ->Result<(),Failure>{
        if let Some(reference)=base_ref && git.commit(reference)?!=base{return Err(failure("原当前分支已移动，已停止后续变基；请检查当前签出状态"));}Ok(())
    };
    verify()?;
    if !git.text(&["status","--porcelain=v1","--untracked-files=no"])?.is_empty(){return Ok(Reply::Blocked{operation:Box::new(operation),paths:vec![],untracked:false,force_allowed:false});}
    if running(git).is_some()||git_path(git,"MERGE_HEAD")?.exists(){return Err(failure("已有未完成 Git 操作"));}
    let checkout=if let Some(branch)=reference.strip_prefix("refs/heads/"){Operation::Checkout{branch:branch.into()}}else{Operation::CheckoutRemote{reference:reference.clone(),local_name:local_name.clone()}};
    if let Reply::Blocked{paths,untracked,..}=super::preservation::checkout(git,checkout)?{return Ok(Reply::Blocked{operation:Box::new(operation),paths,untracked,force_allowed:false});}
    verify()?;
    if git.commit("HEAD")?!=target{return Err(failure("已签出的跟踪分支与选定远程提交不同；未自动重置该分支或开始变基"));}
    rebase(git,&base)
}

fn rebase(git:&Git,reference:&str)->Result<Reply,Failure>{
    let onto=git.commit(reference)?;
    if git.text(&["symbolic-ref","--quiet","HEAD"]).is_err(){return Err(failure("变基需要当前本地分支"));}
    if !git.text(&["status","--porcelain=v1","--untracked-files=no"])?.is_empty(){
        return Ok(Reply::Blocked{operation:Box::new(Operation::Rebase{reference:onto}),paths:vec![],untracked:false,force_allowed:false});
    }
    let record=prepare(git,"rebase",&onto)?;
    let result=git.run(&["-c","core.editor=true","rebase","--no-autostash",&onto],&[],None);
    conclude(git,&record,result)
}

/// Each successful --continue can stop at another commit; preserve changes until Git really ends.
fn resume(git:&Git,action:&str)->Result<Reply,Failure>{
    let record=owned(git).ok_or_else(||failure("没有属于当前插件的可恢复 Git 操作"))?;
    if !matches!(action,"continue"|"abort"|"skip"){return Err(failure("未知的继续操作"));}
    if action=="continue"&&!git.text(&["ls-files","--unmerged"])?.is_empty(){return Err(failure("仍有未解决文件，不能继续"));}
    if action=="continue" && matches!(record.kind.as_str(),"cherry-pick"|"revert") {
        if replay_stop(git).is_some() {
            let draft=fs::read_to_string(git_path(git,"MERGE_MSG")?).map_err(|error|failure(error.to_string()))?;
            return Ok(Reply::LocalChanges{snapshot:super::snapshot(git)?,draft});
        }
        if !git.text(&["status","--porcelain=v1","--untracked-files=no"])?.is_empty() {
            return Ok(Reply::Blocked{operation:Box::new(Operation::ContinueOperation{action:action.into()}),paths:vec![],untracked:false,force_allowed:false});
        }
    }
    let flag=format!("--{action}");
    if record.kind=="revert" && record.review.is_some() && !git_path(git,"sequencer/todo")?.exists()
        && !git_path(git,"REVERT_HEAD")?.exists() && matches!(action,"abort"|"skip") {
        let result=git.run(&["reset","--merge",if action=="abort"{&record.head}else{"HEAD"}],&[],None);
        result?;let mut finished=record.clone();finished.review=None;save(git,&finished)?;
        return conclude(git,&finished,Ok(vec![]));
    }
    let result=if record.interactive{git.run_with_env(&[&record.kind,&flag],&[],&super::rewrite::environment(git)?)}
        else if record.kind=="revert" {git.run_with_env(&[&record.kind,&flag],&[],&super::replay::review_environment(git)?)}
        else{git.run(&["-c","core.editor=true",&record.kind,&flag],&[],None)};
    if record.kind=="revert" && matches!(action,"abort"|"skip") && result.is_ok() {
        let mut finished=record.clone();finished.review=None;save(git,&finished)?;
    }
    conclude(git,&record,result)
}

pub(super) fn conclude(git:&Git,record:&Record,result:Result<Vec<u8>,Failure>)->Result<Reply,Failure>{
    if running(git).is_some(){
        if record.kind=="revert" && replay_stop(git).is_some() && git.text(&["ls-files","--unmerged"])?.is_empty(){
            let draft=fs::read_to_string(git_path(git,"MERGE_MSG")?).map_err(|error|failure(error.to_string()))?;
            return Ok(Reply::LocalChanges{snapshot:super::snapshot(git)?,draft});
        }
        return updated(git,format!("{} 已暂停；逐文件解决后继续、跳过或中止。恢复引用：{}",record.kind,record.backup),None);
    }
    result?;
    let rewritten = super::rewrite::completed_mapping(git, record);
    fs::remove_file(git_path(git,"nanobug-workflow.json")?).map_err(|error|failure(error.to_string()))?;
    let mut reply = if let Some(reply)=super::preservation::after_operation(git)? { reply }
        else { updated(git,format!("{} 已结束；原始提交保留在 {}",record.kind,record.backup),Some(git.commit("HEAD")?))? };
    if let Reply::Updated { rewritten: mapping, .. } = &mut reply { *mapping = rewritten; }
    Ok(reply)
}
