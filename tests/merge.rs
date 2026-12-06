//! Real branch merge fixtures exercise the shipped helper protocol.

use nanobug_git_plugin::protocol::*;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn git_path() -> String {
    String::from_utf8(
        Command::new("where.exe")
            .arg("git.exe")
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .lines()
    .next()
    .unwrap()
    .into()
}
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
fn request(root: &Path, operation: Operation) -> Response {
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
                expected: None,
            })
            .unwrap(),
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn smart_merge_waits_for_completion_before_restoring_and_abort_restores_original_changes(){
    for strategy in ["stash","shelve"] {
        let folder=tempfile::tempdir().unwrap();let root=folder.path();
        git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);
        git(root,&["config","core.autocrlf","false"]);
        std::fs::write(root.join("a"),"base\n").unwrap();std::fs::write(root.join("local"),"base\n").unwrap();git(root,&["add","."]);git(root,&["commit","-m","base"]);
        git(root,&["switch","-c","incoming"]);std::fs::write(root.join("a"),"incoming\n").unwrap();git(root,&["commit","-am","incoming"]);
        git(root,&["switch","main"]);std::fs::write(root.join("a"),"current\n").unwrap();git(root,&["commit","-am","current"]);
        let head=git(root,&["rev-parse","HEAD"]);std::fs::write(root.join("a"),"unsaved local\n").unwrap();std::fs::write(root.join("local"),"retained\n").unwrap();
        let op=Operation::StartMerge{reference:"incoming".into(),expected_head:head.clone()};
        assert!(matches!(request(root,op.clone()).result.unwrap(),Reply::Blocked{force_allowed:false,..}));
        let Reply::Updated{snapshot,..}=request(root,Operation::Smart{operation:Box::new(op),strategy:strategy.into(),force:false}).result.unwrap()else{panic!("smart merge")};
        assert!(snapshot.merge.unwrap().plugin_started);
        assert_eq!(std::fs::read_to_string(root.join("local")).unwrap(),"base\n");
        let Reply::Preservations{records}=request(root,Operation::Preservations).result.unwrap()else{panic!()};
        assert_eq!(records[0].state,"waiting_operation");
        request(root,Operation::AbortMerge).result.unwrap();
        assert_eq!(git(root,&["rev-parse","HEAD"]),head);
        assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(),"unsaved local\n");
        assert_eq!(std::fs::read_to_string(root.join("local")).unwrap(),"retained\n");
        assert!(request(root,Operation::AbortMerge).result.is_err());
        let Reply::Preservations{records}=request(root,Operation::Preservations).result.unwrap()else{panic!()};assert!(records.is_empty());
    }
}

#[test]
fn rebase_continues_real_step_after_helper_restart_and_abort_preserves_original_head(){
    for abort in [false,true] {
        let folder=tempfile::tempdir().unwrap();let root=folder.path();
        git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);git(root,&["config","core.autocrlf","false"]);
        std::fs::write(root.join("a"),"base\n").unwrap();git(root,&["add","."]);git(root,&["commit","-m","base"]);
        git(root,&["switch","-c","topic"]);std::fs::write(root.join("a"),"topic\n").unwrap();git(root,&["commit","-am","topic"]);let original=git(root,&["rev-parse","HEAD"]);
        git(root,&["switch","main"]);std::fs::write(root.join("a"),"main\n").unwrap();git(root,&["commit","-am","main"]);let base=git(root,&["rev-parse","HEAD"]);git(root,&["switch","topic"]);
        let Reply::Updated{snapshot,..}=request(root,Operation::Rebase{reference:base.clone()}).result.unwrap()else{panic!()};
        let merge=snapshot.merge.unwrap();assert_eq!(merge.operation,"rebase");assert!(merge.plugin_started);
        if !abort {
            let Reply::MergeFile{file}=request(root,Operation::MergeFile{path:"a".into()}).result.unwrap()else{panic!()};
            assert_eq!(file.current.text,"main\n");assert_eq!(file.incoming.text,"topic\n");
            request(root,Operation::SaveMergeFile{path:file.path,version:file.version,result:"both\n".into(),advance:false}).result.unwrap();
        }
        let Reply::Updated{snapshot,..}=request(root,Operation::ContinueOperation{action:if abort{"abort"}else{"continue"}.into()}).result.unwrap()else{panic!()};
        assert!(snapshot.merge.is_none());assert_eq!(git(root,&["branch","--show-current"]),"topic");
        if abort{assert_eq!(git(root,&["rev-parse","HEAD"]),original);}else{assert_eq!(git(root,&["rev-parse","HEAD^"]),base);assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(),"both\n");}
        assert!(request(root,Operation::ContinueOperation{action:"continue".into()}).result.is_err());
    }
}

