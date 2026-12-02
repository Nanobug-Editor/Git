//! Safety regressions for successful writes followed by incomplete refreshes or later edits.

use super::*;
use nanobug_plugin_sdk::panel::Content;

fn input(event: PluginEvent, draft: &str) -> Input {
    serde_json::from_value(json!({"event":event,"document":null,"settings":{"git-path":"C:/Git/git.exe"},"draft":draft})).unwrap()
}

/// Opening the draft retains the last reference list and keeps its buttons inside a bounded window.
#[test]
fn commit_window_stays_bounded_beside_one_reference_list() {
    let mut state = State::default();
    for (section, expanded) in [("commit", "local"), ("remote", "remote"), ("commit", "remote"), ("tags", "tags")] {
        let output = state.handle(input(PluginEvent::Ui { action: "section".into(),
            argument: json!({"section": section}) }, "retained draft"));
        let panel = output.surface.unwrap().panel.unwrap();
        panel.validate().unwrap();
        let layout = serde_json::to_value(&panel.layout).unwrap();
        let sidebar = layout["children"][0]["node"]["children"].as_array().unwrap();
        for (index, id) in ["tags", "local", "remote"].into_iter().enumerate() {
            assert_eq!(sidebar[index]["size"]["type"], if id == expanded { "flex" } else { "fixed" });
            if id != expanded { assert_eq!(sidebar[index]["size"]["value"], 2); }
        }
        assert_eq!(sidebar[3]["size"], json!({"type":"fixed", "value":12}));
        assert_eq!(sidebar[3]["node"], json!({"type":"pane_with_footer", "id":"commit", "footer":"commit-buttons", "rows":2}));
        assert_eq!(panel.focus.as_deref(), Some(section));
        assert!(panel.panes.iter().any(|pane| pane.id == "commit" && matches!(&pane.content,
            Content::Text { document } if document.text == "retained draft")));
    }
}

fn deliver(state: &mut State, operation: &Value, reply: Reply, revision: Option<u64>) -> Option<Value> {
    let value = json!({"code":0,"truncated":false,"stdout":serde_json::to_string(&Response { result: Ok(reply) }).unwrap(),"stderr":""});
    state.receive(operation, &Ok(value), revision)
}

fn snapshot() -> Snapshot {
    Snapshot { root: "C:/repos/project".into(), head: Some("a".repeat(40)), branch: Some("main".into()),
        references: vec![], files: vec![], remotes: vec![], upstream: None, merge: None }
}

fn merge_file() -> MergeFile {
    let text = TextVersion { text: "original\n".into(), exists: true, mode: "100644".into() };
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
    let diff = FileDiff { path:"sub/file.txt".into(), source:DiffSource::Unstaged,
        new:TextVersion { text:"fresh\n".into(), exists:true, mode:"100644".into() },
        old:TextVersion { text:"base\n".into(), exists:true, mode:"100644".into() }, version:"v2".into(), rows:vec![], changes:vec![] };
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
    state.action("open-actual-file", &json!({}));
    assert_eq!(state.open_file.as_ref().unwrap().path, "C:/repos/project/sub/file.txt");
}

#[test]
fn changing_merge_parent_refreshes_current_file_and_labels_the_basis() {
    let mut state = State { page:Page::Detail, ..State::default() };
    state.diff = Some(FileDiff { path:"file.txt".into(), source:DiffSource::History { commit:"merge".into(), parent:0 },
        new:TextVersion { text:"new".into(), exists:true, mode:"100644".into() },
        old:TextVersion { text:"old".into(), exists:true, mode:"100644".into() }, version:"v".into(), rows:vec![], changes:vec![] });
    let detail = CommitDetail { commit:Commit { oid:"merge".into(), subject:"Merged".into(), message:"Merged".into(), author:"User".into(), time:"now".into(), references:"".into(), parents:vec!["first-parent".into(),"second-parent".into()] }, parent:1, files:vec![ChangedFile { path:"file.txt".into(), status:"M".into() }] };
    state.detail = Some(detail.clone());
    state.menu = Some(Menu { title:"Parents".into(), items:vec![], on_close:None });
    state.action("parent", &json!({"parent":1}));
    assert!(state.menu.is_none());
    let followup = deliver(&mut state, &json!({"kind":"commit_detail"}), Reply::CommitDetail { detail }, None).unwrap();
    assert_eq!(followup, json!({"kind":"diff","path":"file.txt","source":{"kind":"history","commit":"merge","parent":1}}));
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
    state.selected.insert("history".into(), commit.oid.clone());
    let opened = state.handle(input(PluginEvent::Ui { action: "open-commit".into(),
        argument: json!({"pane":"history", "id":commit.oid}) }, ""));
    let panel = opened.surface.unwrap().panel.unwrap();
    assert_eq!(panel.focus.as_deref(), Some("history-summary"), "loading must focus a visible pane so Escape remains available");
    let wire = serde_json::to_value(&panel.layout).unwrap();
    let outer = &wire["children"][1]["node"];
    assert_eq!(outer["type"], "frame", "opening a commit must retain the enclosing history window, including while loading");
    assert_eq!(outer["title"], "提交历史");
    assert_eq!(outer["child"]["children"][0]["node"]["id"], "history-summary");
    assert_eq!(outer["child"]["children"][1]["node"]["type"], "inline");
    assert!(state.message.is_empty(), "detail loading must not reserve a status row");
    let summary = panel.panes.iter().find(|pane| pane.id == "history-summary").unwrap();
    let summary = serde_json::to_value(&summary.content).unwrap();
    assert_eq!(summary["header"].as_array().unwrap().len(), 4);
    assert_eq!(summary["rows"][0]["columns"][0]["text"], commit.subject);
    assert_eq!(summary["rows"][0]["columns"][1]["text"], commit.references);
    assert_eq!(summary["rows"][0]["columns"][2]["text"], commit.author);
    assert_eq!(summary["rows"][0]["columns"][3]["text"], commit.time);
    let detail = CommitDetail { commit, parent: 0,
        files: vec![ChangedFile { path: "src/file.rs".into(), status: "M".into() }] };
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
    let details = &layout["children"][1]["node"]["child"]["children"][1]["node"];
    assert_eq!(details["type"], "split");
    assert_eq!(details["axis"], "horizontal");
    assert!(!panel.panes.iter().any(|pane| pane.id == "operation-status"));
    let collapsed = state.handle(input(PluginEvent::Ui { action:"escape".into(), argument:json!({"focus":"files"}) }, ""));
    let panel = collapsed.surface.unwrap().panel.unwrap();
    assert_eq!(panel.focus.as_deref(), Some("history"));
    assert!(!panel.closed);
    let history = panel.panes.iter().find(|pane| pane.id == "history").unwrap();
    assert!(matches!(&history.content, Content::List { selected: Some(id), .. } if id == "chosen"));
    assert!(!panel.panes.iter().any(|pane| pane.id == "history-summary"));
}
