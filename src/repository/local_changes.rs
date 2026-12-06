//! Undo Commit adapts Git's soft reset to the shared durable local change catalog.
use super::{Git,commit::git_path,failure,reset,snapshot,workflow};
use crate::protocol::{Failure,LocalChangeSet,Reply};
use nanobug_change_store::{change_sets::Catalog,Bundle,Store};
use std::{collections::BTreeMap,time::{SystemTime,UNIX_EPOCH}};

fn catalog(git:&Git)->Result<Catalog,Failure>{Catalog::read(&git_path(git,"nanobug-change-sets.json")?).map_err(|error|failure(error.to_string()))}
fn save(git:&Git,book:&Catalog)->Result<(),Failure>{book.save(&git_path(git,"nanobug-change-sets.json")?).map_err(|error|failure(error.to_string()))}
pub(super) fn read(git:&Git)->Result<(Vec<LocalChangeSet>,Option<String>),Failure>{
    let book=catalog(git)?;
    Ok((book.sets.into_iter().map(|set|LocalChangeSet{id:set.id,name:set.name,message:set.message,files:set.files.into_iter().collect(),source:set.source,state:set.state}).collect(),book.active))
}

pub(super) fn undo(git:&Git,commit:&str,name:&str,previous_draft:&str)->Result<Reply,Failure>{
    let commit=git.commit(commit)?;
    if git.commit("HEAD")?!=commit{return Err(failure("只能撤消当前分支的末次提交"));}
    git.text(&["symbolic-ref","--quiet","HEAD"]).map_err(|_|failure("撤消提交需要本地分支"))?;
    reset::protect(git,&[commit.clone()])?;
    let parent=git.commit(&format!("{commit}^1")).map_err(|_|failure("根提交没有可撤消到的父提交"))?;
    let message=git.text(&["show","-s","--format=%B",&commit])?;
    let files=git.text(&["diff-tree","--no-commit-id","--name-only","-r","-z",&parent,&commit])?.split('\0').filter(|path|!path.is_empty()).map(str::to_owned).collect();
    let record=workflow::prepare(git,"undo",&parent)?;
    let mut book=catalog(git)?;
    if let Some(active)=&book.active && let Some(set)=book.sets.iter_mut().find(|set|&set.id==active){set.message=previous_draft.into();}
    else if !previous_draft.is_empty(){book.assign("默认改动集",previous_draft,Default::default(),&commit).map_err(|error|failure(error.to_string()))?;}
    let id=book.assign(name,&message,files,&commit).map_err(|error|failure(error.to_string()))?;
    // Preserve previous draft before any ref mutation; the host replaces it only at its exact revision.
    let stamp=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    Store::new(git_path(git,"nanobug-drafts")?).create(&format!("{stamp}-{}",std::process::id()),Bundle{scope:git.root().to_string_lossy().into(),operation:"undo_commit".into(),source:commit,created_unix_ms:stamp,files:vec![],blobs:BTreeMap::new()},BTreeMap::from([("previous".into(),previous_draft.as_bytes().to_vec())])).map_err(|error|failure(error.to_string()))?;
    save(git,&book)?;
    git.run(&["reset","--soft",&parent,"--"],&[],None)?;
    if let Some(set)=book.sets.iter_mut().find(|set|set.id==id){set.state="applied".into();}
    // Git has already changed; a catalog publication failure must report the retained recovery ref.
    save(git,&book).map_err(|error|failure(format!("撤消已执行，分组记录待恢复：{}；{}",error.message,record.backup)))?;
    Ok(Reply::LocalChanges{snapshot:snapshot(git)?,draft:message})
}

pub(super) fn select(git:&Git,id:&str,previous_draft:&str)->Result<Reply,Failure>{
    let mut book=catalog(git)?;
    if let Some(active)=&book.active && let Some(set)=book.sets.iter_mut().find(|set|&set.id==active){set.message=previous_draft.into();}
    let message=book.sets.iter().find(|set|set.id==id).ok_or_else(||failure("改动集已不存在"))?.message.clone();
    book.active=Some(id.into());save(git,&book)?;
    Ok(Reply::LocalChanges{snapshot:snapshot(git)?,draft:message})
}