#[test]
fn checkout_rebase_uses_original_branch_as_base_without_moving_it(){
    let folder=tempfile::tempdir().unwrap();let root=folder.path();
    git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);
    std::fs::write(root.join("base"),"base").unwrap();git(root,&["add","."]);git(root,&["commit","-m","base"]);
    git(root,&["switch","-c","topic"]);std::fs::write(root.join("topic"),"topic").unwrap();git(root,&["add","."]);git(root,&["commit","-m","topic"]);
    git(root,&["switch","main"]);std::fs::write(root.join("main"),"main").unwrap();git(root,&["add","."]);git(root,&["commit","-m","main"]);let base=git(root,&["rev-parse","HEAD"]);
    request(root,Operation::CheckoutRebase{reference:"refs/heads/topic".into(),base:base.clone(),base_ref:Some("refs/heads/main".into()),local_name:None}).result.unwrap();
    assert_eq!(git(root,&["branch","--show-current"]),"topic");assert_eq!(git(root,&["rev-parse","HEAD^"]),base);assert_eq!(git(root,&["rev-parse","main"]),base);
}

#[test]
fn update_fetches_exact_upstream_and_integrates_divergence_with_selected_method(){
    for rebase in [false,true]{
        let folder=tempfile::tempdir().unwrap();let root=folder.path();let remote=tempfile::tempdir().unwrap();git(remote.path(),&["init","--bare"]);
        git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);
        std::fs::write(root.join("base"),"base").unwrap();git(root,&["add","."]);git(root,&["commit","-m","base"]);
        git(root,&["remote","add","origin",remote.path().to_str().unwrap()]);git(root,&["push","-u","origin","main"]);
        git(root,&["switch","-c","peer"]);std::fs::write(root.join("peer"),"peer").unwrap();git(root,&["add","."]);git(root,&["commit","-m","peer"]);let peer=git(root,&["rev-parse","HEAD"]);git(root,&["push","origin","HEAD:main"]);
        git(root,&["switch","main"]);std::fs::write(root.join("local"),"local").unwrap();git(root,&["add","."]);git(root,&["commit","-m","local"]);let local=git(root,&["rev-parse","HEAD"]);
        request(root,Operation::Update{remote:None,branch:None,rebase,set_upstream:false}).result.unwrap();
        assert_eq!(git(remote.path(),&["rev-parse","main"]),peer);
        if rebase{assert_eq!(git(root,&["rev-parse","HEAD^"]),peer);}else{assert_eq!(git(root,&["rev-parse","HEAD^1"]),local);assert_eq!(git(root,&["rev-parse","HEAD^2"]),peer);}
        assert!(root.join("local").exists()&&root.join("peer").exists());
        let head=git(root,&["rev-parse","HEAD"]);
        assert!(request(root,Operation::Update{remote:Some("origin".into()),branch:Some("missing".into()),rebase,set_upstream:false}).result.is_err());
        assert_eq!(git(root,&["rev-parse","HEAD"]),head);
    }
}

/// A ref-transaction hook models an external same-OID branch switch while fetch completes.
#[test]
fn update_rechecks_branch_identity_after_fetch_before_setting_upstream() {
    let folder=tempfile::tempdir().unwrap(); let root=folder.path();
    let remote=tempfile::tempdir().unwrap(); git(remote.path(),&["init","--bare"]);
    git(root,&["init","-b","main"]); git(root,&["config","user.name","Test"]);
    git(root,&["config","user.email","test@example.invalid"]);
    git(root,&["commit","--allow-empty","-m","base"]);
    git(root,&["remote","add","origin",remote.path().to_str().unwrap()]);
    git(root,&["push","origin","main"]);
    let head=git(root,&["rev-parse","HEAD"]);
    git(root,&["branch","other"]);
    git(root,&["switch","-c","peer"]);
    git(root,&["commit","--allow-empty","-m","incoming"]);
    git(root,&["push","origin","HEAD:main"]);
    git(root,&["switch","main"]);
    git(root,&["update-ref","refs/remotes/origin/main",&head]);
    std::fs::write(root.join(".git/hooks/reference-transaction"),
        "#!/bin/sh\n[ \"$1\" = committed ] || exit 0\nwhile read old new name; do\n  if [ \"$name\" = refs/remotes/origin/main ]; then git symbolic-ref HEAD refs/heads/other; fi\ndone\n").unwrap();
    let response=request(root,Operation::Update {remote:Some("origin".into()),branch:Some("main".into()),rebase:false,set_upstream:true});
    assert!(response.result.is_err(),"same-OID branch switch must stop integration");
    assert_eq!(git(root,&["branch","--show-current"]),"other");
    assert_eq!(git(root,&["rev-parse","HEAD"]),head);
    assert!(!Command::new(git_path()).current_dir(root).args(["config","--get","branch.other.remote"]).output().unwrap().status.success());
}

