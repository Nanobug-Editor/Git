//! 通过正式 JSON helper 对真实仓库和本地裸远端验证引用与工作区结果。

use nanobug_git_plugin::protocol::{Operation, Request, Response};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

/// 获取本机 Git；测试夹具和独立结果检查使用同一真实程序。
fn git_path() -> String {
    let output = Command::new(if cfg!(windows) { "where.exe" } else { "which" })
        .arg("git")
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .into()
}

/// 通过打包的 helper 进程入口发送一条完整操作。
fn request(root: &Path, operation: Operation) -> Response {
    request_checked(root, operation, None)
}

/// The menu's readonly query shares protection/worktree policy with actual writes.
#[test]
fn reference_menu_eligibility_disables_protected_and_occupied_branches() {
    use nanobug_git_plugin::protocol::Reply;
    let root=repo(); let occupied=tempfile::tempdir().unwrap();
    git(root.path(),&["branch","topic"]);
    git(root.path(),&["branch","free"]);
    git(root.path(),&["worktree","add",occupied.path().join("linked").to_str().unwrap(),"topic"]);
    let head=git(root.path(),&["rev-parse","HEAD"]);
    let Reply::MenuEligibility{disabled}=request(root.path(),Operation::MenuEligibility{head:head.clone(),commits:vec![],
        references:vec!["refs/heads/main".into(),"refs/heads/topic".into(),"refs/heads/free".into()]}).result.unwrap()else{panic!()};
    for reference in ["refs/heads/main","refs/heads/topic"] { for command in ["delete"] {
        assert!(disabled.contains_key(&format!("{command}:{reference}")),"{command}:{reference}");
    }}
    assert!(!disabled.keys().any(|key|key.ends_with(":refs/heads/free")));
    assert!(!disabled.contains_key("rename:refs/heads/main"),"current-branch rename remains available like IDEA");
    assert!(disabled.contains_key("rename:refs/heads/topic"));
    assert_eq!(git(root.path(),&["rev-parse","HEAD"]),head);
    assert!(request(root.path(),Operation::RenameReference{branch:"topic".into(),name:"changed".into(),unset_upstream:false}).result.is_err());
}

#[test]
fn reviewed_push_stops_at_selected_oid_and_rejects_a_changed_remote_lease(){
    use nanobug_git_plugin::protocol::Reply;
    let root=repo();let bare=tempfile::tempdir().unwrap();git(bare.path(),&["init","--bare"]);
    git(root.path(),&["remote","add","origin",bare.path().to_str().unwrap()]);git(root.path(),&["push","-u","origin","main"]);
    fs::write(root.path().join("a.txt"),"selected\n").unwrap();git(root.path(),&["commit","-am","selected"]);let selected=git(root.path(),&["rev-parse","HEAD"]);
    fs::write(root.path().join("a.txt"),"newer\n").unwrap();git(root.path(),&["commit","-am","newer"]);let head=git(root.path(),&["rev-parse","HEAD"]);
    let Reply::Review{operation,lines,..}=request(root.path(),Operation::PushReview{source:selected.clone(),remote:None,branch:None,force:false}).result.unwrap()else{panic!()};
    assert!(lines.iter().any(|line|line.contains(&selected)));
    request(root.path(),*operation.clone()).result.unwrap();assert_eq!(git(bare.path(),&["rev-parse","main"]),selected);assert_eq!(git(root.path(),&["rev-parse","HEAD"]),head);
    assert!(request(root.path(),*operation).result.is_err());
    assert!(request(root.path(),Operation::PushReview{source:head,remote:None,branch:None,force:true}).result.is_err());
}

#[test]
fn reset_modes_distinguish_head_index_and_worktree_and_keep_refuses_overwrite(){
    for mode in ["soft","mixed","hard","keep"] {
        let root=repo();let base=git(root.path(),&["rev-parse","HEAD"]);
        fs::write(root.path().join("a.txt"),"committed\n").unwrap();git(root.path(),&["commit","-am","second"]);let original=git(root.path(),&["rev-parse","HEAD"]);
        fs::write(root.path().join("a.txt"),"local\n").unwrap();
        let nanobug_git_plugin::protocol::Reply::Review{operation,..}=request(root.path(),Operation::ResetReview{target:base.clone(),mode:mode.into()}).result.unwrap() else {panic!("review")};
        let result=request(root.path(),*operation).result;
        if mode=="keep" {assert!(result.is_err());assert_eq!(git(root.path(),&["rev-parse","HEAD"]),original);assert_eq!(fs::read_to_string(root.path().join("a.txt")).unwrap(),"local\n");continue;}
        result.unwrap();assert_eq!(git(root.path(),&["rev-parse","HEAD"]),base);
        let index=git(root.path(),&["show",":a.txt"]);
        assert_eq!(index,if mode=="soft"{"committed"}else{"base"});
        assert_eq!(fs::read_to_string(root.path().join("a.txt")).unwrap().trim(),if mode=="hard"{"base"}else{"local"});
    }
}

#[test]
fn reset_rejects_files_changed_after_review_without_touching_them() {
    let root=repo(); let base=git(root.path(),&["rev-parse","HEAD"]);
    fs::write(root.path().join("a.txt"),"committed\n").unwrap();
    git(root.path(),&["commit","-am","second"]);
    let head=git(root.path(),&["rev-parse","HEAD"]);
    let nanobug_git_plugin::protocol::Reply::Review{operation,..}=request(root.path(),Operation::ResetReview{target:base,mode:"hard".into()}).result.unwrap() else {panic!("review")};
    fs::write(root.path().join("a.txt"),"new edit after review\n").unwrap();
    assert!(request(root.path(),*operation).result.unwrap_err().message.contains("审阅后"));
    assert_eq!(git(root.path(),&["rev-parse","HEAD"]),head);
    assert_eq!(fs::read_to_string(root.path().join("a.txt")).unwrap(),"new edit after review\n");
}

