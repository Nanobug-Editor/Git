//! Resolve names without Git's ambiguous-ref fallback, and test membership by streaming OIDs only.
use super::{Git,failure,query};
use crate::protocol::{Failure,HistoryQuery,HistorySnapshot,HistoryTarget,Reply};
use std::collections::BTreeMap;

pub(in crate::repository) fn locate(git:&Git,value:&str,query:HistoryQuery,snapshot:Option<HistorySnapshot>)->Result<Reply,Failure>{
    if value.is_empty()||value.len()>1024||value.contains(['\0','\n','\r']) {return Err(failure("请输入一个哈希、分支或标签名称"));}
    query::validate_filters(query.filters())?;
    let mut candidates=resolve(git,value)?;
    if candidates.is_empty(){return Err(failure("目标不是本机可用的提交；请检查名称或浅克隆边界"));}
    if candidates.len()!=1 {return Ok(Reply::HistoryLocation{candidates,visible:false});}
    let roots=if let Some(snapshot)=snapshot {
        if snapshot.query!=query||snapshot.repository!=git.root().to_string_lossy().replace('\\',"/")||snapshot.roots.len()>2048
            ||snapshot.roots.iter().any(|oid|!matches!(oid.len(),40|64)||!oid.bytes().all(|byte|byte.is_ascii_hexdigit())) {return Err(failure("定位上下文已变化，请重试"));}
        snapshot.roots
    }else{query::resolve(git,&query)?};
    let snapshot=HistorySnapshot{repository:git.root().to_string_lossy().replace('\\',"/"),query:query.clone(),roots:roots.clone()};
    if query.filters().follow_renames{
        let position=super::renames::identities(git,&snapshot)?.iter().position(|(oid,_)|*oid==candidates[0].oid);
        let visible=position.is_some();candidates[0].position=position;candidates[0].snapshot=Some(snapshot);
        return Ok(Reply::HistoryLocation{candidates,visible});
    }
    let order=match query.filters().order{crate::protocol::HistoryOrder::Topology=>"--topo-order",crate::protocol::HistoryOrder::CommitTime=>"--date-order"};
    let mut args=vec!["log".into(),order.into(),"--format=%H".into(),"--no-show-signature".into(),"--stdin".into()];
    query::filter_args(&mut args,query.filters());args.push("--".into());
    args.extend(query.filters().paths.iter().map(|path|format!(":(literal){path}")));
    let position=if roots.is_empty(){None}else{git.input_line_index(&args.iter().map(String::as_str).collect::<Vec<_>>(),format!("{}\n",roots.join("\n")).as_bytes(),candidates[0].oid.clone())?};
    let visible=position.is_some();candidates[0].position=position;candidates[0].snapshot=Some(snapshot);
    Ok(Reply::HistoryLocation{candidates,visible})
}

/// Keep different ref labels even when they happen to name the same commit.
fn resolve(git:&Git,value:&str)->Result<Vec<HistoryTarget>,Failure>{
    let mut targets=BTreeMap::new();
    if value=="HEAD" {if let Some(oid)=git.head()?{targets.insert("HEAD".into(),oid);}}
    let names=[value.to_owned(),format!("refs/heads/{value}"),format!("refs/tags/{value}"),format!("refs/remotes/{value}")];
    let refs=git.text(&["for-each-ref","--format=%(refname)","refs/heads/","refs/remotes/","refs/tags/"])?;
    for name in refs.lines().filter(|name|names.iter().any(|candidate|candidate==name)) {
        if let Ok(oid)=git.commit(name){targets.insert(name.into(),oid);}
    }
    if (4..=64).contains(&value.len())&&value.bytes().all(|byte|byte.is_ascii_hexdigit()) {
        let objects=git.text(&["rev-parse",&format!("--disambiguate={value}")])?;
        let ids:Vec<_>=objects.lines().collect();
        if ids.len()>64 {return Err(failure("缩写对应过多对象，请输入更长哈希"));}
        for oid in ids {
            if git.text(&["cat-file","-t",oid])?=="commit" {targets.insert(oid.into(),oid.into());}
        }
    }
    Ok(targets.into_iter().map(|(label,oid)|HistoryTarget{oid,label,..Default::default()}).collect())
}
