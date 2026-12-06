//! Real Git DAGs keep graph rows in descendant-before-parent order across history pages.

use nanobug_git_plugin::protocol::{Commit, Operation, Reply, Request, Response};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// A temporary merge history, including an unrelated branch and deliberately skewed dates.
struct Dag {
    /// Owns the disposable repository for all helper requests.
    directory: tempfile::TempDir,
    /// Installed Git executable shared by fixture setup and production requests.
    executable: PathBuf,
    /// Empty tree shared by commits whose contents do not matter to the graph.
    tree: String,
    /// Selected branch tip, also usable as an immutable pagination anchor.
    head: String,
    /// Two-parent merge in the selected branch's history.
    merge: String,
    /// First-parent commit of the merge.
    main_parent: String,
    /// Second-parent commit of the merge.
    topic_parent: String,
    /// Shared root, whose newer timestamp must not move it above descendants.
    root: String,
    /// Commit reachable only through an unselected branch.
    unrelated: String,
}

/// A project inside a repository must not confuse a captured file with a root-level namesake.
#[test]
fn nested_project_history_lines_and_blame_use_captured_absolute_path() {
    use nanobug_git_plugin::protocol::{HistoryQuery,HistoryFilters};
    let dag=Dag::new();let root=dag.directory.path();dag.git(&["reset","--hard","main"]);
    std::fs::create_dir(root.join("nested")).unwrap();
    std::fs::write(root.join("same.txt"),"wrong root file\n").unwrap();
    dag.git(&["add","same.txt"]);dag.git(&["commit","-m","root namesake"]);
    std::fs::write(root.join("nested/same.txt"),"correct nested file\n").unwrap();
    dag.git(&["add","nested/same.txt"]);dag.git(&["commit","-m","nested birth"]);
    let expected=dag.git(&["rev-parse","HEAD"]);let path=root.join("nested/same.txt").to_string_lossy().into_owned();
    let query=HistoryQuery::References{references:vec!["HEAD".into()],filters:HistoryFilters{paths:vec![path.clone()],follow_renames:true,..Default::default()}};
    let Reply::QueryHistory{commits,history_snapshot,..}=request(&root.join("nested"),&dag.executable,Operation::QueryHistory{query,snapshot:None,skip:0,limit:100}).result.unwrap()else{panic!("query")};
    assert_eq!(commits.iter().map(|row|row.oid.as_str()).collect::<Vec<_>>(),[expected.as_str()]);
    assert_eq!(history_snapshot.query.filters().paths,["nested/same.txt"]);
    let Reply::PreparedHistory{query}=request(&root.join("nested"),&dag.executable,Operation::PrepareLineHistory{revision:"HEAD".into(),path:path.clone(),lines:[0,1],text:Some("correct nested file\n".into())}).result.unwrap()else{panic!("lines")};
    assert_eq!(query.filters().paths,["nested/same.txt"]);
    let Reply::Blame{blame}=request(&root.join("nested"),&dag.executable,Operation::Blame{revision:"HEAD".into(),path,text:None}).result.unwrap()else{panic!("blame")};
    assert_eq!(blame.rows[0].oid.as_deref(),Some(expected.as_str()));
    assert!(dag.git(&["status","--porcelain"]).is_empty());
}

