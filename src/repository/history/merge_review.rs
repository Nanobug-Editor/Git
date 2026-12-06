//! Immutable merge-result inspection, never a replay of the original merge operation.
use super::*;
use crate::protocol::HistoricalMerge;

/// Read only the requested file from three real trees; all worker reads join before returning.
pub(in crate::repository) fn read(git:&Git, commit:&str,left:usize,right:usize,path:&str)->Result<Reply,Failure>{
    super::super::diff::checked_path(git,path)?;
    let commit=git.commit(commit)?;
    let parents=git.commit_parents(&[commit.clone()])?.remove(&commit).ok_or_else(||failure("缺少提交对象"))?;
    if left==right || left>=parents.len() || right>=parents.len(){return Err(failure("请选择两个不同的真实父提交"));}
    let oids=[parents[left].clone(),commit.clone(),parents[right].clone()];
    let paths=[previous_path(git,&commit,Some(&oids[0]),path)?.unwrap_or_else(||path.into()),path.into(),
        previous_path(git,&commit,Some(&oids[2]),path)?.unwrap_or_else(||path.into())];
    let versions=std::thread::scope(|scope|{
        let jobs:Vec<_>=(0..3).map(|index|scope.spawn({let oids=&oids;let paths=&paths;move||super::super::diff::tree(git,&oids[index],&paths[index])})).collect();
        let results:Vec<_>=jobs.into_iter().map(|job|job.join().map_err(|_|failure("读取历史版本失败")).and_then(|result|result)).collect();
        results.into_iter().collect::<Result<Vec<_>,_>>()
    })?;
    let versions:[crate::protocol::TextVersion;3]=versions.try_into().map_err(|_|failure("历史版本数量无效"))?;
    let presentations=nanobug_plugin_sdk::comparison::three_way_presentations(&versions[0].text,&versions[1].text,&versions[2].text,"history-merge");
    Ok(Reply::HistoryMergeReview{review:HistoricalMerge{commit,left,right,path:path.into(),oids,paths,versions,presentations}})
}