#[test]
fn reset_review_accepts_the_same_saved_operation_envelope_as_the_guest() {
    use nanobug_git_plugin::protocol::{OperationPlan, RepositoryVersion, Reply};
    let root=repo();let head=git(root.path(),&["rev-parse","HEAD"]);
    let reply=request(root.path(),Operation::ExecutePlan {plan:Box::new(OperationPlan {
        id:"reset-review-envelope".into(),
        expected:RepositoryVersion {head:Some(head.clone()),branch:Some("main".into()),target:None},
        operation:Operation::ResetReview {target:head.clone(),mode:"hard".into()},
    })}).result.unwrap();
    assert!(matches!(reply,Reply::Review{..}));
    assert_eq!(git(root.path(),&["rev-parse","HEAD"]),head);
}

#[test]
fn undo_commit_keeps_index_and_local_edits_and_persists_independent_change_set(){
    use nanobug_git_plugin::protocol::Reply;
    let root=repo();let base=git(root.path(),&["rev-parse","HEAD"]);
    fs::write(root.path().join("a.txt"),"committed\n").unwrap();git(root.path(),&["commit","-am","message preserved"]);let head=git(root.path(),&["rev-parse","HEAD"]);
    fs::write(root.path().join("a.txt"),"staged local\n").unwrap();git(root.path(),&["add","a.txt"]);let index=git(root.path(),&["write-tree"]);fs::write(root.path().join("a.txt"),"unstaged local\n").unwrap();
    let Reply::LocalChanges{snapshot,draft}=request(root.path(),Operation::UndoCommit{commit:head.clone(),name:"恢复的工作".into(),previous_draft:"previous draft".into()}).result.unwrap()else{panic!()};
    assert_eq!(draft,"message preserved");assert_eq!(git(root.path(),&["rev-parse","HEAD"]),base);assert_eq!(git(root.path(),&["write-tree"]),index);assert_eq!(fs::read_to_string(root.path().join("a.txt")).unwrap(),"unstaged local\n");
    let active=snapshot.change_sets.iter().find(|set|Some(&set.id)==snapshot.active_change_set.as_ref()).unwrap();assert_eq!(active.name,"恢复的工作");assert!(active.files.contains(&"a.txt".into()));
    let Reply::Snapshot{snapshot:again}=request(root.path(),Operation::Snapshot).result.unwrap()else{panic!()};assert_eq!(again.active_change_set,snapshot.active_change_set);
    assert!(request(root.path(),Operation::UndoCommit{commit:head,name:"again".into(),previous_draft:String::new()}).result.is_err());
}

#[test]
fn revert_batch_preserves_history_and_creates_one_inverse_commit_per_selected_item(){
    use nanobug_git_plugin::protocol::{Reply,ReplayItem};
    let root=repo();let base=git(root.path(),&["rev-parse","HEAD"]);
    fs::write(root.path().join("a.txt"),"first\n").unwrap();git(root.path(),&["commit","-am","first"]);let first=git(root.path(),&["rev-parse","HEAD"]);
    fs::write(root.path().join("a.txt"),"second\n").unwrap();git(root.path(),&["commit","-am","second"]);let second=git(root.path(),&["rev-parse","HEAD"]);
    let Reply::Review{operation,..}=request(root.path(),Operation::ReplayReview{items:vec![ReplayItem{oid:first.clone(),mainline:None},ReplayItem{oid:second.clone(),mainline:None}],revert:true}).result.unwrap()else{panic!()};
    let mut next=request(root.path(),*operation).result.unwrap();
    for expected in [&second,&first] {
        let Reply::LocalChanges{snapshot,draft}=next else{panic!("each inverse commit requires a selection form: {next:?}")};
        assert_eq!(snapshot.merge.as_ref().unwrap().stopped.as_ref(),Some(expected));
        let selections=snapshot.files.iter().map(|file|nanobug_git_plugin::protocol::Selection{path:file.path.clone(),source:file.source.clone(),version:file.version.clone(),changes:None}).collect();
        let saved=request(root.path(),Operation::CommitReplay{stopped:expected.clone(),message:draft,selections,expected_head:snapshot.head}).result.unwrap();
        next=if matches!(&saved,Reply::Updated{snapshot,..} if snapshot.merge.is_some()) {
            request(root.path(),Operation::ContinueOperation{action:"continue".into()}).result.unwrap()
        }else{saved};
    }
    assert_eq!(git(root.path(),&["rev-parse","HEAD~2"]),second);assert_eq!(git(root.path(),&["rev-parse","HEAD~3"]),first);assert_eq!(git(root.path(),&["rev-parse","HEAD^{tree}"]),git(root.path(),&["rev-parse",&format!("{base}^{{tree}}") ]));
}

