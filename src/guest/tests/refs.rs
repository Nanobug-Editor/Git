//! Reference snapshots keep tree navigation cheap without sharing stale host baselines.

use super::*;
use nanobug_plugin_sdk::panel::Panel;
use nanobug_ui_model::panel::ListSnapshotCache;

/// Include nested branch folders and a slash-bearing tag to exercise their distinct tree rules.
fn fixture(root: &str) -> Snapshot {
    let mut value = snapshot();
    value.root = root.into();
    value.references = [
        (ReferenceKind::Tag, "tags", "release/v1", false),
        (ReferenceKind::Tag, "tags", "v2", false),
        (ReferenceKind::Local, "heads", "main", true),
        (ReferenceKind::Local, "heads", "feat/topic", false),
        (ReferenceKind::Remote, "remotes", "origin/main", false),
        (ReferenceKind::Remote, "remotes", "origin/team/topic", false),
    ].into_iter().map(|(kind, namespace, display, current)| Reference {
        name: format!("refs/{namespace}/{display}"), display: display.into(), kind,
        oid: "a".repeat(40), upstream: None, current,
    }).collect();
    value
}

/// Dispatch native actions using the pane and row identities emitted by the plugin itself.
fn action(state: &mut State, action: &str, pane: &str, id: &str) -> Output {
    state.handle(input(PluginEvent::Ui { action: action.into(),
        argument: json!({"pane":pane,"focus":pane,"id":id}) }, ""))
}

/// Toggle the panel through the public command path so closure invalidation remains observable.
fn command(state: &mut State) -> Output {
    state.handle(input(PluginEvent::Command { id: "git".into(), argument: Value::Null }, ""))
}

/// Complete a real pending request, retaining the production epoch checks and publication path.
fn response(state: &mut State, token: u32, snapshot: Snapshot) -> Output {
    state.handle(input(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(Reply::Snapshot { snapshot }) }).unwrap()})),
    } }, ""))
}

/// Extract the native wire panel before the host replaces immutable row references.
fn wire(output: Output) -> Panel {
    output.surface.unwrap().panel.unwrap()
}

/// Run the same post-reference selection validation as Session, not just raw panel validation.
fn resolve(mut panel: Panel, cache: &mut ListSnapshotCache) -> Panel {
    cache.resolve(&mut panel).unwrap();
    panel
}

/// Read a complete tree after transport resolution.
fn rows<'a>(panel: &'a Panel, id: &str) -> &'a nanobug_plugin_sdk::panel::Rows {
    let Content::List { rows, .. } = &panel.panes.iter().find(|pane| pane.id == id).unwrap().content
        else { panic!("reference list") };
    rows
}

/// Inspect selection separately from the immutable row baseline.
fn selected<'a>(panel: &'a Panel, id: &str) -> Option<&'a str> {
    let Content::List { selected, .. } = &panel.panes.iter().find(|pane| pane.id == id).unwrap().content
        else { panic!("reference list") };
    selected.as_deref()
}

/// Compact sidebar previews retain their full baseline without republishing immutable rows.
fn assert_retained(panel: &Panel) {
    for id in ["tags", "local", "remote"] {
        assert!(panel.list_snapshots[id].retain_rows, "{id} must reuse its baseline");
        assert!(rows(panel, id).is_empty(), "{id} must not resend immutable rows");
    }
}

/// Start with an empty command frame and a complete data-continuation baseline.
fn open(snapshot: Snapshot) -> (State, ListSnapshotCache, Panel) {
    let mut state = State::default();
    let mut cache = ListSnapshotCache::default();
    let opening = command(&mut state);
    assert_eq!(opening.services.len(), 1);
    let token = opening.services[0].token;
    let initial = resolve(wire(opening), &mut cache);
    assert!(initial.list_snapshots.is_empty());
    let baseline = wire(response(&mut state, token, snapshot));
    for id in ["tags", "local", "remote"] {
        assert!(!baseline.list_snapshots[id].retain_rows);
        assert!(!rows(&baseline, id).is_empty());
    }
    let baseline = resolve(baseline, &mut cache);
    (state, cache, baseline)
}

