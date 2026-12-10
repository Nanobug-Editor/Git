//! Bundled browsing reads preserve the user's cursor without requesting nested host services.

use super::*;

/// Rapid pointer activation must retain only bounded reads and eventually load the last branch.
#[test]
fn rapid_reference_activation_coalesces_pending_reads() {
    let mut state = State { opened: true, ..State::default() };
    deliver(&mut state, &json!({"kind":"browse"}), browse(), None);
    let mut issued = Vec::new();
    for index in 0..100 {
        let output = state.handle(input(PluginEvent::Ui {
            action: "enter-reference".into(),
            argument: json!({"pane":"local","id":format!("refs/heads/branch-{index}")}),
        }, ""));
        issued.extend(output.services.into_iter().map(|request| request.token));
    }
    assert!(issued.len() <= 2, "navigation flooded the native tool queue: {} reads", issued.len());
    let commit = detail().commit;
    let resumed = result(&mut state, issued[0], delta(std::slice::from_ref(&commit), vec![], false));
    assert_eq!(operation(&resumed)["reference"], "refs/heads/branch-99");
    result(&mut state, resumed.services[0].token, delta(std::slice::from_ref(&commit), vec![], false));
    result(&mut state, issued[1], delta(&[], vec![], false));
    assert_eq!(state.history_ref, "refs/heads/branch-99");
    assert!(state.history_switch.is_none());
    let entered = state.handle(input(PluginEvent::Ui { action:"open-commit".into(),
        argument:json!({"pane":"history","id":commit.oid}) }, ""));
    assert_eq!(operation(&entered)["kind"], "commit_preview");
}

/// Opening a context menu during a filter query cannot strand the history's Enter gate.
#[test]
fn menu_read_during_history_query_does_not_strand_activation() {
    let mut state = State { opened:true, ..State::default() };
    deliver(&mut state, &json!({"kind":"browse"}), browse(), None);
    let query = state.handle(input(PluginEvent::Ui { action:"history-scope-apply".into(),
        argument:json!({"scope":"all"}) }, ""));
    assert!(state.query_request.is_some());
    let menu = state.handle(input(PluginEvent::Ui { action:"menu".into(),
        argument:json!({"pane":"history","id":state.history[0].oid}) }, ""));
    assert_eq!(operation(&menu)["kind"], "menu_eligibility");
    // A denied/failed query must still release its own gate, independent of menu bookkeeping.
    state.handle(input(PluginEvent::ServiceResult { result:nanobug_plugin_sdk::ServiceResult {
        token:query.services[0].token, value:Err("fixture query failed".into()),
    } }, ""));
    state.action("escape", &Value::Null);
    assert!(state.query_request.is_none(), "superseded query left Enter disabled forever");
    assert!(state.action("open-commit", &json!({"pane":"history","id":state.history[0].oid})).is_some());
}

/// Local and two-revision comparisons must resume the last selected file after queue pressure.
#[test]
fn queued_comparisons_resume_the_latest_local_or_tree_file() {
    for trees in [false, true] {
        let mut state = State { opened:true, snapshot:Some(snapshot()), ..State::default() };
        if trees { state.start_tree_compare("b".repeat(40), "a".repeat(40)); }
        else { state.start_local_compare("a".repeat(40)); }
        let files = ["first.rs", "second.rs", "last.rs"].map(|path| ChangedFile {
            path:path.into(), old_path:None, status:"M".into(),
        }).to_vec();
        state.receive_local_files("a".repeat(40), files);
        let mut tokens = Vec::new();
        for path in ["first.rs", "second.rs", "last.rs"] {
            let output = state.handle(input(PluginEvent::Ui { action:"local-select".into(),
                argument:json!({"pane":"local-files", "id":path}) }, ""));
            tokens.extend(output.services.into_iter().map(|request| request.token));
        }
        assert_eq!(tokens.len(), 2);
        let mut obsolete = diff();
        obsolete.path = "first.rs".into();
        let resumed = result(&mut state, tokens[0], Reply::Diff { diff:obsolete });
        assert_eq!(operation(&resumed)["path"], "last.rs");
        assert_eq!(operation(&resumed)["source"]["kind"], if trees { "trees" } else { "local" });
        assert!(state.diff.is_none(), "obsolete content cannot replace the latest selection");
    }
}

