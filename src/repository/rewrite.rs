//! One reviewed plan drives Git's real sequencer; editor callbacks are Rust helper modes.
use super::{Git,commit::git_path,failure,workflow};
use crate::protocol::{Failure,Operation,Reply,RewritePlan,RewriteEntry};
use std::{collections::BTreeSet,fs,path::Path};

/// Only an owned sequencer explicitly stopped at `edit` may amend its detached HEAD.
fn editable_stop(git:&Git)->Result<(),Failure>{
 let record=workflow::owned(git).ok_or_else(||failure("没有本插件暂停的变基"))?;
 let done=fs::read_to_string(git_path(git,"rebase-merge/done")?).map_err(|error|failure(error.to_string()))?;
 if !record.interactive || !git_path(git,"rebase-merge/amend")?.exists()
  || !done.lines().rev().find(|line|!line.trim().is_empty()&&!line.starts_with('#')).is_some_and(|line|line.starts_with("edit "))
  || !git.text(&["ls-files","--unmerged"])?.is_empty(){return Err(failure("仅无冲突的 edit 暂停点允许修改当前提交"));}
 Ok(())
}

pub(super) fn amend_review(git:&Git)->Result<Reply,Failure>{
 editable_stop(git)?;
 let head=git.commit("HEAD")?;
 let message=git.text(&["show","-s","--format=%B",&head])?;
 let fingerprint=crate::protocol::snapshot_fingerprint(&super::snapshot(git)?);
 Ok(Reply::Review{title:"修改暂停的提交".into(),lines:vec![format!("提交：{head}"),"仅已暂存的改动会加入当前提交；未暂存内容保留。完成后仍停留在此处，可再继续变基。".into()],operation:Box::new(Operation::AmendPaused{head,message,fingerprint})})
}

pub(super) fn amend(git:&Git,head:&str,message:&str,fingerprint:&str)->Result<Reply,Failure>{
 editable_stop(git)?;
 if git.commit("HEAD")?!=head || fingerprint!=crate::protocol::snapshot_fingerprint(&super::snapshot(git)?){return Err(failure("暂停提交或本地改动已变化，请重新审阅"));}
 if message.trim().is_empty()||message.len()>64*1024||message.contains('\0'){return Err(failure("提交消息为空或超过限制"));}
 git.run(&["commit","--amend","--file=-"],message.as_bytes(),None)?;
 super::updated(git,"已修改暂停提交；可继续编辑，或选择继续变基。",None)
}

