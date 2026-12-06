//! Exercise reviewed history rewrites through the installed helper protocol and real Git.
use std::{fs,io::Write,path::Path,process::{Command,Stdio}};
use serde_json::{Value,json};
fn git(root:&Path,args:&[&str])->String{let out=Command::new("git").current_dir(root).args(args).output().unwrap();assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));String::from_utf8(out.stdout).unwrap().trim_end().into()}
fn repo()->tempfile::TempDir{let root=tempfile::tempdir().unwrap();git(root.path(),&["init","-b","topic"]);git(root.path(),&["config","user.name","Test"]);git(root.path(),&["config","user.email","test@example.invalid"]);git(root.path(),&["config","core.autocrlf","false"]);root}
fn commit(root:&Path,path:&str,text:&str)->String{fs::write(root.join(path),text).unwrap();git(root,&["add",path]);git(root,&["commit","-m",path]);git(root,&["rev-parse","HEAD"])}
fn request(root:&Path,operation:Value)->Value{let path=String::from_utf8(Command::new("where.exe").arg("git").output().unwrap().stdout).unwrap().lines().next().unwrap().to_owned();let mut child=Command::new(env!("CARGO_BIN_EXE_nanobug-git-helper")).current_dir(root).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();child.stdin.take().unwrap().write_all(serde_json::to_string(&json!({"git_path":path,"operation":operation})).unwrap().as_bytes()).unwrap();let out=child.wait_with_output().unwrap();assert!(out.status.success());serde_json::from_slice(&out.stdout).unwrap()}
fn ok(root:&Path,operation:Value)->Value{let response=request(root,operation);response["result"]["Ok"].as_object().map(|_|response["result"]["Ok"].clone()).unwrap_or_else(||panic!("{response}"))}

#[test]
fn reviewed_rewrite_includes_boundary_reorders_and_edits_message_without_changing_tree(){
 let root=repo();let first=commit(root.path(),"first.txt","first\n");let second=commit(root.path(),"second.txt","second\n");let third=commit(root.path(),"third.txt","third\n");let tree=git(root.path(),&["rev-parse","HEAD^{tree}"]);
 let response=ok(root.path(),json!({"kind":"prepare_rewrite","commits":[second],"action":"interactive"}));let mut plan=response["plan"].clone();assert_eq!(plan["base"],first);assert_eq!(plan["entries"][0]["oid"],second);
 let entries=plan["entries"].as_array_mut().unwrap();entries.swap(0,1);entries[0]["action"]="reword".into();entries[0]["message"]="新的说明\n\n多行内容".into();
 ok(root.path(),json!({"kind":"rewrite","plan":plan}));assert_eq!(git(root.path(),&["rev-parse","HEAD^{tree}"]),tree);assert_eq!(git(root.path(),&["log","-1","--format=%B","HEAD~1"]),"新的说明\n\n多行内容");assert_eq!(git(root.path(),&["log","-1","--format=%B"]),"second.txt");assert_ne!(git(root.path(),&["rev-parse","HEAD"]),third);
 assert!(request(root.path(),json!({"kind":"rewrite","plan":plan}))["result"]["Err"].is_object());
}

#[test]
fn root_rewrite_pauses_at_edit_and_fresh_helper_continues_remaining_steps(){
 let root=repo();let first=commit(root.path(),"first.txt","first\n");commit(root.path(),"second.txt","second\n");
 let mut plan=ok(root.path(),json!({"kind":"prepare_rewrite","commits":[first],"action":"interactive"}))["plan"].clone();assert!(plan["base"].is_null());plan["entries"][0]["action"]="edit".into();plan["entries"][1]["action"]="reword".into();plan["entries"][1]["message"]="第二条新消息".into();
 ok(root.path(),json!({"kind":"rewrite","plan":plan}));assert!(root.path().join(".git/rebase-merge").exists());
 let mut amendment=ok(root.path(),json!({"kind":"amend_paused_review"}))["operation"].clone();
 amendment["message"]="第一条新消息".into();ok(root.path(),amendment);
 ok(root.path(),json!({"kind":"continue_operation","action":"continue"}));
 assert!(!root.path().join(".git/rebase-merge").exists());assert_eq!(git(root.path(),&["log","-1","--format=%B"]),"第二条新消息");assert_eq!(git(root.path(),&["log","-1","--format=%B","HEAD~1"]),"第一条新消息");
}

