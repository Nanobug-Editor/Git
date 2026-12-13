//! Historical file selection previews data independently from inward/outward keyboard focus.

use super::*;

/// Model a selected commit with three files and one already loaded paired comparison.
fn state() -> State {
    let commit = Commit { oid: "a".repeat(40), subject: "selected".into(), message: "full".into(),
        author: "User".into(), time: "2026-12-03 12:00:00".into(), references: String::new(),
        parents: vec!["b".repeat(40)] };
    let mut state = State { opened: true, page: Page::Detail, focus: "history-summary".into(),
        section: "remote".into(), reference_section: "remote".into(), history: vec![commit.clone()], ..State::default() };
    state.selected.insert("history".into(), commit.oid.clone());
    let detail = CommitDetail { commit, parent: 0, files: ["src/a.rs", "src/b.rs", "src/c.rs"].into_iter()
        .map(|path| ChangedFile { old_path:None, path: path.into(), status: "M".into() }).collect() };
    deliver(&mut state, &json!({"kind":"commit_preview"}),
        Reply::CommitPreview { detail, diff: Some(diff("src/a.rs", 0)), diff_error: None }, None);
    state
}

/// Build small immutable historical content with an explicit real parent identity.
fn diff(path: &str, parent: usize) -> FileDiff {
    FileDiff { change_runs:Vec::new(), comparison: None, old_path:None, path: path.into(), source: DiffSource::History { commit: "a".repeat(40), parent },
        old: TextVersion { binary: None, text: "old\n".into(), exists: true, mode: "100644".into() },
        new: TextVersion { binary: None, text: format!("new {path}\n"), exists: true, mode: "100644".into() },
        version: format!("{path}:{parent}"), rows: vec![], changes: vec![] }
}

/// Exercise the public native-event path and reject malformed frames immediately.
fn action(state: &mut State, pane: &str, name: &str, id: &str) -> Output {
    let output = state.handle(input(PluginEvent::Ui { action: name.into(),
        argument: json!({"pane":pane,"focus":pane,"id":id}) }, ""));
    output.surface.as_ref().unwrap().panel.as_ref().unwrap().validate().unwrap();
    output
}

/// Deliver the actual outstanding token, retaining normal stale-target and epoch rejection.
fn response(state: &mut State, token: u32, reply: Reply) -> Output {
    let output = state.handle(input(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(reply) }).unwrap()})),
    } }, ""));
    output.surface.as_ref().unwrap().panel.as_ref().unwrap().validate().unwrap();
    output
}

/// One real selection starts exactly one non-mutating helper query.
fn select(state: &mut State, path: &str) -> u32 {
    let output = action(state, "files", "select", path);
    assert_eq!(output.services.len(), 1);
    output.services[0].token
}

/// Entering either diff keeps the source file visibly selected while the editor owns focus.
#[test]
fn entering_diff_retains_the_selected_file_background() {
    let mut state = state();
    let entered = action(&mut state, "files", "open-file", "src/a.rs").surface.unwrap().panel.unwrap();
    assert_eq!(entered.focus.as_deref(), Some("new"));
    assert_eq!(entered.retained_selections, ["remote", "files"]);
    assert!(entered.panes.iter().any(|pane| pane.id == "files" && matches!(&pane.content,
        Content::List { selected: Some(id), .. } if id == "src/a.rs")));
    state.focus = "old".into();
    assert_eq!(state.panel().retained_selections, ["remote", "files"]);
    let returned = action(&mut state, "old", "escape", "").surface.unwrap().panel.unwrap();
    assert_eq!(returned.focus.as_deref(), Some("files"));
    assert!(returned.retained_selections.contains(&"files".into()));
    let history = action(&mut state, "files", "escape", "").surface.unwrap().panel.unwrap();
    assert_eq!(history.retained_selections, ["remote"]);

    state.page = Page::Work;
    state.section = "commit".into();
    state.focus = "new".into();
    state.selected.insert("work-files".into(), "unstaged:file.rs".into());
    assert_eq!(state.panel().retained_selections, ["work-files"]);
}

