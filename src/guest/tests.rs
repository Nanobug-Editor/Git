//! Safety regressions for successful writes followed by incomplete refreshes or later edits.

use super::*;
use nanobug_plugin_sdk::panel::Content;

mod expanded;
mod refs;
mod loading;
mod preview;
mod persistence;
mod pagination;
mod working;
mod publication;
mod file_changes;
mod menus;
mod investigation;

fn input(event: PluginEvent, draft: &str) -> Input {
    serde_json::from_value(json!({"event":event,"document":null,"settings":{"git-path":"C:/Git/git.exe"},"draft":draft})).unwrap()
}

/// Switching sections grants exactly one pane the remaining space and retains four-row previews.
#[test]
fn sidebar_previews_keep_four_content_rows_and_one_expanded_section() {
    let mut state = State { opened: true, ..State::default() };
    let mut actions_visible = false;
    for section in ["local", "tags", "remote", "commit", "remote", "commit", "tags", "local"] {
        actions_visible |= section == "commit";
        let event = if state.section == "commit" {
            let panel = state.panel();
            let pane = panel.panes.iter().find(|pane| pane.id == "commit").unwrap();
            let binding = pane.bindings.iter().find(|binding| binding.argument["section"] == section).unwrap();
            PluginEvent::Ui { action: binding.action.clone(), argument: binding.argument.clone() }
        } else { PluginEvent::Ui { action: "section".into(), argument: json!({"section": section}) } };
        let output = state.handle(input(event, "retained draft"));
        let panel = output.surface.unwrap().panel.unwrap();
        panel.validate().unwrap();
        let layout = serde_json::to_value(&panel.layout).unwrap();
        let sidebar = layout["children"][0]["node"]["children"].as_array().unwrap();
        for (index, id) in ["tags", "local", "remote", "commit"].into_iter().enumerate() {
            assert_eq!(sidebar[index]["size"]["type"], if id == section { "flex" } else { "fixed" });
            let footer_rows = if id == "commit" && actions_visible { 2 } else { 0 };
            if id != section { assert_eq!(sidebar[index]["size"]["value"], 4 + 2 + footer_rows); }
        }
        if actions_visible {
            assert_eq!(sidebar[3]["node"], json!({"type":"pane_with_footer", "id":"commit", "footer":"commit-buttons", "rows":2}));
        }
        assert_eq!(panel.focus.as_deref(), Some(if section == "commit" { "work-files" } else { section }));
        assert!(panel.panes.iter().any(|pane| pane.id == "commit" && matches!(&pane.content,
            Content::Text { document } if document.text == "retained draft")));
    }
}

fn deliver(state: &mut State, operation: &Value, reply: Reply, revision: Option<u64>) -> Option<Value> {
    let value = json!({"code":0,"truncated":false,"stdout":serde_json::to_string(&Response { result: Ok(reply) }).unwrap(),"stderr":""});
    state.receive(operation, &Ok(value), revision)
}

fn snapshot() -> Snapshot {
    Snapshot { root: "C:/repos/project".into(), common_dir: "C:/repos/project/.git".into(), head: Some("a".repeat(40)), branch: Some("main".into()),
        references: vec![], files: vec![], remotes: vec![], remote_urls: BTreeMap::new(), upstream: None, merge: None,change_sets:vec![],active_change_set:None }
}

/// Status refreshes only change the draft's display hint, including staged and untracked files.
#[test]
fn commit_placeholder_follows_local_changes_without_mutating_draft() {
    let mut state = State { opened: true, ..State::default() };
    let document = |state: &State| {
        let panel = state.panel();
        panel.validate().unwrap();
        let Content::Text { document } = &panel.panes.iter().find(|pane| pane.id == "commit").unwrap().content else { panic!() };
        document.clone()
    };
    assert!(document(&state).placeholder.is_empty(), "loading is not a clean working tree");
    state.update_snapshot(snapshot());
    assert_eq!(document(&state).placeholder, "暂无文件更改");
    for (source, status) in [(DiffSource::Unstaged, "M"), (DiffSource::Staged, "A"), (DiffSource::Unstaged, "??")] {
        let mut changed = snapshot();
        changed.files.push(PendingFile { path: "file.rs".into(), source, status: status.into(), version: "1".into() });
        state.update_snapshot(changed);
        assert_eq!(document(&state).placeholder, "请输入描述");
        assert!(document(&state).text.is_empty());
    }
    state.draft = "retained draft".into();
    let revision = state.draft_revision;
    state.update_snapshot(snapshot());
    assert_eq!(document(&state).placeholder, "暂无文件更改");
    assert_eq!(document(&state).text, "retained draft");
    assert_eq!(state.draft_revision, revision);
}