/// Every request launches a new helper: preserved dirty edits survive both integration and restore conflicts.
#[test]
fn rebase_and_update_preservation_survive_restarts_and_restore_conflicts() {
    for strategy in ["stash","shelve"] { for mode in ["rebase","update-merge","update-rebase"] {
        let folder=tempfile::tempdir().unwrap();let root=folder.path();
        let remote=tempfile::tempdir().unwrap();git(remote.path(),&["init","--bare"]);
        git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);
        git(root,&["config","core.autocrlf","false"]);
        std::fs::write(root.join("a"),"base\n").unwrap();std::fs::write(root.join("local"),"base\n").unwrap();
        git(root,&["add","."]);git(root,&["commit","-m","base"]);
        git(root,&["remote","add","origin",remote.path().to_str().unwrap()]);git(root,&["push","-u","origin","main"]);
        git(root,&["switch","-c","incoming"]);std::fs::write(root.join("a"),"incoming\n").unwrap();git(root,&["commit","-am","incoming"]);
        git(root,&["push","origin","HEAD:main"]);
        git(root,&["switch","main"]);std::fs::write(root.join("a"),"current\n").unwrap();git(root,&["commit","-am","current"]);
        std::fs::write(root.join("a"),"unsaved local\n").unwrap();std::fs::write(root.join("local"),"retained\n").unwrap();
        let operation=if mode=="rebase"{Operation::Rebase{reference:"incoming".into()}}
            else{Operation::Update{remote:None,branch:None,rebase:mode=="update-rebase",set_upstream:false}};
        let Reply::Blocked{operation,..}=request(root,operation).result.unwrap()else{panic!("{strategy}/{mode}: must preserve dirty changes")};
        let Reply::Updated{snapshot,..}=request(root,Operation::Smart{operation,strategy:strategy.into(),force:false}).result.unwrap()else{panic!()};
        assert!(snapshot.merge.is_some(),"{strategy}/{mode}");
        let Reply::Preservations{records}=request(root,Operation::Preservations).result.unwrap()else{panic!()};
        assert_eq!(records[0].state,"waiting_operation");let id=records[0].id.clone();
        let Reply::MergeFile{file}=request(root,Operation::MergeFile{path:"a".into()}).result.unwrap()else{panic!()};
        request(root,Operation::SaveMergeFile{path:file.path,version:file.version,result:"resolved integration\n".into(),advance:false}).result.unwrap();
        request(root,if mode=="update-merge"{Operation::FinishMerge}else{Operation::ContinueOperation{action:"continue".into()}}).result.unwrap();
        let integrated=git(root,&["rev-parse","HEAD"]);
        let Reply::Preservations{records}=request(root,Operation::Preservations).result.unwrap()else{panic!()};
        assert_eq!(records[0].id,id);assert_eq!(records[0].state,"restore_conflict","{strategy}/{mode}");
        // Resolve only the restoration; confirming it must never repeat merge/rebase or commit.
        std::fs::write(root.join("a"),"resolved integration and local\n").unwrap();
        std::fs::write(root.join("local"),"retained\n").unwrap();git(root,&["add","a","local"]);
        request(root,Operation::RestorePreserved{id,action:"resolved".into()}).result.unwrap();
        let Reply::Preservations{records}=request(root,Operation::Preservations).result.unwrap()else{panic!()};assert!(records.is_empty());
        assert_eq!(git(root,&["rev-parse","HEAD"]),integrated);
        assert_eq!(std::fs::read_to_string(root.join("local")).unwrap(),"retained\n");
    }}
}