#[test]
fn current_remote_marker_matches_tracking_ref_without_guessing_names_or_oids() {
    for (upstream, checked_out, expected) in [
        (Some("refs/remotes/origin/team/topic"), true, Some("refs/remotes/origin/team/topic")),
        (Some("refs/remotes/origin/main"), true, Some("refs/remotes/origin/main")),
        (None, true, None),
        (Some("refs/remotes/missing/main"), true, None),
        (Some("refs/heads/feat/topic"), true, None),
        (Some("refs/remotes/origin/main"), false, None),
    ] {
        // Every fixture ref has the same OID; the tracked remote may have a different name.
        let mut snapshot = fixture("C:/repos/tracking");
        let local = snapshot.references.iter_mut().find(|reference| reference.current).unwrap();
        local.upstream = upstream.map(str::to_owned);
        local.current = checked_out;
        let (_, _, panel) = open(snapshot);
        let marked = rows(&panel, "remote").iter().filter(|row| row.current)
            .map(|row| row.id.as_str()).collect::<Vec<_>>();
        assert_eq!(marked, expected.into_iter().collect::<Vec<_>>());
        assert_eq!(rows(&panel, "local").iter().filter(|row| row.current).count(), usize::from(checked_out));
        assert!(rows(&panel, "tags").iter().all(|row| !row.current));
    }
}

#[test]
fn restoring_older_reference_trees_recomputes_remote_markers() {
    let mut snapshot = fixture("C:/repos/cached-tracking");
    snapshot.references.iter_mut().find(|reference| reference.current).unwrap().upstream =
        Some("refs/remotes/origin/main".into());
    let (mut state, _, _) = open(snapshot);
    let mut cached = serde_json::to_value(&state.references).unwrap();
    for collection in ["all", "rows"] {
        for row in cached["remote"][collection].as_array_mut().unwrap() {
            row["current"] = json!(false);
        }
    }
    state.references = serde_json::from_value(cached).unwrap();
    state.references.restore(&state.collapsed, &state.snapshot.as_ref().unwrap().references);
    assert!(state.references.get("remote").unwrap().rows.iter()
        .any(|row| row.id == "refs/remotes/origin/main" && row.current));
}

#[test]
fn cursor_and_section_changes_reuse_rows_without_changing_revisions() {
    let (mut state, mut cache, baseline) = open(fixture("C:/repos/one"));
    assert_eq!(selected(&baseline, "local"), Some("refs/heads/main"));
    assert_eq!(rows(&baseline, "tags").iter().map(|row| row.text.as_str()).collect::<Vec<_>>(),
        ["release/v1", "v2"]);
    assert!(rows(&baseline, "tags").iter().all(|row| row.depth == 0 && row.expanded.is_none()));
    for (event, pane, id) in [("select", "tags", "refs/tags/v2"), ("section", "tags", ""),
        ("select", "remote", "refs/remotes/origin/team/topic"), ("section", "remote", "")] {
        let panel = wire(action(&mut state, event, pane, id));
        assert_retained(&panel);
        let panel = resolve(panel, &mut cache);
        for section in ["tags", "local", "remote"] {
            assert_eq!(panel.list_snapshots[section].revision, baseline.list_snapshots[section].revision);
            assert_eq!(rows(&panel, section), rows(&baseline, section));
        }
    }
}

/// Mouse focus and selection are separate native callbacks; Enter must browse that exact leaf.
#[test]
fn mouse_selected_remote_and_tag_enter_request_the_selected_history() {
    for (pane, id) in [("local", "refs/heads/feat/topic"), ("remote", "refs/remotes/origin/team/topic"), ("tags", "refs/tags/v2")] {
        let (mut state, mut cache, _) = open(fixture("C:/repos/one"));
        // NativePanel::focus_pane emits only pane, while press/Enter also include selected and id.
        let focused = state.handle(input(PluginEvent::Ui { action: "section".into(),
            argument: json!({"pane":pane}) }, ""));
        resolve(wire(focused), &mut cache);
        let argument = json!({"pane":pane,"focus":pane,"selected":id,"id":id});
        let selected = state.handle(input(PluginEvent::Ui { action: "select".into(),
            argument: argument.clone() }, ""));
        let selected = resolve(wire(selected), &mut cache);
        assert_eq!(selected.focus.as_deref(), Some(pane));
        let entered = state.handle(input(PluginEvent::Ui { action: "enter-reference".into(),
            argument }, ""));
        assert_reference_history_request(&entered, id);
        let entered = resolve(wire(entered), &mut cache);
        assert_eq!(entered.focus.as_deref(), Some("history"));
        assert_eq!(entered.retained_selections, [pane]);
        assert_eq!(self::selected(&entered, pane), Some(id));
        assert!(entered.panes.iter().any(|pane| pane.id == "history"));
    }
}