/// Every reference leaf uses plugin artwork while typed-looking directory names stay generic.
#[test]
fn reference_tree_uses_plugin_svg_and_host_folders() {
    let mut snapshot = snapshot();
    snapshot.references = [(ReferenceKind::Tag, "v1.0"), (ReferenceKind::Local, "src/main"),
        (ReferenceKind::Remote, "origin/src/main")].into_iter().map(|(kind, display)| Reference {
            name: format!("refs/{kind:?}/{display}"), display: display.into(), kind,
            oid: "a".repeat(40), upstream: None, current: kind == ReferenceKind::Local,
        }).collect();
    let mut state = State { opened: true, ..State::default() };
    state.update_snapshot(snapshot);
    let panel = state.panel();
    panel.validate().unwrap();
    assert_eq!(panel.svg_icons.len(), 2);
    assert!(panel.svg_icons["tag"].contains("#e7bd6f"));
    assert!(panel.svg_icons["branch"].contains("#8ddac0"));
    for id in ["tags", "local", "remote"] {
        let Content::List { rows, .. } = &panel.panes.iter().find(|p| p.id == id).unwrap().content else { panic!() };
        for row in rows {
            if row.expanded.is_some() {
                assert_eq!(row.icon, Some(nanobug_plugin_sdk::panel::HostIcon::Folder));
                assert!(row.svg_icon.is_none());
            } else {
                assert_eq!(row.svg_icon.as_deref(), Some(if id == "tags" { "tag" } else { "branch" }));
                assert!(row.icon.is_none());
            }
        }
    }
}

/// Feedback floats above stable content and ordinary navigation cannot replay an old warning.
#[test]
fn feedback_uses_revisioned_notices_without_content_status_rows() {
    let mut state = State { opened: true, page: Page::Work, ..State::default() };
    let first = state.handle(input(PluginEvent::Ui { action: "commit".into(), argument: json!({}) }, ""));
    let first = first.surface.unwrap().panel.unwrap();
    let notice = first.notice.as_ref().expect("empty selection warning");
    assert!(notice.message.contains("勾选"));
    assert!(!first.panes.iter().any(|pane| matches!(&pane.content, Content::Label { text } if text.contains(&notice.message))));
    assert!(!first.panes.iter().any(|pane| ["operation-status", "work-status", "merge-status"].contains(&pane.id.as_str())));
    let second = state.handle(input(PluginEvent::Ui { action: "select".into(), argument: json!({"pane":"work-files","id":"unstaged:file.rs"}) }, ""));
    let second = second.surface.unwrap().panel.unwrap();
    assert_eq!(second.notice.as_ref().unwrap().id, notice.id);
    assert_eq!(serde_json::to_value(&first.layout).unwrap(), serde_json::to_value(&second.layout).unwrap());
    let repeated = state.handle(input(PluginEvent::Ui { action: "commit".into(), argument: json!({}) }, ""));
    assert!(repeated.surface.unwrap().panel.unwrap().notice.unwrap().id > notice.id);
}

/// A read-only diff is transferred once per visible document, including after hiding and returning.
#[test]
fn diff_content_references_are_small_and_reset_when_panes_disappear() {
    let mut state = State { opened: true, page: Page::Work, ..State::default() };
    state.diff = Some(FileDiff { change_runs:Vec::new(), comparison: None, old_path:None, path: "large.rs".into(), source: DiffSource::Unstaged,
        old: TextVersion { binary: None, text: "let before = 1;\n".repeat(20_000), exists: true, mode: "100644".into() },
        new: TextVersion { binary: None, text: "let after = 2;\n".repeat(20_000), exists: true, mode: "100644".into() },
        version: "v1".into(), rows: vec![], changes: vec![] });
    let event = || input(PluginEvent::Ui { action: "select".into(), argument: json!({"pane":"work-files","id":"unstaged:large.rs"}) }, "");
    let first = state.handle(event());
    assert!(serde_json::to_vec(&first).unwrap().len() > 500_000);
    let next = state.handle(event());
    assert!(serde_json::to_vec(&next).unwrap().len() < 10_000);
    for pane in &next.surface.unwrap().panel.unwrap().panes {
        if ["new", "old"].contains(&pane.id.as_str()) {
            assert!(matches!(&pane.content, Content::Text { document } if document.retain_content && document.text.is_empty()));
        }
    }
    state.page = Page::History;
    state.handle(event());
    state.page = Page::Work;
    let restored = state.handle(event());
    assert!(serde_json::to_vec(&restored).unwrap().len() > 500_000);
}

