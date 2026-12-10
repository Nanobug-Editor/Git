//! Continuous history navigation requests bounded immutable pages without replacing the cursor.

use super::*;

/// Keep test commits ordered so the same fixture can grow across repeated page responses.
fn commits(start: usize, count: usize) -> Vec<Commit> {
    (start..start + count)
        .map(|index| Commit {
            oid: format!("{index:040x}"),
            subject: format!("change {index}"),
            message: String::new(),
            author: "Author".into(),
            time: "2026-12-03 12:00:00".into(),
            references: String::new(),
            parents: vec![format!("{:040x}", index + 1)],
        })
        .collect()
}

/// Publish the first page exactly as a completed history read would.
fn state() -> State {
    let mut state = State {
        opened: true,
        page: Page::History,
        focus: "history".into(),
        history_ref: "refs/heads/main".into(),
        ..State::default()
    };
    state.receive_history(&json!({"skip":0}), commits(0, 100), true);
    state
}

/// Reentering the same tip must not clone or republish thousands of already loaded rows.
#[test]
fn incremental_same_tip_preserves_all_pages_graph_and_wire_baseline() {
    let mut state = state();
    state.receive_history(&json!({"skip":0}), commits(0, 10_000), true);
    select(&mut state, 7_000);
    let revision = state.history_revision;
    let records = state.history.as_ptr();
    let graph = state.history_graph.as_ptr();
    let entered = state.handle(input(PluginEvent::Ui { action: "enter-reference".into(),
        argument: json!({"pane":"remote","id":"refs/remotes/origin/main"}) }, ""));
    assert!(serde_json::to_vec(&entered).unwrap().len() < 64 * 1024, "navigation stays bounded");
    let entries = state.history.iter().take(100).map(|commit| HistoryEntry { oid: commit.oid.clone(),
        references: commit.references.clone(), parents: commit.parents.clone() }).collect();
    let output = state.handle(input(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token: entered.services[0].token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(Reply::HistoryDelta {
                entries, commits: vec![], more: true }) }).unwrap()})),
    } }, ""));
    assert_eq!(state.history.len(), 10_000);
    assert_eq!(state.history.as_ptr(), records);
    assert_eq!(state.history_graph.as_ptr(), graph);
    assert_eq!(state.history_revision, revision);
    assert_eq!(state.selected["history"], format!("{:040x}", 7_000));
    assert!(output.surface.unwrap().panel.unwrap().list_snapshots["history"].retain_rows);
    assert_eq!(state.next_history_operation().unwrap()["skip"], 10_000);
}

/// Exercise normal host row movement rather than the explicit load-more shortcut.
fn select(state: &mut State, index: usize) -> Output {
    state.handle(input(
        PluginEvent::Ui {
            action: "select".into(),
            argument: json!({"pane":"history", "id":format!("{index:040x}")}),
        },
        "",
    ))
}

/// Decode the helper request while ensuring that one input cannot schedule a burst of pages.
fn operation(output: &Output) -> Value {
    assert_eq!(
        output.services.len(),
        1,
        "approaching the page end should request one next page"
    );
    let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) = &output.services[0].operation else {
        panic!("Git helper request")
    };
    serde_json::from_str::<Value>(stdin).unwrap()["operation"].clone()
}

/// Deliver through the real token/epoch guard to cover races with later input.
fn complete(state: &mut State, token: u32, start: usize, more: bool) -> Output {
    state.handle(input(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(Reply::History { commits: commits(start, 100), more }) }).unwrap()})),
    } }, ""))
}