/// File identities are unioned per selected root; page order and locate membership share that union.
#[test]
fn rename_history_unions_independent_branches_without_crossing_file_births() {
    use nanobug_git_plugin::protocol::{HistoryQuery,HistoryFilters};
    let dag=Dag::new();let root=dag.directory.path();dag.git(&["reset","--hard","main"]);
    std::fs::write(root.join("old.txt"),"retained contents\n").unwrap();dag.git(&["add","."]);dag.git(&["commit","-m","file birth"]);
    let birth=dag.git(&["rev-parse","HEAD"]);dag.git(&["branch","codex/other"]);
    dag.git(&["mv","old.txt","new.txt"]);dag.git(&["commit","-m","rename main"]);let main=dag.git(&["rev-parse","HEAD"]);
    dag.git(&["checkout","codex/other"]);dag.git(&["mv","old.txt","new.txt"]);dag.git(&["commit","-m","rename side"]);let side=dag.git(&["rev-parse","HEAD"]);
    let query=HistoryQuery::References{references:vec![main.clone(),side.clone()],filters:HistoryFilters{paths:vec!["new.txt".into()],follow_renames:true,..Default::default()}};
    let Reply::QueryHistory{commits,history_snapshot,more,..}=request(root,&dag.executable,Operation::QueryHistory{query:query.clone(),snapshot:None,skip:0,limit:2}).result.unwrap()else{panic!("page")};
    assert!(more);assert_eq!(commits.len(),2);
    let Reply::QueryHistory{commits:tail,..}=request(root,&dag.executable,Operation::QueryHistory{query:query.clone(),snapshot:Some(history_snapshot.clone()),skip:2,limit:2}).result.unwrap()else{panic!("tail")};
    assert_eq!(tail[0].oid,birth);
    let Reply::HistoryLocation{visible,..}=request(root,&dag.executable,Operation::LocateHistory{value:birth,query,snapshot:Some(history_snapshot)}).result.unwrap()else{panic!("locate")};assert!(visible);
}

/// Readonly attribution traverses a rename and rejects the root without modifying repository state.
#[test]
fn blame_previous_uses_real_renamed_parent_and_explicit_replacement_candidates() {
    let dag=Dag::new();let root=dag.directory.path();dag.git(&["reset","--hard","main"]);
    std::fs::write(root.join("old.txt"),"alpha\nbeta\ngamma\n").unwrap();dag.git(&["add","."]);dag.git(&["commit","-m","text birth"]);
    let birth=dag.git(&["rev-parse","HEAD"]);dag.git(&["mv","old.txt","new.txt"]);dag.git(&["commit","-m","rename"]);
    let rename=dag.git(&["rev-parse","HEAD"]);
    let Reply::Blame{blame}=request(root,&dag.executable,Operation::BlamePrevious{commit:rename,path:"new.txt".into(),line:1,parent:None}).result.unwrap()else{panic!("predecessor")};
    assert_eq!(blame.path,"old.txt");assert_eq!(blame.revision,birth);assert_eq!(blame.focus_line,1);
    std::fs::write(root.join("new.txt"),"replacement\n").unwrap();dag.git(&["add","."]);dag.git(&["commit","-m","replace lines"]);
    let tip=dag.git(&["rev-parse","HEAD"]);let digest=dag.git(&["status","--porcelain"]);
    let Reply::Choices{choices,..}=request(root,&dag.executable,Operation::BlamePrevious{commit:tip.clone(),path:"new.txt".into(),line:0,parent:None}).result.unwrap()else{panic!("candidates")};assert_eq!(choices.len(),3);
    assert!(request(root,&dag.executable,Operation::BlamePrevious{commit:dag.root.clone(),path:"new.txt".into(),line:0,parent:None}).result.is_err());
    assert_eq!(dag.git(&["rev-parse","HEAD"]),tip);assert_eq!(dag.git(&["status","--porcelain"]),digest);
}

#[test]
fn local_comparison_discovers_unsaved_only_files_without_saving_them() {
    let dag=Dag::new();let root=dag.directory.path();dag.git(&["reset","--hard","main"]);
    std::fs::write(root.join("draft.txt"),"disk\n").unwrap();dag.git(&["add","."]);dag.git(&["commit","-m","file"]);
    let documents=BTreeMap::from([(root.join("draft.txt").to_string_lossy().into_owned(),nanobug_git_plugin::protocol::text_stamp("unsaved\n"))]);
    let Reply::LocalFiles{files,..}=request(root,&dag.executable,Operation::CompareLocal{revision:"HEAD".into(),path:None,historical_path:None,documents}).result.unwrap()else{panic!("local")};
    assert_eq!(files.len(),1);assert_eq!(files[0].path,"draft.txt");assert_eq!(std::fs::read_to_string(root.join("draft.txt")).unwrap(),"disk\n");assert!(dag.git(&["status","--porcelain"]).is_empty());
}