/// Canceling a clean review must retire its checkpoint even when HEAD did not move.
#[test]
fn batch_revert_abort_and_last_skip_remove_the_clean_review_checkpoint(){
    use nanobug_git_plugin::protocol::{Reply,ReplayItem};
    for action in ["abort","skip"] {
        let root=repo();
        fs::write(root.path().join("a.txt"),"first\n").unwrap();git(root.path(),&["commit","-am","first"]);let first=git(root.path(),&["rev-parse","HEAD"]);
        fs::write(root.path().join("a.txt"),"second\n").unwrap();git(root.path(),&["commit","-am","second"]);let second=git(root.path(),&["rev-parse","HEAD"]);
        let Reply::LocalChanges{snapshot,draft}=request(root.path(),Operation::Replay{items:vec![ReplayItem{oid:second.clone(),mainline:None},ReplayItem{oid:first,mainline:None}],revert:true}).result.unwrap()else{panic!()};
        if action=="skip" {
            let selections=snapshot.files.iter().map(|file|nanobug_git_plugin::protocol::Selection{path:file.path.clone(),source:file.source.clone(),version:file.version.clone(),changes:None}).collect();
            request(root.path(),Operation::CommitReplay{stopped:second.clone(),message:draft,selections,expected_head:snapshot.head}).result.unwrap();
            assert!(matches!(request(root.path(),Operation::ContinueOperation{action:"continue".into()}).result.unwrap(),Reply::LocalChanges{..}));
        }
        request(root.path(),Operation::ContinueOperation{action:action.into()}).result.unwrap();
        let Reply::Snapshot{snapshot}=request(root.path(),Operation::Snapshot).result.unwrap()else{panic!()};
        assert!(snapshot.merge.is_none());assert!(git(root.path(),&["status","--porcelain"]).is_empty());
        assert_eq!(git(root.path(),&["rev-parse",if action=="abort"{"HEAD"}else{"HEAD^"}]),second);
        let next=git(root.path(),&["rev-parse","HEAD"]);
        assert!(matches!(request(root.path(),Operation::Replay{items:vec![ReplayItem{oid:next,mainline:None}],revert:true}).result.unwrap(),Reply::LocalChanges{..}|Reply::Updated{..}));
    }
}

#[test]
fn smart_checkout_preserves_index_untracked_binary_and_never_pops_user_stash(){
    use nanobug_git_plugin::protocol::Reply;
    let root=repo();let path=root.path().join("a.txt");
    fs::write(&path,"user stash\n").unwrap();git(root.path(),&["stash","push","-m","user original"]);
    let user=git(root.path(),&["rev-parse","refs/stash"]);
    git(root.path(),&["switch","-c","target"]);
    fs::write(root.path().join("other.txt"),"target\n").unwrap();git(root.path(),&["add","."]);git(root.path(),&["commit","-m","other"]);
    git(root.path(),&["switch","main"]);
    fs::write(&path,"staged\n").unwrap();git(root.path(),&["add","a.txt"]);fs::write(&path,"unstaged\n").unwrap();
    fs::write(root.path().join("new.bin"),b"\0binary\xff").unwrap();
    let result=request(root.path(),Operation::Smart{operation:Box::new(Operation::Checkout{branch:"target".into()}),strategy:"stash".into(),force:false});
    assert!(result.result.is_ok(),"{:?}",result.result);assert_eq!(git(root.path(),&["branch","--show-current"]),"target");
    assert_eq!(fs::read_to_string(&path).unwrap(),"unstaged\n");assert_eq!(git(root.path(),&["show",":a.txt"]),"staged");
    assert_eq!(fs::read(root.path().join("new.bin")).unwrap(),b"\0binary\xff");assert_eq!(git(root.path(),&["rev-parse","refs/stash"]),user);
    let Reply::Preservations{records}=request(root.path(),Operation::Preservations).result.unwrap()else{panic!()};assert!(records.is_empty());
}

#[test]
fn shelf_checkout_uses_persistent_patches_preserves_partial_index_and_rejects_untracked_collision(){
    use nanobug_git_plugin::protocol::Reply;
    let root=repo();let file=root.path().join("a.txt");
    fs::write(root.path().join("tracked.bin"),b"\0old").unwrap();git(root.path(),&["add","."]);git(root.path(),&["commit","-m","binary"]);
    git(root.path(),&["switch","-c","target"]);fs::write(root.path().join("target.txt"),"target\n").unwrap();git(root.path(),&["add","."]);git(root.path(),&["commit","-m","target"]);git(root.path(),&["switch","main"]);
    fs::write(&file,"staged\n").unwrap();git(root.path(),&["add","a.txt"]);fs::write(&file,"unstaged\n").unwrap();
    fs::write(root.path().join("tracked.bin"),b"\0new\xff").unwrap();fs::write(root.path().join("untouched.txt"),"untracked").unwrap();
    let operation=||Operation::Smart{operation:Box::new(Operation::Checkout{branch:"target".into()}),strategy:"shelve".into(),force:false};
    let result=request(root.path(),operation());assert!(result.result.is_ok(),"{:?}",result.result);
    assert_eq!(git(root.path(),&["branch","--show-current"]),"target");assert_eq!(fs::read_to_string(&file).unwrap(),"unstaged\n");assert_eq!(git(root.path(),&["show",":a.txt"]),"staged");
    assert_eq!(fs::read(root.path().join("tracked.bin")).unwrap(),b"\0new\xff");assert_eq!(fs::read_to_string(root.path().join("untouched.txt")).unwrap(),"untracked");assert!(git(root.path(),&["stash","list"]).is_empty());
    assert!(root.path().join(".git/nanobug/shelves/blobs").is_dir());
    let Reply::Preservations{records}=request(root.path(),Operation::Preservations).result.unwrap()else{panic!()};assert!(records.is_empty());
    git(root.path(),&["reset","--hard","HEAD"]);git(root.path(),&["switch","main"]);
    fs::write(root.path().join("target.txt"),"never delete me").unwrap();let head=git(root.path(),&["rev-parse","HEAD"]);
    assert!(request(root.path(),operation()).result.is_err());assert_eq!(git(root.path(),&["rev-parse","HEAD"]),head);assert_eq!(fs::read_to_string(root.path().join("target.txt")).unwrap(),"never delete me");
}