#[test]
fn approaching_history_end_prefetches_once_and_completion_keeps_latest_selection() {
    let mut state = state();
    assert!(select(&mut state, 50).services.is_empty());
    let near = select(&mut state, 92);
    assert_eq!(
        operation(&near),
        json!({"kind":"history", "reference":format!("{:040x}", 0), "skip":100, "limit":200})
    );
    let focus_revision = state.focus_revision;
    for index in 93..100 {
        assert!(
            select(&mut state, index).services.is_empty(),
            "pending page must deduplicate movement"
        );
    }
    let appended = complete(&mut state, near.services[0].token, 100, false);
    assert_eq!(state.history.len(), 200);
    assert_eq!(state.selected["history"], format!("{:040x}", 99));
    assert_eq!(state.focus_revision, focus_revision);
    assert!(appended.services.is_empty());
    let panel = appended.surface.unwrap().panel.unwrap();
    assert!(panel.list_snapshots["history"].append_from.is_some());
    assert!(panel.panes.iter().any(|pane| pane.id == "history" && matches!(&pane.content,
        Content::List { rows, selected: Some(id), .. } if rows.len() == 100 && id == &format!("{:040x}", 99))),
        "append wire selection may reference the retained prefix");
    assert!(
        select(&mut state, 199).services.is_empty(),
        "the exhausted history must not query again"
    );
}

#[test]
fn stale_page_response_cannot_append_to_a_new_reference() {
    let mut state = state();
    let old = select(&mut state, 99);
    operation(&old);
    let switched = state.handle(input(
        PluginEvent::Ui {
            action: "enter-reference".into(),
            argument: json!({"pane":"local", "id":"refs/heads/other"}),
        },
        "",
    ));
    assert_eq!(operation(&switched)["reference"], "refs/heads/other");
    complete(&mut state, old.services[0].token, 100, false);
    assert!(
        state.history.len() == 100,
        "the old accepted page remains visible, but its late suffix is rejected"
    );
    assert_eq!(state.history_ref, "refs/heads/other");
}

#[test]
fn viewport_end_prefetch_is_deduplicated_and_stale_events_are_ignored() {
    let mut state = state();
    let first = select(&mut state, 0);
    let panel = first.surface.unwrap().panel.unwrap();
    assert!(panel.panes.iter().any(|pane| pane.id == "history"
        && matches!(&pane.content,
        Content::List { on_reach_end: Some(action), .. } if action == "history-reach-end")));
    let argument = json!({"pane":"history", "loaded":100, "last_id":format!("{:040x}", 99), "selected":format!("{:040x}", 50),
        "visible_start":60, "visible_end":100});
    let event = |argument| {
        input(
            PluginEvent::Ui {
                action: "history-reach-end".into(),
                argument,
            },
            "",
        )
    };
    let prefetched = state.handle(event(argument.clone()));
    assert_eq!(operation(&prefetched)["skip"], 100);
    assert_eq!(state.selected["history"], format!("{:040x}", 0), "a range notification must not replace a newer host selection");
    assert!(state.handle(event(argument.clone())).services.is_empty());
    assert!(
        select(&mut state, 99).services.is_empty(),
        "keyboard and wheel share one pending request"
    );
    complete(&mut state, prefetched.services[0].token, 100, true);
    assert!(
        state.handle(event(argument)).services.is_empty(),
        "old viewport must not prefetch the new tail"
    );
    let next = state.handle(event(
        json!({"pane":"history", "loaded":200, "last_id":format!("{:040x}", 199),
        "visible_start":160, "visible_end":200}),
    ));
    assert_eq!(operation(&next)["skip"], 200);
    assert_eq!(operation(&next)["reference"], format!("{:040x}", 0));
}

/// The explicit paging key must use the same immutable-tail guard as wheel prefetch.
#[test]
fn history_paging_key_survives_selection_repaint_and_rejects_an_old_tail() {
    let mut state = state();
    let panel = select(&mut state, 0).surface.unwrap().panel.unwrap();
    let binding = panel.panes.iter().find(|pane| pane.id == "history").unwrap()
        .bindings.iter().find(|binding| binding.key == "L").unwrap();
    assert!(panel.validated_pagination("history", &binding.action, &binding.argument),
        "paging key must remain valid after a selection-only paint revision");
    select(&mut state, 20);
    let mut argument = binding.argument.clone(); argument["pane"] = json!("history");
    let event = || input(PluginEvent::Ui { action: binding.action.clone(), argument: argument.clone() }, "");
    let next = state.handle(event());
    assert_eq!(operation(&next)["skip"], 100);
    complete(&mut state, next.services[0].token, 100, true);
    assert!(state.handle(event()).services.is_empty(), "the old key cannot page a different tail");
}