#[test]
fn cherry_pick_batch_orders_by_graph_and_continues_only_remaining_commits(){
    let folder=tempfile::tempdir().unwrap();let root=folder.path();
    git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);git(root,&["config","core.autocrlf","false"]);
    std::fs::write(root.join("a"),"base\n").unwrap();std::fs::write(root.join("b"),"base\n").unwrap();git(root,&["add","."]);git(root,&["commit","-m","base"]);
    git(root,&["switch","-c","source"]);std::fs::write(root.join("b"),"first\n").unwrap();git(root,&["commit","-am","first"]);let first=git(root,&["rev-parse","HEAD"]);
    std::fs::write(root.join("a"),"second\n").unwrap();git(root,&["commit","-am","second"]);let second=git(root,&["rev-parse","HEAD"]);
    git(root,&["switch","main"]);std::fs::write(root.join("a"),"conflict\n").unwrap();git(root,&["commit","-am","target"]);let target=git(root,&["rev-parse","HEAD"]);
    let Reply::Review{operation,..}=request(root,Operation::ReplayReview{items:vec![ReplayItem{oid:second.clone(),mainline:None},ReplayItem{oid:first,mainline:None}],revert:false}).result.unwrap()else{panic!()};
    let Reply::Updated{snapshot,..}=request(root,*operation).result.unwrap()else{panic!()};assert_eq!(snapshot.merge.unwrap().operation,"cherry-pick");
    assert_eq!(git(root,&["rev-parse","HEAD^"]),target);assert_eq!(std::fs::read_to_string(root.join("b")).unwrap(),"first\n");
    let Reply::MergeFile{file}=request(root,Operation::MergeFile{path:"a".into()}).result.unwrap()else{panic!()};
    request(root,Operation::SaveMergeFile{path:file.path,version:file.version,result:"resolved\n".into(),advance:false}).result.unwrap();
    let Reply::LocalChanges{snapshot,draft}=request(root,Operation::ContinueOperation{action:"continue".into()}).result.unwrap()else{panic!("conflict resolution must enter the commit form")};
    let stopped=snapshot.merge.as_ref().unwrap().stopped.clone().unwrap();
    let selections=snapshot.files.iter().map(|file|Selection{path:file.path.clone(),source:file.source.clone(),version:file.version.clone(),changes:None}).collect();
    let commit=Operation::CommitReplay{stopped,message:draft,selections,expected_head:snapshot.head};
    let Reply::Updated{snapshot,..}=request(root,commit.clone()).result.unwrap() else {panic!()};
    assert!(request(root,commit).result.is_err(),"confirmation is single-use after Git consumes its stopped marker");
    if snapshot.merge.is_some(){
        let Reply::Updated{snapshot,..}=request(root,Operation::ContinueOperation{action:"continue".into()}).result.unwrap()else{panic!()};assert!(snapshot.merge.is_none());
    }
    assert_eq!(git(root,&["rev-parse","HEAD~2"]),target);assert!(request(root,Operation::ContinueOperation{action:"continue".into()}).result.is_err());
}

#[test]
fn revert_conflict_commit_form_excludes_unchecked_files_and_preserves_their_staging(){
    let folder=tempfile::tempdir().unwrap();let root=folder.path();
    git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);git(root,&["config","core.autocrlf","false"]);
    for path in ["a","b","c"] {std::fs::write(root.join(path),"base\n").unwrap();}
    git(root,&["add","."]);git(root,&["commit","-m","base"]);
    for path in ["a","b"] {std::fs::write(root.join(path),"changed\n").unwrap();}
    git(root,&["commit","-am","revert this"]);let target=git(root,&["rev-parse","HEAD"]);
    std::fs::write(root.join("a"),"later\n").unwrap();git(root,&["commit","-am","later"]);let before=git(root,&["rev-parse","HEAD"]);
    request(root,Operation::Replay{items:vec![ReplayItem{oid:target.clone(),mainline:None}],revert:true}).result.unwrap();
    let Reply::MergeFile{file}=request(root,Operation::MergeFile{path:"a".into()}).result.unwrap() else {panic!()};
    request(root,Operation::SaveMergeFile{path:file.path,version:file.version,result:"base\n".into(),advance:false}).result.unwrap();
    let Reply::LocalChanges{snapshot,draft}=request(root,Operation::ContinueOperation{action:"continue".into()}).result.unwrap()else{panic!()};
    assert!(draft.contains("revert this"));
    let selected=snapshot.files.iter().find(|file|file.path=="a" && file.source==DiffSource::Staged).unwrap();
    let operation=Operation::CommitReplay{stopped:snapshot.merge.as_ref().unwrap().stopped.clone().unwrap(),message:"Reviewed inverse change".into(),
        selections:vec![Selection{path:selected.path.clone(),source:selected.source.clone(),version:selected.version.clone(),changes:None}],expected_head:snapshot.head};
    std::fs::write(root.join("c"),"unrelated\n").unwrap();git(root,&["add","c"]);
    // Repository hooks must not widen the user-reviewed file selection.
    std::fs::write(root.join(".git/hooks/pre-commit"),"#!/bin/sh\ngit add -A\n").unwrap();
    request(root,operation.clone()).result.unwrap();
    assert_eq!(git(root,&["show","HEAD:a"]),"base");assert_eq!(git(root,&["show","HEAD:b"]),"changed");assert_eq!(git(root,&["show","HEAD:c"]),"base");
    assert_eq!(git(root,&["log","-1","--format=%B"]),"Reviewed inverse change");
    assert_eq!(git(root,&["rev-parse","HEAD^"]),before);
    assert_eq!(git(root,&["diff","--cached","--name-only"]),"b\nc");
    assert_eq!(std::fs::read_to_string(root.join("b")).unwrap(),"base\n");
    assert_eq!(std::fs::read_to_string(root.join("c")).unwrap(),"unrelated\n");
    assert!(request(root,operation).result.is_err());
}

