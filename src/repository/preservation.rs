//! Durable local-change preservation. Each record owns its stash object and never pops a user's stash.
use super::{Git,branches,common_directory,failure,updated,shelf};
use crate::protocol::{Failure,Operation,Preservation,Reply};
use std::{fs,io::Write,path::PathBuf,time::{SystemTime,UNIX_EPOCH}};

fn directory(git:&Git)->Result<PathBuf,Failure>{Ok(PathBuf::from(common_directory(git)?).join("nanobug/preserved"))}
fn path(git:&Git,id:&str)->Result<PathBuf,Failure>{
    if id.is_empty()||id.len()>96||!id.bytes().all(|byte|byte.is_ascii_alphanumeric()||byte==b'-'){return Err(failure("无效的恢复记录标识"));}
    Ok(directory(git)?.join(format!("{id}.json")))
}
fn save(git:&Git,record:&Preservation)->Result<(),Failure>{
    let path=path(git,&record.id)?;fs::create_dir_all(path.parent().unwrap()).map_err(|error|failure(error.to_string()))?;
    let mut file=tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|error|failure(error.to_string()))?;
    serde_json::to_writer(file.as_file_mut(),record).map_err(|error|failure(error.to_string()))?;
    file.flush().and_then(|_|file.as_file().sync_all()).map_err(|error|failure(error.to_string()))?;
    file.persist(path).map_err(|error|failure(error.to_string()))?;Ok(())
}
fn read(git:&Git,id:&str)->Result<Preservation,Failure>{
    let path=path(git,id)?;
    if fs::metadata(&path).map_err(|error|failure(error.to_string()))?.len()>64*1024{return Err(failure("恢复记录过大"));}
    let record:Preservation=serde_json::from_slice(&fs::read(path).map_err(|error|failure(error.to_string()))?).map_err(|error|failure(error.to_string()))?;
    if record.id!=id||PathBuf::from(&record.root).canonicalize().ok()!=git.root().canonicalize().ok(){return Err(failure("恢复记录不属于当前工作树"));}
    Ok(record)
}
pub(super) fn list(git:&Git)->Result<Vec<Preservation>,Failure>{
    let directory=directory(git)?;if !directory.exists(){return Ok(vec![]);}
    let mut result=Vec::new();
    for file in fs::read_dir(directory).map_err(|error|failure(error.to_string()))?.flatten(){
        if file.path().extension().is_none_or(|value|value!="json"){continue;}
        if let Some(id)=file.path().file_stem().and_then(|id|id.to_str()) && let Ok(record)=read(git,id) && record.state!="completed"{result.push(record);}
    }
    result.sort_by(|left,right|left.id.cmp(&right.id));Ok(result)
}

/// The initial switch is Git's own safe checkout; only its explicit overwrite refusal opens choices.
pub(super) fn checkout(git:&Git,operation:Operation)->Result<Reply,Failure>{
    match branches::dispatch(git,operation.clone()){
        Err(error) if error.stderr.contains("would be overwritten by checkout")=>{
            let paths=error.stderr.lines().filter_map(|line|line.strip_prefix('\t')).map(str::to_owned).collect();
            Ok(Reply::Blocked{operation:Box::new(operation),paths,untracked:error.stderr.contains("untracked"),force_allowed:true})
        }
        result=>result,
    }
}
fn checkout_operation(operation:&Operation)->bool{matches!(operation,Operation::Checkout{..}|Operation::CheckoutRemote{..}|Operation::CheckoutRevision{..})}

/// Execute the preserved operation once. Continuations resume Git, never replay this request.
fn execute(git:&Git,operation:Operation)->Result<Reply,Failure>{
    if let Operation::Replay{items,revert}=operation{return super::replay::execute(git,items,revert);}
    if let Operation::Rewrite{plan}=operation{return super::rewrite::execute(git,plan);}
    if matches!(operation,Operation::Rebase{..}|Operation::CheckoutRebase{..}|Operation::ContinueOperation{..}){return super::workflow::dispatch(git,operation);}
    if matches!(operation,Operation::StartMerge{..}){super::merge::dispatch(git,operation)}else{branches::dispatch(git,operation)}
}

