//! Reachability queries freeze their commit roots before bounded Git paging.
use super::{Git, failure, parse_commits};
use crate::protocol::{Commit, Failure, HistoryFilters, HistoryQuery, HistorySnapshot, HistoryOrder,HistoryMode,Reply};
use std::collections::{BTreeMap,BTreeSet};

/// Resolve at most 2048 distinct roots; values are passed as arguments, never shell fragments.
pub(super) fn resolve(git: &Git, query: &HistoryQuery) -> Result<Vec<String>, Failure> {
    let mut roots = BTreeSet::new();
    match query {
        HistoryQuery::References { references, .. } => {
            if references.is_empty() || references.len() > 256 { return Err(failure("请选择 1–256 个历史引用")); }
            for reference in references {
                if reference.len() > 8192 || reference.contains('\0') || reference.starts_with('^') || reference.contains("..") {
                    return Err(failure("无效的历史引用"));
                }
                roots.insert(git.commit(reference)?);
            }
        }
        HistoryQuery::All { .. } => {
            let refs = git.text(&["for-each-ref", "--format=%(objecttype) %(objectname) %(*objecttype) %(*objectname) %(refname)",
                "refs/heads/", "refs/remotes/", "refs/tags/"])?;
            for line in refs.lines() {
                let fields: Vec<_> = line.split_whitespace().collect();
                match fields.as_slice() {
                    ["commit", oid, ..] => { roots.insert((*oid).into()); }
                    ["tag", _, "commit", oid, ..] => { roots.insert((*oid).into()); }
                    // Nested annotated tags need explicit peeling; non-commit tags are excluded.
                    ["tag", _, "tag", _, name] => { if let Ok(oid)=git.commit(name) { roots.insert(oid); } }
                    _ => {}
                }
                if roots.len()>2048 {return Err(failure("历史查询起点超过 2048 个，请选择较小的分支集合"));}
            }
            if let Some(head) = git.head()? { roots.insert(head); }
        }
    }
    if roots.len()>2048 {return Err(failure("历史查询起点超过 2048 个，请选择较小的分支集合"));}
    Ok(roots.into_iter().collect())
}

/// Read one page from a newly captured or validated immutable snapshot, without repository writes.
pub(in crate::repository) fn page(git: &Git, mut query: HistoryQuery, snapshot: Option<HistorySnapshot>, skip: usize, limit: usize) -> Result<Reply, Failure> {
    query.filters_mut().paths=query.filters().paths.iter().map(|value|path(git,value)).collect::<Result<_,_>>()?;
    if query.filters().message.len()>4096 || query.filters().message.contains('\0') {
        return Err(failure("历史消息查询过长或包含无效字符"));
    }
    validate_filters(query.filters())?;
    // The repository root is a scope, not a path limitation: retain empty commits and merges too.
    if query.filters().paths.iter().any(|path|path=="."){query.filters_mut().paths.clear();query.filters_mut().follow_renames=false;}
    let repository = git.root().to_string_lossy().replace('\\', "/");
    let snapshot = if let Some(snapshot) = snapshot {
        if snapshot.repository != repository || snapshot.query != query || snapshot.roots.len()>2048
            || snapshot.roots.iter().any(|oid|!matches!(oid.len(),40|64)||!oid.bytes().all(|b|b.is_ascii_hexdigit())) {
            return Err(failure("历史分页不属于当前查询或仓库"));
        }
        snapshot
    } else {
        if skip!=0 {return Err(failure("继续历史分页需要原查询快照"));}
        HistorySnapshot { repository, roots: resolve(git,&query)?, query }
    };
    let limit=limit.clamp(1,100);
    if snapshot.query.filters().follow_renames {
        let page=super::renames::page(git,&snapshot,skip,limit)?;
        let shallow=git.shallow_commits()?;
        let boundaries=page.commits.iter().filter(|commit|shallow.contains(&commit.oid)).map(|commit|commit.oid.clone()).collect::<Vec<_>>();
        let mut projection=page.projection;for oid in &boundaries{projection.insert(oid.clone(),vec![]);}
        return Ok(Reply::QueryHistory{history_snapshot:snapshot,commits:page.commits,more:page.more,projection,boundaries,file_paths:page.paths});
    }
    let commits=if snapshot.roots.is_empty() {vec![]} else {
        let order=match snapshot.query.filters().order{HistoryOrder::Topology=>"--topo-order",HistoryOrder::CommitTime=>"--date-order"};
        let mut args=vec!["log".into(),order.into(),"-z".into(),"--no-show-signature".into(),
            "--date=format-local:%Y-%m-%d %H:%M:%S".into(),"--format=%H%x00%s%x00%x00%an%x00%cd%x00%D%x00%P".into(),
            format!("--skip={skip}"),format!("--max-count={}",limit+1)];
        filter_args(&mut args,snapshot.query.filters());
        args.push("--stdin".into());
        args.push("--end-of-options".into());args.push("--".into());
        args.extend(snapshot.query.filters().paths.iter().map(|path|format!(":(literal){path}")));
        let input=format!("{}\n",snapshot.roots.join("\n"));
        let bytes=git.run_with_env(&args.iter().map(String::as_str).collect::<Vec<_>>(),input.as_bytes(),&[("TZ","UTC".into())])?;
        parse_commits(&String::from_utf8(bytes).map_err(|_|failure("历史编码无效"))?)?
    };
    let more=commits.len()>limit;
    let mut commits:Vec<_>=commits.into_iter().take(limit).collect();
    if snapshot.query.filters().paths.is_empty(){super::restore_boundary_parents(git,&mut commits)?;}
    else {super::restore_parents(git,&mut commits)?;}
    let shallow=git.shallow_commits()?;
    let boundaries=commits.iter().filter(|commit|shallow.contains(&commit.oid)).map(|commit|commit.oid.clone()).collect();
    let projection=project(git,&commits,snapshot.query.filters(),&shallow)?;
    Ok(Reply::QueryHistory {history_snapshot:snapshot,commits,more,projection,boundaries,file_paths:BTreeMap::new()})
}

