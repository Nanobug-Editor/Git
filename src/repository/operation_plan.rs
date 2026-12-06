//! Durable one-shot records never replay a request after a crash or process restart.
use super::{Git,failure,common_directory};
use crate::protocol::{Failure,Operation,Reply};
use std::{fs::{self,OpenOptions},io::Write,path::PathBuf};

pub(super) struct Record { path:PathBuf }

impl Record {
    /// Reserve a bounded caller ID atomically while the common repository write lock is held.
    pub(super) fn begin(git:&Git,id:&str,operation:&Operation)->Result<Self,Failure> {
        if id.is_empty() || id.len()>96 || !id.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'-') {
            return Err(failure("无效的操作标识"));
        }
        let directory=PathBuf::from(common_directory(git)?).join("nanobug/operations");
        fs::create_dir_all(&directory).map_err(|e|failure(format!("无法记录操作：{e}")))?;
        let path=directory.join(format!("{id}.json"));
        let mut file=OpenOptions::new().write(true).create_new(true).open(&path)
            .map_err(|e|failure(format!("操作已执行或无法建立记录，未重复执行：{e}")))?;
        let payload=serde_json::to_vec(&serde_json::json!({"id":id,"state":"running","operation":operation}))
            .map_err(|e|failure(e.to_string()))?;
        file.write_all(&payload).and_then(|_|file.sync_all()).map_err(|e|failure(e.to_string()))?;
        Ok(Self{path})
    }

    /// Failure to update the diagnostic record still leaves the consumed reservation intact.
    pub(super) fn finish(self,result:&Result<Reply,Failure>) {
        let mut status=fs::read(&self.path).ok().and_then(|bytes|serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .unwrap_or_else(||serde_json::json!({}));
        status["state"]=serde_json::json!(if result.is_ok(){"completed"}else{"failed"});
        status["error"]=serde_json::json!(result.as_ref().err().map(|error|&error.message));
        let temporary=self.path.with_extension("result");
        if let Ok(bytes)=serde_json::to_vec(&status) {
            if fs::write(&temporary,bytes).is_ok() {let _=fs::rename(temporary,self.path);}
        }
    }
}