impl Dag {
    /// Create a true merge DAG with a root dated later than both of its descendant branches.
    fn new() -> Self {
        let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|directory| directory.join(if cfg!(windows) { "git.exe" } else { "git" }))
            .find(|path| path.is_file())
            .expect("installed Git");
        let mut dag = Self {
            directory: tempfile::tempdir().unwrap(),
            executable,
            tree: String::new(),
            head: String::new(),
            merge: String::new(),
            main_parent: String::new(),
            topic_parent: String::new(),
            root: String::new(),
            unrelated: String::new(),
        };
        dag.git(&["init", "-b", "main"]);
        dag.git(&["config", "user.name", "Topology fixture"]);
        dag.git(&["config", "user.email", "topology@example.invalid"]);
        dag.tree = dag.git(&["write-tree"]);
        dag.root = dag.commit("root", &[], "2030-01-01T00:00:00+00:00");
        dag.main_parent = dag.commit("main", &[&dag.root], "2020-01-01T00:00:00+00:00");
        let topic = dag.commit("topic start", &[&dag.root], "2010-01-01T00:00:00+00:00");
        dag.topic_parent = dag.commit("topic tip", &[&topic], "2005-01-01T00:00:00+00:00");
        dag.merge = dag.commit(
            "merge",
            &[&dag.main_parent, &dag.topic_parent],
            "2040-01-01T00:00:00+00:00",
        );
        dag.head = dag.commit("tip", &[&dag.merge], "2050-01-01T00:00:00+00:00");
        dag.unrelated = dag.commit("unselected", &[&dag.root], "2060-01-01T00:00:00+00:00");
        dag.git(&["update-ref", "refs/heads/main", &dag.head]);
        dag.git(&["update-ref", "refs/heads/topic", &dag.topic_parent]);
        dag.git(&["update-ref", "refs/heads/unselected", &dag.unrelated]);
        dag
    }

    /// Run fixture-only Git arguments in this temporary repository and return trimmed stdout.
    fn git(&self, arguments: &[&str]) -> String {
        command_output(
            Command::new(&self.executable)
                .current_dir(self.directory.path())
                .args(arguments),
        )
    }

    /// Write an actual commit with ordered `parents`, `subject`, and equal author/committer `date`.
    fn commit(&self, subject: &str, parents: &[&str], date: &str) -> String {
        let mut command = Command::new(&self.executable);
        command
            .current_dir(self.directory.path())
            .args(["commit-tree", &self.tree, "-m", subject])
            .env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date);
        for parent in parents {
            command.args(["-p", parent]);
        }
        command_output(&mut command)
    }

    /// Read `limit` history rows after `skip` from the single selected `reference` through the helper.
    fn page(&self, reference: &str, skip: usize, limit: usize) -> (Vec<Commit>, bool) {
        let response = request(
            self.directory.path(),
            &self.executable,
            Operation::History {
                reference: reference.into(),
                skip,
                limit,
            },
        );
        let Reply::History { commits, more } = response.result.expect("valid history page") else {
            panic!("expected history reply");
        };
        (commits, more)
    }
}

/// Execute a fixture command, rejecting failed Git operations before consuming their output.
#[test]
fn shallow_query_preserves_true_parent_objects_and_marks_traversal_boundary() {
    use nanobug_git_plugin::protocol::{HistoryQuery,HistoryFilters};
    let dag=Dag::new();let clone=tempfile::tempdir().unwrap();
    command_output(Command::new(&dag.executable).args(["clone","--no-local","--depth=1",dag.directory.path().to_str().unwrap(),clone.path().to_str().unwrap()]));
    let response=request(clone.path(),&dag.executable,Operation::QueryHistory{query:HistoryQuery::All{filters:HistoryFilters::default()},snapshot:None,skip:0,limit:100});
    let Reply::QueryHistory{commits,boundaries,projection,..}=response.result.unwrap() else{panic!("query reply")};
    assert_eq!(commits.len(),1);assert_eq!(commits[0].parents,[dag.merge]);
    assert_eq!(boundaries,[dag.head.clone()]);assert!(projection[&dag.head].is_empty());
}