#[test]
fn blocked_checkout_has_fixed_choices_and_failed_restore_survives_a_new_helper(){
    use nanobug_git_plugin::protocol::Reply;
    let root=repo();let path=root.path().join("a.txt");git(root.path(),&["switch","-c","target"]);
    fs::write(&path,"target\n").unwrap();git(root.path(),&["commit","-am","target"]);git(root.path(),&["switch","main"]);
    fs::write(&path,"my local\n").unwrap();
    let Reply::Blocked{operation,paths,force_allowed,..}=request(root.path(),Operation::Checkout{branch:"target".into()}).result.unwrap()else{panic!()};
    assert_eq!(paths,vec!["a.txt"]);assert!(force_allowed);assert_eq!(git(root.path(),&["branch","--show-current"]),"main");
    request(root.path(),Operation::Smart{operation,strategy:"stash".into(),force:false}).result.unwrap();
    let Reply::Preservations{records}=request(root.path(),Operation::Preservations).result.unwrap()else{panic!()};
    assert_eq!(records.len(),1);assert_eq!(records[0].state,"restore_conflict");
    let object=records[0].object.as_ref().unwrap();assert_eq!(git(root.path(),&["show",&format!("{object}:a.txt")]),"my local");
    assert!(request(root.path(),Operation::RestorePreserved{id:records[0].id.clone(),action:"resolved".into()}).result.is_err());
    fs::write(&path,"resolved\n").unwrap();git(root.path(),&["add","a.txt"]);
    request(root.path(),Operation::RestorePreserved{id:records[0].id.clone(),action:"resolved".into()}).result.unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(),"resolved\n");
    assert!(request(root.path(),Operation::RestorePreserved{id:records[0].id.clone(),action:"resolved".into()}).result.is_err());
}

#[test]
fn binary_and_deleted_comparisons_prepare_exact_host_file_operations(){
    use nanobug_git_plugin::protocol::{Reply,DiffSource};
    let root=repo();let path=root.path().join("image.bin");let original=b"\0binary\xff";
    fs::write(&path,original).unwrap();git(root.path(),&["add","."]);git(root.path(),&["commit","-m","binary"]);
    let head=git(root.path(),&["rev-parse","HEAD"]);let index=fs::read(root.path().join(".git/index")).unwrap();
    fs::remove_file(&path).unwrap();
    let Reply::Diff{diff}=request(root.path(),Operation::Diff{source:DiffSource::Unstaged,path:"image.bin".into()}).result.unwrap()else{panic!()};
    assert!(!diff.new.exists);assert_eq!(diff.old.binary.as_deref(),Some(original.as_slice()));assert!(diff.rows.is_empty());
    let plan=Operation::FilePlan{source:diff.source,path:diff.path,version:diff.version,delete:false};
    let Reply::FilePlan{file_operation}=request(root.path(),plan.clone()).result.unwrap()else{panic!()};
    let nanobug_plugin_sdk::FileOperation::SetContents{expected_sha256,contents,..}=file_operation else{panic!()};
    assert!(expected_sha256.is_none());assert_eq!(contents.as_deref(),Some(original.as_slice()));assert!(!path.exists());
    fs::write(&path,b"another writer").unwrap();assert!(request(root.path(),plan).result.is_err());
    let Reply::RevisionBlob{binary,..}=request(root.path(),Operation::RevisionBlob{revision:head,path:"image.bin".into()}).result.unwrap()else{panic!()};
    assert_eq!(binary.as_deref(),Some(original.as_slice()));assert_eq!(fs::read(root.path().join(".git/index")).unwrap(),index);
}

/// Reference forms create exactly the captured revision and never overwrite a duplicate name.
#[test]
fn selected_patch_compounds_gaps_applies_and_honors_export_options() {
    let root=repo();
    fs::create_dir(root.path().join("dir")).unwrap();
    fs::write(root.path().join("dir/中文.txt"),"base\n").unwrap();
    git(root.path(),&["add","."]);git(root.path(),&["commit","-m","base"]);
    let baseline=git(root.path(),&["rev-parse","HEAD"]);
    let mut commits=Vec::new();
    for text in ["first\n","middle\n","last\n"] {
        fs::write(root.path().join("dir/中文.txt"),text).unwrap();git(root.path(),&["commit","-am",text.trim()]);
        commits.push(git(root.path(),&["rev-parse","HEAD"]));
    }
    let operation=|base:&str,reverse,encoding:&str,destination:Option<String>,overwrite|Operation::ExportPatch{
        commits:vec![commits[2].clone(),commits[0].clone()],base:base.into(),reverse,encoding:encoding.into(),destination,overwrite};
    let nanobug_git_plugin::protocol::Reply::Patch{text}=request(root.path(),operation("",false,"UTF-8",None,false)).result.unwrap() else{panic!()};
    assert!(text.contains("+last")&&text.contains("-base")&&!text.contains("+first"));
    let artifact=tempfile::tempdir().unwrap();let patch=artifact.path().join("export.patch");
    fs::write(&patch,&text).unwrap();git(root.path(),&["checkout","--detach",&baseline]);
    git(root.path(),&["apply",patch.to_str().unwrap()]);
    assert_eq!(fs::read_to_string(root.path().join("dir/中文.txt")).unwrap(),"last\n");
    let reversed=artifact.path().join("reverse.patch");
    assert!(request(root.path(),operation("dir",true,"UTF-8",Some(reversed.to_string_lossy().into()),false)).result.is_ok());
    let reverse_text=fs::read_to_string(&reversed).unwrap();assert!(reverse_text.contains("+base")&&!reverse_text.contains("a/dir/"));
    assert!(request(root.path(),operation("",true,"UTF-8",Some(reversed.to_string_lossy().into()),false)).result.is_err());
    assert!(request(root.path(),operation("",true,"UTF-16LE",Some(reversed.to_string_lossy().into()),true)).result.is_ok());
    assert_eq!(&fs::read(&reversed).unwrap()[..2],&[0xff,0xfe]);
    assert!(request(root.path(),operation("../escape",false,"UTF-8",None,false)).result.is_err());
}

