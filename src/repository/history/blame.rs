//! One-file porcelain attribution plus a single bounded projection onto unsaved text.
use super::{Git,failure};
use crate::{protocol::{BlameData,BlameRow,Failure,Reply,ChangeKind},repository::diff};
use std::collections::HashMap;

pub(in crate::repository) fn read(git:&Git,revision:&str,path:&str,text:Option<&str>)->Result<Reply,Failure>{
    let captured=super::query::path(git,path)?;let path=captured.as_str();
    diff::checked_path(git,path)?;
    let oid=git.commit(revision)?;let version=diff::tree(git,&oid,path)?;
    if !version.exists||version.binary.is_some(){return Err(failure("此版本没有可标注的文本文件"));}
    let output=git.text(&["-c","core.quotepath=false","blame","--porcelain","--encoding=UTF-8",&oid,"--",path])?;
    let old=version.text.replace("\r\n","\n");let current=text.unwrap_or(&version.text).replace("\r\n","\n");
    if current.len()>1024*1024||current.lines().count()>50_000{return Err(failure("Blame 超过单文件 1 MiB／50000 行预算"));}
    let original=parse(&output)?;
    if original.len()!=old.lines().count(){return Err(failure("Blame 行数与固定版本不符"));}
    let rows=if old==current {original}else{project(&old,&current,&original,path)};
    Ok(Reply::Blame{blame:BlameData{revision:oid,path:path.into(),text:current,rows,traced:false,focus_line:0}})
}

pub(in crate::repository) fn at(git:&Git,revision:&str,path:&str,line:usize)->Result<Reply,Failure>{
    let Reply::Blame{mut blame}=read(git,revision,path,None)?else{unreachable!()};
    if line>=blame.rows.len(){return Err(failure("前一版本不存在所选源行"));}
    blame.traced=true;blame.focus_line=line;Ok(Reply::Blame{blame})
}

/// Replacements with several possible old rows are explicitly selected, never offset-guessed.
pub(in crate::repository) fn previous(git:&Git,commit:&str,path:&str,line:usize,parent:Option<usize>)->Result<Reply,Failure>{
    use crate::protocol::{Operation,OperationChoice};
    diff::checked_path(git,path)?;let oid=git.commit(commit)?;
    let parents=git.commit_parents(&[oid.clone()])?.remove(&oid).ok_or_else(||failure("提交不存在"))?;
    if parents.is_empty(){return Err(failure("已到达首提交，没有更早版本"));}
    if parent.is_none()&&parents.len()>1 {
        if parents.len()>128{return Err(failure("父提交超过 128 个选择预算，请明确指定父提交"));}
        return Ok(Reply::Choices{title:"选择真实父提交".into(),choices:parents.iter().enumerate().take(128).map(|(index,parent)|OperationChoice{
            label:format!("父提交 {} · {}",index+1,&parent[..8]),operation:Operation::BlamePrevious{commit:oid.clone(),path:path.into(),line,parent:Some(index)}}).collect()});
    }
    let parent=parents.get(parent.unwrap_or(0)).ok_or_else(||failure("父提交不存在"))?;
    let previous=super::previous_path(git,&oid,Some(parent),path)?.unwrap_or_else(||path.into());
    let before=diff::tree(git,parent,&previous)?;let after=diff::tree(git,&oid,path)?;
    if !before.exists||before.binary.is_some()||after.binary.is_some(){return Err(failure("父版本没有可追溯的文本行"));}
    let (rows,changes)=nanobug_comparison::align(&before.text,&after.text);
    let row=rows.iter().find(|row|row.new==Some(line)).ok_or_else(||failure("提交中没有该源行"))?;
    let candidates:Vec<_>=if row.kind==ChangeKind::Equal{row.old.into_iter().collect()}else{
        row.change.and_then(|id|changes.get(id)).map(|change|(change.old_start..change.old_end).collect()).unwrap_or_default()
    };
    if candidates.is_empty(){return Err(failure("该行在此提交中新增，没有可追溯的父版本行"));}
    if candidates.len()==1{return at(git,parent,&previous,candidates[0]);}
    if candidates.len()>128{return Err(failure("替换段超过 128 个候选源行，请在父版本中缩小范围"));}
    let text:Vec<_>=before.text.lines().collect();
    Ok(Reply::Choices{title:"替换段有多个可能的前身，请选择源行".into(),choices:candidates.into_iter().map(|line|OperationChoice{
        label:format!("{}:{} · {}",previous,line+1,text.get(line).unwrap_or(&"").chars().take(64).collect::<String>()),
        operation:Operation::BlameAt{revision:parent.clone(),path:previous.clone(),line}}).collect()})
}