#[test]
fn selecting_previews_enter_reuses_pending_and_escape_walks_out_without_late_focus() {
    let mut state = state();
    let epoch = state.epoch;
    let token = select(&mut state, "src/b.rs");
    assert_eq!(state.epoch, epoch, "file cursor reads must not cancel unrelated work");
    assert!(state.diff.is_none(), "the old file must disappear immediately");
    assert_eq!(state.focus, "files");
    assert!(action(&mut state, "files", "select", "src/b.rs").services.is_empty());
    assert!(action(&mut state, "files", "open-file", "src/b.rs").services.is_empty());
    assert_eq!(state.focus, "new", "Enter enters the existing pane even while its text is loading");
    action(&mut state, "new", "escape", "");
    assert_eq!(state.focus, "files");
    assert!(response(&mut state, token, Reply::Diff { diff: diff("src/b.rs", 0) }).services.is_empty());
    assert_eq!(state.focus, "files");
    assert_eq!(state.diff.as_ref().unwrap().path, "src/b.rs");
    assert!(action(&mut state, "files", "open-file", "src/b.rs").services.is_empty());
    action(&mut state, "old", "escape", "");
    assert_eq!(state.focus, "files");
    action(&mut state, "files", "escape", "");
    assert_eq!(state.focus, "history");
    assert!(matches!(state.page, Page::History));
    action(&mut state, "history", "escape", "");
    assert_eq!(state.focus, "remote");
    assert_eq!(state.selected["files"], "src/b.rs");
    assert_eq!(state.selected["history"], "a".repeat(40));
}

/// File cursors and directory folds reuse full host rows; new details publish a fresh baseline.
#[test]
fn changed_file_tree_reuses_immutable_rows_and_filters_old_directory_folds() {
    let mut state = state();
    let mut cache = nanobug_ui_model::panel::ListSnapshotCache::default();
    let mut first = action(&mut state, "files", "select", "src/a.rs").surface.unwrap().panel.unwrap();
    let revision = first.list_snapshots["files"].revision;
    assert!(!first.list_snapshots["files"].retain_rows);
    cache.resolve(&mut first).unwrap();
    let full_rows = first.panes.iter().find_map(|pane| match &pane.content {
        Content::List { rows, .. } if pane.id == "files" => Some(rows.clone()), _ => None,
    }).unwrap();
    for (pane, name, id) in [("files", "open-file", "src/a.rs"), ("new", "escape", ""),
        ("files", "select", "src/b.rs"), ("files", "open-file", "history-dir:src"),
        ("files", "open-file", "history-dir:src")] {
        let mut frame = action(&mut state, pane, name, id).surface.unwrap().panel.unwrap();
        assert!(frame.list_snapshots["files"].retain_rows);
        assert_eq!(frame.list_snapshots["files"].revision, revision);
        assert!(frame.panes.iter().any(|pane| pane.id == "files"
            && matches!(&pane.content, Content::List { rows, .. } if rows.is_empty())));
        cache.resolve(&mut frame).unwrap();
        let rows = frame.panes.iter().find_map(|pane| match &pane.content {
            Content::List { rows, .. } if pane.id == "files" => Some(rows), _ => None,
        }).unwrap();
        if state.collapsed.contains("history-dir:src") {
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].expanded, Some(false));
        } else { assert_eq!(*rows, full_rows); }
        if name == "escape" {
            assert!(frame.panes.iter().any(|pane| pane.id == "files" && matches!(&pane.content,
                Content::List { selected, .. } if selected.as_deref() == Some("src/a.rs"))));
        }
    }
    state.collapsed.insert("history-dir:src".into());
    let mut detail = state.detail.clone().unwrap();
    detail.files = vec![ChangedFile { old_path:None, path: "fresh/deleted.rs".into(), status: "D".into() }];
    state.receive_detail(detail);
    let mut replaced = action(&mut state, "files", "select", "fresh/deleted.rs").surface.unwrap().panel.unwrap();
    assert!(replaced.list_snapshots["files"].revision > revision);
    assert!(!replaced.list_snapshots["files"].retain_rows);
    assert!(replaced.list_snapshots["files"].collapsed.is_empty());
    cache.resolve(&mut replaced).unwrap();
    assert!(replaced.panes.iter().any(|pane| pane.id == "files" && matches!(&pane.content,
        Content::List { rows, selected, .. } if selected.as_deref() == Some("fresh/deleted.rs")
            && rows.iter().any(|row| row.id == "fresh/deleted.rs" && row.file.as_ref().unwrap().decoration == "D"))));
}

