//! Batch apply order comes from Git's graph. Git's sequencer owns partial completion and recovery.
use super::{Git,failure,workflow};
use crate::protocol::{Failure,Operation,OperationChoice,ReplayItem,Reply};
use std::collections::BTreeMap;

/// Git invokes this fixed helper mode as its editor and pauses before each revert commit.
pub(super) fn review_environment(git:&Git)->Result<Vec<(&'static str,String)>,Failure>{
    let exe=std::env::current_exe().map_err(|error|failure(error.to_string()))?;
    let quote=|path:&std::path::Path|format!("'{}'",path.to_string_lossy().replace('\\',"/").replace('\'',"'\\''"));
    let plan=super::commit::git_path(git,"nanobug-workflow.json")?;
    Ok(vec![("GIT_EDITOR",format!("{} --commit-review {} {}",quote(&exe),quote(&plan),git.commit("HEAD")?))])
}

/// Git's editor checkpoint records the exact prepared item without replacing its sequencer queue.
pub fn editor(args:&[String])->Result<(),String>{
    use std::{fs,path::Path};
    if args.len()!=4 || args[0]!="--commit-review" {return Err("invalid review editor arguments".into());}
    let path=Path::new(&args[1]).canonicalize().map_err(|error|error.to_string())?;
    let root=path.parent().ok_or("missing Git directory")?;
    if path.file_name().and_then(|name|name.to_str())!=Some("nanobug-workflow.json")
        || Path::new(&args[3]).canonicalize().map_err(|error|error.to_string())?!=root.join("COMMIT_EDITMSG").canonicalize().map_err(|error|error.to_string())?
        || !matches!(args[2].len(),40|64) || !args[2].bytes().all(|byte|byte.is_ascii_hexdigit()) {return Err("invalid review target".into());}
    let bytes=fs::read(&path).map_err(|error|error.to_string())?;
    if bytes.len()>256*1024{return Err("review plan too large".into());}
    let mut record:workflow::Record=serde_json::from_slice(&bytes).map_err(|error|error.to_string())?;
    if record.kind!="revert" {return Err("not a revert review".into());}
    let oid=if let Ok(todo)=fs::read_to_string(root.join("sequencer/todo")) {
        let short=todo.lines().next().and_then(|line|line.strip_prefix("revert ")).and_then(|line|line.split_whitespace().next()).ok_or("invalid revert todo")?;
        let matches=record.targets.iter().filter(|oid|oid.starts_with(short)).collect::<Vec<_>>();
        if matches.len()!=1{return Err("ambiguous revert todo".into());}matches[0].clone()
    }else if record.targets.len()==1{record.targets[0].clone()}else{return Err("missing revert sequencer".into());};
    record.review=Some((oid,args[2].clone()));
    workflow::save_path(&path,&record).map_err(|error|error.message)
}

/// Commit only reviewed files, retaining unchecked index/worktree changes for explicit preservation.
/// Repeated confirmations cannot create another commit after Git removes the stopped marker.
pub(super) fn commit(git:&Git,stopped:&str,message:&str,selections:&[crate::protocol::Selection],expected_head:Option<&str>)->Result<Reply,Failure>{
    let record=workflow::owned(git).ok_or_else(||failure("当前没有属于插件的冲突提交"))?;
    if !matches!(record.kind.as_str(),"cherry-pick"|"revert") || workflow::replay_stop(git).as_deref()!=Some(stopped) {
        return Err(failure("冲突提交目标已变化，请重新进入继续流程"));
    }
    if !git.text(&["ls-files","--unmerged"])?.is_empty(){return Err(failure("请先解决全部冲突文件"));}
    let reply=super::commit::commit_replay(git,message,selections,expected_head)?;
    if matches!(&reply,Reply::Updated{recovery_required:true,..}|Reply::Completed{..}) {return Ok(reply);}
    if workflow::running(git).is_none(){return workflow::conclude(git,&record,Ok(vec![]));}
    Ok(reply)
}

fn ordered(git:&Git,items:Vec<ReplayItem>,revert:bool)->Result<Vec<ReplayItem>,Failure>{
    if items.is_empty()||items.len()>1024{return Err(failure("一次选择 1 至 1024 个提交"));}
    let mut by_oid=BTreeMap::new();
    for mut item in items{item.oid=git.commit(&item.oid)?;if by_oid.insert(item.oid.clone(),item).is_some(){return Err(failure("选择包含重复提交"));}}
    let mut order=git.ordered_ids(&by_oid.keys().cloned().collect::<Vec<_>>())?;
    if order.len()!=by_oid.len(){return Err(failure("无法取得所选集合的完整拓扑顺序"));}
    if !revert{order.reverse();}
    Ok(order.into_iter().map(|oid|by_oid.remove(&oid).unwrap()).collect())
}