/// Execute a fixture command, rejecting failed Git operations before consuming their output.
fn command_output(command: &mut Command) -> String {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Exercise the shipped JSON helper with a root-bound `operation` and installed `executable`.
fn request(root: &Path, executable: &Path, operation: Operation) -> Response {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nanobug-git-helper"));
    command
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().unwrap();
    let request = Request {
        git_path: executable.to_string_lossy().into_owned(),
        operation,
        expected: None,
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&request).unwrap())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn history_keeps_true_topology_despite_skewed_dates_and_excludes_other_branches() {
    let dag = Dag::new();
    let (commits, more) = dag.page("refs/heads/main", 0, 100);
    assert!(!more);
    assert_eq!(commits.len(), 6);
    assert_eq!(commits.first().unwrap().oid, dag.head);
    assert_eq!(commits.last().unwrap().oid, dag.root);
    let positions: BTreeMap<_, _> = commits
        .iter()
        .enumerate()
        .map(|(index, commit)| (&commit.oid, index))
        .collect();
    for (child_index, commit) in commits.iter().enumerate() {
        for parent in &commit.parents {
            assert!(
                positions[parent] > child_index,
                "parent {parent} appeared before child {}",
                commit.oid
            );
        }
    }
    let merge = commits
        .iter()
        .find(|commit| commit.oid == dag.merge)
        .unwrap();
    assert_eq!(
        merge.parents,
        [dag.main_parent.as_str(), dag.topic_parent.as_str()]
    );
    assert!(!positions.contains_key(&dag.unrelated));
    let (topic, _) = dag.page("refs/heads/topic", 0, 100);
    assert_eq!(topic.len(), 3);
    assert_eq!(topic[0].oid, dag.topic_parent);
    assert_eq!(topic.last().unwrap().oid, dag.root);
    assert!(
        !topic
            .iter()
            .any(|commit| commit.oid == dag.main_parent || commit.oid == dag.merge)
    );
}

/// Sparse reads must agree with Git's real DAG ordering, including side branches and moved tags.
#[test]
fn branch_delta_fetches_only_unknown_summaries_and_refreshes_decorations() {
    let dag = Dag::new();
    let (main, _) = dag.page("refs/heads/main", 0, 100);
    let known: Vec<_> = main.iter().map(|commit| commit.oid.clone()).collect();
    let read = |reference: &str| request(dag.directory.path(), &dag.executable,
        Operation::HistoryDelta { reference: reference.into(), known: known.clone() }).result.unwrap();
    let Reply::HistoryDelta { entries, commits, more } = read("refs/heads/topic") else { panic!("delta") };
    assert!(commits.is_empty(), "shared commit summaries must not be returned again");
    assert!(!more);
    let (topic, _) = dag.page("refs/heads/topic", 0, 100);
    assert_eq!(entries.iter().map(|row| &row.oid).collect::<Vec<_>>(), topic.iter().map(|commit| &commit.oid).collect::<Vec<_>>());
    let Reply::HistoryDelta { entries, commits, more } = read("refs/heads/unselected") else { panic!("delta") };
    assert!(!more);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].oid, dag.unrelated);
    assert_eq!(entries.iter().map(|row| &row.oid).collect::<Vec<_>>(), [&dag.unrelated, &dag.root]);
    dag.git(&["tag", "delta-tag", &dag.root]);
    let Reply::HistoryDelta { entries, commits, .. } = read("refs/heads/main") else { panic!("delta") };
    assert!(commits.is_empty());
    assert!(entries.iter().find(|row| row.oid == dag.root).unwrap().references.contains("tag: delta-tag"));
    dag.git(&["tag", "-f", "delta-tag", &dag.head]);
    let Reply::HistoryDelta { entries, commits, .. } = read("refs/heads/main") else { panic!("delta") };
    assert!(commits.is_empty());
    assert!(!entries.iter().find(|row| row.oid == dag.root).unwrap().references.contains("delta-tag"));
    assert!(entries[0].references.contains("tag: delta-tag"));
    assert_eq!(entries.iter().map(|row| (&row.oid, &row.parents)).collect::<Vec<_>>(),
        main.iter().map(|commit| (&commit.oid, &commit.parents)).collect::<Vec<_>>());
}

