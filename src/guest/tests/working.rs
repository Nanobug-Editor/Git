//! Commit selection, automatic working previews and native inward/outward navigation.

use super::*;

/// Unstaged paths include a deleted file, a nested directory and a similarly prefixed sibling.
fn repository() -> Snapshot {
    let mut snapshot = snapshot();
    snapshot.files = [("src/a.rs", "D", DiffSource::Unstaged), ("src/nested/b.rs", "M", DiffSource::Unstaged),
        ("src/z.rs", "??", DiffSource::Unstaged), ("src2/c.rs", "M", DiffSource::Unstaged),
        ("src/a.rs", "M", DiffSource::Staged)].into_iter().map(|(path, status, source)| PendingFile {
            path: path.into(), status: status.into(), source, version: "v1".into(),
        }).collect();
    snapshot
}

fn state() -> State {
    let mut state = State { opened: true, ..State::default() };
    state.update_snapshot(repository());
    state
}

#[test]
fn resolved_replay_uses_pending_selection_form_and_disables_push(){
    let mut state=state();
    let mut snapshot=repository();
    snapshot.merge=Some(MergeState{conflicts:vec![],plugin_started:true,source:None,operation:"revert".into(),stopped:Some("reverting-oid".into())});
    let response=Response{result:Ok(Reply::LocalChanges{snapshot,draft:"Revert reviewed change".into()})};
    state.receive(&json!({"kind":"continue_operation","action":"continue"}),&Ok(json!({"code":0,"truncated":false,"stderr":"","stdout":serde_json::to_string(&response).unwrap()})),None);
    assert!(state.page==Page::Work);assert_eq!(state.focus,"work-files");
    assert_eq!(state.draft,"Revert reviewed change");
    state.work_action("check-file",&json!({}),"work-files","unstaged:src/a.rs");
    let operation=state.work_action("commit",&json!({}),"commit","").unwrap();
    assert_eq!(operation["kind"],"commit_replay");assert_eq!(operation["stopped"],"reverting-oid");
    assert_eq!(operation["selections"].as_array().unwrap().len(),1);
    assert!(state.work_action("commit-push",&json!({}),"commit","").is_none());
}

/// A repository result that prepared its message earlier must not overwrite typing during IO.
#[test]
fn delayed_replay_form_preserves_a_newer_commit_draft(){
    let mut state=state();
    let opened=state.handle(input(PluginEvent::Ui{action:"branch-execute".into(),argument:json!({"operation":{"kind":"continue_operation","action":"continue"}})},"old draft"));
    let token=opened.services.first().unwrap().token;
    assert_eq!(state.pending[&token].operation["previous_draft"],"old draft");
    let result=Response{result:Ok(Reply::LocalChanges{snapshot:repository(),draft:"generated revert message".into()})};
    let output=state.handle(input(PluginEvent::ServiceResult{result:nanobug_plugin_sdk::ServiceResult{token,value:Ok(json!({"code":0,"truncated":false,"stderr":"","stdout":serde_json::to_string(&result).unwrap()}))}},"new draft typed during IO"));
    assert_eq!(state.draft,"new draft typed during IO");
    assert_eq!(output.draft_edit.unwrap().expected,"old draft");
}

fn action(state: &mut State, pane: &str, action: &str, id: &str) -> Output {
    let output = state.handle(input(PluginEvent::Ui { action: action.into(),
        argument: json!({"pane":pane,"focus":pane,"id":id}) }, "commit description"));
    output.surface.as_ref().unwrap().panel.as_ref().unwrap().validate().unwrap();
    output
}

fn response(state: &mut State, token: u32, reply: Reply) -> Output {
    state.handle(input(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(reply) }).unwrap()})),
    } }, "commit description"))
}

fn diff(path: &str) -> FileDiff {
    FileDiff { change_runs:Vec::new(), comparison: None, old_path:None, path: path.into(), source: DiffSource::Unstaged,
        old: TextVersion { binary: None, text: "before\n".into(), exists: true, mode: "100644".into() },
        new: TextVersion { binary: None, text: String::new(), exists: false, mode: String::new() },
        version: "v1".into(), rows: vec![], changes: vec![] }
}