fn merge_file() -> MergeFile {
    let text = TextVersion { binary: None, text: "original\n".into(), exists: true, mode: "100644".into() };
    MergeFile { path: "file.txt".into(), version: "version".into(), current: text.clone(), base: text.clone(), incoming: text,
        result: "edited\n".into(), blocks: vec![], marker_error: None }
}

#[test]
fn completed_commit_clears_only_submitted_draft_and_blocks_recovery_writes() {
    let mut state = State { draft: "newer draft".into(), ..State::default() };
    state.selections.insert("unstaged:file.txt".into(), Selection { path: "file.txt".into(), source: DiffSource::Unstaged, version:"v".into(), changes:None });
    let operation = json!({"kind":"commit","message":"submitted","selections":state.selections.values().collect::<Vec<_>>()});
    deliver(&mut state, &operation, Reply::Completed { message:"committed".into(), commit:Some("b".repeat(40)), refresh_error:"refresh too large".into(), recovery_required:true, push_error:None }, None);
    assert_eq!(state.draft, "newer draft");
    assert_eq!(state.draft_edit.as_ref().unwrap().expected, "submitted");
    assert!(state.selections.is_empty());
    assert!(state.message.contains("refresh too large"));
    let output = state.handle(input(PluginEvent::Ui { action:"merge-finish".into(), argument:json!({}) }, "newer draft"));
    assert!(output.services.is_empty(), "a known partially published index cannot accept more writes");
    assert!(state.message.contains("恢复"));
}

/// Temporary forms must not reference selections or action locks in hidden underlying panes.
#[test]
fn operation_forms_validate_above_detail_and_merge_pages() {
    for page in [Page::Detail, Page::Merge, Page::Work] {
        let mut state = State { opened: true, page, merge_file: Some(merge_file()), ..State::default() };
        state.review = Some(Review { title: "Review".into(), lines: vec!["fixed target".into()], operation: json!({"kind":"merge"}) });
        state.panel().validate().unwrap();
        state.review = None;
        state.worktree_form = Some(json!({"name":"copy","parent":"C:/test","branch":"topic","create":true}));
        state.panel().validate().unwrap();
        state.worktree_form = None;
        state.rewrite = Some(rewrite::Editor::new(RewritePlan { head: "a".repeat(40), branch:"topic".into(), base:None,
            entries:vec![RewriteEntry { oid:"a".repeat(40), action:"pick".into(), message:"root".into() }] }, None));
        state.panel().validate().unwrap();
    }
}

#[test]
fn late_merge_save_never_discards_newer_native_text() {
    let mut state = State { merge_file:Some(merge_file()), merge_native_revision:8, page:Page::Merge, ..State::default() };
    deliver(&mut state, &json!({"kind":"save_merge_file"}), Reply::MergeSaved { snapshot:snapshot(), next:None, message:"saved".into() }, Some(7));
    assert_eq!(state.merge_file.as_ref().unwrap().result, "edited\n");
    assert!(state.message.contains("未跳转或覆盖"));
}

#[test]
fn prompt_and_merge_lock_declarations_always_match_visible_editors() {
    let mut state = State { opened:true, page:Page::Merge, merge_file:Some(merge_file()), focus:"merge-result".into(), ..State::default() };
    state.panel().validate().unwrap();
    state.prompt = Some(Prompt { title:"Branch".into(), text:"".into(), operation:json!({"kind":"create_branch"}), field:"name".into(), id:1 });
    let panel = state.panel();
    panel.validate().unwrap();
    assert!(panel.action_locks.is_empty());
    assert!(!panel.panes.iter().any(|pane| pane.id == "merge-result"));
}

