//! Cold module restoration and bounded navigation use the real guest input/output contract.

use super::*;

fn enabled(event: PluginEvent) -> Input {
    let mut input = input(event, "durable draft");
    input.ui_state_enabled = true;
    input
}

fn command(state: &mut State) -> Output {
    state.handle(enabled(PluginEvent::Command { id: "git".into(), argument: Value::Null }))
}

fn seeded() -> (State, BTreeMap<String, Value>) {
    let mut state = State::default();
    let open = command(&mut state);
    let mut snapshot = snapshot();
    snapshot.references.push(Reference { name: "refs/heads/main".into(), display: "main".into(),
        oid: "a".repeat(40), kind: ReferenceKind::Local, current: true, upstream: None });
    let commit = Commit { oid: "a".repeat(40), subject: "Subject".into(), message: "".into(),
        author: "Author".into(), time: "now".into(), references: "main".into(), parents: vec![] };
    let reply = Reply::Browse { snapshot, reference: Some("refs/heads/main".into()),
        commits: Some(vec![commit]), more: false, history_error: None };
    let output = state.handle(enabled(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token: open.services[0].token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(reply) }).unwrap()})) } }));
    assert!(output.ui_state.contains_key("git.data"));
    assert!(output.ui_state.contains_key("git.navigation"));
    (state, output.ui_state)
}

/// Large immutable payloads fall back to exact descriptors instead of exceeding the host slot.
#[test]
fn large_blame_checkpoint_is_bounded_and_resumes_the_same_source() {
    let (mut state,mut saved)=seeded();let oid=state.history[0].oid.clone();
    state.page=Page::Blame;state.focus("blame-source");
    state.blame=Some(blame::View{pane:Some("blame-source".into()),guard:None,path:"file.rs".into(),revision:oid.clone(),
        data:Some(crate::protocol::BlameData{revision:oid.clone(),path:"file.rs".into(),text:"large body\n".repeat(600_000),rows:vec![],traced:true,focus_line:7}),focus_line:7,
        labels:Default::default(),published:None,enabled:true,needs_rebind:false,needs_publish:false});
    state.persist_data=true;saved.extend(state.checkpoint_patch());
    assert!(serde_json::to_vec(&saved).unwrap().len()<16*1024*1024);
    let(mut state,_)=restored(saved);assert!(state.page==Page::Blame);assert!(state.blame.as_ref().unwrap().data.is_none());
    let output=command(&mut state);let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) =&output.services[0].operation else{panic!("resume read")};
    let request:Request=serde_json::from_str(stdin).unwrap();
    assert!(matches!(request.operation,Operation::BlameAt{revision,path,line:7} if revision==oid&&path=="file.rs"));
    assert!(state.pending.values().any(|pending|pending.operation["_resume"]==true));
}

#[test]
fn compact_graph_checkpoint_retains_shallow_and_filtered_boundary_kinds() {
    let(mut state,mut saved)=seeded();state.history_graph[0].shallow=true;state.history_graph[0].omitted=false;
    state.graph_folds.long_edges=true;state.linear_folds.enabled=true;state.history_checkpoint_len=0;
    state.persist_data=true;saved.extend(state.checkpoint_patch());
    let(state,_)=restored(saved);assert!(state.history_graph[0].shallow&&!state.history_graph[0].omitted);
    assert!(state.graph_folds.long_edges&&state.linear_folds.enabled);
}

/// Oversized metadata must not revive a previous repository or navigation checkpoint.
#[test]
fn oversized_metadata_invalidates_previous_cache_without_exceeding_slot() {
    let (mut state, mut saved) = seeded();
    state.snapshot.as_mut().unwrap().references[0].display = "x".repeat(2 * 1024 * 1024);
    state.snapshot_fingerprint.push('x');
    state.collapsed.insert("x".repeat(600 * 1024));
    state.persist_data = true;
    saved.extend(state.checkpoint_patch());
    assert_eq!(saved["git.repo"], Value::Null);
    assert_eq!(saved["git.navigation"], Value::Null);
    assert!(serde_json::to_vec(&saved).unwrap().len() < 16 * 1024 * 1024);
    let (restored, _) = restored(saved);
    assert!(restored.snapshot.is_none());
}

