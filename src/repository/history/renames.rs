//! Follow one file's recognized identity without joining copies or same-name rebirths.
use super::{Git,failure,parse_commits,query};
use crate::protocol::{Commit,Failure,HistorySnapshot,HistoryOrder,HistoryMode};
use std::collections::{BTreeMap,BTreeSet};

/// A bounded path walk carries paths separately from immutable commit metadata.
pub(super) struct Page {
    pub commits:Vec<Commit>, pub more:bool, pub paths:BTreeMap<String,String>,
    pub projection:BTreeMap<String,Vec<String>>,
}

/// Inspect statuses before applying filters so a hidden copy/birth still terminates the chain.
/// No commit bodies enter memory; Git applies message/author/date conditions to the captured IDs.
pub(super) fn page(git:&Git,snapshot:&HistorySnapshot,skip:usize,limit:usize)->Result<Page,Failure>{
    let chain=identities(git,snapshot)?;
    let matching:BTreeSet<_>=chain.iter().map(|(id,_)|id.as_str()).collect();
    let selected:Vec<_>=chain.iter().skip(skip).take(limit+1).collect();
    render(git,snapshot,selected,matching,limit)
}

/// Membership and page reads share the same rename/birth/line filtering, including historical names.
pub(super) fn identities(git:&Git,snapshot:&HistorySnapshot)->Result<Vec<(String,String)>,Failure>{
    if snapshot.roots.len()<=1{return identity_chain(git,snapshot);}
    if snapshot.query.filters().lines.is_some(){return Err(failure("行历史绑定固定源修订，切换范围前请清除行条件"));}
    let mut paths=BTreeMap::new();
    for root in &snapshot.roots {
        let branch=HistorySnapshot{roots:vec![root.clone()],..snapshot.clone()};
        for (oid,path) in identity_chain(git,&branch)? {
            if let Some(previous)=paths.insert(oid,path.clone())&&previous!=path {
                return Err(failure("多个分支中的同次提交对应不同文件身份，请分别查看这些分支"));
            }
            if paths.len()>20_000{return Err(failure("改名历史超过 20000 个提交，请缩小范围"));}
        }
    }
    let order=if snapshot.query.filters().order==HistoryOrder::CommitTime{"--date-order"}else{"--topo-order"};
    let input=format!("{}\n",snapshot.roots.join("\n"));
    let bytes=git.run(&["rev-list",order,"--stdin","--end-of-options","--"],input.as_bytes(),None)?;
    let order=String::from_utf8(bytes).map_err(|_|failure("历史顺序编码无效"))?;
    Ok(order.lines().filter_map(|oid|paths.remove(oid).map(|path|(oid.into(),path))).collect())
}

/// Each branch has its own birth/rename chain; unioning branches must not cross an identity reset.
fn identity_chain(git:&Git,snapshot:&HistorySnapshot)->Result<Vec<(String,String)>,Failure>{
    let filters=snapshot.query.filters();
    if filters.paths.len()!=1||snapshot.roots.len()!=1{return Err(failure("改名追踪需要一个文件和一个历史起点；多路径请关闭改名追踪"));}
    let order=if filters.order==HistoryOrder::CommitTime{"--date-order"}else{"--topo-order"};
    let mut args=vec!["log",order,"--follow","--find-renames=50%","-l1000","--name-status","-z","--format=%x00%H","--no-show-signature"];
    if filters.mode==HistoryMode::FirstParent{args.push("--first-parent");}
    let literal=format!(":(literal){}",filters.paths[0]);
    args.extend(["--end-of-options",&snapshot.roots[0],"--",&literal]);
    let output=git.text(&args)?;
    let mut chain=parse(&output)?;
    if let Some(lines)=filters.lines {
        if filters.line_revision.as_ref()!=snapshot.roots.first(){return Err(failure("行历史的源修订已变化，请重新选择源行"));}
        let ids=super::lines::ids(git,&snapshot.roots[0],&filters.paths[0],lines)?;
        chain.retain(|(oid,_)|ids.contains(oid));
    }
    let input=format!("{}\n",chain.iter().map(|(oid,_)|oid.as_str()).collect::<Vec<_>>().join("\n"));
    if chain.is_empty(){return Ok(chain);}
    let mut args=vec!["log".into(),"--no-walk=unsorted".into(),"--format=%H".into(),"--no-show-signature".into(),"--stdin".into()];
    query::filter_args(&mut args,filters);args.extend(["--end-of-options".into(),"--".into()]);
    let output=git.run_with_env(&args.iter().map(String::as_str).collect::<Vec<_>>(),input.as_bytes(),&[("TZ","UTC".into())])?;
    let matched:String=String::from_utf8(output).map_err(|_|failure("文件历史编码无效"))?;
    let matching:BTreeSet<_>=matched.lines().collect();
    chain.retain(|(id,_)|matching.contains(id.as_str()));Ok(chain)
}