fn parents(git:&Git,oid:&str)->Result<Vec<String>,Failure>{Ok(git.text(&["show","-s","--format=%P",oid])?.split_whitespace().map(str::to_owned).collect())}

pub(super) fn review(git:&Git,items:Vec<ReplayItem>,revert:bool)->Result<Reply,Failure>{
    let items=ordered(git,items,revert)?;
    for (index,item) in items.iter().enumerate(){
        let parents=parents(git,&item.oid)?;
        if parents.len()>1 {
            if revert{return Err(failure("与 IDEA 一致：不能从此菜单还原合并提交"));}
            if item.mainline.is_none(){
                return Ok(Reply::Choices{title:format!("优选 {}：选择要保留的主线父提交",&item.oid[..8]),choices:parents.iter().enumerate().map(|(parent,oid)|{
                    let mut items=items.clone();items[index].mainline=Some(parent+1);
                    OperationChoice{label:format!("父提交 {} · {}",parent+1,&oid[..8]),operation:Operation::ReplayReview{items,revert}}
                }).collect()});
            }
            if item.mainline.is_none_or(|value|value==0||value>parents.len()){return Err(failure("主线父提交编号无效"));}
        }
    }
    let mut lines=vec![format!("目标当前分支：{}",git.text(&["symbolic-ref","--short","HEAD"])?),format!("{} 个提交；每个提交分别生成结果提交，顺序按真实拓扑",items.len())];
    for item in &items{lines.push(format!("{} {}{}",&item.oid[..8],git.text(&["show","-s","--format=%s",&item.oid])?,item.mainline.map_or(String::new(),|line|format!(" · 主线 {line}"))));}
    Ok(Reply::Review{title:if revert{"审阅还原提交"}else{"审阅优选提交"}.into(),lines,operation:Box::new(Operation::Replay{items,revert})})
}

pub(super) fn execute(git:&Git,items:Vec<ReplayItem>,revert:bool)->Result<Reply,Failure>{
    let items=ordered(git,items,revert)?;
    if !git.text(&["status","--porcelain=v1","--untracked-files=no"])?.is_empty(){return Ok(Reply::Blocked{operation:Box::new(Operation::Replay{items,revert}),paths:vec![],untracked:false,force_allowed:false});}
    let kind=if revert{"revert"}else{"cherry-pick"};
    let mut record=workflow::prepare(git,kind,kind)?;
    record.commits=items.iter().map(|item|item.oid.clone()).collect();
    let mut commits=Vec::new();
    for item in &items{
        let parents=parents(git,&item.oid)?;
        if parents.len()>1 {
            if revert{return Err(failure("不支持还原合并提交"));}
            let parent=item.mainline.and_then(|number|number.checked_sub(1)).and_then(|index|parents.get(index)).ok_or_else(||failure("必须明确选择合并提交的主线父提交"))?;
            // A one-parent carrier preserves this exact parent-relative patch and original author.
            // It allows one native sequencer to handle heterogeneous mainline choices atomically.
            let tree=git.text(&["show","-s","--format=%T",&item.oid])?;
            let message=git.run(&["show","-s","--format=%B",&item.oid],&[],None)?;
            let env=[("GIT_AUTHOR_NAME",git.text(&["show","-s","--format=%an",&item.oid])?),("GIT_AUTHOR_EMAIL",git.text(&["show","-s","--format=%ae",&item.oid])?),("GIT_AUTHOR_DATE",git.text(&["show","-s","--format=%aI",&item.oid])?)];
            let oid=String::from_utf8(git.run_with_env(&["commit-tree",&tree,"-p",parent,"-F","-"],&message,&env)?).map_err(|_|failure("提交对象编码错误"))?.trim().to_owned();
            git.text(&["update-ref",&format!("{}-mainline-{}",record.backup,commits.len()),&oid])?;
            commits.push(oid);
        }else{commits.push(item.oid.clone());}
    }
    record.targets=commits.clone();workflow::save(git,&record)?;
    let mut args=vec!["-c","core.editor=true",kind,if revert{"--edit"}else{"--no-edit"}];
    args.extend(commits.iter().map(String::as_str));
    let result=if revert{git.run_with_env(&args,&[],&review_environment(git)?)}else{git.run(&args,&[],None)};
    workflow::conclude(git,&record,result)
}