/// Failed admissions release loading gates but never automatically retry a rejected service.
#[test]
fn rejected_queued_navigation_can_be_retried_by_the_user() {
    let mut state = State { opened:true, ..State::default() };
    deliver(&mut state, &json!({"kind":"browse"}), browse(), None);
    let mut tokens = Vec::new();
    for _ in 0..3 {
        let output = state.handle(input(PluginEvent::Ui { action:"history-scope-apply".into(),
            argument:json!({"scope":"all"}) }, ""));
        tokens.extend(output.services.into_iter().map(|request| request.token));
    }
    assert_eq!(tokens.len(), 2);
    for token in tokens {
        let output = state.handle(input(PluginEvent::ServiceResult { result:nanobug_plugin_sdk::ServiceResult {
            token, value:Err("queue rejected".into()),
        } }, ""));
        assert!(output.services.is_empty());
    }
    assert!(state.query_request.is_none());
    assert!(state.deferred_read.is_none());
    let retry = state.handle(input(PluginEvent::Ui { action:"history-scope-apply".into(),
        argument:json!({"scope":"all"}) }, ""));
    assert_eq!(operation(&retry)["kind"], "query_history");
}

/// Complete the selected request through the normal epoch and publication path.
fn result(state: &mut State, token: u32, reply: Reply) -> Output {
    state.handle(input(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(reply) }).unwrap()})),
    } }, ""))
}

/// Decode exactly one helper request to check each user action's finite operation.
fn operation(output: &Output) -> Value {
    assert_eq!(output.services.len(), 1);
    let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) = &output.services[0].operation else { panic!("helper operation") };
    serde_json::from_str::<crate::protocol::Request>(stdin).expect("emitted request must match the strict helper protocol");
    serde_json::from_str::<Value>(stdin).unwrap()["operation"].clone()
}

/// A nested changed file precedes a root file in the tree despite reversed helper order.
fn detail() -> CommitDetail {
    CommitDetail { commit: Commit { oid: "a".repeat(40), subject: "change".into(),
        message: "change".into(), author: "User".into(), time: "now".into(),
        references: "".into(), parents: vec!["b".repeat(40)] }, parent: 0,
        files: vec![ChangedFile { old_path:None, path: "z.rs".into(), status: "M".into() },
            ChangedFile { old_path:None, path: "src/nested/a.rs".into(), status: "A".into() }] }
}

/// Return a small valid paired document for the automatically selected file.
fn diff() -> FileDiff {
    FileDiff { change_runs:Vec::new(), comparison: None, old_path:None, path: "src/nested/a.rs".into(), source: DiffSource::History { commit: "a".repeat(40), parent: 0 },
        old: TextVersion { binary: None, text: String::new(), exists: false, mode: "100644".into() },
        new: TextVersion { binary: None, text: "let value = 1;\n".into(), exists: true, mode: "100644".into() },
        version: "one".into(), rows: vec![], changes: vec![] }
}

/// The native helper returns current references and their first commit page in one bounded result.
fn browse() -> Reply {
    let mut snapshot = snapshot();
    snapshot.references.push(Reference { name: "refs/heads/team/main".into(), display: "team/main".into(),
        kind: ReferenceKind::Local, oid: "a".repeat(40), current: true, upstream: None });
    Reply::Browse { snapshot, reference: Some("refs/heads/team/main".into()),
        commits: Some(vec![detail().commit]), more: false, history_error: None }
}

/// Keep production detail data and its optional comparison in the same transport result.
fn preview() -> Reply {
    Reply::CommitPreview { detail: detail(), diff: Some(diff()), diff_error: None }
}