/// Reference forms create exactly the captured revision and never overwrite a duplicate name.
#[test]
fn reference_forms_preserve_start_checkout_and_annotation() {
    let root=repo();
    let oid=git(root.path(), &["rev-parse","HEAD"]);
    let create=|name:&str, tag, checkout, message:Option<String>| Operation::CreateReference {
        name:name.into(),start:oid.clone(),tag,checkout,message
    };
    assert!(request(root.path(),create("新分支",false,true,None)).result.is_ok());
    assert_eq!(git(root.path(), &["symbolic-ref","--short","HEAD"]),"新分支");
    assert!(request(root.path(),create("v-form",true,false,Some("发布说明".into()))).result.is_ok());
    assert_eq!(git(root.path(), &["rev-parse","v-form^{commit}"]),oid);
    assert_eq!(git(root.path(), &["cat-file","-t","v-form"]),"tag");
    assert!(request(root.path(),create("v-form",true,false,None)).result.is_err());
    assert!(request(root.path(),create("bad..name",false,false,None)).result.is_err());
    assert!(request(root.path(),Operation::RenameReference {branch:"新分支".into(),name:"renamed".into(),unset_upstream:false}).result.is_ok());
    assert_eq!(git(root.path(), &["symbolic-ref","--short","HEAD"]),"renamed");
}

#[test]
fn delete_reference_recovers_oid_without_replacing_an_existing_name() {
    let root=repo(); let oid=git(root.path(),&["rev-parse","HEAD"]);
    git(root.path(),&["branch","topic"]);
    assert!(request(root.path(),Operation::DeleteReference{reference:"refs/heads/topic".into(),oid:oid.clone(),force:false}).result.is_ok());
    assert!(request(root.path(),Operation::RestoreReference{reference:"refs/heads/topic".into(),oid:oid.clone()}).result.is_ok());
    assert_eq!(git(root.path(),&["rev-parse","topic"]),oid);
    assert!(request(root.path(),Operation::RestoreReference{reference:"refs/heads/topic".into(),oid:oid.clone()}).result.is_err());
    git(root.path(),&["config","nanobug.protectedBranches","topic"]);
    assert!(request(root.path(),Operation::DeleteReference{reference:"refs/heads/topic".into(),oid,force:true}).result.is_err());
}

#[test]
fn remote_delete_uses_lease_and_explicit_recovery() {
    let root=repo(); let remote=tempfile::tempdir().unwrap();
    git(remote.path(),&["init","--bare","-b","main"]);
    git(root.path(),&["remote","add","origin",remote.path().to_str().unwrap()]);
    git(root.path(),&["push","origin","HEAD:refs/heads/topic"]);
    let oid=git(root.path(),&["rev-parse","HEAD"]);
    let reference="refs/remotes/origin/topic";
    assert!(request(root.path(),Operation::DeleteReference{reference:reference.into(),oid:oid.clone(),force:false}).result.is_ok());
    assert!(git(remote.path(),&["for-each-ref","--format=%(refname)","refs/heads/topic"]).is_empty());
    assert!(request(root.path(),Operation::RestoreReference{reference:reference.into(),oid:oid.clone()}).result.is_ok());
    assert_eq!(git(remote.path(),&["rev-parse","refs/heads/topic"]),oid);
    assert!(request(root.path(),Operation::RestoreReference{reference:reference.into(),oid}).result.is_err());
}

#[test]
fn branch_range_is_directional_and_cannot_escape_its_immutable_bounds() {
    use nanobug_git_plugin::protocol::Reply;
    let root=repo(); let base=git(root.path(),&["rev-parse","HEAD"]);
    git(root.path(),&["commit","--allow-empty","-m","next"]); let tip=git(root.path(),&["rev-parse","HEAD"]);
    let range=|a:&str,b:&str|Operation::History{reference:format!("range:{a}:{b}"),skip:0,limit:10};
    let Reply::History{commits,..}=request(root.path(),range(&base,&tip)).result.unwrap() else{panic!()};
    assert_eq!(commits.iter().map(|commit|&commit.oid).collect::<Vec<_>>(),vec![&tip]);
    let Reply::History{commits,..}=request(root.path(),range(&tip,&base)).result.unwrap() else{panic!()};
    assert!(commits.is_empty());
    assert!(request(root.path(),range("HEAD","--all")).result.is_err());
}

