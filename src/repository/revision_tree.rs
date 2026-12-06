//! Immutable object browsing is bounded and never follows filesystem symlinks.
use super::{Git,failure};
use crate::protocol::{Failure,Reply,TreeEntry};
use std::path::{Path,Component};

/// Paths select tree objects rather than OS files; reject traversal before constructing a tree spec.
fn path(value:&str)->Result<(),Failure>{
    if value.len()>32768 || Path::new(value).components().any(|part|!matches!(part,Component::Normal(_))){return Err(failure("无效的修订路径"));}
    Ok(())
}

pub(super) fn directory(git:&Git,revision:&str,directory:&str,skip:usize)->Result<Reply,Failure>{
    path(directory)?;let revision=git.commit(revision)?;
    let object=if directory.is_empty(){revision.clone()}else{format!("{revision}:{directory}")};
    let output=git.text(&["ls-tree","-z",&object])?;
    let mut entries=Vec::new();
    for record in output.split('\0').filter(|record|!record.is_empty()).skip(skip).take(513){
        let (metadata,name)=record.split_once('\t').ok_or_else(||failure("无效的 Git 树条目"))?;
        let mut fields=metadata.split_whitespace();
        let mode=fields.next().unwrap_or("");let kind=fields.next().unwrap_or("");let oid=fields.next().unwrap_or("");
        entries.push(TreeEntry{path:if directory.is_empty(){name.into()}else{format!("{directory}/{name}")},mode:mode.into(),kind:kind.into(),oid:oid.into()});
    }
    let more=entries.len()>512;entries.truncate(512);
    Ok(Reply::RevisionTree{revision,path:directory.into(),entries,more})
}

pub(super) fn blob(git:&Git,revision:&str,file:&str)->Result<Reply,Failure>{
    path(file)?;if file.is_empty(){return Err(failure("请选择修订中的文件"));}
    let revision=git.commit(revision)?;
    let object=format!("{revision}:{file}");
    let size=git.text(&["cat-file","-s",&object])?.parse::<usize>().map_err(|_|failure("无效的对象大小"))?;
    if size>1024*1024{return Err(failure("历史对象超过 1 MiB 预览上限，未截断内容"));}
    let text=super::diff::tree(git,&revision,file)?;
    if !text.exists{return Err(failure("修订中不存在此文件"));}
    Ok(Reply::RevisionBlob{revision,path:file.into(),mode:text.mode,text:text.text,binary:text.binary})
}