#[test]
fn initial_browse_loads_current_history_without_moving_sidebar_focus_or_chaining() {
    let mut state = State::default();
    let opened = state.handle(input(PluginEvent::Command { id: "git".into(), argument: Value::Null }, ""));
    assert_eq!(operation(&opened), json!({"kind":"browse","reference":null,"limit":200}));
    let output = result(&mut state, opened.services[0].token, browse());
    assert!(output.services.is_empty(), "host service callbacks must not schedule nested requests");
    assert_eq!(state.selected["local"], "refs/heads/team/main");
    assert_eq!(state.history.len(), 1);
    assert_eq!(state.focus, "local");
    assert!(state.action("select", &json!({"pane":"local","id":"refs/heads/other"})).is_none());
    assert_eq!(state.history_ref, "refs/heads/team/main");
    assert_eq!(state.action("enter-reference", &json!({"pane":"local","id":"refs/heads/other"})).unwrap()["reference"], "refs/heads/other");
    assert_eq!(state.focus, "history");
}

#[test]
fn closed_browse_caches_history_without_reopening_or_stealing_another_section() {
    let mut state = State::default();
    let command = || input(PluginEvent::Command { id: "git".into(), argument: Value::Null }, "");
    let opened = state.handle(command());
    state.handle(command());
    let closed = result(&mut state, opened.services[0].token, browse());
    assert!(closed.services.is_empty());
    assert!(!state.opened);
    let reopened = state.handle(command());
    assert_eq!(operation(&reopened)["kind"], "check");
    assert_eq!(state.history.len(), 1);
    state.action("section", &json!({"section":"tags"}));
    assert_eq!(state.focus, "tags");
    assert!(state.action("select", &json!({"pane":"tags","id":"tag"})).is_none());
}

/// Branch navigation must keep the last accepted list until its replacement is complete.
#[test]
fn switching_branch_keeps_published_history_while_read_is_pending() {
    let mut state = State { opened: true, ..State::default() };
    deliver(&mut state, &json!({"kind":"browse"}), browse(), None);
    let initial = state.handle(input(PluginEvent::Ui { action: "select".into(),
        argument: json!({"pane":"history","id":"a".repeat(40)}) }, ""));
    let before = state.history_revision;
    assert!(initial.surface.unwrap().panel.unwrap().list_snapshots.contains_key("history"));
    let switched = state.handle(input(PluginEvent::Ui { action: "enter-reference".into(),
        argument: json!({"pane":"remote","id":"refs/remotes/origin/feature"}) }, ""));
    assert_eq!(state.history.len(), 1, "pending branch reads must not blank the history");
    assert_eq!(state.history_revision, before);
    let panel = switched.surface.unwrap().panel.unwrap();
    assert!(panel.list_snapshots["history"].retain_rows);
    assert!(state.next_history_operation().is_none(), "do not page the displayed old branch");
}

/// Produce an authoritative ordered page with sparse summaries, as the native helper does.
fn delta(commits: &[Commit], missing: Vec<Commit>, more: bool) -> Reply {
    Reply::HistoryDelta { entries: commits.iter().map(|commit| HistoryEntry {
        oid: commit.oid.clone(), references: commit.references.clone(), parents: commit.parents.clone(),
    }).collect(), commits: missing, more }
}

#[test]
fn incremental_switch_reuses_common_commits_returns_from_cache_and_rejects_stale_data() {
    let mut state = State { opened: true, ..State::default() };
    deliver(&mut state, &json!({"kind":"browse"}), browse(), None);
    let common = state.history[0].clone();
    let mut added = common.clone();
    added.oid = "c".repeat(40); added.subject = "new branch change".into(); added.parents = vec![common.oid.clone()];
    let enter = |state: &mut State, branch: &str| state.handle(input(PluginEvent::Ui {
        action: "enter-reference".into(), argument: json!({"pane":"local","id":branch}) }, ""));
    let first = enter(&mut state, "refs/heads/first");
    let second = enter(&mut state, "refs/heads/second");
    result(&mut state, first.services[0].token, delta(std::slice::from_ref(&added), vec![added.clone()], false));
    assert_eq!(state.history[0].oid, common.oid);
    assert!(state.history_switch.is_some(), "superseded data cannot finish the active transition");
    result(&mut state, second.services[0].token, delta(&[added.clone(), common.clone()], vec![added.clone()], false));
    assert_eq!(state.history.iter().map(|commit| &commit.oid).collect::<Vec<_>>(), [&added.oid, &common.oid]);
    assert!(state.history_switch.is_none());
    let back = enter(&mut state, "refs/heads/team/main");
    assert!(operation(&back)["known"].as_array().unwrap().contains(&json!(common.oid)));
    result(&mut state, back.services[0].token, delta(std::slice::from_ref(&common), vec![], false));
    assert_eq!(state.history.len(), 1);
    assert_eq!(state.history[0].subject, common.subject);
    let again = enter(&mut state, "refs/heads/second");
    assert!(operation(&again)["known"].as_array().unwrap().contains(&json!(added.oid)));
    result(&mut state, again.services[0].token, delta(&[added.clone(), common], vec![], false));
    assert_eq!(state.history[0].subject, added.subject);
    assert_eq!(serde_json::to_value(&state.history_graph).unwrap(), serde_json::to_value(graph::rows(&state.history).unwrap()).unwrap());
}

