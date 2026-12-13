//! Expanded history keeps real adjacent rows around details and preserves the paged list baseline.

use super::*;
use nanobug_plugin_sdk::panel::{Layout, Panel};
use nanobug_ui_model::panel::ListSnapshotCache;

/// Build a history fixture with explicit ancestry, independent of its displayed next row.
fn commit(id: &str, parents: &[&str]) -> Commit {
    Commit { oid: id.into(), subject: id.into(), message: format!("Message {id}"),
        author: "Author".into(), time: "2026-12-02 21:00:00".into(), references: String::new(),
        parents: parents.iter().map(|parent| (*parent).into()).collect() }
}

/// Start with a page whose first object is the immutable pagination anchor.
fn state(commits: Vec<Commit>, more: bool) -> State {
    let mut state = State { opened: true, page: Page::History, focus: "history".into(),
        history_ref: "refs/heads/main".into(), ..State::default() };
    deliver(&mut state, &json!({"kind":"history","skip":0}), Reply::History { commits, more }, None);
    state
}

/// Dispatch one UI action with the same pane identity used by the native host.
fn action(state: &mut State, action: &str, pane: &str, id: &str) -> Output {
    state.handle(input(PluginEvent::Ui { action: action.into(),
        argument: json!({"pane":pane,"focus":pane,"id":id}) }, ""))
}

/// Decode the single helper request without spawning Git for a guest-state regression.
fn operation(output: &Output) -> Value {
    assert_eq!(output.services.len(), 1);
    let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) = &output.services[0].operation else { panic!("helper request") };
    serde_json::from_str::<Value>(stdin).unwrap()["operation"].clone()
}

/// Deliver one actual service token so stale-epoch and continuation behavior stay under test.
fn response(state: &mut State, token: u32, reply: Reply) -> Output {
    state.handle(input(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(reply) }).unwrap()})),
    } }, ""))
}

/// Resolve the immutable list transport exactly as Session does before native presentation.
fn resolve(output: Output, cache: &mut ListSnapshotCache) -> Panel {
    let mut panel = output.surface.unwrap().panel.unwrap();
    cache.resolve(&mut panel).unwrap();
    panel
}

/// Read a complete published list pane for semantic row equality assertions.
fn rows<'a>(panel: &'a Panel, pane: &str) -> &'a nanobug_plugin_sdk::panel::Rows {
    let Content::List { rows, .. } = &panel.panes.iter().find(|item| item.id == pane).unwrap().content
        else { panic!("list pane") };
    rows
}

/// A side branch can follow a commit without being its parent; footer activation opens that row.
#[test]
fn expanded_footer_keeps_up_to_three_next_history_rows_and_root_has_no_footer() {
    let mut state = state(vec![commit("merge", &["left", "right"]), commit("left", &["root"]),
        commit("right", &["root"]), commit("root", &[])], false);
    let mut cache = ListSnapshotCache::default();
    let initial = resolve(action(&mut state, "select", "history", "left"), &mut cache);
    let history = initial.panes.iter().find(|pane| pane.id == "history").unwrap();
    assert!(matches!(&history.content, Content::List { on_select: Some(select), on_activate: Some(open), .. }
        if select == "select" && open == "open-commit"));
    assert!(history.bindings.iter().any(|binding| binding.key == "DoubleClick" && binding.action == "open-commit"));
    assert!(!history.bindings.iter().any(|binding| binding.key == "Click"));
    let opened = action(&mut state, "open-commit", "history", "merge");
    let first_token = opened.services[0].token;
    let merge = resolve(opened, &mut cache);
    assert!(rows(&merge, "history-next").iter().eq(rows(&initial, "history").slice(1..4)));
    let panel = resolve(action(&mut state, "open-commit", "history", "left"), &mut cache);
    assert!(rows(&panel, "history-summary").iter().eq(rows(&initial, "history").slice(1..2)));
    assert!(rows(&panel, "history-next").iter().eq(rows(&initial, "history").slice(2..4)));
    assert_eq!(state.history[1].parents, ["root"]);
    let footer = panel.panes.iter().find(|pane| pane.id == "history-next").unwrap();
    assert!(matches!(&footer.content, Content::List { header, on_activate: Some(action), .. }
        if header.is_empty() && action == "open-commit"));
    assert!(footer.bindings.iter().any(|binding| binding.key == "DoubleClick" && binding.action == "open-commit"));
    assert!(!footer.bindings.iter().any(|binding| binding.key == "Click"));
    let next = action(&mut state, "open-commit", "history-next", "right");
    assert!(next.services.is_empty());
    let next = response(&mut state, first_token, Reply::CommitPreview {
        detail: CommitDetail { commit:commit("merge", &["left", "right"]), parent:0, files:vec![] },
        diff:None, diff_error:None,
    });
    assert_eq!(operation(&next)["commit"], "right");
    assert_eq!(state.selected.get("history").map(String::as_str), Some("right"));
    let root = resolve(action(&mut state, "open-commit", "history-next", "root"), &mut cache);
    assert!(!root.panes.iter().any(|pane| pane.id == "history-next"));
    let Layout::Split { children, .. } = &root.layout else { panic!("root split") };
    let Layout::Frame { child, .. } = &children[1].node else { panic!("history frame") };
    let Layout::Split{children,..}=child.as_ref()else{panic!("history toolbar and content")};
    assert!(matches!(&children[1].node, Layout::ExpandedRow { next: None, .. }));
    assert!(rows(&root, "history-summary")[0].graph.as_ref().unwrap().outgoing.is_empty());
}