/// One helper request returns anchored neighboring rows and details against a real selected parent.
#[test]
fn expanded_page_reads_history_and_parent_detail_without_modifying_repository() {
    let dag = Dag::new();
    let (original, _) = dag.page(&dag.head, 0, 100);
    let new_tip = dag.commit("moved branch", &[&dag.head], "2051-01-01T00:00:00+00:00");
    dag.git(&["update-ref", "refs/heads/main", &new_tip]);
    let before = dag.git(&["status", "--porcelain=v1"]);
    let response = request(dag.directory.path(), &dag.executable, Operation::HistoryDetail {
        reference: dag.head.clone(), skip: 2, limit: 2, commit: dag.merge.clone(), parent: 1,
    });
    let Reply::HistoryDetail { commits, more, history_error, detail } = response.result.unwrap()
        else { panic!("combined history detail reply") };
    let commits = commits.unwrap();
    assert_eq!(commits.iter().map(|commit| &commit.oid).collect::<Vec<_>>(),
        original[2..4].iter().map(|commit| &commit.oid).collect::<Vec<_>>());
    assert!(more);
    assert!(history_error.is_none());
    assert_eq!(detail.commit.oid, dag.merge);
    assert_eq!(detail.parent, 1);
    assert_eq!(detail.commit.parents, [dag.main_parent.clone(), dag.topic_parent.clone()]);
    assert_eq!(dag.git(&["rev-parse", "HEAD"]), new_tip);
    assert_eq!(dag.git(&["status", "--porcelain=v1"]), before);
}

/// A rejected page reference does not hide a valid detail or report a successful empty page.
#[test]
fn expanded_page_failure_retains_current_commit_detail() {
    let dag = Dag::new();
    let response = request(dag.directory.path(), &dag.executable, Operation::HistoryDetail {
        reference: "missing-reference".into(), skip: 2, limit: 100, commit: dag.merge.clone(), parent: 0,
    });
    let Reply::HistoryDetail { commits, history_error, detail, .. } = response.result.unwrap()
        else { panic!("combined history detail reply") };
    assert!(commits.is_none());
    assert!(history_error.is_some());
    assert_eq!(detail.commit.oid, dag.merge);
    assert_eq!(detail.parent, 0);
}

#[test]
fn topology_pages_match_full_history_and_oid_anchor_survives_branch_advance() {
    let dag = Dag::new();
    let (full, _) = dag.page(&dag.head, 0, 100);
    let expected: Vec<_> = full.iter().map(|commit| &commit.oid).collect();
    let advanced = dag.commit("advanced", &[&dag.head], "2051-01-01T00:00:00+00:00");
    dag.git(&["update-ref", "refs/heads/main", &advanced]);
    for size in [1, 2, 4] {
        let mut loaded = Vec::new();
        loop {
            let (page, more) = dag.page(&dag.head, loaded.len(), size);
            assert!(!page.is_empty());
            loaded.extend(page);
            assert_eq!(more, loaded.len() < full.len());
            if !more {
                break;
            }
        }
        assert_eq!(
            loaded.iter().map(|commit| &commit.oid).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            loaded
                .iter()
                .map(|commit| &commit.parents)
                .collect::<Vec<_>>(),
            full.iter()
                .map(|commit| &commit.parents)
                .collect::<Vec<_>>()
        );
    }
    let (past_end, more) = dag.page(&dag.head, full.len(), 2);
    assert!(past_end.is_empty());
    assert!(!more);
}