#[test]
fn cold_return_reloads_original_query_even_when_the_ref_name_is_unchanged() {
    let (mut state, mut saved)=seeded();
    let original=HistorySnapshot{repository:state.snapshot.as_ref().unwrap().root.clone(),roots:vec![state.history[0].oid.clone()],
        query:HistoryQuery::All{filters:HistoryFilters::default()}};
    state.history_query=Some(original.clone());state.page=Page::History;state.focus("history");
    assert!(state.push_query_origin());state.park_range();
    let mut child=original.clone();child.query.filters_mut().message="child filter".into();
    state.history_query=Some(child);state.persist_data=true;
    saved.extend(state.checkpoint_patch());
    let (mut cold,_)=restored(saved);
    let request=cold.return_range().expect("reload parked query after restart");
    assert_eq!(request["kind"],"query_history");
    assert_eq!(request["snapshot"],serde_json::to_value(original).unwrap());
    assert_eq!(request["skip"],0);
}

#[test]
fn cold_return_from_query_restores_legacy_detail_after_history_delta() {
    let (mut state,mut saved)=previewed();let original=state.history.clone();
    state.history_file=Some(HistoryFile{commit:original[0].oid.clone(),parent:0,path:"src/a.rs".into()});
    let selected=state.selected["history"].clone();assert!(state.history_query.is_none());
    assert!(state.push_query_origin());state.park_range();state.page=Page::History;
    state.history_query=Some(HistorySnapshot{repository:state.snapshot.as_ref().unwrap().root.clone(),roots:vec![selected.clone()],
        query:HistoryQuery::All{filters:HistoryFilters{message:"child".into(),..Default::default()}}});
    state.persist_data=true;saved.extend(state.checkpoint_patch());let (mut cold,_)=restored(saved);
    let request=cold.return_range().unwrap();assert_eq!(cold.query_anchor.as_ref(),Some(&selected));
    let entries=original.iter().map(|commit|crate::protocol::HistoryEntry{oid:commit.oid.clone(),parents:commit.parents.clone(),references:commit.references.clone()}).collect();
    deliver(&mut cold,&request,Reply::HistoryDelta{entries,commits:original,more:false},None);
    assert!(cold.range.is_none());assert!(cold.page==Page::Detail);assert!(cold.query_anchor.is_none());
    assert_eq!(cold.selected.get("history"),Some(&selected));assert_eq!(cold.history_file.as_ref().unwrap().path,"src/a.rs");
}

#[test]
fn evicted_large_diff_resumes_saved_file_instead_of_first_file() {
    let (mut state,mut saved)=previewed();
    state.detail.as_mut().unwrap().files.push(ChangedFile{old_path:None,path:"src/b.rs".into(),status:"M".into()});
    state.selected.insert("files".into(),"src/b.rs".into());
    let diff=state.diff.as_mut().unwrap();diff.path="src/b.rs".into();diff.new.text="b\n".repeat(900_000);
    state.persist_data=true;saved.extend(state.checkpoint_patch());assert_eq!(saved["git.diff"],Value::Null);
    let (mut cold,_)=restored(saved);assert_eq!(cold.history_file.as_ref().unwrap().path,"src/b.rs");
    let output=command(&mut cold);assert_eq!(cold.pending[&output.services[0].token].operation["path"],"src/b.rs");
}

fn restored(values: BTreeMap<String, Value>) -> (State, Output) {
    let mut state = State::default();
    let mut input = enabled(PluginEvent::Open);
    input.ui_state = Some(nanobug_plugin_sdk::ui_state::Snapshot { values });
    let output = state.handle(input);
    (state, output)
}