/// Checkpoint a real accepted-data state while keeping UI-only inputs free of large patches.
fn persist(state: &mut State) -> BTreeMap<String, Value> {
    state.persistent_ui = true;
    state.persist_data = true;
    state.checkpoint_patch()
}

#[test]
fn history_chunks_restore_across_boundaries_and_append_only_the_changed_tail() {
    let mut state = state();
    state.snapshot = Some(snapshot());
    state
        .selected
        .insert("history".into(), format!("{:040x}", 99));
    let mut saved = persist(&mut state);
    for start in (100..2100).step_by(100) {
        state.receive_history(&json!({"skip":start}), commits(start, 100), true);
        let patch = persist(&mut state);
        let first_chunk = start / 1024;
        assert!(
            !patch.keys().any(|key| key.starts_with("git.history.")
                && key != &format!("git.history.{first_chunk}")
                && key != &format!("git.history.{}", first_chunk + 1)),
            "only a partial tail and the next block can change"
        );
        assert!(patch["git.data"].get("history").is_none());
        saved.extend(patch);
    }
    assert_eq!(saved["git.data"]["history_count"], 2100);
    assert_eq!(saved["git.data"]["history_chunks"], 3);
    assert!(
        persist(&mut state)
            .keys()
            .all(|key| !key.starts_with("git.history.")),
        "metadata updates reuse immutable chunks"
    );
    let previous_graph = serde_json::to_value(&state.history_graph).unwrap();
    let mut restored = State {
        persistent_ui: true,
        ..State::default()
    };
    restored.restore_checkpoint(saved);
    assert_eq!(restored.history.len(), 2100);
    assert_eq!(
        restored.history_position(&format!("{:040x}", 2099)),
        Some(2099)
    );
    assert_eq!(
        serde_json::to_value(&restored.history_graph).unwrap(),
        previous_graph
    );
    assert_eq!(
        restored.next_history_operation().unwrap()["reference"],
        format!("{:040x}", 0)
    );
    restored.receive_history(&json!({"skip":2100}), commits(2100, 100), true);
    state.receive_history(&json!({"skip":2100}), commits(2100, 100), true);
    assert_eq!(
        serde_json::to_value(&restored.history_graph).unwrap(),
        serde_json::to_value(&state.history_graph).unwrap()
    );
    let patch = persist(&mut restored);
    assert_eq!(
        patch
            .keys()
            .filter(|key| key.starts_with("git.history."))
            .collect::<Vec<_>>(),
        ["git.history.2"]
    );
}

#[test]
fn legacy_inline_history_migrates_only_after_new_repository_data() {
    let mut state = state();
    state.snapshot = Some(snapshot());
    let mut saved = persist(&mut state);
    saved.remove("git.history.0");
    let data = saved.get_mut("git.data").unwrap().as_object_mut().unwrap();
    data.remove("history_chunks");
    data.remove("history_count");
    data.remove("history_builder");
    data.insert(
        "history".into(),
        serde_json::to_value(&state.history).unwrap(),
    );
    data.insert(
        "history_graph".into(),
        serde_json::to_value(&state.history_graph).unwrap(),
    );
    let mut restored = State {
        persistent_ui: true,
        ..State::default()
    };
    restored.restore_checkpoint(saved);
    assert_eq!(restored.history.len(), 100);
    assert!(
        restored.checkpoint_patch().is_empty(),
        "cold loading must not synchronously migrate large data"
    );
    restored.receive_history(&json!({"skip":100}), commits(100, 100), true);
    let migrated = persist(&mut restored);
    assert!(migrated.contains_key("git.history.0"));
    assert!(migrated["git.data"].get("history").is_none());
    assert_eq!(migrated["git.data"]["history_count"], 200);
    assert_eq!(restored.history_graph.len(), 200);
}