/// Exact first-parent membership excludes unsupported merge replay and detached/unrelated targets.
fn members(git:&Git,base:Option<&str>,head:&str)->Result<Vec<String>,Failure>{
 let range=base.map(|base|format!("{base}..{head}")).unwrap_or_else(||head.into());
 let lines=git.text(&["rev-list","--reverse","--topo-order","--parents","--max-count=1025",&range,"--"])?;
 let mut ids=vec![];for line in lines.lines(){let fields=line.split_whitespace().collect::<Vec<_>>();if fields.len()>2{return Err(failure("当前计划包含合并提交，不能以线性历史改写；请选择合并后的普通提交"));}if let Some(id)=fields.first(){ids.push((*id).into());}}
 if ids.is_empty()||ids.len()>1024{return Err(failure("变基计划须包含 1 至 1024 个提交，请缩小范围"));}Ok(ids)
}
pub(super) fn prepare(git:&Git,commits:Vec<String>,action:&str)->Result<Reply,Failure>{
 if commits.is_empty()||commits.len()>1024{return Err(failure("请选择要改写的提交"));}
 let head=git.commit("HEAD")?;let branch=git.text(&["symbolic-ref","--quiet","HEAD"]).map_err(|_|failure("历史改写需要当前本地分支"))?;
 let selected=commits.iter().map(|id|git.commit(id)).collect::<Result<BTreeSet<_>,_>>()?;
 for id in &selected{git.run(&["merge-base","--is-ancestor",id,&head],&[],None).map_err(|_|failure("选择包含当前分支以外的提交"))?;}
 let order=git.ordered_ids(&selected.iter().cloned().collect::<Vec<_>>())?;let oldest=order.last().ok_or_else(||failure("缺少所选提交"))?;
 let parents=git.text(&["show","-s","--format=%P",oldest])?;if parents.split_whitespace().count()>1{return Err(failure("不能从合并提交开始线性改写计划"));}
 let base=parents.split_whitespace().next().map(str::to_owned);let ids=members(git,base.as_deref(),&head)?;
 super::reset::protect_range(git,base.as_deref(),&head)?;
 let mut entries=Vec::with_capacity(ids.len());for oid in ids{let message=git.text(&["show","-s","--format=%B",&oid])?;entries.push(RewriteEntry{oid,action:"pick".into(),message});}
 match action{
  "interactive"=>{},
  "edit-message"=>{if selected.len()!=1{return Err(failure("编辑消息需要选择一个提交"));}for entry in &mut entries{if selected.contains(&entry.oid){entry.action="reword".into();}}},
  "drop"=>{for entry in &mut entries{if selected.contains(&entry.oid){entry.action="drop".into();}}},
  "squash-commits"=>{
   if selected.len()<2{return Err(failure("压缩需要至少两个提交"));}
   let message=entries.iter().filter(|entry|selected.contains(&entry.oid)).map(|entry|entry.message.as_str()).collect::<Vec<_>>().join("\n\n");
   let (mut group,rest):(Vec<_>,Vec<_>)=entries.into_iter().partition(|entry|selected.contains(&entry.oid));
   group[0].action="reword".into();group[0].message=message;for entry in &mut group[1..]{entry.action="fixup".into();}group.extend(rest);entries=group;
  },
  _=>return Err(failure("未知的历史改写入口")),
 }
 let plan=RewritePlan{head,branch,base,entries};validate(git,&plan)?;Ok(Reply::RewritePlan{plan})
}
pub(super) fn validate(git:&Git,plan:&RewritePlan)->Result<(),Failure>{
 if git.commit("HEAD")?!=plan.head||git.text(&["symbolic-ref","--quiet","HEAD"])?!=plan.branch{return Err(failure("当前分支或 HEAD 已变化，请重新生成改写计划"));}
 if let Some(base)=&plan.base{git.run(&["merge-base","--is-ancestor",base,&plan.head],&[],None)?;}
 let actual=members(git,plan.base.as_deref(),&plan.head)?.into_iter().collect::<BTreeSet<_>>();let given=plan.entries.iter().map(|entry|entry.oid.clone()).collect::<BTreeSet<_>>();
 if actual!=given||given.len()!=plan.entries.len(){return Err(failure("改写计划的提交集合已变化；删除提交必须使用 drop 动作"));}
 let mut prior=false;for entry in &plan.entries{
  if !matches!(entry.action.as_str(),"pick"|"reword"|"edit"|"drop"|"squash"|"fixup"){return Err(failure("计划包含不支持的动作"));}
  if entry.message.trim().is_empty()||entry.message.contains('\0')||entry.message.len()>64*1024{return Err(failure("提交消息不能为空或超过 64 KiB"));}
  if matches!(entry.action.as_str(),"squash"|"fixup")&&!prior{return Err(failure("第一个保留提交不能使用 squash 或 fixup"));}
  prior|=entry.action!="drop";
 }
 if !prior{return Err(failure("计划至少需要保留一个提交"));}
 if serde_json::to_vec(plan).map_err(|e|failure(e.to_string()))?.len()>200*1024{return Err(failure("改写计划超过传输容量，请缩小范围"));}
 super::reset::protect_range(git,plan.base.as_deref(),&plan.head)
}
pub(super) fn execute(git:&Git,plan:RewritePlan)->Result<Reply,Failure>{
 validate(git,&plan)?;
 if !git.text(&["status","--porcelain=v1","--untracked-files=no"])?.is_empty(){return Ok(Reply::Blocked{operation:Box::new(Operation::Rewrite{plan}),paths:vec![],untracked:false,force_allowed:false});}
 let mut record=workflow::prepare(git,"rebase",plan.base.as_deref().unwrap_or("root"))?;
 record.commits=plan.entries.iter().map(|entry|entry.oid.clone()).collect();record.interactive=true;
 let path=git_path(git,"nanobug-rewrite.json")?;let mut tmp=tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|e|failure(e.to_string()))?;
 serde_json::to_writer(tmp.as_file_mut(),&plan).map_err(|e|failure(e.to_string()))?;tmp.as_file().sync_all().map_err(|e|failure(e.to_string()))?;tmp.persist(&path).map_err(|e|failure(e.to_string()))?;workflow::save(git,&record)?;
 let mut args=vec!["rebase","-i","--no-autostash","--reapply-cherry-picks","--keep-empty","--empty=stop"];
 if let Some(base)=&plan.base{args.push(base);}else{args.push("--root");}
 let result=git.run_with_env(&args,&[],&environment(git)?);workflow::conclude(git,&record,result)
}

