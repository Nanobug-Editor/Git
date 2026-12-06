//! Convert a captured physical range into a fixed Git line-history query.
use super::{Git,failure};
use crate::{protocol::{Failure,HistoryFilters,HistoryQuery,Reply},repository::diff};

/// Uncommitted text must be mapped explicitly; numeric row reuse could silently blame another line.
pub(in crate::repository) fn prepare(git:&Git,revision:&str,path:&str,lines:[usize;2],text:Option<&str>)->Result<Reply,Failure>{
    let captured=super::query::path(git,path)?;let path=captured.as_str();
    diff::checked_path(git,path)?;
    let oid=git.commit(revision)?;
    let version=diff::tree(git,&oid,path)?;
    if !version.exists||version.binary.is_some(){return Err(failure("此版本没有可追溯的文本文件"));}
    let lines=if let Some(text)=text {map_range(&version.text,text,lines)?}else{lines};
    if lines[0]>=lines[1]||lines[1]>version.text.lines().count(){return Err(failure("所选范围没有可追溯的源行"));}
    Ok(Reply::PreparedHistory{query:HistoryQuery::References{references:vec![oid.clone()],filters:HistoryFilters{
        paths:vec![path.into()],follow_renames:true,lines:Some(lines),line_revision:Some(oid),..Default::default()}}})
}

/// Equal runs are authoritative only when the selected text has a unique placement on both sides.
/// Inserts and replacements never borrow an adjacent line's identity; deleted gaps cannot form a range.
pub(super) fn map_range(old:&str,new:&str,lines:[usize;2])->Result<[usize;2],Failure>{
    let old=old.replace("\r\n","\n");let new=new.replace("\r\n","\n");
    let before:Vec<_>=old.lines().collect();let after:Vec<_>=new.lines().collect();
    if lines[0]>=lines[1]||lines[1]>after.len(){return Err(failure("所选范围没有可追溯的源行"));}
    if old==new{return Ok(lines);}
    let (rows,_)=nanobug_comparison::align(&old,&new);
    let mut mapped=Vec::new();let mut added=0;
    for row in rows.iter().filter(|row|row.new.is_some_and(|line|line>=lines[0]&&line<lines[1])) {
        if row.kind==crate::protocol::ChangeKind::Equal {if let Some(line)=row.old {mapped.push(line);}}
        else if row.kind==crate::protocol::ChangeKind::Addition {added+=1;}
    }
    if added==lines[1]-lines[0]{return Err(failure("所选行尚未提交，没有 Git 历史归属"));}
    if mapped.len()!=lines[1]-lines[0]||mapped.windows(2).any(|pair|pair[1]!=pair[0]+1){
        return Err(failure("选区包含替换、新增或不连续的历史行，请缩小到未改动的连续范围"));
    }
    let selected=&after[lines[0]..lines[1]];
    if !unique(&before,selected)||!unique(&after,selected) {
        return Err(failure("重复文本的历史位置不唯一，请扩大选区以包含唯一上下文"));
    }
    Ok([mapped[0],mapped[mapped.len()-1]+1])
}

/// KMP avoids quadratic rescans when a large selection contains many identical lines.
fn unique(haystack:&[&str],needle:&[&str])->bool{
    let mut prefix=vec![0;needle.len()];
    for index in 1..needle.len(){let mut matched=prefix[index-1];while matched>0&&needle[index]!=needle[matched]{matched=prefix[matched-1];}if needle[index]==needle[matched]{matched+=1;}prefix[index]=matched;}
    let(mut matched,mut found)=(0,0);
    for line in haystack {while matched>0&&*line!=needle[matched]{matched=prefix[matched-1];}if *line==needle[matched]{matched+=1;}
        if matched==needle.len(){found+=1;if found>1{return false;}matched=prefix[matched-1];}}
    found==1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn map_range_tracks_insertions_deletions_and_character_covered_ranges(){
        assert_eq!(map_range("a\nb\nc\n","new\na\nb\nc\n",[2,4]).unwrap(),[1,3]);
        assert_eq!(map_range("a\nb\nc\n","b\nc\n",[0,2]).unwrap(),[1,3]);
        assert_eq!(map_range("a\r\nb\r\n","a\nb\n",[0,2]).unwrap(),[0,2]);
    }
    #[test] fn map_range_rejects_new_replaced_discontinuous_and_ambiguous_text(){
        assert!(map_range("a\nb\n","new\na\nb\n",[0,1]).unwrap_err().message.contains("尚未提交"));
        assert!(map_range("a\nb\nc\n","a\nreplacement\nc\n",[0,3]).is_err());
        assert!(map_range("a\nb\nc\n","a\nc\n",[0,2]).is_err());
        assert!(map_range("same\na\nsame\n","new\nsame\na\nsame\n",[1,2]).is_err());
    }
}

/// Git tracks ranges through edits and renames. No alignment row or display fold enters this walk.
pub(super) fn ids(git:&Git,root:&str,path:&str,lines:[usize;2])->Result<std::collections::BTreeSet<String>,Failure>{
    if lines[0]>=lines[1]||lines[1]>50_000{return Err(failure("行历史范围无效或超过 50000 行预算"));}
    let output=git.text(&["log","--no-patch","--format=%H","--no-show-signature",
        &format!("-L{},{}:{}",lines[0]+1,lines[1],path),"--end-of-options",root])?;
    let ids=output.lines().map(str::to_owned).collect::<std::collections::BTreeSet<_>>();
    if ids.len()>20_000{return Err(failure("行历史超过 20000 条预算，请选择更早的起点"));}Ok(ids)
}