#[test]
fn incomplete_delta_keeps_accepted_data_and_allows_retry() {
    let mut state = State { opened: true, ..State::default() };
    deliver(&mut state, &json!({"kind":"browse"}), browse(), None);
    let entered = state.handle(input(PluginEvent::Ui { action: "enter-reference".into(),
        argument: json!({"pane":"local","id":"refs/heads/missing"}) }, ""));
    let mut missing = detail().commit; missing.oid = "c".repeat(40);
    let failed = result(&mut state, entered.services[0].token, delta(&[missing], vec![], false));
    assert_eq!(state.history[0].oid, "a".repeat(40));
    assert_eq!(state.history_ref, "refs/heads/team/main");
    assert!(state.history_switch.is_none());
    assert!(failed.surface.unwrap().panel.unwrap().notice.unwrap().message.contains("增量不完整"));
}

#[test]
fn empty_repository_retries_bundled_browse_on_refresh_and_keeps_section_focus() {
    let mut state = State { opened: true, ..State::default() };
    let mut empty = snapshot();
    empty.head = None;
    let reply = Reply::Browse { snapshot: empty, reference: None, commits: Some(vec![]), more: false, history_error: None };
    assert!(deliver(&mut state, &json!({"kind":"browse"}), reply, None).is_none());
    assert!(matches!(state.page, Page::References));
    state.action("section", &json!({"section":"tags"}));
    let refreshed = state.handle(input(PluginEvent::Ui { action: "refresh".into(), argument: Value::Null }, ""));
    assert_eq!(operation(&refreshed)["kind"], "browse");
    let output = result(&mut state, refreshed.services[0].token, browse());
    assert!(output.services.is_empty());
    assert_eq!(state.history.len(), 1);
    assert_eq!(state.focus, "tags");
}

#[test]
fn preview_reveals_first_actual_file_with_diff_without_stealing_focus_or_chaining() {
    let mut state = State { opened: true, page: Page::History, history: vec![detail().commit], ..State::default() };
    state.collapsed.extend(["history-dir:src".into(), "history-dir:src/nested".into(), "history-dir:other".into()]);
    let opened = state.handle(input(PluginEvent::Ui { action: "open-commit".into(),
        argument: json!({"pane":"history","id":"a".repeat(40)}) }, ""));
    assert_eq!(operation(&opened)["kind"], "commit_preview");
    let output = result(&mut state, opened.services[0].token, preview());
    assert!(output.services.is_empty());
    assert_eq!(state.selected["files"], "src/nested/a.rs");
    assert_eq!(state.collapsed, BTreeSet::from(["history-dir:other".into()]));
    assert_eq!(state.focus, "files");
    assert_eq!(state.diff.as_ref().unwrap().new.text, "let value = 1;\n");
    let explicit = state.handle(input(PluginEvent::Ui { action: "open-file".into(),
        argument: json!({"pane":"files","id":"src/nested/a.rs"}) }, ""));
    assert!(explicit.services.is_empty(), "Enter reuses the already loaded immutable comparison");
    assert_eq!(state.focus, "new");
}