/// A completed linear plan has one output per pick/reword/edit group. Preserve every
/// squash/fixup member's identity without extra Git processes per commit. If an external
/// edit split or skipped commits, fail closed instead of guessing a positional mapping.
pub(super) fn completed_mapping(git: &Git, record: &workflow::Record) -> std::collections::BTreeMap<String, String> {
    let read = || -> Result<_, Failure> {
        if !record.interactive { return Ok(Default::default()); }
        let bytes = fs::read(git_path(git, "nanobug-rewrite.json")?).map_err(|error|failure(error.to_string()))?;
        if bytes.len() > 200 * 1024 { return Ok(Default::default()); }
        let plan: RewritePlan = serde_json::from_slice(&bytes).map_err(|error|failure(error.to_string()))?;
        let head = git.commit("HEAD")?;
        if plan.head != record.head || head == plan.head { return Ok(Default::default()); }
        let mut groups: Vec<Vec<String>> = Vec::new();
        for entry in &plan.entries {
            match entry.action.as_str() {
                "pick" | "reword" | "edit" => groups.push(vec![entry.oid.clone()]),
                "squash" | "fixup" => {
                    let Some(group) = groups.last_mut() else { return Ok(Default::default()); };
                    group.push(entry.oid.clone());
                }
                "drop" => {},
                _ => return Ok(Default::default()),
            }
        }
        let range = plan.base.as_ref().map_or(head.clone(), |base|format!("{base}..{head}"));
        let outputs = git.text(&["rev-list", "--reverse", "--topo-order", "--parents", "--max-count=1025", &range, "--"])?;
        let rows = outputs.lines().map(|line|line.split_whitespace().collect::<Vec<_>>()).collect::<Vec<_>>();
        if rows.len() != groups.len() { return Ok(Default::default()); }
        let mut parent = plan.base.as_deref();
        let mut mapping = std::collections::BTreeMap::new();
        for (row, group) in rows.iter().zip(groups) {
            if row.len() != 1 + usize::from(parent.is_some()) || row.get(1).copied() != parent { return Ok(Default::default()); }
            for oid in group { mapping.insert(oid, row[0].to_owned()); }
            parent = Some(row[0]);
        }
        Ok(mapping)
    };
    read().unwrap_or_default()
}
/// The helper path and plan are shell-quoted solely for Git's documented editor invocation.
pub(super) fn environment(git:&Git)->Result<Vec<(&'static str,String)>,Failure>{
 let exe=std::env::current_exe().map_err(|e|failure(e.to_string()))?;let plan=git_path(git,"nanobug-rewrite.json")?;
 let quote=|path:&Path|format!("'{}'",path.to_string_lossy().replace('\\',"/").replace('\'',"'\\''"));
 Ok(vec![("GIT_SEQUENCE_EDITOR",format!("{} --sequence-editor {}",quote(&exe),quote(&plan))),("GIT_EDITOR",format!("{} --message-editor {}",quote(&exe),quote(&plan)))])
}
/// Git alone calls these bounded editor modes; never execute user-provided todo commands.
pub fn editor(args:&[String])->Result<(),String>{
 if args.len()!=3||!matches!(args[0].as_str(),"--sequence-editor"|"--message-editor"){return Err("invalid editor arguments".into());}
 let path=Path::new(&args[1]).canonicalize().map_err(|e|e.to_string())?;let root=path.parent().ok_or("missing Git directory")?;
 if path.file_name().and_then(|n|n.to_str())!=Some("nanobug-rewrite.json"){return Err("invalid plan path".into());}
 let target=Path::new(&args[2]).canonicalize().map_err(|e|e.to_string())?;
 let allowed=if args[0]=="--sequence-editor"{root.join("rebase-merge/git-rebase-todo")}else{root.join("COMMIT_EDITMSG")};
 if target!=allowed.canonicalize().map_err(|e|e.to_string())?{return Err("editor target is outside the active rebase".into());}
 let bytes=fs::read(&path).map_err(|e|e.to_string())?;if bytes.len()>200*1024{return Err("plan too large".into());}let plan:RewritePlan=serde_json::from_slice(&bytes).map_err(|e|e.to_string())?;
 let text=if args[0]=="--sequence-editor"{
  let mut todo=String::new();for entry in &plan.entries{if !matches!(entry.action.as_str(),"pick"|"reword"|"edit"|"drop"|"squash"|"fixup")||!entry.oid.bytes().all(|b|b.is_ascii_hexdigit())||!matches!(entry.oid.len(),40|64){return Err("invalid todo entry".into());}todo.push_str(&format!("{} {}\n",entry.action,entry.oid));}todo
 }else{
  let done=fs::read_to_string(root.join("rebase-merge/done")).map_err(|e|e.to_string())?;
  let applied=done.lines().filter_map(|line|line.split_whitespace().nth(1)).filter_map(|id|plan.entries.iter().find(|e|e.oid.starts_with(id))).collect::<Vec<_>>();
  let Some(last)=applied.last()else{return Err("no current rebase entry".into());};
  if last.action=="reword"{last.message.clone()}else if last.action=="squash"{
   let start=applied.iter().rposition(|e|matches!(e.action.as_str(),"pick"|"reword"|"edit")).unwrap_or(0);
   applied[start..].iter().filter(|e|!matches!(e.action.as_str(),"fixup"|"drop")).map(|e|e.message.as_str()).collect::<Vec<_>>().join("\n\n")
  }else{return Ok(());}
 };
 fs::write(target,text).map_err(|e|e.to_string())
}