/// Normalize a captured host path without requiring deleted historical files to exist on disk.
pub(in crate::repository) fn path(git:&Git,value:&str)->Result<String,Failure>{
    let candidate=std::path::Path::new(value);
    if !candidate.is_absolute(){return Ok(value.replace('\\',"/"));}
    let root=git.root().to_string_lossy().replace('\\',"/");
    let value=value.replace('\\',"/");
    let root=root.trim_start_matches("//?/").trim_end_matches('/');
    let value=value.trim_start_matches("//?/");
    let prefix=value.get(..root.len()).ok_or_else(||failure("文件不属于此仓库"))?;
    let equal=if cfg!(windows){prefix.eq_ignore_ascii_case(root)}else{prefix==root};
    if !equal||!value.get(root.len()..).is_some_and(|tail|tail.is_empty()||tail.starts_with('/')){return Err(failure("文件不属于此仓库"));}
    let relative=value[root.len()..].trim_start_matches('/');
    if relative.split('/').any(|part|part==".."){return Err(failure("文件路径越过仓库边界"));}
    Ok(if relative.is_empty(){".".into()}else{relative.into()})
}

/// Git applies message conditions while walking, including bodies outside the loaded page.
pub(super) fn filter_args(args:&mut Vec<String>,filters:&HistoryFilters) {
    match filters.mode {HistoryMode::Full=>{},HistoryMode::FirstParent=>args.push("--first-parent".into()),HistoryMode::NoMerges=>args.push("--no-merges".into())}
    args.push("--extended-regexp".into());
    if !filters.case_sensitive {args.push("--regexp-ignore-case".into());}
    if !filters.message.is_empty() {
        args.push(format!("--grep={}",if filters.regex{filters.message.clone()}else{literal(&filters.message)}));
    }
    for author in &filters.authors {
        let pattern=if author.contains('<') {format!("^{}$",literal(author))}
            else if author.contains('@'){format!("<{}>$",literal(author))}else{format!("^{} <",literal(author))};
        args.push(format!("--author={pattern}"));
    }
    if !filters.after.is_empty(){args.push(format!("--since-as-filter={}+0000",filters.after.replace(' ',"T")));}
    if !filters.before.is_empty(){args.push(format!("--until={}+0000",filters.before.replace(' ',"T")));}
}

