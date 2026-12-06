//! IDEA-style change aggregation: chain each earliest before to its latest selected after.
use super::{Git,failure};
use crate::protocol::{Failure,Reply};
use std::{path::{Path,Component},io::Write};

#[derive(Clone)]
struct Version {path:String,mode:String,oid:String}
struct Change {before:Option<Version>,after:Option<Version>}

/// Selection order is the visible newest-first log order; gaps are intentionally compounded.
pub(super) fn export(git:&Git,commits:&[String],base:&str,reverse:bool,encoding:&str,destination:Option<&str>,overwrite:bool)->Result<Reply,Failure>{
    if commits.is_empty()||commits.len()>1000{return Err(failure("请选择 1 至 1000 个提交"));}
    if !matches!(encoding,"UTF-8"|"UTF-16LE"|"UTF-16BE"){return Err(failure("不支持的补丁编码"));}
    let base=base.trim_matches('/');
    if Path::new(base).components().any(|part|!matches!(part,Component::Normal(_)))||base.contains('\\'){return Err(failure("补丁基准目录必须是仓库内的相对目录"));}
    let mut changes:Vec<Change>=Vec::new();
    for revision in commits.iter().rev(){
        let oid=git.commit(revision)?;
        let raw=git.text(&["diff-tree","--root","--diff-merges=first-parent","--no-commit-id","--raw","-r","-z","-M","--no-abbrev",&oid])?;
        let mut fields=raw.split('\0').filter(|part|!part.is_empty());
        while let Some(header)=fields.next(){
            let columns:Vec<_>=header.trim_start_matches(':').split_whitespace().collect();
            if columns.len()!=5{return Err(failure("补丁文件状态无效"));}
            let before_path=fields.next().ok_or_else(||failure("补丁路径缺失"))?;
            let after_path=if columns[4].starts_with(['R','C']){fields.next().ok_or_else(||failure("补丁重命名路径缺失"))?}else{before_path};
            let before=(columns[0]!="000000").then(||Version{path:before_path.into(),mode:columns[0].into(),oid:columns[2].into()});
            let after=(columns[1]!="000000").then(||Version{path:after_path.into(),mode:columns[1].into(),oid:columns[3].into()});
            let old=before.as_ref().and_then(|before|changes.iter().position(|change|change.after.as_ref().is_some_and(|after|after.path==before.path)));
            let before=if let Some(index)=old{changes.remove(index).before}else{before};
            if before.is_some()||after.is_some(){changes.push(Change{before,after});}
            if changes.len()>100_000{return Err(failure("补丁文件数量超限"));}
        }
    }
    let temporary=tempfile::tempdir().map_err(|error|failure(error.to_string()))?;
    let old=tree(git,&temporary.path().join("old-index"),changes.iter().filter_map(|change|change.before.as_ref()))?;
    let new=tree(git,&temporary.path().join("new-index"),changes.iter().filter_map(|change|change.after.as_ref()))?;
    let relative=format!("--relative={base}");
    let (old,new)=if reverse{(new,old)}else{(old,new)};
    let text=String::from_utf8(git.run(&["diff","--binary","--full-index","--no-ext-diff","--no-textconv","-M",&relative,&old,&new,"--"],&[],None)?).map_err(|_|failure("补丁不是 UTF-8"))?;
    if let Some(destination)=destination {
        let target=Path::new(destination);
        if !target.is_absolute(){return Err(failure("补丁目标必须为绝对路径"));}
        let parent=target.parent().ok_or_else(||failure("补丁目标目录不存在"))?.canonicalize().map_err(|error|failure(error.to_string()))?;
        let common=std::path::PathBuf::from(git.text(&["rev-parse","--path-format=absolute","--git-common-dir"])?).canonicalize().map_err(|error|failure(error.to_string()))?;
        if parent.starts_with(&common)||target.symlink_metadata().is_ok_and(|metadata|metadata.file_type().is_symlink()){return Err(failure("不能写入 Git 元数据或符号链接"));}
        let bytes=encode(&text,encoding);
        let mut staged=tempfile::NamedTempFile::new_in(&parent).map_err(|error|failure(error.to_string()))?;
        staged.write_all(&bytes).and_then(|_|staged.as_file().sync_all()).map_err(|error|failure(error.to_string()))?;
        if overwrite {staged.persist(target)}else{staged.persist_noclobber(target)}.map_err(|error|failure(format!("补丁未写入（覆盖须明确勾选）：{error}")))?;
        Ok(Reply::Patch{text:String::new()})
    }else{Ok(Reply::Patch{text})}
}

fn tree<'a>(git:&Git,index:&Path,versions:impl Iterator<Item=&'a Version>)->Result<String,Failure>{
    git.run(&["read-tree","--empty"],&[],Some(index))?;
    let mut entries=String::new();
    for version in versions {entries.push_str(&format!("{} {}\t{}\0",version.mode,version.oid,version.path));}
    git.run(&["update-index","-z","--index-info"],entries.as_bytes(),Some(index))?;
    String::from_utf8(git.run(&["write-tree"],&[],Some(index))?).map(|oid|oid.trim().into()).map_err(|_|failure("无效树对象"))
}

fn encode(text:&str,encoding:&str)->Vec<u8>{
    match encoding {
        "UTF-16LE"=>[vec![0xff,0xfe],text.encode_utf16().flat_map(u16::to_le_bytes).collect()].concat(),
        "UTF-16BE"=>[vec![0xfe,0xff],text.encode_utf16().flat_map(u16::to_be_bytes).collect()].concat(),
        _=>text.as_bytes().to_vec(),
    }
}