#[test]
fn refresh_replaces_diff_and_actual_file_uses_repository_root() {
    let mut state = State::default();
    let diff = FileDiff { change_runs:Vec::new(), comparison: None, old_path:None, path:"sub/file.txt".into(), source:DiffSource::Unstaged,
        new:TextVersion { binary: None, text:"fresh\n".into(), exists:true, mode:"100644".into() },
        old:TextVersion { binary: None, text:"base\n".into(), exists:true, mode:"100644".into() }, version:"v2".into(), rows:vec![], changes:vec![] };
    deliver(&mut state, &json!({"kind":"refresh"}), Reply::Refreshed { snapshot:snapshot(), diff:Some(diff), diff_error:None }, None);
    assert_eq!(state.diff.as_ref().unwrap().new.text, "fresh\n");
    let mut panes = vec![];
    state.diff_panes(&mut panes);
    let Content::Text { document:unstaged } = &panes[0].content else { panic!("new text pane missing") };
    let first_id = unstaged.id.clone();
    state.diff.as_mut().unwrap().source = DiffSource::Staged;
    panes.clear(); state.diff_panes(&mut panes);
    let Content::Text { document:staged } = &panes[0].content else { panic!("new text pane missing") };
    assert_ne!(first_id, staged.id, "same file/version with another source must replace the native document");
    let opened = state.handle(input(PluginEvent::Ui { action: "open-actual-file".into(), argument: json!({}) }, ""));
    assert_eq!(state.open_file.as_ref().unwrap().path, "C:/repos/project/sub/file.txt");
    let closing = opened.surface.unwrap().panel.unwrap();
    assert!(closing.closed);
    assert_eq!(closing.open_file.unwrap().path, "C:/repos/project/sub/file.txt");
}

#[test]
fn changing_merge_parent_refreshes_current_file_and_labels_the_basis() {
    let mut state = State { opened:true, page:Page::Detail, ..State::default() };
    state.diff = Some(FileDiff { change_runs:Vec::new(), comparison: None, old_path:None, path:"file.txt".into(), source:DiffSource::History { commit:"merge".into(), parent:0 },
        new:TextVersion { binary: None, text:"new".into(), exists:true, mode:"100644".into() },
        old:TextVersion { binary: None, text:"old".into(), exists:true, mode:"100644".into() }, version:"v".into(), rows:vec![], changes:vec![] });
    let detail = CommitDetail { commit:Commit { oid:"merge".into(), subject:"Merged".into(), message:"Merged".into(), author:"User".into(), time:"now".into(), references:"".into(), parents:vec!["first-parent".into(),"second-parent".into()] }, parent:1, files:vec![ChangedFile { old_path:None, path:"file.txt".into(), status:"M".into() }] };
    state.detail = Some(detail.clone());
    state.menu = Some(Menu { title:"Parents".into(), items:vec![], on_close:None });
    let mut diff = state.diff.clone().unwrap();
    let request = state.action("parent", &json!({"parent":1})).unwrap();
    assert_eq!(request, json!({"kind":"commit_preview","commit":"merge","parent":1,"path":"file.txt"}));
    assert!(state.menu.is_none());
    diff.source = DiffSource::History { commit:"merge".into(), parent:1 };
    assert!(deliver(&mut state, &request, Reply::CommitPreview { detail, diff:Some(diff), diff_error:None }, None).is_none());
    assert!(state.panel().panes.iter().any(|pane| pane.id == "old" && pane.title.contains("父提交 2 · second-p")));
}