#[test]
fn clean_single_revert_waits_for_review_and_can_abort_or_commit_exact_selection(){
    for abort in [true,false] {
        let folder=tempfile::tempdir().unwrap();let root=folder.path();
        git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);
        for path in ["a","b"] {std::fs::write(root.join(path),"base\n").unwrap();}
        git(root,&["add","."]);git(root,&["commit","-m","base"]);
        for path in ["a","b"] {std::fs::write(root.join(path),"changed\n").unwrap();}
        git(root,&["commit","-am","change both"]);let before=git(root,&["rev-parse","HEAD"]);
        let Reply::LocalChanges{snapshot,..}=request(root,Operation::Replay{items:vec![ReplayItem{oid:before.clone(),mainline:None}],revert:true}).result.unwrap()else{panic!("clean revert must show the commit form")};
        assert_eq!(git(root,&["rev-parse","HEAD"]),before);
        if abort {
            request(root,Operation::ContinueOperation{action:"abort".into()}).result.unwrap();
            assert_eq!(git(root,&["rev-parse","HEAD"]),before);assert!(git(root,&["status","--porcelain"]).is_empty());
        }else{
            let file=snapshot.files.iter().find(|file|file.path=="a").unwrap();
            let commit=Operation::CommitReplay{stopped:before.clone(),message:"only a reversed".into(),selections:vec![Selection{path:file.path.clone(),source:file.source.clone(),version:file.version.clone(),changes:None}],expected_head:Some(before.clone())};
            git(root,&["switch","-c","other"]);
            assert!(request(root,commit.clone()).result.is_err(),"same OID on another branch cannot inherit the review");
            assert_eq!(git(root,&["rev-parse","HEAD"]),before);git(root,&["switch","main"]);
            request(root,commit).result.unwrap();
            assert_eq!(git(root,&["rev-parse","HEAD^"]),before);assert_eq!(git(root,&["show","HEAD:a"]),"base");assert_eq!(git(root,&["show","HEAD:b"]),"changed");assert_eq!(git(root,&["diff","--cached","--name-only"]),"b");
            let Reply::Snapshot{snapshot}=request(root,Operation::Snapshot).result.unwrap()else{panic!()};assert!(snapshot.merge.is_none());
        }
    }
}