#[test]
fn editing_an_older_message_preserves_tree_and_rewrites_only_required_descendants(){
 let root=repo();let base=commit(root.path(),"base.txt","base\n");let target=commit(root.path(),"target.txt","target\n");let tip=commit(root.path(),"tip.txt","tip\n");let tree=git(root.path(),&["rev-parse","HEAD^{tree}"]);
 let mut plan=ok(root.path(),json!({"kind":"prepare_rewrite","commits":[target],"action":"edit-message"}))["plan"].clone();assert_eq!(plan["entries"][0]["action"],"reword");plan["entries"][0]["message"]="修改旧消息\n\n保留内容".into();
 let result=ok(root.path(),json!({"kind":"rewrite","plan":plan}));assert_eq!(git(root.path(),&["rev-parse","HEAD^{tree}"]),tree);assert_eq!(git(root.path(),&["rev-parse","HEAD~2"]),base);assert_ne!(git(root.path(),&["rev-parse","HEAD"]),tip);assert_eq!(git(root.path(),&["log","-1","--format=%B","HEAD~1"]),"修改旧消息\n\n保留内容");
 assert_eq!(result["rewritten"][&target],git(root.path(),&["rev-parse","HEAD~1"]));
 assert_eq!(result["rewritten"][&tip],git(root.path(),&["rev-parse","HEAD"]));
}

#[test]
fn dropping_non_adjacent_commits_replays_unselected_descendants_without_inverse_commits(){
 let root=repo();let base=commit(root.path(),"base.txt","base\n");let first=commit(root.path(),"first.txt","first\n");commit(root.path(),"keep.txt","keep\n");let second=commit(root.path(),"second.txt","second\n");commit(root.path(),"tip.txt","tip\n");
 let plan=ok(root.path(),json!({"kind":"prepare_rewrite","commits":[second,first],"action":"drop"}))["plan"].clone();ok(root.path(),json!({"kind":"rewrite","plan":plan}));
 assert_eq!(git(root.path(),&["rev-list","--count","HEAD"]),"3");assert_eq!(git(root.path(),&["rev-parse","HEAD~2"]),base);assert!(!root.path().join("first.txt").exists());assert!(!root.path().join("second.txt").exists());assert!(root.path().join("keep.txt").exists());assert!(root.path().join("tip.txt").exists());
}

#[test]
fn squashing_selected_non_adjacent_commits_leaves_other_commits_and_dirty_content_out(){
 let root=repo();let base=commit(root.path(),"base.txt","base\n");let first=commit(root.path(),"first.txt","first\n");commit(root.path(),"keep.txt","keep\n");let second=commit(root.path(),"second.txt","second\n");commit(root.path(),"tip.txt","tip\n");let tree=git(root.path(),&["rev-parse","HEAD^{tree}"]);
 let mut plan=ok(root.path(),json!({"kind":"prepare_rewrite","commits":[second,first],"action":"squash-commits"}))["plan"].clone();assert_eq!(plan["entries"][0]["oid"],first);assert_eq!(plan["entries"][1]["oid"],second);plan["entries"][0]["message"]="合并说明".into();
 fs::write(root.path().join("untracked.txt"),"not selected\n").unwrap();let result=ok(root.path(),json!({"kind":"rewrite","plan":plan}));
 assert_eq!(result["rewritten"][&first],git(root.path(),&["rev-parse","HEAD~2"]));
 assert_eq!(result["rewritten"][&second],result["rewritten"][&first]);
 assert_eq!(git(root.path(),&["rev-list","--count","HEAD"]),"4");assert_eq!(git(root.path(),&["rev-parse","HEAD^{tree}"]),tree);assert_eq!(git(root.path(),&["rev-parse","HEAD~3"]),base);assert_eq!(git(root.path(),&["log","-1","--format=%B","HEAD~2"]),"合并说明");assert_eq!(git(root.path(),&["ls-files","untracked.txt"]),"");
}

