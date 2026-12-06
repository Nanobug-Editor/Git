//! Commit only explicit selections, then preserve remaining changes while replaying into the target.
use super::{Git,commit,commit::git_path,failure,rewrite,preservation,updated};
use crate::protocol::{Failure,Operation,Reply,RewritePlan,RewriteEntry,Selection};
use serde::{Deserialize,Serialize};
use std::fs;

/// Retain the created commit separately from rebase ownership, so retry never commits it twice.
#[derive(Serialize,Deserialize)]
struct Record{original_head:String,created:Option<String>,strategy:String,plan:RewritePlan,completed:bool}
fn save(git:&Git,record:&Record)->Result<(),Failure>{let path=git_path(git,"nanobug-fixup.json")?;let mut tmp=tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|e|failure(e.to_string()))?;serde_json::to_writer(tmp.as_file_mut(),record).map_err(|e|failure(e.to_string()))?;tmp.as_file().sync_all().map_err(|e|failure(e.to_string()))?;tmp.persist(path).map_err(|e|failure(e.to_string()))?;Ok(())}
pub(super) fn prepare(git:&Git,target:&str,selections:Vec<Selection>,message:String,squash:bool,strategy:String)->Result<Reply,Failure>{
 if selections.is_empty(){return Err(failure("请先在待提交改动中勾选文件或改动行"));}
 if !matches!(strategy.as_str(),"stash"|"shelve"){return Err(failure("未知的本地改动保留策略"));}
 if squash&&message.trim().is_empty(){return Err(failure("Squash Into 需要填写补入说明"));}
 for selection in &selections{super::pending::check(git,&selection.path,&selection.version)?;}
 let Reply::RewritePlan{mut plan}=rewrite::prepare(git,vec![target.into()],"interactive")?else{unreachable!()};
 let lines=vec![format!("目标：{}",plan.entries[0].oid),format!("选择：{} 个文件/改动范围；未选变化用 {} 保留并恢复",selections.len(),strategy),if squash{format!("合并消息：\n{}\n\n{message}",plan.entries[0].message)}else{"保留目标提交的原消息".into()},"先创建所选改动提交，再执行变基；中止变基会保留这个新提交。".into()];
 if squash{plan.entries[0].message.push_str(&format!("\n\n{message}"));}
 Ok(Reply::Review{title:if squash{"Squash Into"}else{"Fixup"}.into(),lines,operation:Box::new(Operation::Fixup{plan,selections,message,squash,strategy})})
}
pub(super) fn execute(git:&Git,mut plan:RewritePlan,selections:Vec<Selection>,_message:String,squash:bool,strategy:String)->Result<Reply,Failure>{
 rewrite::validate(git,&plan)?;
 if super::workflow::running(git).is_some()||super::merge::in_progress(git){return Err(failure("先完成当前 Git 操作"));}
 if !preservation::list(git)?.is_empty(){return Err(failure("先处理现有本地改动恢复记录"));}
 if !matches!(strategy.as_str(),"stash"|"shelve"){return Err(failure("未知的保留策略"));}
 let mut record=Record{original_head:plan.head.clone(),created:None,strategy,plan:plan.clone(),completed:false};save(git,&record)?;
 let temporary_message=format!("fixup! {}",plan.entries[0].message.lines().next().unwrap_or(""));
 let committed=commit::commit(git,&temporary_message,&selections,Some(&plan.head))?;
 let created=match &committed{Reply::Updated{commit:Some(oid),recovery_required:false,..}|Reply::Completed{commit:Some(oid),recovery_required:false,..}=>oid.clone(),_=>return Ok(committed)};
 plan.head=created.clone();if squash{plan.entries[0].action="reword".into();}
 plan.entries.insert(1,RewriteEntry{oid:created.clone(),action:"fixup".into(),message:temporary_message});record.created=Some(created.clone());record.plan=plan;
 if let Err(error)=save(git,&record){return updated(git,format!("所选改动已创建提交 {created}，但保存变基计划失败：{}；未自动开始或重复提交",error.message),Some(created));}
 let result=run(git,&mut record);match result{
  Ok(Reply::Updated{snapshot,message,recovery_required,rewritten,..})=>Ok(Reply::Updated{snapshot,message,commit:Some(created),recovery_required,rewritten}),
  Ok(other)=>Ok(other),
  Err(error)=>updated(git,format!("所选改动已创建提交 {created}，变基未完成：{} {}。可从菜单恢复补入变基。",error.message,error.stderr),Some(created)),
 }
}
fn run(git:&Git,record:&mut Record)->Result<Reply,Failure>{
 let result=preservation::smart(git,Operation::Rewrite{plan:record.plan.clone()},&record.strategy,false)?;
 if !super::merge::in_progress(git)&&git.commit("HEAD")?!=record.plan.head{record.completed=true;save(git,record)?;}
 Ok(result)
}
pub(super) fn resume(git:&Git)->Result<Reply,Failure>{
 let bytes=fs::read(git_path(git,"nanobug-fixup.json")?).map_err(|e|failure(e.to_string()))?;if bytes.len()>240*1024{return Err(failure("补入计划超出容量"));}
 let mut record:Record=serde_json::from_slice(&bytes).map_err(|e|failure(e.to_string()))?;
 if record.completed||record.created.is_none(){return Err(failure("没有可自动恢复的已创建补入提交；请检查当前 HEAD 和恢复记录"));}
 if super::merge::in_progress(git){return Err(failure("变基已启动，请使用冲突流程继续或中止"));}
 rewrite::validate(git,&record.plan)?;run(git,&mut record)
}