/// Only summary double clicks restore history; late preview data cannot reopen the detail.
#[test]
fn summary_double_click_collapses_without_reloading_or_republishing_history() {
    let mut state = state(vec![commit("tip", &["middle"]), commit("middle", &["root"]), commit("root", &[])], false);
    let mut cache = ListSnapshotCache::default();
    let initial = resolve(action(&mut state, "select", "history", "middle"), &mut cache);
    let opened = action(&mut state, "open-commit", "history", "middle");
    let token = opened.services[0].token;
    let panel = resolve(opened, &mut cache);
    let summary = panel.panes.iter().find(|pane| pane.id == "history-summary").unwrap();
    assert!(!summary.bindings.iter().any(|binding| binding.key == "Click"));
    assert!(matches!(summary.content, Content::List { on_select: None, .. }));
    assert!(summary.bindings.iter().any(|binding| binding.key == "DoubleClick" && binding.action == "collapse-commit"));
    assert!(panel.metadata_actions.iter().any(|action| action == "collapse-commit"));
    // Neither another pane nor a delayed click for an older commit may close this detail.
    for (pane, id) in [("history-next", "middle"), ("history-summary", "tip")] {
        action(&mut state, "collapse-commit", pane, id);
        assert!(state.page == Page::Detail);
    }
    let collapsed = action(&mut state, "collapse-commit", "history-summary", "middle");
    assert!(collapsed.services.is_empty());
    let raw = collapsed.surface.as_ref().unwrap().panel.as_ref().unwrap();
    assert!(raw.list_snapshots["history"].retain_rows);
    assert!(rows(raw, "history").is_empty(), "reuse the hidden list instead of retransmitting it");
    let collapsed = resolve(collapsed, &mut cache);
    collapsed.validate().unwrap();
    assert_eq!(collapsed.focus.as_deref(), Some("history"));
    assert_eq!(state.selected["history"], "middle");
    assert!(rows(&collapsed, "history").iter().eq(rows(&initial, "history").iter()));
    assert!(!collapsed.panes.iter().any(|pane| pane.id == "history-summary" || pane.id == "files"));
    // A repeated action and the in-flight preview both leave the list open and selected.
    action(&mut state, "collapse-commit", "history-summary", "middle");
    let late = response(&mut state, token, Reply::CommitPreview {
        detail: CommitDetail { commit: commit("middle", &["root"]), parent: 0, files: vec![] },
        diff: None, diff_error: None,
    });
    assert!(late.services.is_empty());
    assert!(state.page == Page::History);
    assert_eq!(state.focus, "history");
    assert_eq!(state.selected["history"], "middle");
}

