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
