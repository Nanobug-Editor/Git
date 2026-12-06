//! Bounded menu applicability checks share the same protection policy as execution.
use super::*;
use std::collections::BTreeMap;

pub(super) fn read(git:&Git,head:&str,commits:&[String],references:&[String])->Result<Reply,Failure>{
    if (commits.is_empty()&&references.is_empty())||commits.len()>1024||references.len()>1024||commits.iter().any(|id|!matches!(id.len(),40|64)||!id.bytes().all(|byte|byte.is_ascii_hexdigit())){return Err(failure("菜单提交集合无效"));}
    if git.head()?.as_deref().unwrap_or("")!=head{return Err(failure("菜单打开后 HEAD 已变化，请重新打开菜单"));}
    let mut disabled=BTreeMap::new();
    if !references.is_empty() {
        let occupied=git.text(&["worktree","list","--porcelain"])?;
        let current=git.text(&["symbolic-ref","--quiet","HEAD"]).ok();
        for reference in references {
            if reference.len()>512 || !(reference.starts_with("refs/heads/")||reference.starts_with("refs/remotes/")||reference.starts_with("refs/tags/")) {return Err(failure("菜单引用无效"));}
            git.text(&["check-ref-format",reference])?;
            if let Err(error)=reference_delete::check_protected(git,reference) {
                disabled.insert(format!("delete:{reference}"),error.message);
            }
            if occupied.lines().any(|line|line==format!("branch {reference}")) {
                disabled.insert(format!("delete:{reference}"),"不能删除当前或其他工作树已签出的分支".into());
                if current.as_deref()!=Some(reference){disabled.insert(format!("rename:{reference}"),"此分支已被其他工作树占用".into());}
            }
            if !git.text(&["for-each-ref","--format=%(symref)",reference])?.is_empty() {
                disabled.insert(format!("delete:{reference}"),"不能删除符号引用".into());
            }
        }
    }
    if commits.is_empty(){return Ok(Reply::MenuEligibility{disabled});}
    let rewriting=["interactive-rebase","edit-message","drop","squash-commits","fixup","squash-into"];
    let check=(||->Result<(),Failure>{
        if workflow::running(git).is_some()||commit::git_path(git,"MERGE_HEAD")?.exists(){return Err(failure("请先完成或中止正在进行的 Git 操作"));}
        git.text(&["symbolic-ref","--quiet","HEAD"]).map_err(|_|failure("此操作需要当前本地分支"))?;
        let history=git.text(&["rev-list","--topo-order","--parents","--max-count=1025",head])?;
        let rows:Vec<_>=history.lines().map(|line|line.split_whitespace().collect::<Vec<_>>()).collect();
        let last=commits.iter().map(|oid|rows.iter().position(|row|row.first()==Some(&oid.as_str()))
            .ok_or_else(||failure("提交不属于当前分支的可改写范围，或范围超过 1024 条"))).collect::<Result<Vec<_>,_>>()?.into_iter().max().unwrap();
        if last>=1024||rows[..=last].iter().any(|row|row.len()>2){return Err(failure("线性改写范围包含合并提交或超过 1024 条"));}
        reset::protect_range(git,rows[last].get(1).copied(),head)
    })();
    if let Err(error)=check {for command in rewriting {disabled.insert(command.into(),error.message.clone());}}
    if let Err(error)=reset::protect_range(git,Some(&commits[0]),head){disabled.insert("reset".into(),error.message);}
    if let Err(error)=reset::protect(git,&[head.into()]){disabled.insert("undo".into(),error.message);}
    Ok(Reply::MenuEligibility{disabled})
}