/// The selected historical row stays above unwrapped detail panes, including asynchronous loading.
#[test]
fn historical_commit_expands_inside_history_and_collapses_to_the_same_selection() {
    let commit = Commit { oid: "chosen".into(), subject: "Selected change".into(),
        message: "Selected change\n\nFull explanation".into(), author: "Author".into(),
        time: "2026-12-02 08:00:00".into(), references: "HEAD -> main".into(),
        parents: vec!["parent".into()] };
    let mut state = State { opened: true, page: Page::History, focus: "history".into(),
        history: vec![commit.clone()], message: String::new(), ..State::default() };
    state.history_graph = graph::rows(&state.history).unwrap();
    let graph = serde_json::to_value(&state.history_graph[0]).unwrap();
    state.selected.insert("history".into(), commit.oid.clone());
    let opened = state.handle(input(PluginEvent::Ui { action: "open-commit".into(),
        argument: json!({"pane":"history", "id":commit.oid}) }, ""));
    let panel = opened.surface.unwrap().panel.unwrap();
    assert_eq!(panel.focus.as_deref(), Some("files"), "loading must focus the already visible file pane so Escape remains available");
    let wire = serde_json::to_value(&panel.layout).unwrap();
    let outer = &wire["children"][1]["node"];
    assert_eq!(outer["type"], "frame", "opening a commit must retain the enclosing history window, including while loading");
    assert_eq!(outer["title"], "提交历史");
    let expanded=&outer["child"]["children"][1]["node"];
    assert_eq!(expanded["type"], "expanded_row");
    assert_eq!(expanded["row"], "history-summary");
    assert!(expanded["next"].is_null());
    assert_eq!(expanded["child"]["type"], "split");
    assert!(state.message.is_empty(), "detail loading must not reserve a status row");
    let summary = panel.panes.iter().find(|pane| pane.id == "history-summary").unwrap();
    let summary = serde_json::to_value(&summary.content).unwrap();
    assert_eq!(summary["header"].as_array().unwrap().len(), 5);
    assert_eq!(summary["header"][0]["text"], "哈希");
    assert_eq!(summary["rows"][0]["columns"][0]["text"], commit.oid.chars().take(8).collect::<String>());
    assert_eq!(summary["rows"][0]["columns"][1]["text"], commit.subject);
    assert_eq!(summary["rows"][0]["columns"][2]["text"], commit.references);
    assert_eq!(summary["rows"][0]["columns"][3]["text"], commit.author);
    assert_eq!(summary["rows"][0]["columns"][4]["text"], commit.time);
    assert_eq!(summary["rows"][0]["graph"], graph);
    let detail = CommitDetail { commit, parent: 0,
        files: vec![ChangedFile { old_path:None, path: "src/file.rs".into(), status: "M".into() }] };
    state.handle(input(PluginEvent::Ui { action:"escape".into(), argument:json!({"focus":"history-summary"}) }, ""));
    deliver(&mut state, &json!({"kind":"commit_detail"}), Reply::CommitDetail { detail: detail.clone() }, None);
    assert_eq!(state.panel().focus.as_deref(), Some("history"), "a late detail result must not reopen or steal the collapsed history focus");
    state.handle(input(PluginEvent::Ui { action:"open-commit".into(), argument:json!({"pane":"history","id":"chosen"}) }, ""));
    deliver(&mut state, &json!({"kind":"commit_detail"}), Reply::CommitDetail { detail }, None);
    assert_eq!(state.panel().focus.as_deref(), Some("files"));
    state.panel().validate().unwrap();
    let panel = state.handle(input(PluginEvent::Ui { action:"open-file".into(),
        argument:json!({"pane":"files", "id":"src/file.rs"}) }, "")).surface.unwrap().panel.unwrap();
    let layout = serde_json::to_value(&panel.layout).unwrap();
    let details = &layout["children"][1]["node"]["child"]["children"][1]["node"]["child"];
    assert_eq!(details["type"], "split");
    assert_eq!(details["axis"], "horizontal");
    assert!(panel.panes.iter().any(|pane| pane.id == "message" && matches!(&pane.content,
        Content::Text { document } if document.presentation.soft_wrap && document.read_only
            && matches!(document.presentation.gutter, nanobug_plugin_sdk::panel::GutterSide::Hidden))));
    assert!(panel.panes.iter().any(|pane| pane.id == "commit" && matches!(&pane.content,
        Content::Text { document } if document.draft && !document.read_only
            && matches!(document.normal_mode, nanobug_plugin_sdk::panel::NormalMode::Navigation)
            && matches!(document.presentation.gutter, nanobug_plugin_sdk::panel::GutterSide::Hidden))));
    assert!(!panel.panes.iter().any(|pane| pane.id == "operation-status"));
    let collapsed = state.handle(input(PluginEvent::Ui { action:"escape".into(), argument:json!({"focus":"files"}) }, ""));
    let panel = collapsed.surface.unwrap().panel.unwrap();
    assert_eq!(panel.focus.as_deref(), Some("history"));
    assert!(!panel.closed);
    let history = panel.panes.iter().find(|pane| pane.id == "history").unwrap();
    assert!(matches!(&history.content, Content::List { selected: Some(id), .. } if id == "chosen"));
    assert!(!panel.panes.iter().any(|pane| pane.id == "history-summary"));
}