#[test]
fn smart_replay_can_preserve_unchecked_resolution_before_remaining_members(){
    for strategy in ["stash","shelve"] {
        let folder=tempfile::tempdir().unwrap();let root=folder.path();
        git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);git(root,&["config","core.autocrlf","false"]);
        for path in ["a","b","c","local"]{std::fs::write(root.join(path),"base\n").unwrap();}
        git(root,&["add","."]);git(root,&["commit","-m","base"]);
        git(root,&["switch","-c","source"]);
        for path in ["a","b"]{std::fs::write(root.join(path),"incoming\n").unwrap();}
        git(root,&["commit","-am","first"]);let first=git(root,&["rev-parse","HEAD"]);
        std::fs::write(root.join("c"),"next\n").unwrap();git(root,&["commit","-am","second"]);let second=git(root,&["rev-parse","HEAD"]);
        git(root,&["switch","main"]);std::fs::write(root.join("a"),"current\n").unwrap();git(root,&["commit","-am","target"]);let target=git(root,&["rev-parse","HEAD"]);
        std::fs::write(root.join("local"),"original local work\n").unwrap();
        request(root,Operation::Smart{operation:Box::new(Operation::Replay{items:vec![ReplayItem{oid:first,mainline:None},ReplayItem{oid:second,mainline:None}],revert:false}),strategy:strategy.into(),force:false}).result.unwrap();
        let Reply::MergeFile{file}=request(root,Operation::MergeFile{path:"a".into()}).result.unwrap()else{panic!()};
        request(root,Operation::SaveMergeFile{path:file.path,version:file.version,result:"resolved\n".into(),advance:false}).result.unwrap();
        let Reply::LocalChanges{snapshot,draft}=request(root,Operation::ContinueOperation{action:"continue".into()}).result.unwrap()else{panic!()};
        let file=snapshot.files.iter().find(|file|file.path=="a"&&file.source==DiffSource::Staged).unwrap();
        request(root,Operation::CommitReplay{stopped:snapshot.merge.as_ref().unwrap().stopped.clone().unwrap(),message:draft,
            selections:vec![Selection{path:file.path.clone(),source:file.source.clone(),version:file.version.clone(),changes:None}],expected_head:snapshot.head}).result.unwrap();
        let Reply::Blocked{operation,..}=request(root,Operation::ContinueOperation{action:"continue".into()}).result.unwrap()else{panic!("unchecked staged file must not enter the next commit")};
        let reply=request(root,Operation::Smart{operation,strategy:strategy.into(),force:false}).result.unwrap();
        let Reply::Updated{snapshot,..}=reply else{panic!()};assert!(snapshot.merge.is_none());
        assert_eq!(git(root,&["rev-parse","HEAD~2"]),target);
        assert_eq!(git(root,&["show","HEAD:b"]),"base");assert_eq!(git(root,&["show","HEAD:c"]),"next");
        assert_eq!(std::fs::read_to_string(root.join("b")).unwrap(),"incoming\n");
        assert_eq!(git(root,&["diff","--cached","--name-only"]),"b");
        assert_eq!(std::fs::read_to_string(root.join("local")).unwrap(),"original local work\n");
        let Reply::Preservations{records}=request(root,Operation::Preservations).result.unwrap()else{panic!()};assert!(records.is_empty());
    }
}

#[test]
fn cherry_pick_merge_requires_explicit_parent_and_keeps_that_relative_patch(){
    let folder=tempfile::tempdir().unwrap();let root=folder.path();
    git(root,&["init","-b","main"]);git(root,&["config","user.name","Test"]);git(root,&["config","user.email","test@example.invalid"]);
    std::fs::write(root.join("base"),"base").unwrap();git(root,&["add","."]);git(root,&["commit","-m","base"]);
    git(root,&["switch","-c","topic"]);std::fs::write(root.join("topic"),"topic").unwrap();git(root,&["add","."]);git(root,&["commit","-m","topic"]);let topic=git(root,&["rev-parse","HEAD"]);
    git(root,&["switch","main"]);std::fs::write(root.join("main"),"main").unwrap();git(root,&["add","."]);git(root,&["commit","-m","main"]);git(root,&["merge","--no-ff","topic","-m","merge"]);let merged=git(root,&["rev-parse","HEAD"]);
    git(root,&["switch","-c","target",&topic]);
    let Reply::Choices{choices,..}=request(root,Operation::ReplayReview{items:vec![ReplayItem{oid:merged,mainline:None}],revert:false}).result.unwrap()else{panic!()};assert_eq!(choices.len(),2);
    let Reply::Review{operation,..}=request(root,choices[1].operation.clone()).result.unwrap()else{panic!()};request(root,*operation).result.unwrap();
    assert!(root.join("main").exists()&&root.join("topic").exists());assert_eq!(git(root,&["show","-s","--format=%P","HEAD"]),topic);assert_eq!(git(root,&["show","-s","--format=%s","HEAD"]),"merge");
}