#[test]
fn cold_restore_prepares_closed_full_baselines_and_open_reuses_them() {
    let (_, saved) = seeded();
    let (mut state, loaded) = restored(saved);
    assert!(loaded.services.is_empty(), "restore itself never queries Git");
    let panel = loaded.surface.unwrap().panel.unwrap();
    panel.validate().unwrap();
    assert!(panel.panes.iter().any(|pane| pane.id == "commit" && matches!(&pane.content,
        Content::Text { document } if matches!(document.normal_mode, nanobug_plugin_sdk::panel::NormalMode::Navigation))));
    let draft = panel.panes.iter().find(|pane| pane.id == "commit").unwrap();
    for (key, section) in [("1", "tags"), ("2", "local"), ("3", "remote"), ("4", "commit")] {
        assert!(draft.bindings.iter().any(|binding| binding.key == key && binding.action == "section"
            && binding.argument["section"] == section));
    }
    assert!(panel.closed);
    assert!(!panel.list_snapshots["local"].retain_rows);
    assert!(!panel.list_snapshots["history"].retain_rows);
    assert_eq!(state.history.len(), 1);
    assert!(state.cached_mutable);
    let opened = command(&mut state);
    let panel = opened.surface.unwrap().panel.unwrap();
    panel.validate().unwrap();
    assert!(!panel.closed);
    assert!(panel.list_snapshots.values().all(|snapshot| snapshot.retain_rows));
    assert!(opened.ui_state.is_empty());
    assert_eq!(state.draft, "durable draft");
}

#[test]
fn cold_open_retains_current_draft_revision_focus_and_language() {
    let (mut before, mut saved) = seeded();
    before.commit_expanded = true;
    before.focus("obsolete-pane");
    before.persist_data = true;
    saved.extend(before.checkpoint_patch());
    let mut state = State::default();
    let mut open = enabled(PluginEvent::Open);
    open.draft = "当前未提交的草稿".into();
    open.ui_state = Some(nanobug_plugin_sdk::ui_state::Snapshot { values: saved });
    open.viewport = Some(serde_json::from_value(json!({"id":1,"width":1200.0,"height":800.0,"scale":1.0,
        "appearance":{"language":"en","font_size":14.0,"user_scale":1.0,
            "colors":{"background":0,"text":0,"muted":0,"accent":0,"selection":0,"warning":0}}})).unwrap());
    let output = state.handle(open);
    assert!(output.services.is_empty());
    assert!(output.ui_state.is_empty());
    let panel = output.surface.unwrap().panel.unwrap();
    panel.validate().unwrap();
    assert_eq!(panel.revision, state.revision);
    assert_eq!(panel.focus.as_deref(), Some("local"));
    assert!(panel.panes.iter().any(|pane| pane.id == "commit" && matches!(&pane.content,
        Content::Text { document } if document.text == "当前未提交的草稿" && document.revision == state.draft_revision)));
    assert!(panel.panes.iter().any(|pane| pane.id == "commit-buttons" && matches!(&pane.content,
        Content::Buttons { items } if items[0].label == "&Commit")));
    assert!(panel.panes.iter().any(|pane| pane.id == "history" && matches!(&pane.content,
        Content::List { rows, .. } if rows.len() == 1 && rows[0].columns[1].text == "Subject")));
}