/// Ambiguous repeated lines remain explicitly unattributed instead of borrowing nearby authors.
fn project(old:&str,new:&str,original:&[BlameRow],path:&str)->Vec<BlameRow>{
    let before:Vec<_>=old.lines().collect();let after:Vec<_>=new.lines().collect();
    let count=|lines:&[&str]|{let mut counts=HashMap::new();for &line in lines{*counts.entry(line.to_owned()).or_insert(0usize)+=1;}counts};
    let old_counts=count(&before);let new_counts=count(&after);
    let empty=BlameRow{oid:None,author:String::new(),date:String::new(),path:path.into(),original:0,uncommitted:true};
    let mut result=vec![empty;after.len()];
    for row in nanobug_comparison::align(old,new).0 {
        let Some(new)=row.new.filter(|&new|new<result.len())else{continue;};
        if row.kind==ChangeKind::Equal&&let Some(old)=row.old {
            if old_counts.get(before[old])==Some(&1)&&new_counts.get(after[new])==Some(&1){result[new]=original[old].clone();}
            else {result[new].uncommitted=false;}
        }
    }result
}

/// Porcelain emits metadata once per commit, retaining original and final physical line numbers.
fn parse(output:&str)->Result<Vec<BlameRow>,Failure>{
    let mut cache=HashMap::<String,BlameRow>::new();let mut rows=Vec::new();let mut current:Option<(String,usize,usize,BlameRow)>=None;
    for line in output.lines(){
        if let Some(_text)=line.strip_prefix('\t') {
            let (oid,source,target,mut row)=current.take().ok_or_else(||failure("Blame 缺少行头"))?;
            if target!=rows.len(){return Err(failure("Blame 源行不连续"));}
            cache.insert(oid,row.clone());row.original=source;rows.push(row);
            if rows.len()>50_000{return Err(failure("Blame 行数超过预算"));}continue;
        }
        let fields:Vec<_>=line.split_whitespace().collect();
        if fields.len()>=3&&matches!(fields[0].len(),40|64)&&fields[0].bytes().all(|byte|byte.is_ascii_hexdigit()){
            let source=fields[1].parse::<usize>().ok().and_then(|n|n.checked_sub(1)).ok_or_else(||failure("Blame 源行无效"))?;
            let target=fields[2].parse::<usize>().ok().and_then(|n|n.checked_sub(1)).ok_or_else(||failure("Blame 目标行无效"))?;
            let row=cache.get(fields[0]).cloned().unwrap_or(BlameRow{oid:Some(fields[0].into()),author:String::new(),date:String::new(),path:String::new(),original:source,uncommitted:false});
            current=Some((fields[0].to_owned(),source,target,row));continue;
        }
        let Some((_,_,_,row))=&mut current else{continue;};
        if let Some(author)=line.strip_prefix("author "){row.author=author.chars().take(80).collect();}
        else if let Some(time)=line.strip_prefix("author-time "){row.date=date(time.parse::<i64>().map_err(|_|failure("Blame 日期无效"))?);}
        else if let Some(path)=line.strip_prefix("filename "){row.path=unquote(path)?;}
    }
    if current.is_some()||rows.iter().any(|row|row.path.is_empty()){return Err(failure("Blame 记录不完整"));}Ok(rows)
}

/// Decode Git's quoted filename bytes, including octal UTF-8 sequences; never interpret shell syntax.
fn unquote(path:&str)->Result<String,Failure>{
    if !path.starts_with('"'){return Ok(path.into());}
    let bytes=path.strip_prefix('"').and_then(|path|path.strip_suffix('"')).ok_or_else(||failure("Blame 路径引号无效"))?.as_bytes();
    let mut result=Vec::new();let mut i=0;
    while i<bytes.len(){let b=bytes[i];i+=1;if b!=b'\\'{result.push(b);continue;}
        let b=*bytes.get(i).ok_or_else(||failure("Blame 路径转义无效"))?;i+=1;
        if (b'0'..=b'7').contains(&b){let mut value=b-b'0';for _ in 0..2{if let Some(&next)=bytes.get(i).filter(|&&next|(b'0'..=b'7').contains(&next)){value=value.wrapping_mul(8).wrapping_add(next-b'0');i+=1;}else{break;}}result.push(value);}
        else{result.push(match b{b'n'=>b'\n',b't'=>b'\t',b'r'=>b'\r',b'a'=>7,b'b'=>8,b'v'=>11,b'f'=>12,b'\\'=>b'\\',b'"'=>b'"',_=>return Err(failure("Blame 路径转义无效"))});}
    }String::from_utf8(result).map_err(|_|failure("Blame 路径不是 UTF-8"))
}

/// Convert an epoch day to a proleptic Gregorian UTC date without locale-dependent parsing.
fn date(seconds:i64)->String {
    let z=seconds.div_euclid(86400)+719468;let era=z.div_euclid(146097);let doe=z-era*146097;
    let yoe=(doe-doe/1460+doe/36524-doe/146096)/365;let y=yoe+era*400;
    let doy=doe-(365*yoe+yoe/4-yoe/100);let mp=(5*doy+2)/153;let d=doy-(153*mp+2)/5+1;
    let m=mp+if mp<10{3}else{-9};let y=y+i64::from(m<=2);format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn dates_and_git_quoted_paths_are_not_locale_dependent(){assert_eq!(date(0),"1970-01-01");assert_eq!(date(-1),"1969-12-31");assert_eq!(date(951782400),"2000-02-29");assert_eq!(unquote("\"space\\tname\\\\file\"").unwrap(),"space\tname\\file");}
}