/// Capacity-limited checkpoints retain a prefix, so their next page must start from its frontier.
#[test]
fn partial_checkpoint_recovers_the_saved_topology_frontier_before_paging() {
    let mut original = state();
    original.snapshot = Some(snapshot());
    original.receive_history(&json!({"skip":100}), commits(100, 2000), true);
    let mut saved = persist(&mut original);
    saved.remove("git.history.2");
    let data = saved.get_mut("git.data").unwrap();
    data["history_count"] = json!(2048);
    data["history_chunks"] = json!(2);
    data["history_builder"] = Value::Null;
    let mut restored = State { persistent_ui: true, ..State::default() };
    assert!(restored.restore_checkpoint(saved).is_some());
    assert_eq!(restored.history.len(), 2048);
    assert_eq!(restored.history_builder.as_ref().unwrap().targets(), [format!("{:040x}", 2048)]);
    assert!(restored.checkpoint_patch().is_empty(), "restoring a frontier does not rewrite cache data");
    restored.receive_history(&json!({"skip":2048}), commits(2048, 152), false);
    original.receive_history(&json!({"skip":2100}), commits(2100, 100), false);
    assert_eq!(serde_json::to_value(&restored.history_graph).unwrap(), serde_json::to_value(&original.history_graph).unwrap());
}

#[test]
fn replacing_history_removes_old_cache_chunks_without_blocking_browsing() {
    let mut state = state();
    state.snapshot = Some(snapshot());
    state.receive_history(&json!({"skip":100}), commits(100, 2100), true);
    persist(&mut state);
    state.receive_history(&json!({"skip":0}), commits(3000, 10), false);
    let patch = persist(&mut state);
    assert_eq!(patch["git.history.1"], Value::Null);
    assert_eq!(patch["git.history.2"], Value::Null);
    assert_eq!(patch["git.data"]["history_chunks"], 1);
    state.receive_history(&json!({"skip":0}), vec![], false);
    let patch = persist(&mut state);
    assert_eq!(patch["git.history.0"], Value::Null);
    assert_eq!(patch["git.data"]["history_chunks"], 0);
}

/// Reference changes retain history and defer only the large expanded comparison's destruction.
#[test]
fn rapid_reference_switches_keep_one_retired_generation_until_a_data_callback() {
    let mut state = state();
    state.receive_history(&json!({"skip":0}), commits(0, 10_000), true);
    state.page = Page::Detail;
    state.detail = Some(CommitDetail { commit: state.history[0].clone(), parent: 0,
        files: vec![ChangedFile { old_path:None, path: "large.rs".into(), status: "M".into() }] });
    state.diff = Some(FileDiff { change_runs:Vec::new(), comparison: None, old_path:None, path: "large.rs".into(),
        source: DiffSource::History { commit: state.history[0].oid.clone(), parent: 0 },
        new: TextVersion { binary: None, text: "new contents\n".repeat(50_000), exists: true, mode: "100644".into() },
        old: TextVersion { binary: None, text: "old contents\n".repeat(50_000), exists: true, mode: "100644".into() },
        version: "large".into(),
        rows: (0..50_000).map(|index| DiffRow { new: Some(index), old: Some(index), kind: ChangeKind::Modification, change: Some(index) }).collect(),
        changes: (0..50_000).map(|index| Change { id: index, old_start: index, old_end: index + 1,
            new_start: index, new_end: index + 1, kind: ChangeKind::Modification }).collect() });
    let commits_ptr = state.history.as_ptr();
    let graph_ptr = state.history_graph.as_ptr();
    let text_ptr = state.diff.as_ref().unwrap().new.text.as_ptr();
    let mut tokens = Vec::new();
    for index in 0..8 {
        let pane = if index % 2 == 0 { "tags" } else { "remote" };
        let reference = format!("refs/{pane}/target-{index}");
        let output = state.handle(input(PluginEvent::Ui { action: "enter-reference".into(),
            argument: json!({"pane":pane,"focus":pane,"selected":reference,"id":reference}) }, ""));
        tokens.extend(output.services.iter().map(|request| request.token));
        let retired = state.retired_history.as_ref().expect("one detached generation");
        assert_eq!(state.history.as_ptr(), commits_ptr);
        assert_eq!(state.history.len(), 10_000);
        assert_eq!(state.history_indices.len(), 10_000);
        assert_eq!(state.history_graph.as_ptr(), graph_ptr);
        assert_eq!(retired._detail.as_ref().unwrap().files[0].path, "large.rs");
        assert_eq!(retired._diff.as_ref().unwrap().new.text.as_ptr(), text_ptr);
        assert_eq!(retired._diff.as_ref().unwrap().rows.len(), 50_000);
        assert!(state.detail.is_none() && state.diff.is_none());
        let panel = output.surface.unwrap().panel.unwrap();
        assert!(panel.panes.iter().any(|pane| pane.id == "history"));
    }
    // Even a superseded reply releases old allocations, but never installs stale history.
    assert_eq!(tokens.len(), 2, "obsolete reads cannot fill the host queue");
    let resumed = complete(&mut state, tokens[0], 20_000, false);
    assert!(state.retired_history.is_none());
    assert_eq!(state.history.len(), 10_000);
    complete(&mut state, resumed.services[0].token, 30_000, false);
    assert_eq!(state.history_ref, "refs/remote/target-7");
    assert_eq!(state.history.len(), 100);
    assert_eq!(state.history[0].oid, format!("{:040x}", 30_000));
    assert!(state.retired_history.is_none());
}