fn enter(state: &mut State) -> Output {
    state.handle(input(PluginEvent::Ui { action: "section".into(), argument: json!({"section":"commit"}) }, "commit description"))
}

fn operation(output: &Output) -> Value {
    let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) = &output.services[0].operation else { panic!() };
    serde_json::from_str::<Value>(stdin).unwrap()["operation"].clone()
}

/// Layout and cursor arrive first; data never moves focus after Enter or Esc.
#[test]
fn entry_previews_first_file_and_escape_walks_back_to_draft() {
    let mut state = state();
    state.collapsed.extend(["unstaged".into(), "file-dir:unstaged:src".into()]);
    let opened = enter(&mut state);
    assert_eq!(state.focus, "work-files");
    assert_eq!(state.selected["work-files"], "unstaged:src/a.rs");
    assert!(state.selections.is_empty());
    assert!(!state.collapsed.contains("file-dir:unstaged:src"));
    assert_eq!(operation(&opened), json!({"kind":"work_preview","source":{"kind":"unstaged"},"path":"src/a.rs"}));
    assert!(action(&mut state, "work-files", "open-working-file", "unstaged:src/a.rs").services.is_empty());
    assert_eq!(state.focus, "new");
    action(&mut state, "new", "escape", "");
    assert_eq!(state.focus, "work-files");
    let loaded = response(&mut state, opened.services[0].token, Reply::WorkPreview {
        snapshot: repository(), diff: Some(diff("src/a.rs")), diff_error: None, message: String::new() });
    assert!(loaded.services.is_empty(), "host callbacks cannot start another native tool");
    assert_eq!(state.focus, "work-files");
    action(&mut state, "work-files", "escape", "");
    assert_eq!(state.focus, "commit");
    assert!(action(&mut state, "commit", "section", "").services.is_empty());
    assert!(state.diff.is_some());
    let panel = state.panel();
    let binding = panel.panes.iter().find(|pane| pane.id == "commit").unwrap().bindings.iter().find(|b| b.key == "Enter").unwrap();
    assert!(action(&mut state, "commit", &binding.action, "").services.is_empty());
    assert_eq!(state.focus, "work-files");
    action(&mut state, "work-files", "escape", "");
    action(&mut state, "commit", "escape", "");
    assert!(state.opened);
    action(&mut state, "commit", "close", "");
    assert!(!state.opened);
}

/// Late metadata must preserve a directory cursor, collapsed children and the next s target.
#[test]
fn delayed_work_snapshot_preserves_directory_cursor_and_recursive_marks() {
    for directory in ["file-dir:unstaged:src", "group:unstaged"] {
        let mut state = state();
        let opened = enter(&mut state);
        action(&mut state, "work-files", "select", directory);
        action(&mut state, "work-files", "check-file", directory);
        action(&mut state, "work-files", "open-working-file", directory);
        let collapsed = state.collapsed.clone();
        let selections = state.selections.len();
        response(&mut state, opened.services[0].token, Reply::WorkPreview {
            snapshot: repository(), diff: Some(diff("src/a.rs")), diff_error: None, message: String::new() });
        assert_eq!(state.selected["work-files"], directory, "late snapshots must not move the user's directory cursor");
        assert_eq!(state.collapsed, collapsed);
        assert_eq!(state.selections.len(), selections);
        assert_eq!(state.diff.as_ref().unwrap().path, "src/a.rs");
        action(&mut state, "work-files", "check-file", directory);
        assert!(state.selections.is_empty(), "the next s must toggle the same whole subtree off");
    }
}