#[test]
fn navigation_patches_never_rewrite_repository_or_document_data() {
    let (mut state, _) = seeded();
    let selected = state.handle(enabled(PluginEvent::Ui { action: "select".into(),
        argument: json!({"pane":"history","id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}) }));
    assert_eq!(selected.ui_state.keys().map(String::as_str).collect::<Vec<_>>(), ["git.navigation"]);
    assert!(state.handle(enabled(PluginEvent::Layout)).ui_state.is_empty());
    let closed = command(&mut state);
    let panel = closed.surface.unwrap().panel.unwrap();
    assert!(panel.closed && panel.list_snapshots["history"].retain_rows);
    let opened = command(&mut state);
    assert!(opened.ui_state.is_empty());
    assert!(opened.surface.unwrap().panel.unwrap().list_snapshots["history"].retain_rows);
}

/// Finishing an interrupted branch load must also validate the restored mutable sidebar cache.
#[test]
fn restored_branch_transition_refreshes_tags_after_loading_history() {
    let (mut before, mut saved) = seeded();
    saved.extend(before.handle(enabled(PluginEvent::Ui { action:"enter-reference".into(),
        argument:json!({"pane":"local","id":"refs/heads/topic"}) })).ui_state);
    let (mut state, _) = restored(saved);
    let opened = command(&mut state);
    assert_eq!(state.pending[&opened.services[0].token].operation["kind"], "history_delta");
    let reply = Reply::HistoryDelta { entries:vec![], commits:vec![], more:false };
    let completed = state.handle(enabled(PluginEvent::ServiceResult { result:nanobug_plugin_sdk::ServiceResult {
        token:opened.services[0].token, value:Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result:Ok(reply) }).unwrap()})),
    } }));
    assert_eq!(completed.services.len(), 1, "restored references must not stay stale after the branch read");
    assert_eq!(state.pending[&completed.services[0].token].operation["kind"], "check");
    let mut snapshot = state.snapshot.clone().unwrap();
    snapshot.references.push(Reference { name:"refs/tags/new-tag".into(), display:"new-tag".into(),
        oid:"a".repeat(40), kind:ReferenceKind::Tag, current:false, upstream:None });
    let refreshed = checked(&mut state, completed.services[0].token, Some(snapshot), None);
    assert!(refreshed.services.is_empty());
    assert!(!state.cached_mutable);
    assert!(state.references.get("tags").unwrap().rows.iter().any(|row| row.id == "refs/tags/new-tag"));
    assert_eq!(state.history_ref, "refs/heads/topic");
}

#[test]
fn corrupt_or_incompatible_checkpoint_falls_back_without_panics() {
    let (_, saved) = seeded();
    for bad in [json!(null), json!({"version":999}), json!("invalid")] {
        let mut values = saved.clone();
        values.insert("git.data".into(), bad);
        let (mut state, _) = restored(values);
        assert!(state.snapshot.is_none());
        assert_eq!(command(&mut state).services.len(), 1);
    }
    let mut values = saved;
    let mut chunk: Value = serde_json::from_str(values["git.history.0"].as_str().unwrap()).unwrap();
    chunk["commits"][0]["oid"] = json!("中文中文中文");
    values.insert("git.history.0".into(), Value::String(chunk.to_string()));
    assert!(restored(values).0.snapshot.is_none());
}

#[test]
fn restored_navigation_never_revives_pending_operations_or_commit_selection() {
    let (mut state, mut saved) = seeded();
    state.focus("history");
    state.menu = Some(Menu { title: "old menu".into(), items: vec![], on_close: None });
    state.recovery_required = true;
    state.persist_data = true;
    saved.extend(state.checkpoint_patch());
    let (state, _) = restored(saved);
    assert_eq!(state.focus, "history");
    assert!(state.menu.is_none() && state.pending.is_empty() && state.selections.is_empty());
    assert!(!state.recovery_required);
    assert!(state.draft_edit.is_none() && state.open_file.is_none());
}

/// Complete a real background token using the same transport envelope as the native helper.
fn checked(state: &mut State, token: u32, snapshot: Option<Snapshot>, commits: Option<Vec<Commit>>) -> Output {
    let fingerprint = snapshot.as_ref().map(snapshot_fingerprint).unwrap_or_else(|| state.snapshot_fingerprint.clone());
    let reply = Reply::Checked { fingerprint, snapshot, commits, more: false, history_error: None };
    state.handle(enabled(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(reply) }).unwrap()})) } }))
}