#[test]
fn resolving_each_file_finishes_one_merge_commit_without_pushing() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.invalid"]);
    for path in ["a.txt", "b.txt"] {
        std::fs::write(root.join(path), "base\n").unwrap();
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    git(root, &["switch", "-c", "incoming"]);
    for path in ["a.txt", "b.txt"] {
        std::fs::write(root.join(path), "incoming\n").unwrap();
    }
    git(root, &["commit", "-am", "incoming"]);
    let incoming = git(root, &["rev-parse", "HEAD"]);
    git(root, &["switch", "main"]);
    for path in ["a.txt", "b.txt"] {
        std::fs::write(root.join(path), "current\n").unwrap();
    }
    git(root, &["commit", "-am", "current"]);
    let current = git(root, &["rev-parse", "HEAD"]);
    let Reply::Updated { snapshot, .. } = request(
        root,
        Operation::StartMerge {
            reference: "incoming".into(),
            expected_head: current.clone(),
        },
    )
    .result
    .unwrap() else {
        panic!("start")
    };
    assert!(snapshot.merge.as_ref().unwrap().plugin_started);
    assert_eq!(snapshot.merge.unwrap().conflicts.len(), 2);
    assert!(request(root, Operation::FinishMerge).result.is_err());
    let Reply::MergeFile { file } = request(
        root,
        Operation::MergeFile {
            path: "a.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("file")
    };
    assert_eq!(file.current.text, "current\n");
    assert_eq!(file.incoming.text, "incoming\n");
    let Reply::MergeSaved { next, .. } = request(
        root,
        Operation::SaveMergeFile {
            path: file.path,
            version: file.version,
            result: "manual result\n".into(),
            advance: true,
        },
    )
    .result
    .unwrap() else {
        panic!("save")
    };
    let file = next.unwrap();
    assert_eq!(file.path, "b.txt");
    assert_eq!(git(root, &["rev-parse", "HEAD"]), current);
    request(
        root,
        Operation::SaveMergeFile {
            path: file.path,
            version: file.version,
            result: "resolved second\n".into(),
            advance: false,
        },
    )
    .result
    .unwrap();
    let Reply::Updated {
        commit, snapshot, ..
    } = request(root, Operation::FinishMerge).result.unwrap()
    else {
        panic!("finish")
    };
    assert!(snapshot.merge.is_none());
    assert_eq!(
        git(
            root,
            &["show", "-s", "--format=%P", commit.as_deref().unwrap()]
        ),
        format!("{current} {incoming}")
    );
    assert_eq!(git(root, &["show", "HEAD:a.txt"]), "manual result");
    assert_eq!(git(root, &["show", "HEAD:b.txt"]), "resolved second");
}

#[test]
fn automatic_actions_keep_complex_choices_and_external_merges_do_not_auto_commit() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.invalid"]);
    std::fs::write(root.join("a.txt"), "base\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    git(root, &["switch", "-c", "incoming"]);
    std::fs::write(root.join("a.txt"), "incoming\n").unwrap();
    git(root, &["commit", "-am", "incoming"]);
    git(root, &["switch", "main"]);
    std::fs::write(root.join("a.txt"), "current\n").unwrap();
    git(root, &["commit", "-am", "current"]);
    let status = Command::new(git_path())
        .current_dir(root)
        .args(["-c", "merge.conflictstyle=diff3", "merge", "incoming"])
        .output()
        .unwrap();
    assert!(!status.status.success());
    let Reply::MergeFile { file } = request(
        root,
        Operation::MergeFile {
            path: "a.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("file")
    };
    let Reply::MergeFile { file: unchanged } = request(
        root,
        Operation::TransformMerge {
            path: file.path.clone(),
            version: file.version.clone(),
            result: file.result.clone(),
            action: MergeAction::ResolveSimple,
            block: None,
        },
    )
    .result
    .unwrap() else {
        panic!("simple")
    };
    assert_eq!(unchanged.result, file.result);
    assert_eq!(unchanged.blocks.len(), 1);
    let input = "prefix\n<<<<<<< current\nsame\n||||||| base\nbase\n=======\nsame\n>>>>>>> incoming\nsuffix\n";
    let Reply::MergeFile { file: simple } = request(
        root,
        Operation::TransformMerge {
            path: file.path.clone(),
            version: file.version.clone(),
            result: input.into(),
            action: MergeAction::ResolveSimple,
            block: None,
        },
    )
    .result
    .unwrap() else {
        panic!("simple")
    };
    assert_eq!(simple.result, "prefix\nsame\nsuffix\n");
    assert!(simple.blocks.is_empty());
    request(
        root,
        Operation::SaveMergeFile {
            path: file.path,
            version: file.version,
            result: "manual\n".into(),
            advance: false,
        },
    )
    .result
    .unwrap();
    let error = request(root, Operation::FinishMerge).result.unwrap_err();
    assert!(error.message.contains("不是插件"));
    assert_eq!(git(root, &["show", "-s", "--format=%s", "HEAD"]), "current");
    assert!(!git(root, &["rev-parse", "--verify", "MERGE_HEAD"]).is_empty());
}

/// Build a genuine Git line conflict from three complete file versions.
fn conflict_fixture(base: &str, current: &str, incoming: &str) -> (tempfile::TempDir, MergeFile) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "user.name", "Test"]);
    git(root, &["config", "user.email", "test@example.invalid"]);
    git(root, &["config", "core.autocrlf", "false"]);
    std::fs::write(root.join("a.txt"), base).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "base"]);
    git(root, &["switch", "-c", "incoming"]);
    std::fs::write(root.join("a.txt"), incoming).unwrap();
    git(root, &["commit", "-am", "incoming"]);
    git(root, &["switch", "main"]);
    std::fs::write(root.join("a.txt"), current).unwrap();
    git(root, &["commit", "-am", "current"]);
    request(
        root,
        Operation::StartMerge {
            reference: "incoming".into(),
            expected_head: git(root, &["rev-parse", "HEAD"]),
        },
    )
    .result
    .unwrap();
    let Reply::MergeFile { file } = request(
        root,
        Operation::MergeFile {
            path: "a.txt".into(),
        },
    )
    .result
    .unwrap() else {
        panic!("file")
    };
    (folder, file)
}