/// Tab focus keeps the native cursor, and its Enter payload is sufficient without a new select.
#[test]
fn tab_focused_remote_and_tag_enter_request_the_native_selected_history() {
    for (pane, id) in [("remote", "refs/remotes/origin/team/topic"), ("tags", "refs/tags/release/v1")] {
        let (mut state, mut cache, _) = open(fixture("C:/repos/one"));
        let focused = state.handle(input(PluginEvent::Ui { action: "section".into(),
            argument: json!({"pane":pane}) }, ""));
        resolve(wire(focused), &mut cache);
        let entered = state.handle(input(PluginEvent::Ui { action: "enter-reference".into(),
            argument: json!({"pane":pane,"focus":pane,"selected":id,"id":id}) }, ""));
        assert_reference_history_request(&entered, id);
        let entered = resolve(wire(entered), &mut cache);
        assert_eq!(entered.focus.as_deref(), Some("history"));
        assert_eq!(entered.retained_selections, [pane]);
        assert_eq!(selected(&entered, pane), Some(id));
    }
}

/// Assert the public service request, rather than only the guest's internal selected reference.
fn assert_reference_history_request(output: &Output, reference: &str) {
    assert_eq!(output.services.len(), 1, "Enter must issue a history read for {reference}");
    let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) = &output.services[0].operation else { panic!("helper operation") };
    let request: Value = serde_json::from_str(stdin).unwrap();
    assert_eq!(request["operation"]["kind"], "history_delta");
    assert_eq!(request["operation"]["reference"], reference);
    assert!(request["operation"]["known"].is_array());
}

#[test]
fn folding_retains_full_tree_baseline_and_filters_hidden_selection() {
    let initial = fixture("C:/repos/one");
    let (mut state, mut cache, baseline) = open(initial.clone());
    let leaf = "refs/remotes/origin/team/topic";
    resolve(wire(action(&mut state, "select", "remote", leaf)), &mut cache);
    let folded = wire(action(&mut state, "enter-reference", "remote", "dir:remote:origin/team"));
    assert_retained(&folded);
    assert_eq!(folded.list_snapshots["remote"].revision, baseline.list_snapshots["remote"].revision);
    let folded = resolve(folded, &mut cache);
    assert_eq!(selected(&folded, "remote"), None);
    assert!(!rows(&folded, "remote").iter().any(|row| row.id == leaf));
    assert_eq!(rows(&folded, "remote").iter().find(|row| row.id == "dir:remote:origin/team").unwrap().expanded, Some(false));

    let refresh = action(&mut state, "refresh", "remote", "");
    let token = refresh.services[0].token;
    resolve(wire(refresh), &mut cache);
    let refreshed = resolve(wire(response(&mut state, token, initial)), &mut cache);
    assert_eq!(rows(&refreshed, "remote"), rows(&folded, "remote"));
    assert_eq!(selected(&refreshed, "remote"), None);
    let expanded = resolve(wire(action(&mut state, "enter-reference", "remote", "dir:remote:origin/team")), &mut cache);
    assert_eq!(rows(&expanded, "remote"), rows(&baseline, "remote"));
    assert_eq!(selected(&expanded, "remote"), Some(leaf));
}

#[test]
fn refresh_removes_deleted_selection_and_updates_current_branch_marker() {
    let (mut state, mut cache, baseline) = open(fixture("C:/repos/one"));
    resolve(wire(action(&mut state, "select", "tags", "refs/tags/v2")), &mut cache);
    let refresh = action(&mut state, "refresh", "tags", "");
    let token = refresh.services[0].token;
    let pending = wire(refresh);
    assert_retained(&pending);
    resolve(pending, &mut cache);
    let mut changed = fixture("C:/repos/one");
    changed.references.retain(|reference| reference.name != "refs/tags/v2");
    changed.branch = Some("feat/topic".into());
    for reference in &mut changed.references {
        reference.current = reference.name == "refs/heads/feat/topic";
    }
    let updated = resolve(wire(response(&mut state, token, changed)), &mut cache);
    assert_eq!(selected(&updated, "tags"), None);
    assert_eq!(rows(&updated, "tags").len(), 1);
    assert_eq!(updated.panes.iter().find(|pane| pane.id == "tags").unwrap().title, "[1] 标签");
    assert!(updated.list_snapshots["tags"].revision > baseline.list_snapshots["tags"].revision);
    assert_eq!(rows(&updated, "local").iter().filter(|row| row.current).map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["refs/heads/feat/topic"]);
    let retained = wire(action(&mut state, "section", "local", ""));
    assert_retained(&retained);
    resolve(retained, &mut cache);
}