#[test]
fn unchanged_background_check_keeps_baselines_without_rewriting_large_cache() {
    let (_, saved) = seeded();
    let (mut state, _) = restored(saved);
    let open = command(&mut state);
    let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) = &open.services[0].operation else { panic!("check") };
    let operation: Value = serde_json::from_str(stdin).unwrap();
    assert_eq!(operation["operation"]["kind"], "check");
    assert!(stdin.len() < 512, "checks carry only fingerprint and reference identity");
    let output = checked(&mut state, open.services[0].token, None, None);
    assert!(output.ui_state.is_empty());
    assert!(!state.cached_mutable);
    let panel = output.surface.unwrap().panel.unwrap();
    assert!(panel.list_snapshots.values().all(|snapshot| snapshot.retain_rows));
    assert_eq!(state.focus, "local");
}

#[test]
fn changed_background_data_updates_cached_history_without_stealing_focus() {
    let (_, saved) = seeded();
    let (mut state, _) = restored(saved);
    let open = command(&mut state);
    state.handle(enabled(PluginEvent::Ui { action: "section".into(), argument: json!({"section":"tags"}) }));
    let mut snapshot = state.snapshot.clone().unwrap();
    snapshot.references[0].oid = "b".repeat(40);
    let mut commit = state.history[0].clone();
    commit.oid = "b".repeat(40);
    let output = checked(&mut state, open.services[0].token, Some(snapshot), Some(vec![commit]));
    output.surface.unwrap().panel.unwrap().validate().unwrap();
    assert_eq!(state.history_tip.as_deref(), Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
    assert_eq!(state.focus, "tags");
    assert!(output.ui_state.contains_key("git.data"));
}

/// Produce a historical preview ready for both legacy and compact checkpoint transport tests.
fn previewed() -> (State, BTreeMap<String, Value>) {
    let (mut state, mut saved) = seeded();
    state.page = Page::Detail;
    state.focus("new");
    let commit = state.history[0].clone();
    state.selected.insert("history".into(), commit.oid.clone());
    state.selected.insert("files".into(), "src/a.rs".into());
    state.detail = Some(CommitDetail { commit: commit.clone(), parent: 0,
        files: vec![ChangedFile { old_path:None, path: "src/a.rs".into(), status: "A".into() }] });
    state.diff = Some(FileDiff { change_runs:Vec::new(), comparison: None, old_path:None, path: "src/a.rs".into(), source: DiffSource::History { commit: commit.oid, parent: 0 },
        old: TextVersion { binary: None, text: String::new(), exists: false, mode: "100644".into() },
        new: TextVersion { binary: None, text: "let value = 42;\n".into(), exists: true, mode: "100644".into() },
        version: "immutable".into(), rows: vec![], changes: vec![] });
    state.persist_data = true;
    saved.extend(state.checkpoint_patch());
    assert!(saved["git.diff"].is_string());
    assert!(saved["git.data"].get("diff").is_none());
    (state, saved)
}

/// Cold local comparisons restore cached geometry first, then acquire fresh grants, never writes.
#[test]
fn local_comparison_restores_origin_and_rebinds_without_replaying_menu(){
    let (mut before,mut saved)=previewed();
    let revision="a".repeat(40);let files=before.detail.as_ref().unwrap().files.clone();
    let diff=before.diff.take();
    before.start_local_compare(revision.clone());before.receive_local_files(revision.clone(),files);
    before.diff=diff;
    before.diff.as_mut().unwrap().source=DiffSource::Local{revision,historical_path:None};
    before.bound_paths.insert(format!("{}/src/a.rs",before.snapshot.as_ref().unwrap().root),999);
    before.focus("new");before.persist_data=true;saved.extend(before.checkpoint_patch());
    let (mut cold,loaded)=restored(saved);
    assert!(cold.page==Page::Local);assert!(cold.bound_paths.is_empty());
    assert!(loaded.services.is_empty());assert!(cold.context_menu.is_none() && cold.pending.is_empty());
    assert!(cold.local_compare.as_ref().unwrap().origin==Page::Detail);
    let cached=loaded.surface.unwrap().panel.unwrap();
    let identity=match &cached.panes.iter().find(|pane|pane.id=="new").unwrap().content{Content::Text{document}=>{assert!(document.read_only&&document.binding.is_none());document.id.clone()},_=>panic!()};
    let opened=command(&mut cold);assert!(matches!(opened.services[0].operation,Service::BindProjectDocument{..}));
    let bound=cold.handle(enabled(PluginEvent::ServiceResult{result:nanobug_plugin_sdk::ServiceResult{token:opened.services[0].token,value:Ok(json!({"handle":71}))}}));
    let panel=bound.surface.unwrap().panel.unwrap();
    assert!(matches!(&panel.panes.iter().find(|pane|pane.id=="new").unwrap().content,Content::Text{document} if document.binding==Some(71)&&!document.read_only&&document.id==identity));
    cold.action("escape",&Value::Null);assert_eq!(cold.focus,"local-files");
    let back=cold.action("escape",&Value::Null).unwrap();assert_eq!(back["kind"],"commit_preview");assert!(cold.page==Page::Detail);assert!(cold.diff.is_none());
}

#[test]
fn immutable_diff_restores_complete_once_then_retains_documents_on_open() {
    let (_, saved) = previewed();
    let (mut restored, output) = restored(saved);
    let panel = output.surface.unwrap().panel.unwrap();
    assert!(!panel.list_snapshots["files"].retain_rows);
    assert!(restored.files_directories.contains("history-dir:src"));
    let mut cache = nanobug_ui_model::panel::ListSnapshotCache::default();
    // The host keeps checkpoint-enabled baselines even when cold Open publishes a closed panel.
    let mut baseline = panel.clone();
    baseline.closed = false;
    cache.resolve(&mut baseline).unwrap();
    let Content::Text { document } = &panel.panes.iter().find(|pane| pane.id == "new").unwrap().content else { panic!("document") };
    assert!(!document.retain_content);
    assert_eq!(document.text, "let value = 42;\n");
    let identity = document.id.clone();
    assert_eq!(restored.focus, "new");
    let panel = command(&mut restored).surface.unwrap().panel.unwrap();
    assert!(panel.list_snapshots["files"].retain_rows);
    cache.resolve(&mut panel.clone()).unwrap();
    let Content::Text { document } = &panel.panes.iter().find(|pane| pane.id == "new").unwrap().content else { panic!("document") };
    assert!(document.retain_content);
    assert_eq!(document.id, identity);
    assert!(document.text.is_empty());
}

/// Escape follows the existing navigation chain but cannot dismiss its outermost window.
#[test]
fn escape_returns_to_references_and_keeps_the_panel_open() {
    let (mut state, _) = previewed();
    for (from, expected) in [("new", "files"), ("files", "history"),
        ("history", "local"), ("local", "local"), ("local", "local")] {
        let output = state.handle(enabled(PluginEvent::Ui { action: "escape".into(),
            argument: json!({"pane":from,"focus":from}) }));
        let panel = output.surface.unwrap().panel.unwrap();
        assert!(!panel.closed, "Escape closed the panel from {from}");
        assert_eq!(panel.focus.as_deref(), Some(expected));
        assert!(output.services.is_empty());
    }
    state.handle(enabled(PluginEvent::Ui { action: "section".into(), argument: json!({"section":"commit"}) }));
    for (from, expected) in [("new", "work-files"), ("work-files", "commit"), ("commit", "commit")] {
        let output = state.handle(enabled(PluginEvent::Ui { action: "escape".into(),
            argument: json!({"pane":from,"focus":from}) }));
        let panel = output.surface.unwrap().panel.unwrap();
        assert!(!panel.closed, "Escape closed the work view from {from}");
        assert_eq!(panel.focus.as_deref(), Some(expected));
    }
}

/// Closing through the declared q binding preserves warm baselines and durable navigation.
#[test]
fn quit_binding_retains_detail_and_restores_it_without_refetching_content() {
    let (mut state, mut saved) = previewed();
    let visible = state.handle(enabled(PluginEvent::Layout)).surface.unwrap().panel.unwrap();
    let pane = visible.panes.iter().find(|pane| pane.id == "old").unwrap();
    let binding = pane.bindings.iter().find(|binding| binding.key == "q").expect("q closes from a diff pane");
    let closed = state.handle(enabled(PluginEvent::Ui { action: binding.action.clone(),
        argument: json!({"pane":"old","focus":"old"}) }));
    assert!(closed.services.is_empty());
    assert!(closed.surface.unwrap().panel.unwrap().closed);
    assert!(closed.ui_state.keys().all(|key| key == "git.navigation"));
    saved.extend(closed.ui_state);
    let opened = command(&mut state);
    let panel = opened.surface.unwrap().panel.unwrap();
    assert!(!panel.closed);
    assert_eq!(panel.focus.as_deref(), Some("old"));
    assert!(matches!(state.page, Page::Detail));
    assert_eq!(state.selected.get("files").map(String::as_str), Some("src/a.rs"));
    assert_eq!(state.diff.as_ref().unwrap().new.text, "let value = 42;\n");
    assert_eq!(state.draft, "durable draft");
    assert!(panel.list_snapshots.values().all(|snapshot| snapshot.retain_rows));
    for pane in &panel.panes {
        assert!(pane.bindings.iter().any(|binding| binding.key == "q"), "{} has no close binding", pane.id);
    }
    assert_eq!(state.pending.values().last().unwrap().operation["kind"], "check");
    let (mut cold, loaded) = restored(saved);
    assert!(loaded.services.is_empty());
    let panel = command(&mut cold).surface.unwrap().panel.unwrap();
    assert_eq!(panel.focus.as_deref(), Some("old"));
    assert!(matches!(cold.page, Page::Detail));
    assert_eq!(cold.selected.get("files").map(String::as_str), Some("src/a.rs"));
}

/// A close during asynchronous detail loading must resume that page instead of leaving it empty.
#[test]
fn quit_while_detail_loads_retries_that_preview_on_reopen() {
    let (mut state, _) = previewed();
    let detail = state.detail.clone().unwrap();
    let diff = state.diff.clone();
    state.handle(enabled(PluginEvent::Ui { action: "open-commit".into(),
        argument: json!({"pane":"history","id":detail.commit.oid}) }));
    state.handle(enabled(PluginEvent::Ui { action: "close".into(), argument: json!({"focus":"files"}) }));
    let opened = command(&mut state);
    let request = &state.pending[&opened.services[0].token].operation;
    assert_eq!(request["kind"], "commit_preview");
    assert_eq!(request["commit"], detail.commit.oid);
    let output = state.handle(enabled(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
        token: opened.services[0].token, value: Ok(json!({"code":0,"truncated":false,"stderr":"",
            "stdout":serde_json::to_string(&Response { result: Ok(Reply::CommitPreview { detail, diff, diff_error: None }) }).unwrap()})) } }));
    let panel = output.surface.unwrap().panel.unwrap();
    assert!(!panel.closed);
    assert_eq!(panel.focus.as_deref(), Some("files"));
    assert_eq!(state.diff.as_ref().unwrap().path, "src/a.rs");
}