#[test]
fn rapid_selection_reuses_a_still_pending_target_and_ignores_other_results() {
    let mut state = state();
    let b = select(&mut state, "src/b.rs");
    let c = select(&mut state, "src/c.rs");
    assert!(action(&mut state, "files", "select", "src/b.rs").services.is_empty());
    response(&mut state, c, Reply::Diff { diff: diff("src/c.rs", 0) });
    assert!(state.diff.is_none());
    response(&mut state, b, Reply::Diff { diff: diff("src/b.rs", 0) });
    assert_eq!(state.diff.as_ref().unwrap().path, "src/b.rs");
    assert_eq!(state.focus, "files");
    assert!(state.pending.is_empty());
}

#[test]
fn directory_selection_keeps_preview_and_late_files_cannot_replace_newer_content() {
    let mut state = state();
    let b = select(&mut state, "src/b.rs");
    let c = select(&mut state, "src/c.rs");
    response(&mut state, c, Reply::Diff { diff: diff("src/c.rs", 0) });
    response(&mut state, b, Reply::Diff { diff: diff("src/b.rs", 0) });
    assert!(action(&mut state, "files", "select", "history-dir:src").services.is_empty());
    assert!(action(&mut state, "files", "open-file", "history-dir:src").services.is_empty());
    assert_eq!(state.diff.as_ref().unwrap().path, "src/c.rs");
    assert_eq!(state.focus, "files");
    assert!(state.collapsed.contains("history-dir:src"));
}

#[test]
fn leaving_files_discards_preview_results_without_reopening_detail() {
    let mut state = state();
    let b = select(&mut state, "src/b.rs");
    action(&mut state, "files", "escape", "");
    response(&mut state, b, Reply::Diff { diff: diff("src/b.rs", 0) });
    assert!(state.diff.is_none());
    assert_eq!(state.focus, "history");
    assert!(matches!(state.page, Page::History));
}

/// Promote the same fixture to two real parent groups without inventing unloaded rows.
fn merge_state() -> State {
    let mut state=state();
    let mut detail=state.detail.clone().unwrap();
    detail.commit.parents.push("c".repeat(40));
    state.receive_preview(detail,Some(diff("src/a.rs",0)));state
}

#[test]
fn selecting_loaded_group_discards_pending_other_parent_in_either_order() {
    for file_first in [false, true] {
        let mut state = merge_state();
        let old = select(&mut state, "history-file:0:src/c.rs");
        let parent = state.handle(input(PluginEvent::Ui { action: "parent".into(), argument: json!({"parent":1}) }, ""));
        assert_eq!(state.detail.as_ref().unwrap().parent, 1);
        assert!(state.diff.is_none());
        let detail = state.detail.clone().unwrap();
        let queued = action(&mut state, "files", "select", "history-file:0:src/b.rs");
        assert!(queued.services.is_empty());
        let resumed = response(&mut state, old, Reply::Diff { diff: diff("src/c.rs", 0) });
        let b = resumed.services[0].token;
        assert_eq!(state.pending[&b].history_file.as_ref().unwrap().parent, 0);
        if file_first { response(&mut state, b, Reply::Diff { diff: diff("src/b.rs", 0) }); }
        response(&mut state, parent.services[0].token,
            Reply::CommitPreview { detail, diff: Some(diff("src/c.rs", 1)), diff_error: None });
        assert_eq!(state.selected["files"], "history-file:0:src/b.rs");
        if !file_first {
            assert!(state.diff.is_none(), "the older bundled file cannot flash while the latest file loads");
            response(&mut state, b, Reply::Diff { diff: diff("src/b.rs", 0) });
        }
        response(&mut state, old, Reply::Diff { diff: diff("src/c.rs", 0) });
        assert!(matches!(state.diff.as_ref().unwrap().source, DiffSource::History { parent: 0, .. }));
        assert_eq!(state.diff.as_ref().unwrap().path, "src/b.rs");
        assert_eq!(state.focus, "files");
    }
}