#[test]
fn revision_tree_reads_only_requested_directory_and_exact_blob() {
    use nanobug_git_plugin::protocol::Reply;
    let root=repo();fs::create_dir(root.path().join("nested")).unwrap();fs::write(root.path().join("nested/旧.md"),"旧内容\n").unwrap();
    git(root.path(),&["add","."]);git(root.path(),&["commit","-m","tree"]);let revision=git(root.path(),&["rev-parse","HEAD"]);
    fs::write(root.path().join("nested/旧.md"),"本地未保存快照之外\n").unwrap();
    let Reply::RevisionTree{entries,..}=request(root.path(),Operation::RevisionTree{revision:revision.clone(),path:String::new(),skip:0}).result.unwrap() else{panic!()};
    assert!(entries.iter().any(|entry|entry.path=="nested"&&entry.kind=="tree"));
    assert!(!entries.iter().any(|entry|entry.path.contains('/')));
    let Reply::RevisionTree{entries,..}=request(root.path(),Operation::RevisionTree{revision:revision.clone(),path:"nested".into(),skip:0}).result.unwrap() else{panic!()};
    assert_eq!(entries[0].path,"nested/旧.md");
    let Reply::RevisionBlob{text,..}=request(root.path(),Operation::RevisionBlob{revision,path:"nested/旧.md".into()}).result.unwrap() else{panic!()};
    assert_eq!(text,"旧内容\n");
}

#[test]
fn related_navigation_uses_real_parents_and_children() {
    use nanobug_git_plugin::protocol::Reply;
    let root=repo();let base=git(root.path(),&["rev-parse","HEAD"]);
    git(root.path(),&["commit","--allow-empty","-m","child"]);let child=git(root.path(),&["rev-parse","HEAD"]);
    let Reply::Related{targets}=request(root.path(),Operation::Related{commit:child.clone(),children:false}).result.unwrap() else{panic!()};
    assert_eq!(targets,vec![base.clone()]);
    let Reply::Related{targets}=request(root.path(),Operation::Related{commit:base,children:true}).result.unwrap() else{panic!()};
    assert_eq!(targets,vec![child]);
}

#[test]
fn revision_checkout_keeps_local_changes_and_plan_cannot_replay() {
    use nanobug_git_plugin::protocol::{OperationPlan,Reply,RepositoryVersion};
    let root=repo();
    let Reply::Snapshot{snapshot}=request(root.path(),Operation::Snapshot).result.unwrap() else {panic!()};
    let oid=snapshot.head.clone().unwrap();
    let plan=Operation::ExecutePlan{plan:Box::new(OperationPlan{id:"checkout-fixture-1".into(),
        expected:RepositoryVersion{head:snapshot.head,branch:snapshot.branch,target:None},
        operation:Operation::CheckoutRevision{revision:oid.clone()}})};
    assert!(request(root.path(),plan.clone()).result.is_ok());
    assert!(!Command::new(git_path()).args(["symbolic-ref","--quiet","HEAD"]).current_dir(root.path()).status().unwrap().success());
    assert!(request(root.path(),plan).result.is_err(),"same operation cannot replay");
    git(root.path(), &["switch","main"]);
    fs::write(root.path().join("a.txt"),"second\n").unwrap();
    git(root.path(), &["commit","-am","second"]);
    fs::write(root.path().join("a.txt"),"unsaved local content\n").unwrap();
    assert!(matches!(request(root.path(),Operation::CheckoutRevision{revision:oid}).result,Ok(Reply::Blocked{..})));
    assert_eq!(fs::read_to_string(root.path().join("a.txt")).unwrap(),"unsaved local content\n");
}

/// Send a frozen UI target through the same standalone helper entry point.
fn request_checked(root: &Path, operation: Operation, expected: Option<nanobug_git_plugin::protocol::RepositoryVersion>) -> Response {
    let mut child = Command::new(env!("CARGO_BIN_EXE_nanobug-git-helper"))
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            &serde_json::to_vec(&Request {
                git_path: git_path(),
                operation,
                expected,
            })
            .unwrap(),
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error|panic!("{error}: {}",String::from_utf8_lossy(&output.stdout)))
}

/// A branch moved after a menu opened must not be signed out, even if HEAD stayed unchanged.
#[test]
fn fixed_menu_write_rejects_moved_reference_and_wrong_worktree() {
    use nanobug_git_plugin::protocol::{Reply, RepositoryTarget, RepositoryVersion};
    let root=repo();
    git(root.path(), &["branch","topic"]);
    let Reply::Snapshot{snapshot}=request(root.path(),Operation::Snapshot).result.unwrap() else {panic!()};
    let reference=snapshot.references.iter().find(|reference|reference.name=="refs/heads/topic").unwrap().clone();
    let expected=RepositoryVersion{head:snapshot.head.clone(),branch:snapshot.branch.clone(),target:Some(RepositoryTarget{
        root:snapshot.root.clone(),common_dir:snapshot.common_dir.clone(),reference:Some(reference)})};
    git(root.path(), &["checkout","topic"]);
    fs::write(root.path().join("a.txt"),"topic\n").unwrap();
    git(root.path(), &["commit","-am","topic"]);
    git(root.path(), &["checkout","main"]);
    let response=request_checked(root.path(),Operation::Checkout{branch:"topic".into()},Some(expected.clone()));
    assert!(response.result.unwrap_err().message.contains("菜单目标"));
    assert_eq!(git(root.path(), &["branch","--show-current"]),"main");
    let other=repo();
    let response=request_checked(other.path(),Operation::CreateBranch{name:"must-not-exist".into(),start:"HEAD".into()},Some(expected));
    assert!(response.result.is_err());
    assert!(!git(other.path(), &["branch","--list"]).contains("must-not-exist"));
}