#[test]
fn fixup_into_old_commit_keeps_unselected_staging_and_restores_only_remaining_local_edits(){
 for squash in [false,true]{
 let root=repo();commit(root.path(),"base.txt","base\n");let target=commit(root.path(),"a.txt","one\ntwo\nthree\nfour\n");commit(root.path(),"other.txt","keep\n");
 fs::write(root.path().join("a.txt"),"staged\ntwo\nthree\nfour\n").unwrap();git(root.path(),&["add","a.txt"]);fs::write(root.path().join("a.txt"),"staged\ntwo\nthree\nselected\n").unwrap();fs::write(root.path().join("other.txt"),"untouched staging\n").unwrap();git(root.path(),&["add","other.txt"]);
 let diff:nanobug_git_plugin::protocol::FileDiff=serde_json::from_value(ok(root.path(),json!({"kind":"diff","source":{"kind":"unstaged"},"path":"a.txt"}))["diff"].clone()).unwrap();
 let change=diff.changes.iter().find(|c|c.old_start==3).unwrap().id;let selection=json!(nanobug_git_plugin::protocol::Selection{path:"a.txt".into(),source:nanobug_git_plugin::protocol::DiffSource::Unstaged,version:diff.version,changes:Some(vec![change])});
 let review=ok(root.path(),json!({"kind":"prepare_fixup","target":target,"selections":[selection],"message":"补入说明","squash":squash,"strategy":"shelve"}));ok(root.path(),review["operation"].clone());
 assert_eq!(git(root.path(),&["rev-list","--count","HEAD"]),"3");assert_eq!(git(root.path(),&["show","HEAD:a.txt"]),"one\ntwo\nthree\nselected");assert_eq!(git(root.path(),&["show",":a.txt"]),"staged\ntwo\nthree\nselected");assert_eq!(git(root.path(),&["show","HEAD:other.txt"]),"keep");assert_eq!(git(root.path(),&["show",":other.txt"]),"untouched staging");assert_eq!(git(root.path(),&["log","-1","--format=%B","HEAD~1"]),if squash{"a.txt\n\n补入说明"}else{"a.txt"});
 }
}

#[test]
fn worktree_create_reviews_occupied_branch_and_never_overwrites_nonempty_directory(){
 let root=repo();let head=commit(root.path(),"a.txt","base\n");let parent=tempfile::tempdir().unwrap();
 let args=json!({"kind":"prepare_worktree","source":head,"branch":"topic","create":false,"parent":parent.path(),"name":"中文 工作树","force":false});
 let review=ok(root.path(),args.clone());assert_eq!(review["kind"],"choices");let choice=review["choices"].as_array().unwrap().iter().find(|c|c["operation"]["force"]==true).unwrap()["operation"].clone();
 let reviewed=ok(root.path(),choice);let operation=reviewed["operation"].clone();let created=ok(root.path(),operation.clone());let new=Path::new(created["path"].as_str().unwrap());assert_eq!(git(new,&["rev-parse","HEAD"]),head);assert_eq!(git(root.path(),&["rev-parse","--git-common-dir"]),".git");assert!(new.join(".git").is_file());assert!(request(root.path(),operation)["result"]["Err"].is_object());
 fs::create_dir(parent.path().join("occupied")).unwrap();fs::write(parent.path().join("occupied/keep"),"do not touch").unwrap();let mut bad=args;bad["name"]="occupied".into();assert!(request(root.path(),bad)["result"]["Err"].is_object());assert_eq!(fs::read_to_string(parent.path().join("occupied/keep")).unwrap(),"do not touch");
}