/// Double clicking during page prefetch keeps the useful suffix without reopening the detail.
#[test]
fn summary_double_click_during_page_prefetch_keeps_history_closed() {
    let mut state = state(vec![commit("edge", &["root"])], true);
    let opened = action(&mut state, "open-commit", "history", "edge");
    action(&mut state, "collapse-commit", "history-summary", "edge");
    let late = response(&mut state, opened.services[0].token, Reply::HistoryPreview {
        commits: Some(vec![commit("root", &[])]), more: false, history_error: None,
        detail: CommitDetail { commit: commit("edge", &["root"]), parent: 0, files: vec![] },
        diff: None, diff_error: None,
    });
    assert!(late.services.is_empty());
    assert!(state.page == Page::History);
    assert_eq!(state.history.len(), 2);
    assert_eq!(state.selected["history"], "edge");
    assert_eq!(late.surface.unwrap().panel.unwrap().focus.as_deref(), Some("history"));
}

/// Near-page-end expansion fetches ahead for missing footer rows, without reading when all three exist.
#[test]
fn expansion_prefetches_for_each_incomplete_three_row_footer() {
    let history = vec![commit("tip", &["second"]), commit("second", &["third"]),
        commit("third", &["fourth"]), commit("fourth", &["fifth"]), commit("fifth", &["root"])];
    for (index, selected) in history.iter().enumerate() {
        let mut state = state(history.clone(), true);
        let opened = action(&mut state, "open-commit", "history", &selected.oid);
        let request = operation(&opened);
        assert_eq!(request["kind"], if index >= 2 { "history_preview" } else { "commit_preview" });
        if index >= 2 {
            assert_eq!(request["reference"], "tip");
            assert_eq!(request["skip"], history.len());
            let appended = response(&mut state, opened.services[0].token, Reply::HistoryPreview { diff: None, diff_error: None,
                commits: Some(vec![commit("root", &[])]), more: false, history_error: None,
                detail: CommitDetail { commit: selected.clone(), parent: 0, files: vec![] },
            });
            let panel = appended.surface.unwrap().panel.unwrap();
            panel.validate().unwrap();
            let footer = rows(&panel, "history-next");
            assert_eq!(footer.len(), (history.len() - index).min(3));
            assert_eq!(footer.last().unwrap().id, "root");
        }
    }
}

/// Appending at a detail boundary updates the hidden baseline before Escape's small UI publication.
#[test]
fn page_edge_expansion_loads_the_adjacent_row_and_updates_hidden_history() {
    let edge = commit("edge", &["root"]);
    let mut state = state(vec![commit("tip", &["edge", "side"]), edge.clone()], true);
    let mut cache = ListSnapshotCache::default();
    resolve(action(&mut state, "select", "history", "edge"), &mut cache);
    let opened = action(&mut state, "open-commit", "history", "edge");
    assert_eq!(operation(&opened), json!({"kind":"history_preview","reference":"tip","skip":2,"limit":200,"commit":"edge","parent":0,"path":null}));
    assert!(!work::is_write(&operation(&opened)));
    let token = opened.services[0].token;
    let opened = resolve(opened, &mut cache);
    assert_eq!(opened.focus.as_deref(), Some("files"));
    assert!(!opened.panes.iter().any(|pane| pane.id == "history-next"));
    let appended = response(&mut state, token, Reply::HistoryPreview { diff: None, diff_error: None,
        commits: Some(vec![commit("side", &["root"]), commit("root", &[])]), more: false, history_error: None,
        detail: CommitDetail { commit: edge, parent: 0,
            files: vec![ChangedFile { old_path:None, path: "file.rs".into(), status: "M".into() }] },
    });
    assert!(appended.services.is_empty(), "the native callback cannot schedule nested requests");
    assert_eq!(state.selected["files"], "file.rs");
    let raw = appended.surface.as_ref().unwrap().panel.as_ref().unwrap();
    assert!(!raw.list_snapshots["history"].retain_rows, "data callback publishes the new hidden baseline");
    assert!(raw.list_snapshots["history"].append_from.is_some());
    assert_eq!(rows(raw, "history").len(), 2, "only the newly fetched suffix crosses the plugin boundary");
    let panel = resolve(appended, &mut cache);
    assert_eq!(rows(&panel, "history-next")[0].id, "side");
    assert_eq!(panel.focus.as_deref(), Some("files"));
    let escaped = action(&mut state, "escape", "files", "");
    let raw = escaped.surface.as_ref().unwrap().panel.as_ref().unwrap();
    assert!(raw.list_snapshots["history"].retain_rows);
    assert!(rows(raw, "history").is_empty());
    let escaped = resolve(escaped, &mut cache);
    assert_eq!(rows(&escaped, "history").len(), 4);
    assert_eq!(escaped.focus.as_deref(), Some("history"));
    assert_eq!(state.selected.get("history").map(String::as_str), Some("edge"));
}