/// Full column data stays available to native truncation without carrying a second formatted copy.
#[test]
fn long_history_columns_preserve_metadata_with_bounded_wire_storage() {
    let commit = Commit { oid: "12345678".repeat(5), subject: "合并多个分支并保留完整说明 ".repeat(1000),
        message: String::new(), author: "开发者 · Author".into(), time: "2026-12-03 12:00:00".into(),
        references: "HEAD -> main, origin/main, v1.0".into(), parents: vec![] };
    let state = State { opened: true, page: Page::History, history: vec![commit.clone()], ..State::default() };
    let panel = state.panel();
    panel.validate().unwrap();
    let Content::List { rows, .. } = &panel.panes.iter().find(|pane| pane.id == "history").unwrap().content else { panic!("history list") };
    let row = &rows[0];
    assert_eq!(row.id, commit.oid);
    assert_eq!(row.columns.iter().map(|column| column.text.as_str()).collect::<Vec<_>>(),
        ["12345678", commit.subject.as_str(), commit.references.as_str(), commit.author.as_str(), commit.time.as_str()]);
    let metadata_bytes: usize = row.columns.iter().map(|column| column.text.len()).sum();
    assert!(serde_json::to_vec(row).unwrap().len() < metadata_bytes + 1024,
        "the table transport carries each long field once, with bounded structural overhead");
}

/// Paging follows the original tip and navigation never recomputes or drops the published graph.
#[test]
fn history_graph_is_cached_across_navigation_and_paging_uses_an_immutable_tip() {
    let commit = |oid: &str, parents: &[&str]| Commit { oid: oid.into(), subject: oid.into(),
        message: String::new(), author: "Author".into(), time: "2026-12-02 20:00:00".into(),
        references: String::new(), parents: parents.iter().map(|parent| (*parent).into()).collect() };
    let mut state = State { opened: true, ..State::default() };
    state.action("enter-reference", &json!({"pane":"local", "id":"refs/heads/main"}));
    deliver(&mut state, &json!({"kind":"history", "skip":0}), Reply::History {
        commits: vec![commit("merge", &["first", "side"]), commit("first", &["root"])], more: true,
    }, None);
    let original = serde_json::to_value(&state.history_graph).unwrap();
    state.action("select", &json!({"pane":"history", "id":"first"}));
    let next = state.action("more-history", &json!({})).unwrap();
    assert_eq!(next["reference"], "merge");
    assert_eq!(next["skip"], 2);
    assert_eq!(serde_json::to_value(&state.history_graph).unwrap(), original);
    deliver(&mut state, &next, Reply::History {
        commits: vec![commit("side", &["root"]), commit("root", &[])], more: false,
    }, None);
    assert_eq!(serde_json::to_value(&state.history_graph[..2]).unwrap(), original);
    assert_eq!(state.history_graph.len(), state.history.len());
    state.panel().validate().unwrap();
    state.action("enter-reference", &json!({"pane":"local", "id":"refs/heads/other"}));
    assert_eq!(state.history_graph.len(), 4);
    assert_eq!(state.history_tip.as_deref(), Some("merge"));
    assert!(state.history_switch.is_some());
    assert!(!state.history_more);
}

/// Branch-name forms temporarily replace history without declaring an invisible snapshot pane.
#[test]
fn history_snapshot_survives_branch_prompt_edit_and_cancel() {
    let mut state = State { opened: true, page: Page::History, history_revision: 1,
        history: vec![Commit { oid: "root".into(), subject: "initial".into(), message: String::new(),
            author: "Author".into(), time: "2026-12-02 20:00:00".into(), references: String::new(), parents: vec![] }],
        ..State::default() };
    state.history_graph = graph::rows(&state.history).unwrap();
    let mut cache = nanobug_plugin_sdk::panel::ListSnapshotCache::default();
    for (action, argument, prompted) in [
        ("select", json!({"pane":"history","id":"root"}), false),
        ("branch-name", json!({"title":"创建分支","text":"", "operation":{"kind":"create_branch"},"field":"name"}), true),
        ("prompt-change", json!({"text":"feat/new-branch"}), true),
        ("prompt-cancel", json!({}), false),
    ] {
        let output = state.handle(input(PluginEvent::Ui { action: action.into(), argument }, ""));
        let mut panel = output.surface.unwrap().panel.unwrap();
        panel.validate().unwrap();
        assert_eq!(!panel.list_snapshots.contains_key("history"), prompted);
        cache.resolve(&mut panel).unwrap();
        if !prompted {
            assert!(panel.panes.iter().any(|pane| pane.id == "history" && matches!(&pane.content,
                Content::List { rows, selected: Some(id), .. } if rows.len() == 1 && id == "root" && rows[0].graph.is_some())));
        }
    }
}