/// Complete save coordination precedes this function; the common repository write lock is held.
pub(super) fn smart(git:&Git,operation:Operation,strategy:&str,force:bool)->Result<Reply,Failure>{
    if !checkout_operation(&operation)&&!matches!(operation,Operation::StartMerge{..}|Operation::Rebase{..}|Operation::CheckoutRebase{..}|Operation::Replay{..}|Operation::Rewrite{..}|Operation::ContinueOperation{..}){return Err(failure("该操作尚不能使用本地改动保留流程"));}
    if !matches!(strategy,"stash"|"shelve"){return Err(failure("未知的本地改动保留策略"));}
    if !git.text(&["ls-files","--unmerged"])?.is_empty(){return Err(failure("请先解决现有冲突"));}
    let continuing=matches!(&operation,Operation::ContinueOperation{action} if action=="continue")
        && super::workflow::owned(git).is_some() && super::workflow::replay_stop(git).is_none();
    if list(git)?.iter().any(|record|record.state!="kept" && !(continuing && record.state=="waiting_operation")){
        return Err(failure("有尚未结束的本地改动恢复记录，请先在菜单中处理"));
    }
    if force {
        if !checkout_operation(&operation){return Err(failure("此操作不支持强制覆盖本地改动"));}
        return branches::dispatch_with_force(git,operation,true);
    }
    let head=git.commit("HEAD")?;
    let id=format!("{}-{}",SystemTime::now().duration_since(UNIX_EPOCH).map_err(|error|failure(error.to_string()))?.as_nanos(),std::process::id());
    let files=super::pending::files(git)?.0.into_iter().map(|file|file.path).collect();
    let mut record=Preservation{id,root:git.root().to_string_lossy().into(),strategy:strategy.into(),state:"preparing".into(),head,object:None,error:String::new(),files,
        branch:git.text(&["symbolic-ref","--quiet","--short","HEAD"]).ok(),created_unix_ms:SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
        operation:serde_json::to_string(&operation).map_err(|error|failure(error.to_string()))?};
    save(git,&record)?;
    if strategy=="shelve" {
        match shelf::prepare(git,&record,&operation){
            Ok(false)=>{record.state="completed".into();save(git,&record)?;return execute(git,operation);},
            Ok(true)=>{record.state="preserved".into();save(git,&record)?;},
            Err(error)=>{record.state="preserve_failed".into();record.error=error.message.clone();save(git,&record)?;return Err(error);}
        }
        return execute_preserved(git,operation,&mut record);
    }
    let marker=format!("nanobug:{}",record.id);
    let original=git.text(&["rev-parse","--verify","refs/stash"]).ok();
    if let Err(error)=git.text(&["stash","push","--include-untracked","--message",&marker]){
        record.state="preserve_failed".into();record.error=error.stderr.clone();save(git,&record)?;return Err(error);
    }
    let object=git.text(&["rev-parse","--verify","refs/stash"]).ok();
    if object==original {record.state="completed".into();save(git,&record)?;return execute(git,operation);}
    let object=object.ok_or_else(||failure("保留完成但缺少 Stash 对象；尚未签出"))?;
    if !git.text(&["show","-s","--format=%s",&object])?.contains(&marker){return Err(failure("Stash 身份变化；尚未签出，请检查恢复记录"));}
    record.object=Some(object.clone());record.state="preserved".into();save(git,&record)?;
    git.text(&["update-ref",&format!("refs/nanobug/preserved/{}",record.id),&object])?;
    execute_preserved(git,operation,&mut record)
}

fn execute_preserved(git:&Git,operation:Operation,record:&mut Preservation)->Result<Reply,Failure>{
    // Register before dispatch: a successful sequencer continuation can finish synchronously
    // and restore the whole stack. Newer partial selections must be restored before older work.
    record.state="waiting_operation".into();save(git,record)?;
    let result=execute(git,operation);
    let persisted=read(git,&record.id)?;
    if matches!(persisted.state.as_str(),"completed"|"restore_conflict"|"restoring") {return result;}
    if let Err(error)=result {
        record.state="operation_failed".into();record.error=error.stderr;save(git,record)?;
        return updated(git,format!("Git 操作未完成；本地改动已保留，恢复记录 {}。请从菜单恢复。",record.id),None);
    }
    if matches!(result, Ok(Reply::Blocked { .. })) {
        record.state="operation_failed".into();
        record.error="保存本地改动后仍存在阻挡，目标操作尚未执行".into();
        save(git,record)?;
        return updated(git,format!("目标操作仍被阻挡；本地改动保留在恢复记录 {}，请先检查阻挡文件再恢复。",record.id),None);
    }
    if super::merge::in_progress(git) {
        record.state="waiting_operation".into();save(git,record)?;
        return result;
    }
    record.state="executed".into();save(git,record)?;
    let rewritten = match result { Ok(Reply::Updated { rewritten, .. }) => rewritten, _ => Default::default() };
    let mut reply = apply(git,record,true)?;
    if let Reply::Updated { rewritten: mapping, .. } = &mut reply { *mapping = rewritten; }
    Ok(reply)
}