#[test]
fn pending_parent_preview_reuses_its_file_and_later_missing_path_falls_back() {
    let mut state = merge_state();
    let parent = state.handle(input(PluginEvent::Ui { action: "parent".into(), argument: json!({"parent":1}) }, ""));
    assert!(action(&mut state, "files", "select", "history-parent:1").services.is_empty());
    assert!(action(&mut state, "files", "open-file", "history-file:1:src/a.rs").services.is_empty(),"unloaded rows cannot be activated");
    assert_eq!(state.focus, "files");
    let mut detail = state.detail.clone().unwrap();
    detail.files.retain(|file| file.path == "src/b.rs");
    response(&mut state, parent.services[0].token,
        Reply::CommitPreview { detail, diff: Some(diff("src/b.rs", 1)), diff_error: None });
    assert_eq!(state.selected["files"], "history-file:1:src/b.rs");
    assert_eq!(state.diff.as_ref().unwrap().path, "src/b.rs");
    assert_eq!(state.focus, "files");
}

#[test]
fn missing_latest_path_falls_back_to_the_nonfirst_file_already_returned_by_parent_query() {
    let mut state = merge_state();
    let c = select(&mut state, "history-file:0:src/c.rs");
    response(&mut state, c, Reply::Diff { diff: diff("src/c.rs", 0) });
    let parent = state.handle(input(PluginEvent::Ui { action: "parent".into(), argument: json!({"parent":1}) }, ""));
    let mut detail = state.detail.clone().unwrap();
    detail.files.retain(|file| file.path != "src/c.rs");
    response(&mut state, parent.services[0].token,
        Reply::CommitPreview { detail, diff: Some(diff("src/b.rs", 1)), diff_error: None });
    assert_eq!(state.selected["files"], "history-file:1:src/b.rs");
    assert_eq!(state.diff.as_ref().unwrap().path, "src/b.rs");
    assert_eq!(state.focus, "files");
}

#[test]
fn concurrent_refresh_updates_snapshot_without_replacing_the_new_file_target() {
    let mut state = state();
    let refresh = action(&mut state, "files", "refresh", "");
    let b = select(&mut state, "src/b.rs");
    response(&mut state, refresh.services[0].token,
        Reply::Refreshed { snapshot: snapshot(), diff: Some(diff("src/a.rs", 0)), diff_error: None });
    assert!(state.snapshot.is_some(), "cursor reads must not drop repository refreshes");
    assert!(state.diff.is_none(), "an older refresh must not restore the previous file");
    response(&mut state, b, Reply::Diff { diff: diff("src/b.rs", 0) });
    assert_eq!(state.diff.as_ref().unwrap().path, "src/b.rs");
}

#[test]
fn unknown_working_file_cursor_does_not_request_a_diff() {
    let mut state = State { opened: true, page: Page::Work, focus: "work-files".into(), ..State::default() };
    assert!(action(&mut state, "work-files", "select", "unstaged:file.rs").services.is_empty());
    assert_eq!(state.focus, "work-files");
    assert!(state.history_file.is_none());
}