#[test]
fn simple_conflicts_combine_disjoint_unicode_character_edits_on_one_line() {
    let (folder, file) = conflict_fixture(
        "左边=base; 右边=base\n",
        "左边=local; 右边=base\n",
        "左边=base; 右边=incoming\n",
    );
    assert_eq!(file.blocks.len(), 1);
    let Reply::MergeFile { file } = request(
        folder.path(),
        Operation::TransformMerge {
            path: file.path,
            version: file.version,
            result: file.result,
            action: MergeAction::ResolveSimple,
            block: None,
        },
    )
    .result
    .unwrap() else {
        panic!("simple result")
    };
    assert_eq!(file.result, "左边=local; 右边=incoming\n");
    assert!(file.blocks.is_empty());
}

#[test]
fn apply_non_conflicting_restores_only_uncontested_changes_and_keeps_manual_context() {
    let (folder, file) = conflict_fixture(
        "header=base\nkeep1\nconflict=base\nkeep2\nfooter=base\n",
        "header=local\nkeep1\nconflict=current\nkeep2\nfooter=base\n",
        "header=base\nkeep1\nconflict=incoming\nkeep2\nfooter=remote\n",
    );
    let edited = file
        .result
        .replace("header=local", "header=base")
        .replace("footer=remote", "footer=base")
        .replace("keep1", "custom context");
    let Reply::MergeFile { file: applied } = request(
        folder.path(),
        Operation::TransformMerge {
            path: file.path,
            version: file.version,
            result: edited,
            action: MergeAction::ApplyNonConflicting,
            block: None,
        },
    )
    .result
    .unwrap() else {
        panic!("nonconflicting result")
    };
    assert!(applied.result.starts_with("header=local\ncustom context\n"));
    assert!(applied.result.ends_with("footer=remote\n"));
    assert_eq!(applied.blocks.len(), 1);
    assert!(applied.result.contains("conflict=current"));
    assert!(applied.result.contains("conflict=incoming"));
}

#[test]
fn apply_non_conflicting_rejects_overwriting_manual_text_beside_a_source_insertion() {
    let (folder, file) = conflict_fixture(
        "a\nb\nkeep1\nkeep2\nconflict=base\n",
        "a\nsource\nb\nkeep1\nkeep2\nconflict=current\n",
        "a\nb\nkeep1\nkeep2\nconflict=incoming\n",
    );
    let edited = file.result.replace("source\n", "source\nmanual\n");
    assert!(edited.contains("source\nmanual\n"));
    let error = request(
        folder.path(),
        Operation::TransformMerge {
            path: file.path.clone(),
            version: file.version,
            result: edited,
            action: MergeAction::ApplyNonConflicting,
            block: None,
        },
    )
    .result
    .expect_err("automatic application must not erase the adjacent manual insertion");
    assert!(error.message.contains("手改"));
    assert_eq!(
        std::fs::read_to_string(folder.path().join(file.path)).unwrap(),
        file.result,
        "a rejected automatic action must leave the saved conflict untouched"
    );
}