#[test]
fn metadata_changes_do_not_reserialize_unchanged_diff_and_removal_is_explicit() {
    let (_, mut saved) = previewed();
    let (mut state, _) = restored(saved.clone());
    let opened = command(&mut state);
    let mut snapshot = state.snapshot.clone().unwrap();
    snapshot.references[0].upstream = Some("origin/main".into());
    let output = checked(&mut state, opened.services[0].token, Some(snapshot), None);
    assert!(output.ui_state.contains_key("git.data"));
    assert!(output.ui_state.contains_key("git.repo"), "changed snapshot metadata has its own checkpoint");
    assert!(!output.ui_state.contains_key("git.diff"));
    saved.extend(output.ui_state);
    assert_eq!(restored(saved).0.diff.unwrap().new.text, "let value = 42;\n");
    state.diff = None;
    state.persist_data = true;
    assert_eq!(state.checkpoint_patch()["git.diff"], Value::Null);
    state.persist_data = true;
    assert!(!state.checkpoint_patch().contains_key("git.diff"));
}

#[test]
fn history_updates_reuse_repository_metadata_and_compact_graphs_remain_exact() {
    let (mut state, saved) = seeded();
    assert!(saved["git.repo"].is_string());
    assert!(saved["git.data"].get("snapshot").is_none());
    assert!(saved["git.data"].get("references").is_none());
    let chunk: Value = serde_json::from_str(saved["git.history.0"].as_str().unwrap()).unwrap();
    assert!(chunk["compact_graph"][0].is_array());
    assert!(chunk.get("graph").is_none());
    state.persist_data = true;
    let patch = state.checkpoint_patch();
    assert!(!patch.contains_key("git.repo"), "history and diff data do not serialize unchanged repository trees");
    assert!(!patch.contains_key("git.history.0"));
    let (restored, _) = restored(saved);
    assert_eq!(serde_json::to_value(restored.history_graph).unwrap(), serde_json::to_value(state.history_graph).unwrap());
}