/// Repeated movement reuses identical reads; newer navigation does not await an obsolete file.
#[test]
fn rapid_cursor_previews_reuse_identical_reads_and_ignore_obsolete_text_and_errors() {
    let mut state = state();
    state.page = Page::Work;
    state.section = "commit".into();
    let epoch = state.epoch;
    let first = action(&mut state, "work-files", "select", "unstaged:src/a.rs");
    assert_eq!(state.epoch, epoch);
    assert!(action(&mut state, "work-files", "select", "unstaged:src/a.rs").services.is_empty());
    let middle = action(&mut state, "work-files", "select", "unstaged:src/nested/b.rs");
    let latest = action(&mut state, "work-files", "select", "unstaged:src/z.rs");
    assert!(latest.services.is_empty(), "the last selection waits for bounded read capacity");
    let latest = response(&mut state, first.services[0].token, Reply::Diff { diff: diff("src/a.rs") });
    assert!(state.diff.is_none());
    assert_eq!(operation(&latest)["path"], "src/z.rs");
    action(&mut state, "work-files", "select", "file-dir:unstaged:src");
    assert!(response(&mut state, latest.services[0].token, Reply::Diff { diff: diff("src/z.rs") }).services.is_empty());
    assert_eq!(state.diff.as_ref().unwrap().path, "src/z.rs");
    assert!(response(&mut state, middle.services[0].token, Reply::Diff { diff: diff("src/nested/b.rs") }).services.is_empty());
    assert_eq!(state.diff.as_ref().unwrap().path, "src/z.rs");
    let pending = action(&mut state, "work-files", "select", "unstaged:src/a.rs");
    action(&mut state, "work-files", "close", "");
    assert!(response(&mut state, pending.services[0].token, Reply::Diff { diff: diff("src/a.rs") }).services.is_empty());
    assert!(state.diff.is_none(), "closed panels must not accept late content");
}

#[test]
fn legacy_bulk_selection_publishes_complete_marks_without_pending_deltas() {
    let mut snapshot = repository();
    snapshot.files.extend((0..200).map(|index| PendingFile {
        path: format!("src/nested/file-{index}.rs"),
        status: "M".into(),
        source: DiffSource::Unstaged,
        version: "v1".into(),
    }));
    let mut state = State { opened: true, ..State::default() };
    state.update_snapshot(snapshot);
    enter(&mut state);
    action(&mut state, "work-files", "check-file", "staged:src/a.rs");
    for checked in [true, false] {
        let output = action(&mut state, "work-files", "check-directory", "group:unstaged");
        let panel = output.surface.unwrap().panel.unwrap();
        let marks = &panel.list_snapshots["work-files"].row_states;
        for id in ["group:unstaged", "file-dir:unstaged:src/nested", "unstaged:src/nested/file-199.rs"] {
            let index = state.work_tree.indices[id];
            assert_eq!(marks.get(&index).and_then(|row| row.checkbox.as_ref()),
                checked.then_some(&panel::CheckState::Checked));
        }
        assert!(state.selections.contains_key("staged:src/a.rs"));
        assert!(state.work_tree.take_delta().is_empty());
        assert!(!output.ui_maintenance);
    }
}