/// Restore only after the actual Git operation has finished or aborted, independently of its UI.
pub(super) fn after_operation(git:&Git)->Result<Option<Reply>,Failure>{
    if super::merge::in_progress(git){return Ok(None);}
    let mut reply=None;
    let records=list(git)?;
    if records.iter().any(|record|matches!(record.state.as_str(),"restore_conflict"|"restoring")){return Ok(None);}
    for mut record in records.into_iter().rev().filter(|record|record.state=="waiting_operation") {
        reply=Some(apply(git,&mut record,true)?);
        if record.state!="completed"{break;}
    }
    Ok(reply)
}

fn apply(git:&Git,record:&mut Preservation,index:bool)->Result<Reply,Failure>{
    record.state="restoring".into();save(git,record)?;
    let restored=if record.strategy=="shelve" {shelf::apply(git,record,index)}else{
        let object=record.object.clone().ok_or_else(||failure("尚未找到该记录的 Stash 对象"))?;
        let mut args=vec!["stash","apply"];if index{args.push("--index");}args.push(&object);git.text(&args).map(|_|())
    };
    match restored{
        Ok(_)=>{finish(git,record)?;updated(git,"操作与本地改动恢复完成；原有 Stash 保持不变",None)},
        Err(error)=>{record.state="restore_conflict".into();record.error=error.stderr;save(git,record)?;
            updated(git,format!("本地改动恢复未完成，已保留记录 {} 和原始对象；请解决冲突后确认恢复完成。",record.id),None)}
    }
}
fn finish(git:&Git,record:&mut Preservation)->Result<(),Failure>{
    if record.strategy=="shelve" {shelf::retire(git,record)?;}
    if let Some(object)=&record.object {
        // Locate this exact object after any intervening user stashes, never use stash@{0} blindly.
        let stashes=git.text(&["stash","list","--format=%H%x00%gd"])?;
        for line in stashes.lines(){if let Some((oid,name))=line.split_once('\0') && oid==object {git.text(&["stash","drop",name])?;break;}}
        git.text(&["update-ref","-d",&format!("refs/nanobug/preserved/{}",record.id),object])?;
    }
    record.state="completed".into();record.error.clear();save(git,record)
}
pub(super) fn restore(git:&Git,id:&str,action:&str)->Result<Reply,Failure>{
    let mut record=read(git,id)?;
    if record.state=="completed"{return Err(failure("该恢复已经完成，未重复执行"));}
    if record.strategy=="stash" && record.object.is_none(){
        let marker=format!("nanobug:{}",record.id);
        record.object=git.text(&["stash","list","--format=%H%x00%gs"])?.lines().find_map(|line|{let (oid,message)=line.split_once('\0')?;message.contains(&marker).then(||oid.to_owned())});
        save(git,&record)?;
    }
    match action {
        "apply"|"apply-worktree"=>{
            if !git.text(&["status","--porcelain","--untracked-files=all"])?.is_empty(){return Err(failure("当前工作树仍有变化，请处理或保留这些变化后重试恢复；若已手动解决，选择确认恢复完成"));}
            apply(git,&mut record,action=="apply")
        }
        "resolved"=>{
            if !git.text(&["ls-files","--unmerged"])?.is_empty(){return Err(failure("仍有未解决文件，不能结束恢复"));}
            finish(git,&mut record)?;
            if let Some(reply)=after_operation(git)? {Ok(reply)}else{updated(git,"已确认本地改动恢复完成",None)}
        }
        "keep"=>{record.state="kept".into();save(git,&record)?;updated(git,"保留材料继续留存，未自动签出或恢复",None)}
        _=>Err(failure("未知的恢复操作"))
    }
}