/// Escape permits a useful page update but prevents a late combined reply from reopening details.
#[test]
fn page_edge_escape_cancels_detail_continuation() {
    let mut state = state(vec![commit("edge", &["root"])], true);
    let opened = action(&mut state, "open-commit", "history", "edge");
    action(&mut state, "escape", "history-summary", "edge");
    let late = response(&mut state, opened.services[0].token,
        Reply::HistoryPreview { diff: None, diff_error: None, commits: Some(vec![commit("root", &[])]), more: false, history_error: None,
            detail: CommitDetail { commit: commit("edge", &["root"]), parent: 0, files: vec![] } });
    assert!(late.services.is_empty());
    let panel = late.surface.unwrap().panel.unwrap();
    panel.validate().unwrap();
    assert_eq!(panel.focus.as_deref(), Some("history"));
    assert!(!panel.panes.iter().any(|pane| pane.id == "history-summary"));
    assert_eq!(state.history.len(), 2);
}

/// A failed neighboring-page read still opens the selected commit and preserves its warning.
#[test]
fn page_edge_failure_keeps_current_commit_readable() {
    let mut state = state(vec![commit("edge", &["root"])], true);
    let opened = action(&mut state, "open-commit", "history", "edge");
    let failed = response(&mut state, opened.services[0].token, Reply::HistoryPreview { diff: None, diff_error: None,
        commits: None, more: false, history_error: Some("page unavailable".into()),
        detail: CommitDetail { commit: commit("edge", &["root"]), parent: 0, files: vec![] },
    });
    assert!(failed.services.is_empty());
    let panel = failed.surface.unwrap().panel.unwrap();
    assert!(panel.notice.unwrap().message.contains("page unavailable"));
    assert_eq!(state.detail.as_ref().unwrap().commit.oid, "edge");
    assert_eq!(state.history.len(), 1);
    assert!(state.history_more, "failed page must not become end-of-history");
}

/// Automatic first-file preview must not erase an independently completed paging warning.
#[test]
fn page_edge_failure_notice_survives_bundled_preview() {
    let mut state = state(vec![commit("edge", &["root"])], true);
    let opened = action(&mut state, "open-commit", "history", "edge");
    let failed = response(&mut state, opened.services[0].token, Reply::HistoryPreview { diff: None, diff_error: None,
        commits: None, more: false, history_error: Some("page unavailable".into()),
        detail: CommitDetail { commit: commit("edge", &["root"]), parent: 0,
            files: vec![ChangedFile { old_path:None, path: "file.rs".into(), status: "M".into() }] },
    });
    assert!(failed.services.is_empty());
    let panel = failed.surface.unwrap().panel.unwrap();
    panel.validate().unwrap();
    let notice = panel.notice.as_ref().expect("completed paging warning");
    assert!(notice.message.contains("page unavailable"));
    assert!(!panel.panes.iter().any(|pane| matches!(&pane.content,
        Content::Label { text } if text.contains("page unavailable"))));
    assert_eq!(state.selected["files"], "file.rs");
    assert!(state.history_more);
    let next = action(&mut state, "select", "files", "file.rs");
    assert_eq!(next.surface.unwrap().panel.unwrap().notice.unwrap().id, notice.id);
}

/// A new reference invalidates a pending combined page and detail with the existing request epoch.
#[test]
fn page_edge_reply_cannot_replace_a_new_reference() {
    let mut state = state(vec![commit("edge", &["root"])], true);
    let opened = action(&mut state, "open-commit", "history", "edge");
    action(&mut state, "enter-reference", "local", "refs/heads/other");
    let late = response(&mut state, opened.services[0].token, Reply::HistoryPreview { diff: None, diff_error: None,
        commits: Some(vec![commit("root", &[])]), more: false, history_error: None,
        detail: CommitDetail { commit: commit("edge", &["root"]), parent: 0, files: vec![] },
    });
    assert!(late.services.is_empty());
    assert_eq!(state.history.len(), 1);
    assert_eq!(state.history[0].oid, "edge");
    assert!(state.detail.is_none());
    assert_eq!(state.history_ref, "refs/heads/other");
}