/// Three-state controls and commit availability follow s/S, including collapsed descendants.
#[test]
fn commit_marks_are_recursive_side_specific_and_drive_buttons() {
    let mut state = state();
    enter(&mut state);
    let buttons_disabled = |state: &State| {
        let panel = state.panel();
        let Content::Buttons { items } = &panel.panes.iter().find(|p| p.id == "commit-buttons").unwrap().content else { panic!() };
        items.iter().all(|item| item.disabled)
    };
    assert!(buttons_disabled(&state));
    let panel = state.panel();
    let bindings = &panel.panes.iter().find(|p| p.id == "work-files").unwrap().bindings;
    for (key, expected) in [("s", "check-file"), ("S", "check-directory"), ("a", "stage-file")] {
        assert_eq!(bindings.iter().find(|b| b.key == key).unwrap().action, expected);
    }
    action(&mut state, "work-files", "check-file", "unstaged:src/a.rs");
    let check = |state: &State, id: &str| state.work_tree.snapshot(&state.collapsed).row_states
        .get(&state.work_tree.indices[id]).and_then(|row| row.checkbox).unwrap_or(panel::CheckState::Unchecked);
    assert_eq!(check(&state, "unstaged:src/a.rs"), panel::CheckState::Checked);
    assert_eq!(check(&state, "file-dir:unstaged:src"), panel::CheckState::Mixed);
    assert_eq!(check(&state, "group:unstaged"), panel::CheckState::Mixed);
    assert!(!buttons_disabled(&state));
    assert_eq!(enter(&mut state).surface.unwrap().panel.unwrap().focus.as_deref(), Some("commit"));
    state.collapsed.insert("file-dir:unstaged:src/nested".into());
    action(&mut state, "work-files", "check-directory", "unstaged:src/a.rs");
    assert_eq!(state.selections.keys().map(String::as_str).collect::<Vec<_>>(),
        ["unstaged:src/a.rs", "unstaged:src/nested/b.rs", "unstaged:src/z.rs"]);
    assert_eq!(check(&state, "file-dir:unstaged:src"), panel::CheckState::Checked);
    assert_eq!(check(&state, "file-dir:unstaged:src/nested"), panel::CheckState::Checked);
    let marks = state.work_tree.snapshot(&state.collapsed).row_states;
    for row in state.work_tree.all.iter().filter(|row| row.file.is_some() && row.expanded.is_none()) {
        assert!(row.checked.is_none());
        assert_eq!(row.checkbox, Some(panel::CheckState::Unchecked));
        assert!(!row.current);
        assert_eq!(marks.contains_key(&state.work_tree.indices[&row.id]), state.selections.contains_key(&row.id));
    }
    action(&mut state, "work-files", "check-file", "file-dir:unstaged:src");
    assert!(state.selections.is_empty(), "a complete directory toggles off, including hidden descendants");
    assert!(state.work_tree.snapshot(&state.collapsed).row_states.is_empty());
    assert!(buttons_disabled(&state));
    action(&mut state, "work-files", "check-file", "staged:src/a.rs");
    action(&mut state, "work-files", "check-file", "unstaged:src2/c.rs");
    action(&mut state, "work-files", "check-directory", "file-dir:unstaged:src");
    assert_eq!(state.selections.len(), 5);
    state.selections.get_mut("unstaged:src/nested/b.rs").unwrap().changes = Some(vec![1]);
    state.work_tree.update_marks(&state.selections);
    assert_eq!(check(&state, "unstaged:src/nested/b.rs"), panel::CheckState::Mixed);
    assert_eq!(check(&state, "file-dir:unstaged:src/nested"), panel::CheckState::Mixed);
    assert_eq!(check(&state, "file-dir:unstaged:src"), panel::CheckState::Mixed);
    action(&mut state, "work-files", "check-directory", "file-dir:unstaged:src");
    assert!(state.selections["unstaged:src/nested/b.rs"].changes.is_none(), "partial changes must first become whole-file selections");
    action(&mut state, "work-files", "check-directory", "unstaged:src/a.rs");
    assert_eq!(state.selections.keys().map(String::as_str).collect::<Vec<_>>(),
        ["staged:src/a.rs", "unstaged:src2/c.rs"], "other staging sides and sibling directories must stay selected");
    action(&mut state, "work-files", "check-directory", "group:staged");
    assert_eq!(state.selections.len(), 1);
    action(&mut state, "work-files", "check-directory", "group:unstaged");
    assert_eq!(state.selections.len(), 4);
    assert_eq!(check(&state, "group:unstaged"), panel::CheckState::Checked);
    action(&mut state, "work-files", "check-file", "group:unstaged");
    assert!(state.selections.is_empty());
    assert!(buttons_disabled(&state));
    assert!(action(&mut state, "commit", "commit", "").services.is_empty());
    let stage = action(&mut state, "work-files", "stage-file", "unstaged:src/a.rs");
    assert_eq!(operation(&stage), json!({"kind":"stage","path":"src/a.rs","version":"v1"}));
    assert!(state.selections.is_empty());
    assert!(action(&mut state, "work-files", "stage-file", "staged:src/a.rs").services.is_empty());
}

#[test]
fn empty_worktree_has_no_preview_or_selected_commit() {
    let mut state = State { opened: true, ..State::default() };
    let opened = enter(&mut state);
    let output = response(&mut state, opened.services[0].token, Reply::WorkPreview {
        snapshot: snapshot(), diff: None, diff_error: None, message: String::new() });
    assert!(output.services.is_empty());
    assert!(state.work_file.is_none());
    assert!(!state.selected.contains_key("work-files"));
    assert_eq!(state.focus, "work-files");
}