/// Closing never runs the large destructor on a key event; failed late data still releases it.
#[test]
fn failed_reply_after_close_releases_retired_history_without_reopening() {
    let mut state = state();
    state.detail = Some(CommitDetail { commit: state.history[0].clone(), parent: 0, files: vec![] });
    let entered = state.handle(input(PluginEvent::Ui { action: "enter-reference".into(),
        argument: json!({"pane":"tags","id":"refs/tags/v2"}) }, ""));
    assert!(state.retired_history.is_some());
    state.handle(input(PluginEvent::Command { id: "git".into(), argument: Value::Null }, ""));
    assert!(!state.opened);
    assert!(state.retired_history.is_some());
    let failed = state.handle(input(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token: entered.services[0].token, value: Err("history unavailable".into()),
    } }, ""));
    assert!(state.retired_history.is_none());
    assert_eq!(state.history.len(), 100);
    assert_eq!(state.history_ref, "refs/heads/main");
    assert!(!state.opened);
    assert!(failed.surface.unwrap().panel.unwrap().closed);
}

/// Interrupted transitions restore accepted data with its true reference while retrying the target.
#[test]
fn unfinished_reference_switch_checkpoint_excludes_retired_history() {
    let mut state = state();
    state.snapshot = Some(snapshot());
    let mut saved = persist(&mut state);
    state.start_history("refs/tags/v2".into());
    assert_eq!(state.history.len(), 100);
    let navigation = state.checkpoint_patch();
    assert_eq!(navigation.keys().map(String::as_str).collect::<Vec<_>>(), ["git.navigation"]);
    saved.extend(navigation);
    let mut restored = State { persistent_ui: true, ..State::default() };
    assert!(restored.restore_checkpoint(saved).is_some());
    assert_eq!(restored.history_ref, "refs/tags/v2");
    assert_eq!(restored.history.len(), 100);
    assert_eq!(restored.history_switch.as_deref(), Some("refs/heads/main"));
    assert!(restored.retired_history.is_none());
}

/// A repeatable local benchmark separates ordinary row movement from infrequent page publication.
#[test]
#[ignore = "manual navigation timing"]
fn history_navigation_timing() {
    for count in [100, 20_000] {
        let mut state = State {
            opened: true,
            page: Page::History,
            focus: "history".into(),
            ..State::default()
        };
        state.receive_history(&json!({"skip":0}), commits(0, count), false);
        select(&mut state, 0);
        let graph = state.history_graph.as_ptr();
        let start = std::time::Instant::now();
        let mut bytes = 0;
        for step in 0..600 {
            let output = select(&mut state, count - 1 - step % 50);
            bytes += serde_json::to_vec(&output).unwrap().len();
        }
        eprintln!(
            "history count={count}, 600 moves+serialize={:?}, bytes_per_move={}",
            start.elapsed(),
            bytes / 600
        );
        assert_eq!(
            state.history_graph.as_ptr(),
            graph,
            "movement must not rebuild topology"
        );
    }
}