#[test]
fn reopening_waits_for_data_before_republishing_discarded_host_baselines() {
    let initial = fixture("C:/repos/one");
    let (mut state, mut cache, baseline) = open(initial.clone());
    let closed = resolve(wire(command(&mut state)), &mut cache);
    assert!(closed.closed);
    let opening = command(&mut state);
    let token = opening.services[0].token;
    let opening = resolve(wire(opening), &mut cache);
    assert!(!opening.closed);
    assert!(opening.list_snapshots.is_empty());
    for id in ["tags", "local", "remote"] {
        assert!(rows(&opening, id).is_empty());
        assert_eq!(selected(&opening, id), None);
    }
    let refreshed = wire(response(&mut state, token, initial));
    for id in ["tags", "local", "remote"] {
        assert!(!refreshed.list_snapshots[id].retain_rows);
        assert!(refreshed.list_snapshots[id].revision > baseline.list_snapshots[id].revision);
    }
    let refreshed = resolve(refreshed, &mut cache);
    for id in ["tags", "local", "remote"] { assert_eq!(rows(&refreshed, id), rows(&baseline, id)); }
    let retained = wire(action(&mut state, "section", "tags", ""));
    assert_retained(&retained);
    resolve(retained, &mut cache);
}

#[test]
fn opening_and_dismissing_prompt_preserves_sidebar_baselines() {
    let (mut state, mut cache, baseline) = open(fixture("C:/repos/one"));
    state.prompt = Some(Prompt { title: "Branch name".into(), text: String::new(),
        operation: json!({"kind":"create_branch"}), field: "name".into(), id: 1 });
    let prompt = wire(state.handle(input(PluginEvent::Layout, "")));
    assert_retained(&prompt);
    resolve(prompt, &mut cache);
    let dismissed = wire(action(&mut state, "escape", "local", ""));
    assert_retained(&dismissed);
    let dismissed = resolve(dismissed, &mut cache);
    assert!(state.prompt.is_none());
    assert!(state.opened);
    for id in ["tags", "local", "remote"] { assert_eq!(rows(&dismissed, id), rows(&baseline, id)); }
}

#[test]
fn stale_snapshot_result_cannot_replace_a_newer_requested_reference_tree() {
    let (mut state, mut cache, baseline) = open(fixture("C:/repos/one"));
    let older = action(&mut state, "refresh", "local", "");
    let older_token = older.services[0].token;
    resolve(wire(older), &mut cache);
    let newer = action(&mut state, "refresh", "local", "");
    let newer_token = newer.services[0].token;
    resolve(wire(newer), &mut cache);
    let mut stale = fixture("C:/repos/one");
    stale.references.clear();
    let ignored = wire(response(&mut state, older_token, stale));
    assert_retained(&ignored);
    let ignored = resolve(ignored, &mut cache);
    for id in ["tags", "local", "remote"] {
        assert_eq!(ignored.list_snapshots[id].revision, baseline.list_snapshots[id].revision);
        assert_eq!(rows(&ignored, id), rows(&baseline, id));
    }
    let updated = resolve(wire(response(&mut state, newer_token, fixture("C:/repos/one"))), &mut cache);
    assert!(updated.list_snapshots["local"].revision > baseline.list_snapshots["local"].revision);
}

#[test]
fn independent_projects_keep_distinct_reference_baselines_and_close_state() {
    let (mut first, mut first_cache, _) = open(fixture("C:/repos/one"));
    let mut second_snapshot = fixture("C:/repos/two");
    second_snapshot.references.retain(|reference| reference.kind != ReferenceKind::Tag);
    second_snapshot.references.push(Reference { name: "refs/tags/second-only".into(), display: "second-only".into(),
        kind: ReferenceKind::Tag, oid: "b".repeat(40), upstream: None, current: false });
    let (mut second, mut second_cache, second_baseline) = open(second_snapshot);
    resolve(wire(action(&mut first, "select", "tags", "refs/tags/v2")), &mut first_cache);
    resolve(wire(command(&mut first)), &mut first_cache);
    let second_panel = wire(action(&mut second, "select", "tags", "refs/tags/second-only"));
    assert_retained(&second_panel);
    let second_panel = resolve(second_panel, &mut second_cache);
    assert!(second.opened);
    assert_eq!(second.snapshot.as_ref().unwrap().root, "C:/repos/two");
    assert_eq!(selected(&second_panel, "tags"), Some("refs/tags/second-only"));
    assert_eq!(rows(&second_panel, "tags"), rows(&second_baseline, "tags"));
    assert_eq!(rows(&second_panel, "tags").len(), 1);
}