fn render(git:&Git,snapshot:&HistorySnapshot,selected:Vec<&(String,String)>,matching:BTreeSet<&str>,limit:usize)->Result<Page,Failure>{
    let filters=snapshot.query.filters();
    let more=selected.len()>limit;
    let selected:Vec<_>=selected.into_iter().take(limit).collect();
    if selected.is_empty(){return Ok(Page{commits:vec![],more:false,paths:BTreeMap::new(),projection:BTreeMap::new()});}
    let input=format!("{}\n",selected.iter().map(|(id,_)|id.as_str()).collect::<Vec<_>>().join("\n"));
    let output=git.run_with_env(&["log","--no-walk=unsorted","-z","--no-show-signature","--stdin",
        "--date=format-local:%Y-%m-%d %H:%M:%S","--format=%H%x00%s%x00%x00%an%x00%cd%x00%D%x00%P","--end-of-options","--"],input.as_bytes(),&[("TZ","UTC".into())])?;
    let mut commits=parse_commits(&String::from_utf8(output).map_err(|_|failure("文件历史编码无效"))?)?;
    super::restore_parents(git,&mut commits)?;
    let projection=commits.iter().filter_map(|commit|{
        let parents:Vec<_>=commit.parents.iter().enumerate().filter(|(index,parent)|matching.contains(parent.as_str())&&(filters.mode!=HistoryMode::FirstParent||*index==0)).map(|(_,id)|id.clone()).collect();
        (parents.len()!=commit.parents.len()).then(||(commit.oid.clone(),parents))
    }).collect();
    Ok(Page{commits,more,paths:selected.into_iter().cloned().collect(),projection})
}

/// NUL records preserve spaces, newlines and non-ASCII names. A copy is a birth, not a rename.
fn parse(output:&str)->Result<Vec<(String,String)>,Failure>{
    let mut fields=output.split('\0').peekable();let mut chain=Vec::new();
    while fields.peek().is_some(){
        while fields.peek().is_some_and(|value|value.is_empty()){fields.next();}
        let Some(oid)=fields.next()else{break;};
        if !matches!(oid.len(),40|64)||!oid.bytes().all(|byte|byte.is_ascii_hexdigit()){return Err(failure("文件历史记录无效"));}
        let mut path=None;let mut birth=false;
        while fields.peek().is_some_and(|value|!value.is_empty()){
            let status=fields.next().unwrap().trim_start_matches(['\r','\n']);
            let first=fields.next().ok_or_else(||failure("文件历史路径缺失"))?;
            let current=if status.starts_with(['R','C']){fields.next().ok_or_else(||failure("文件历史改名路径缺失"))?}else{first};
            path=Some(current.to_owned());birth|=status.starts_with(['A','C']);
        }
        if let Some(path)=path{chain.push((oid.into(),path));}
        if chain.len()>20_000{return Err(failure("单文件改名链超过 20000 条识别预算，请关闭改名追踪或选择更早的起点"));}
        if birth{break;}
    }
    Ok(chain)
}