#[test]
fn empty_preview_leaves_no_stale_file_selection_or_diff() {
    let mut state = State { opened: true, page: Page::Detail, focus: "history-summary".into(), ..State::default() };
    state.selected.insert("files".into(), "old.rs".into());
    state.diff = Some(diff());
    let mut empty = detail();
    empty.files.clear();
    assert!(deliver(&mut state, &json!({"kind":"commit_preview"}),
        Reply::CommitPreview { detail: empty, diff: None, diff_error: None }, None).is_none());
    assert!(!state.selected.contains_key("files"));
    assert!(state.diff.is_none());
}

#[test]
fn late_preview_cannot_reopen_collapsed_history_or_replace_another_branch() {
    let mut state = State { opened: true, page: Page::History, history: vec![detail().commit], ..State::default() };
    let open = |state: &mut State| state.handle(input(PluginEvent::Ui { action: "open-commit".into(),
        argument: json!({"pane":"history","id":"a".repeat(40)}) }, ""));
    let opened = open(&mut state);
    state.action("escape", &json!({"focus":"history-summary"}));
    let output = result(&mut state, opened.services[0].token, preview());
    assert!(output.services.is_empty());
    assert_eq!(state.focus, "history");
    assert!(matches!(state.page, Page::History));
    assert!(state.diff.is_none(), "collapsed preview data must not become the next refresh target");
    let opened = open(&mut state);
    state.handle(input(PluginEvent::Ui { action: "enter-reference".into(),
        argument: json!({"pane":"local","id":"refs/heads/other"}) }, ""));
    result(&mut state, opened.services[0].token, preview());
    assert!(state.diff.is_none());
    assert_eq!(state.history_ref, "refs/heads/other");
}

/// A queued activation from the preceding frame cannot expand a row absent from new branch data.
#[test]
fn old_commit_activation_while_another_branch_loads_keeps_a_valid_history_frame() {
    let mut state = State { opened: true, ..State::default() };
    deliver(&mut state, &json!({"kind":"browse"}), browse(), None);
    state.handle(input(PluginEvent::Ui { action: "enter-reference".into(),
        argument: json!({"pane":"local","id":"refs/heads/other"}) }, ""));
    let stale = state.handle(input(PluginEvent::Ui { action: "open-commit".into(),
        argument: json!({"pane":"history","id":"a".repeat(40)}) }, ""));
    stale.surface.as_ref().unwrap().panel.as_ref().unwrap().validate().unwrap();
    assert!(stale.services.is_empty());
    assert!(matches!(state.page, Page::History));
}

