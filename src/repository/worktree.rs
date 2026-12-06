//! Reviewed worktree creation uses the common repository lock and never removes failed destinations.
use super::{Git,failure};
use crate::protocol::{Failure,Operation,OperationChoice,Reply};
use std::{fs,path::{Path,Component}};
pub(super) fn dispatch(git:&Git,operation:Operation)->Result<Reply,Failure>{
 let execute=matches!(operation,Operation::CreateWorktree{..});
 let (source,branch,create,parent,name,force,upstream)=match operation{Operation::PrepareWorktree{source,branch,create,parent,name,force,upstream}|Operation::CreateWorktree{source,branch,create,parent,name,force,upstream}=>(source,branch,create,parent,name,force,upstream),_=>return Err(failure("不是工作树操作"))};
 let source=git.commit(&source)?;git.run(&["check-ref-format","--branch",&branch],&[],None)?;
 let parent=Path::new(&parent).canonicalize().map_err(|e|failure(format!("父目录不可用：{e}")))?;
 if !parent.is_dir()||name.is_empty()||Path::new(&name).components().count()!=1||!matches!(Path::new(&name).components().next(),Some(Component::Normal(_)))||name.contains(['\\','/']){return Err(failure("请选择已有父目录并输入单层项目名称"));}
 let target=parent.join(&name);
 if target.exists()&&(!target.is_dir()||fs::read_dir(&target).map_err(|e|failure(e.to_string()))?.next().is_some()){return Err(failure("目标目录已存在且非空；未覆盖任何内容"));}
 if fs::symlink_metadata(&target).is_ok_and(|m|m.file_type().is_symlink()){return Err(failure("工作树目标不能是符号链接"));}
 let reference=format!("refs/heads/{branch}");let existing=git.commit(&reference).ok();
 if create&&existing.is_some(){return Err(failure("新分支名称已存在"));}
 if !create&&existing.as_deref()!=Some(source.as_str()){return Err(failure("已有分支已移动或与固定来源不同，请重新选择分支"));}
 if let Some(upstream)=&upstream{if !upstream.starts_with("refs/remotes/")||git.commit(upstream)?!=source{return Err(failure("跟踪来源已变化，请重新选择"));}}
 let occupied=git.text(&["worktree","list","--porcelain","-z"])?.split('\0').any(|line|line==format!("branch {reference}"));
 let plain=|path:&Path|{let text=path.to_string_lossy();if let Some(unc)=text.strip_prefix("\\\\?\\UNC\\"){format!("\\\\{unc}")}else{text.strip_prefix("\\\\?\\").unwrap_or(&text).to_string()}};
 let parent=plain(&parent);
 if occupied&&!force{
  if execute{return Err(failure("分支已被另一工作树占用，需要重新确认 Create Anyway"));}
  return Ok(Reply::Choices{title:"分支已在另一工作树签出；共同使用分支不会同步文件".into(),choices:vec![OperationChoice{label:"仍然创建（Create Anyway，共享分支引用）".into(),operation:Operation::PrepareWorktree{source:source.clone(),branch:branch.clone(),create:false,parent:parent.clone(),name:name.clone(),force:true,upstream:upstream.clone()}},OperationChoice{label:"创建独立的新分支".into(),operation:Operation::PrepareWorktree{source,branch:format!("{branch}-worktree"),create:true,parent,name,force:false,upstream:None}}]});
 }
 if !execute{return Ok(Reply::Review{title:"创建并打开工作树".into(),lines:vec![format!("来源：{source}"),format!("{}：{branch}",if create{"新分支"}else{"已有分支"}),format!("完整路径：{}",target.display()),if force{"明确允许同一分支被多个工作树签出；文件各自独立。"}else{"保留原项目 Tab，完成后打开新项目 Tab。"}.into()],operation:Box::new(Operation::CreateWorktree{source,branch,create,parent,name,force,upstream})});}
 let path=plain(&target);let mut args=vec!["worktree","add"];
 if force{args.push("--force");}if create{args.extend(["-b",&branch]);}args.extend(["--",&path,if create{&source}else{&branch}]);git.run(&args,&[],None)?;
 let mut message="工作树已创建".to_string();
 if let Some(upstream)=upstream{if let Err(error)=git.run(&["-C",&path,"branch","--set-upstream-to",&upstream,&branch],&[],None){message.push_str(&format!("；设置跟踪关系失败，请手动重试：{} {}",error.message,error.stderr));}}
 Ok(Reply::WorktreeCreated{path,message})
}
