//! Git's patch/index adapter for the shared durable shelf store; no stash commands or stash refs.
use super::{Git,common_directory,failure};
use crate::protocol::{Failure,Operation,Preservation};
use nanobug_change_store::{Bundle,Store};
use std::{collections::BTreeMap,path::PathBuf};

fn store(git:&Git)->Result<Store,Failure>{Ok(Store::new(PathBuf::from(common_directory(git)?).join("nanobug/shelves")))}
fn error(error:impl std::fmt::Display)->Failure{failure(format!("Shelf：{error}"))}

/// Persist both full worktree and index deltas before clearing any tracked file.
pub(super) fn prepare(git:&Git,record:&Preservation,operation:&Operation)->Result<bool,Failure>{
    let untracked=git.text(&["ls-files","--others","--exclude-standard","-z"])?;
    if !untracked.is_empty(){
        let reference=match operation{Operation::Checkout{branch}=>branch.as_str(),Operation::CheckoutRemote{reference,..}|Operation::CheckoutRebase{reference,..}|Operation::StartMerge{reference,..}|Operation::Rebase{reference}=>reference.as_str(),Operation::CheckoutRevision{revision}=>revision.as_str(),_=>"HEAD"};
        let target=git.commit(reference)?;
        let names=git.text(&["ls-tree","-r","--name-only","-z",&target])?;
        let tracked=git.text(&["ls-files","-z"])?;
        let collision=untracked.split('\0').filter(|path|!path.is_empty()).find(|path| {
            names.split('\0').chain(tracked.split('\0')).any(|tracked|
                !tracked.is_empty() && (*path==tracked||path.starts_with(&format!("{tracked}/"))||tracked.starts_with(&format!("{path}/"))))
        });
        if let Some(path)=collision {
            return Err(error(format!("未跟踪文件 {path} 不属于 Shelf 且会被覆盖；请选择 Stash 或先移动文件")));
        }
    }
    let worktree=git.run(&["diff","--binary","--full-index","--no-ext-diff","HEAD","--"],&[],None)?;
    let index=git.run(&["diff","--cached","--binary","--full-index","--no-ext-diff","HEAD","--"],&[],None)?;
    if worktree.is_empty()&&index.is_empty(){return Ok(false);}
    let metadata=Bundle{scope:record.root.clone(),operation:record.operation.clone(),source:record.head.clone(),created_unix_ms:record.created_unix_ms,files:record.files.clone(),blobs:BTreeMap::new()};
    let store=store(git)?;
    let bundle=store.create(&record.id,metadata,BTreeMap::from([("worktree".into(),worktree),("index".into(),index)])).map_err(error)?;
    if git.run(&["diff","--binary","--full-index","--no-ext-diff","HEAD","--"],&[],None)?!=store.bytes(&bundle,"worktree").map_err(error)?
        ||git.run(&["diff","--cached","--binary","--full-index","--no-ext-diff","HEAD","--"],&[],None)?!=store.bytes(&bundle,"index").map_err(error)?{
        return Err(error("保存期间工作区或暂存区再次变化；未清理本地文件"));
    }
    // Keep original blobs reachable so --3way still has its real base after GC.
    git.text(&["update-ref",&format!("refs/nanobug/shelves/{}",record.id),&record.head])?;
    git.text(&["restore","--source=HEAD","--staged","--worktree","--",":/"])?;
    Ok(true)
}

/// Reapply against the checked-out tree; conflicting patches keep both the shelf and real index stages.
pub(super) fn apply(git:&Git,record:&Preservation,restore_index:bool)->Result<(),Failure>{
    let store=store(git)?;let bundle=store.read(&record.id).map_err(error)?;
    if PathBuf::from(&bundle.scope).canonicalize().ok()!=git.root().canonicalize().ok(){return Err(error("仓库身份不匹配"));}
    let worktree=store.bytes(&bundle,"worktree").map_err(error)?;let index=store.bytes(&bundle,"index").map_err(error)?;
    let before_index=git.text(&["write-tree"])?;
    if !worktree.is_empty(){git.run(&["apply","--3way","--binary","--whitespace=nowarn","-"],&worktree,None)?;}
    // --3way stages its worktree patch. Restore the pre-apply index, including staging
    // recovered by a newer shelf, then add only this record's original staged changes.
    git.text(&["read-tree",&before_index])?;
    if restore_index&&!index.is_empty(){git.run(&["apply","--cached","--3way","--binary","--whitespace=nowarn","-"],&index,None)?;}
    Ok(())
}

pub(super) fn retire(git:&Git,record:&Preservation)->Result<(),Failure>{
    // Completed bundles remain immutable recovery evidence; only their temporary Git reachability retires.
    git.text(&["update-ref","-d",&format!("refs/nanobug/shelves/{}",record.id),&record.head])?;Ok(())
}