/// Service replies are deliberately withheld so the first publication must stand on its own.
#[test]
fn opening_history_publishes_complete_detail_layout_before_any_service_reply() {
    let mut commits = vec![detail().commit];
    for (id, parent) in [("b", Some("c")), ("c", Some("d")), ("d", None)] {
        let mut commit = commits[0].clone();
        commit.oid = id.repeat(40);
        commit.message = format!("Cached message {id}");
        commit.parents = parent.map(|id| id.repeat(40)).into_iter().collect();
        commits.push(commit);
    }
    let mut state = State { opened: true, page: Page::History, focus: "history".into(),
        history_graph: graph::rows(&commits).unwrap(), history: commits, ..State::default() };
    let opened = state.handle(input(PluginEvent::Ui { action: "open-commit".into(),
        argument: json!({"pane":"history","id":"a".repeat(40)}) }, ""));
    assert_eq!(operation(&opened)["kind"], "commit_preview");
    let initial = opened.surface.as_ref().unwrap().panel.as_ref().unwrap();
    initial.validate().unwrap();
    for id in ["files", "message", "new", "old"] {
        assert!(initial.panes.iter().any(|pane| pane.id == id),
            "first publication must contain {id} before Git data returns");
    }
    assert!(!initial.panes.iter().any(|pane| pane.id == "loading"));
    assert_eq!(initial.focus.as_deref(), Some("files"));
    let layout = serde_json::to_value(&initial.layout).unwrap();
    let expanded = &layout["children"][1]["node"]["child"]["children"][1]["node"];
    assert_eq!(expanded["type"], "expanded_row");
    assert_eq!(expanded["child"]["type"], "split");
    assert!(initial.panes.iter().any(|pane| pane.id == "history-next" && matches!(&pane.content,
        Content::List { rows, .. } if rows.len() == 3)));
    assert!(initial.panes.iter().any(|pane| pane.id == "files" && matches!(&pane.content,
        Content::List { rows, selected: None, .. } if rows.is_empty())));
    assert!(initial.panes.iter().any(|pane| pane.id == "message" && matches!(&pane.content,
        Content::Text { document } if document.text == "change" && document.presentation.soft_wrap)));
    let Content::Text { document: initial_message } = &initial.panes.iter()
        .find(|pane| pane.id == "message").unwrap().content else { panic!("message editor") };
    for id in ["new", "old"] {
        assert!(initial.panes.iter().any(|pane| pane.id == id && matches!(&pane.content,
            Content::Text { document } if document.text.is_empty() && document.read_only)));
    }
    let mut completed = detail();
    completed.commit.message = "change\n\nComplete message from Git".into();
    let loaded = result(&mut state, opened.services[0].token,
        Reply::CommitPreview { detail: completed, diff: Some(diff()), diff_error: None });
    let loaded = loaded.surface.unwrap().panel.unwrap();
    assert_eq!(serde_json::to_value(&loaded.layout).unwrap(), layout,
        "data arrival fills the existing panes without replacing their layout");
    assert_eq!(state.selected["files"], "src/nested/a.rs");
    assert_eq!(state.diff.as_ref().unwrap().new.text, "let value = 1;\n");
    let Content::Text { document: completed_message } = &loaded.panes.iter()
        .find(|pane| pane.id == "message").unwrap().content else { panic!("message editor") };
    assert_ne!(initial_message.id, completed_message.id,
        "the native read-only buffer must replace its cached message when full metadata arrives");
    assert!(completed_message.text.ends_with("Complete message from Git"));
}

/// A second loading frame must replace old data immediately and remain escapable while empty.
#[test]
fn opening_another_commit_clears_old_content_before_loading_and_escape_stays_available() {
    let mut next = detail().commit;
    next.oid = "b".repeat(40);
    next.parents.clear();
    next.message = "New cached message".into();
    let commits = vec![detail().commit, next.clone()];
    let mut state = State { opened: true, page: Page::History, focus: "history".into(),
        history_graph: graph::rows(&commits).unwrap(), history: commits, ..State::default() };
    let first = state.handle(input(PluginEvent::Ui { action: "open-commit".into(),
        argument: json!({"pane":"history","id":"a".repeat(40)}) }, ""));
    result(&mut state, first.services[0].token, preview());
    let opened = state.handle(input(PluginEvent::Ui { action: "open-commit".into(),
        argument: json!({"pane":"history-next","id":next.oid}) }, ""));
    let panel = opened.surface.as_ref().unwrap().panel.as_ref().unwrap();
    panel.validate().unwrap();
    assert_eq!(panel.focus.as_deref(), Some("files"));
    assert!(panel.panes.iter().any(|pane| pane.id == "files" && matches!(&pane.content,
        Content::List { rows, selected: None, .. } if rows.is_empty())));
    assert!(panel.panes.iter().any(|pane| pane.id == "message" && matches!(&pane.content,
        Content::Text { document } if document.text == next.message)));
    for id in ["new", "old"] {
        assert!(panel.panes.iter().any(|pane| pane.id == id && matches!(&pane.content,
            Content::Text { document } if document.text.is_empty() && !document.retain_content)));
    }
    state.handle(input(PluginEvent::Ui { action: "escape".into(),
        argument: json!({"focus":"files"}) }, ""));
    let late = result(&mut state, opened.services[0].token, Reply::CommitPreview {
        detail: CommitDetail { commit: next, parent: 0, files: vec![] }, diff: None, diff_error: None,
    });
    let panel = late.surface.unwrap().panel.unwrap();
    assert_eq!(panel.focus.as_deref(), Some("history"));
    assert!(matches!(state.page, Page::History));
    assert!(!panel.panes.iter().any(|pane| pane.id == "files"));
}