/// Classify only this page's direct parents in one bounded batch, without walking full ancestry.
/// Filtered edges terminate explicitly; matching off-page parents remain genuine continuations.
fn project(git:&Git,commits:&[Commit],filters:&HistoryFilters,shallow:&std::collections::HashSet<String>)->Result<BTreeMap<String,Vec<String>>,Failure> {
    let boundaries:BTreeMap<_,_>=commits.iter().filter(|commit|shallow.contains(&commit.oid)).map(|commit|(commit.oid.clone(),vec![])).collect();
    if !filters.active(){return Ok(boundaries);}
    let parents:BTreeSet<_>=commits.iter().filter(|commit|!shallow.contains(&commit.oid)).flat_map(|commit|commit.parents.iter().cloned()).collect();
    if parents.is_empty(){return Ok(boundaries);}
    if parents.len()>1024 {return Err(failure("当前页父提交超过查询预算，请缩小查询范围"));}
    let mut args=vec!["log".into(),"--no-walk=unsorted".into(),"--format=%H".into(),"--no-show-signature".into()];
    filter_args(&mut args,filters);args.push("--stdin".into());args.push("--end-of-options".into());args.push("--".into());
    args.extend(filters.paths.iter().map(|path|format!(":(literal){path}")));
    let input=format!("{}\n",parents.into_iter().collect::<Vec<_>>().join("\n"));
    let output=String::from_utf8(git.run_with_env(&args.iter().map(String::as_str).collect::<Vec<_>>(),input.as_bytes(),&[("TZ","UTC".into())])?).map_err(|_|failure("父关系编码无效"))?;
    let matching:BTreeSet<_>=output.lines().collect();
    Ok(commits.iter().filter_map(|commit|{
        if shallow.contains(&commit.oid){return Some((commit.oid.clone(),vec![]));}
        let displayed:Vec<_>=commit.parents.iter().enumerate().filter(|(index,parent)|
            (filters.mode!=HistoryMode::FirstParent||*index==0)&&matching.contains(parent.as_str())).map(|(_,parent)|parent.clone()).collect();
        (displayed.len()!=commit.parents.len()).then(||(commit.oid.clone(),displayed))
    }).collect())
}

/// Literal patterns use ERE escaping so author OR groups can coexist with optional message regex.
fn literal(text:&str)->String {
    let mut escaped=String::new();
    for ch in text.chars(){if ".^$[](){}*+?|\\".contains(ch){escaped.push('\\');}escaped.push(ch);}
    escaped
}

/// Validate strict civil timestamps before invoking Git's permissive date parser.
pub(super) fn validate_filters(filters:&HistoryFilters)->Result<(),Failure> {
    if filters.lines.is_some()&&(!filters.follow_renames||filters.paths.len()!=1){return Err(failure("行历史必须绑定一个文件及其改名链"));}
    if filters.paths.len()>128||filters.paths.iter().map(String::len).sum::<usize>()>8192||filters.paths.iter().any(|path|
        path.is_empty()||path.contains('\0')||path.starts_with(['/', '\\'])||path.contains(':')||path.split(['/', '\\']).any(|part|part=="..")) {
        return Err(failure("路径须属于当前仓库；最多 128 个路径，总长度不超过 8192 字节"));
    }
    if filters.authors.len()>32||filters.authors.iter().any(|author|author.is_empty()||author.len()>512||author.contains(['\0','\n','\r'])) {
        return Err(failure("作者条件最多 32 个，每个为一行名称或邮箱"));
    }
    for value in [&filters.after,&filters.before].into_iter().filter(|value|!value.is_empty()) {
        let bytes=value.as_bytes();
        if bytes.len()!=19||bytes.iter().enumerate().any(|(index,byte)|match index{4|7=>*byte!=b'-',10=>*byte!=b' ',13|16=>*byte!=b':',_=>!byte.is_ascii_digit()}) {
            return Err(failure("日期须为 YYYY-MM-DD HH:mm:ss（UTC 提交时间）"));
        }
        let number=|start:usize,end:usize|value[start..end].parse::<u32>().unwrap();
        let (year,month,day)=(number(0,4),number(5,7),number(8,10));
        let leap=year%4==0&&(year%100!=0||year%400==0);
        let days=match month{1|3|5|7|8|10|12=>31,4|6|9|11=>30,2 if leap=>29,2=>28,_=>0};
        if year==0||day==0||day>days||number(11,13)>23||number(14,16)>59||number(17,19)>59{return Err(failure("日期超出有效范围"));}
    }
    if !filters.after.is_empty()&&!filters.before.is_empty()&&filters.after>filters.before{return Err(failure("起始日期不能晚于结束日期"));}
    Ok(())
}