/// 独立 Git 命令仅用于构造夹具和检查持久化事实。
fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new(git_path())
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// 创建包含一个提交的真实工作区。
fn repo() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-b", "main"]);
    git(root.path(), &["config", "core.autocrlf", "false"]);
    git(root.path(), &["config", "user.name", "Test"]);
    git(
        root.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    fs::write(root.path().join("a.txt"), "base\n").unwrap();
    git(root.path(), &["add", "."]);
    git(root.path(), &["commit", "-m", "base"]);
    root
}

/// 创建、签出和重命名通过真正的引用验证；当前分支和名称冲突不会被覆盖。
#[test]
fn local_branch_menu_operations_preserve_protected_references() {
    let root = repo();
    let initial = git(root.path(), &["rev-parse", "HEAD"]);
    request(
        root.path(),
        Operation::CreateBranch {
            name: "feat/中文/v1".into(),
            start: "refs/heads/main".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(git(root.path(), &["branch", "--show-current"]), "main");
    request(
        root.path(),
        Operation::Checkout {
            branch: "refs/heads/feat/中文/v1".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(root.path(), &["branch", "--show-current"]),
        "feat/中文/v1"
    );
    assert!(
        request(
            root.path(),
            Operation::DeleteBranch {
                branch: "feat/中文/v1".into()
            }
        )
        .result
        .is_err()
    );
    assert!(
        request(
            root.path(),
            Operation::RenameBranch {
                branch: "feat/中文/v1".into(),
                name: "main".into()
            }
        )
        .result
        .is_err()
    );
    request(
        root.path(),
        Operation::RenameBranch {
            branch: "feat/中文/v1".into(),
            name: "feat/renamed".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(root.path(), &["branch", "--show-current"]),
        "feat/renamed"
    );
    assert!(
        request(
            root.path(),
            Operation::CreateBranch {
                name: "../invalid".into(),
                start: "HEAD".into()
            }
        )
        .result
        .is_err()
    );
    request(
        root.path(),
        Operation::Checkout {
            branch: "main".into(),
        },
    )
    .result
    .unwrap();
    request(
        root.path(),
        Operation::DeleteBranch {
            branch: "feat/renamed".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(
            root.path(),
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        "refs/heads/main"
    );
    assert_eq!(git(root.path(), &["rev-parse", "HEAD"]), initial);
}

/// Fetch 不触碰当前工作区；远程签出复用正确跟踪分支，同名非跟踪分支绝不改绑。
#[test]
fn fetch_and_remote_checkout_preserve_worktree_and_tracking_identity() {
    let producer = repo();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-b", "main"]);
    git(
        producer.path(),
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(
        producer.path(),
        &["push", "--set-upstream", "origin", "main"],
    );
    let client = tempfile::tempdir().unwrap();
    git(
        client.path(),
        &["clone", remote.path().to_str().unwrap(), "."],
    );
    git(producer.path(), &["branch", "feat/xiaoming/v1"]);
    git(producer.path(), &["push", "origin", "feat/xiaoming/v1"]);
    let before = git(client.path(), &["rev-parse", "HEAD"]);
    fs::write(client.path().join("untracked.txt"), "keep local\n").unwrap();
    request(
        client.path(),
        Operation::Fetch {
            remote: "origin".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(git(client.path(), &["rev-parse", "HEAD"]), before);
    assert_eq!(
        fs::read_to_string(client.path().join("untracked.txt")).unwrap(),
        "keep local\n"
    );
    git(client.path(), &["branch", "feat/xiaoming/v1"]);
    assert!(
        request(
            client.path(),
            Operation::CheckoutRemote {
                reference: "refs/remotes/origin/feat/xiaoming/v1".into(),
                local_name: None
            }
        )
        .result
        .is_err()
    );
    assert_eq!(git(client.path(), &["branch", "--show-current"]), "main");
    request(
        client.path(),
        Operation::CheckoutRemote {
            reference: "refs/remotes/origin/feat/xiaoming/v1".into(),
            local_name: Some("other-local".into()),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(client.path(), &["branch", "--show-current"]),
        "other-local"
    );
    assert_eq!(
        git(
            client.path(),
            &["rev-parse", "--symbolic-full-name", "@{upstream}"]
        ),
        "refs/remotes/origin/feat/xiaoming/v1"
    );
    let branches = git(
        client.path(),
        &["for-each-ref", "--format=%(refname)", "refs/heads"],
    );
    request(
        client.path(),
        Operation::Checkout {
            branch: "main".into(),
        },
    )
    .result
    .unwrap();
    request(
        client.path(),
        Operation::CheckoutRemote {
            reference: "refs/remotes/origin/feat/xiaoming/v1".into(),
            local_name: None,
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(client.path(), &["branch", "--show-current"]),
        "other-local"
    );
    assert_eq!(
        git(
            client.path(),
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        branches
    );
    let output = Command::new(git_path())
        .current_dir(client.path())
        .args(["config", "--get", "branch.feat/xiaoming/v1.remote"])
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "same-name non-tracking branch was rebound"
    );
}

/// 在目标远程分支尚不存在时先保存关联，推送和失败重试都只使用已有本地提交。
#[test]
fn explicit_upstream_push_and_retry_do_not_create_commits() {
    let root = repo();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-b", "main"]);
    git(
        root.path(),
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    let initial = git(root.path(), &["rev-parse", "HEAD"]);
    assert!(request(root.path(), Operation::Push).result.is_err());
    request(
        root.path(),
        Operation::SetUpstream {
            remote: "origin".into(),
            branch: "publish/new".into(),
        },
    )
    .result
    .unwrap();
    assert_eq!(
        git(root.path(), &["config", "--get", "branch.main.remote"]),
        "origin"
    );
    assert_eq!(
        git(root.path(), &["config", "--get", "branch.main.merge"]),
        "refs/heads/publish/new"
    );
    assert_eq!(
        git(
            remote.path(),
            &["for-each-ref", "--format=%(refname)", "refs/heads"]
        ),
        ""
    );
    request(root.path(), Operation::Push).result.unwrap();
    assert_eq!(
        git(remote.path(), &["rev-parse", "refs/heads/publish/new"]),
        initial
    );
    // 另一工作区推进远端，本地落后 push 必须拒绝；重试没有本地 commit 副作用。
    let other = tempfile::tempdir().unwrap();
    git(
        other.path(),
        &[
            "clone",
            "--branch",
            "publish/new",
            remote.path().to_str().unwrap(),
            ".",
        ],
    );
    git(other.path(), &["config", "user.name", "Test"]);
    git(
        other.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    fs::write(other.path().join("remote.txt"), "remote\n").unwrap();
    git(other.path(), &["add", "."]);
    git(other.path(), &["commit", "-m", "remote"]);
    git(other.path(), &["push"]);
    let remote_head = git(remote.path(), &["rev-parse", "refs/heads/publish/new"]);
    for _ in 0..2 {
        assert!(request(root.path(), Operation::Push).result.is_err());
    }
    assert_eq!(git(root.path(), &["rev-parse", "HEAD"]), initial);
    assert_eq!(git(root.path(), &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(
        git(remote.path(), &["rev-parse", "refs/heads/publish/new"]),
        remote_head
    );
    assert!(
        request(
            root.path(),
            Operation::SetUpstream {
                remote: "missing".into(),
                branch: "main".into()
            }
        )
        .result
        .is_err()
    );
    assert_eq!(
        git(root.path(), &["config", "--get", "branch.main.merge"]),
        "refs/heads/publish/new"
    );
}

/// 快进拉取保留本地阻碍内容，明确拒绝分叉，且覆盖用户配置的自动 rebase。
#[test]
fn pull_fast_forward_rejects_divergence_and_preserves_local_content() {
    let producer = repo();
    assert!(
        request(producer.path(), Operation::PullFastForward)
            .result
            .is_err()
    );
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-b", "main"]);
    git(
        producer.path(),
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(
        producer.path(),
        &["push", "--set-upstream", "origin", "main"],
    );
    let client = tempfile::tempdir().unwrap();
    git(
        client.path(),
        &["clone", remote.path().to_str().unwrap(), "."],
    );
    git(client.path(), &["config", "user.name", "Test"]);
    git(
        client.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    git(client.path(), &["config", "pull.rebase", "true"]);
    git(client.path(), &["config", "core.autocrlf", "false"]);
    fs::write(producer.path().join("a.txt"), "remote one\n").unwrap();
    git(producer.path(), &["commit", "-am", "remote one"]);
    git(producer.path(), &["push"]);
    let old = git(client.path(), &["rev-parse", "HEAD"]);
    fs::write(client.path().join("a.txt"), "unsaved local\n").unwrap();
    assert!(
        request(client.path(), Operation::PullFastForward)
            .result
            .is_err()
    );
    assert_eq!(git(client.path(), &["rev-parse", "HEAD"]), old);
    assert_eq!(
        fs::read_to_string(client.path().join("a.txt")).unwrap(),
        "unsaved local\n"
    );
    git(client.path(), &["restore", "a.txt"]);
    request(client.path(), Operation::PullFastForward)
        .result
        .unwrap();
    assert_eq!(
        git(client.path(), &["rev-parse", "HEAD"]),
        git(producer.path(), &["rev-parse", "HEAD"])
    );
    assert_eq!(
        fs::read_to_string(client.path().join("a.txt")).unwrap(),
        "remote one\n"
    );
    fs::write(client.path().join("local.txt"), "local commit\n").unwrap();
    git(client.path(), &["add", "."]);
    git(client.path(), &["commit", "-m", "local"]);
    fs::write(producer.path().join("remote.txt"), "another remote\n").unwrap();
    git(producer.path(), &["add", "."]);
    git(producer.path(), &["commit", "-m", "remote two"]);
    git(producer.path(), &["push"]);
    let before = git(client.path(), &["rev-parse", "HEAD"]);
    let index = fs::read(client.path().join(".git/index")).unwrap();
    let failure = request(client.path(), Operation::PullFastForward)
        .result
        .unwrap_err();
    assert!(
        failure.code.is_some(),
        "must preserve the actual Git failure"
    );
    assert_eq!(git(client.path(), &["rev-parse", "HEAD"]), before);
    assert_eq!(fs::read(client.path().join(".git/index")).unwrap(), index);
    assert!(!client.path().join(".git/MERGE_HEAD").exists());
    assert!(!client.path().join(".git/rebase-merge").exists());
    assert!(!client.path().join(".git/rebase-apply").exists());
}