#[test]
fn legacy_repository_and_object_graph_chunks_restore_without_eager_rewrite() {
    let (state, mut saved) = seeded();
    let mut repo: Value = serde_json::from_str(saved.remove("git.repo").unwrap().as_str().unwrap()).unwrap();
    let data = saved.get_mut("git.data").unwrap().as_object_mut().unwrap();
    data.insert("snapshot".into(), repo["snapshot"].take());
    data.insert("references".into(), repo["references"].take());
    let encoded = json!({"commits":state.history,"graph":state.history_graph}).to_string();
    saved.insert("git.history.0".into(), Value::String(encoded));
    let (mut state, loaded) = restored(saved.clone());
    assert_eq!(state.history.len(), 1);
    assert!(loaded.ui_state.is_empty(), "reading legacy cache never writes a large eager migration");
    state.persist_data = true;
    let migrated = state.checkpoint_patch();
    assert!(migrated["git.repo"].is_string());
    assert!(migrated["git.data"].get("snapshot").is_none());
    assert!(!migrated.contains_key("git.history.0"), "unchanged legacy chunks remain readable without rewrite");
    saved.extend(migrated);
    assert_eq!(restored(saved).0.history.len(), 1);
}

#[test]
fn legacy_embedded_diff_migrates_before_the_inline_copy_is_removed() {
    let (_, mut saved) = previewed();
    let encoded = saved.remove("git.diff").unwrap();
    saved.get_mut("git.data").unwrap()["diff"] = serde_json::from_str(encoded.as_str().unwrap()).unwrap();
    let (mut state, _) = restored(saved.clone());
    assert!(state.diff.is_some());
    state.persist_data = true;
    let migrated = state.checkpoint_patch();
    assert!(migrated["git.diff"].is_string());
    assert!(migrated["git.data"].get("diff").is_none());
    saved.extend(migrated);
    assert_eq!(restored(saved).0.diff.unwrap().new.text, "let value = 42;\n");
}

#[test]
fn unfinished_navigation_never_labels_old_data_as_the_new_commit_or_branch() {
    let (mut state, mut saved) = seeded();
    let original = state.history[0].clone();
    state.detail = Some(CommitDetail { commit: original, parent: 0, files: vec![] });
    state.persist_data = true;
    saved.extend(state.checkpoint_patch());
    state.page = Page::Detail;
    state.selected.insert("history".into(), "b".repeat(40));
    state.focus("new");
    saved.extend(state.checkpoint_patch());
    let (restored, output) = restored(saved.clone());
    assert!(restored.page == Page::History && restored.detail.is_none() && restored.diff.is_none());
    assert_eq!(restored.focus, "history");
    output.surface.unwrap().panel.unwrap().validate().unwrap();
    state.start_history("refs/heads/new-branch".into());
    saved.extend(state.checkpoint_patch());
    let (restored, output) = self::restored(saved);
    assert!(!restored.history.is_empty() && restored.history_switch.is_some());
    assert_eq!(restored.history_ref, "refs/heads/new-branch");
    output.surface.unwrap().panel.unwrap().validate().unwrap();
}
