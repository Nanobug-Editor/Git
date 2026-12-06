//! Prepare exact bytes for the editor's existing confirmed file transaction; no filesystem writes here.
use super::*;
use crate::protocol::DiffSource;
use sha2::{Digest,Sha256};

pub(super) fn prepare(git:&Git,source:DiffSource,path:&str,version:&str,delete:bool)->Result<Reply,Failure>{
    if !matches!(source,DiffSource::Unstaged|DiffSource::Local{..}){return Err(failure("文件操作只允许写入本地工作区"));}
    let current=diff::read(git,source,path)?;
    if current.version!=version{return Err(failure("文件版本已变化，请重新比较"));}
    if !matches!(current.old.mode.as_str(),"100644"|"100755") || !matches!(current.new.mode.as_str(),"100644"|"100755") {
        return Err(failure("链接和特殊文件仅支持只读查看"));
    }
    let full=diff::checked_path(git,path)?;
    let expected=if current.new.exists {Some(format!("{:x}",Sha256::digest(std::fs::read(&full).map_err(|error|failure(error.to_string()))?)))}else{None};
    if delete && expected.is_none(){return Err(failure("本地文件不存在"));}
    if !delete && !current.old.exists{return Err(failure("源版本不存在，不能创建空文件代替它"));}
    let contents=if delete{None}else{Some(current.old.binary.unwrap_or_else(||current.old.text.into_bytes()))};
    Ok(Reply::FilePlan{file_operation:nanobug_plugin_sdk::FileOperation::SetContents{path:path.into(),expected_sha256:expected,contents,executable:current.old.mode=="100755"}})
}
