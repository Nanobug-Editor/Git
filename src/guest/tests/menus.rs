//! Menus exercise the guest event/publication seam with immutable repository targets.
use super::*;

fn state() -> State {
    let mut repository = snapshot();
    repository.references = vec![
        Reference { name: "refs/heads/main".into(), display: "main".into(), kind: ReferenceKind::Local,
            oid: "a".repeat(40), upstream: Some("refs/remotes/origin/main".into()), current: true },
        Reference { name: "refs/heads/topic".into(), display: "topic".into(), kind: ReferenceKind::Local,
            oid: "b".repeat(40), upstream: None, current: false },
        Reference { name: "refs/remotes/origin/main".into(), display: "origin/main".into(), kind: ReferenceKind::Remote,
            oid: "a".repeat(40), upstream: None, current: true },
        Reference { name: "refs/tags/v1".into(), display: "v1".into(), kind: ReferenceKind::Tag,
            oid: "c".repeat(40), upstream: None, current: false },
    ];
    let mut state = State { opened: true, ..Default::default() };
    state.update_snapshot(repository);
    state
}

#[test]
fn menu_eligibility_uses_strict_wire_and_keeps_invocation_target() {
    let mut state=state();
    let commit=Commit {oid:"a".repeat(40),subject:"commit".into(),message:String::new(),author:String::new(),time:String::new(),references:String::new(),parents:vec![]};
    state.receive_history(&json!({"skip":0}),vec![commit.clone()],false);
    let output=state.handle(input(PluginEvent::Ui{action:"menu".into(),argument:json!({"pane":"history","id":commit.oid})},""));
    let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) =&output.services[0].operation else {panic!("eligibility request")};
    let request:Request=serde_json::from_str(stdin).expect("host metadata must not reach strict helper protocol");
    assert!(matches!(request.operation,Operation::MenuEligibility{..}));
    let before=state.context_menu.clone().unwrap();
    state.receive_menu_eligibility(before.id,BTreeMap::new());
    let after=state.context_menu.as_ref().unwrap();
    assert_eq!(after.target,before.target);
    assert_eq!(after.id,before.id);
    assert!(after.tree.levels["root"].items.iter().any(|entry|entry.id=="root:edit-message" && entry.enabled));
}

/// Ref-specific availability updates root and nested targets without retargeting the invocation.
#[test]
fn branch_menu_guards_root_and_upstream_before_enabling_delete() {
    let mut state=state();
    let output=state.handle(input(PluginEvent::Ui{action:"menu".into(),argument:json!({"pane":"local","id":"refs/heads/main"})},""));
    let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) =&output.services[0].operation else{panic!()};
    let request:Request=serde_json::from_str(stdin).unwrap();
    let Operation::MenuEligibility{references,..}=request.operation else{panic!()};
    assert!(references.contains(&"refs/heads/main".into())&&references.contains(&"refs/remotes/origin/main".into()));
    let before=state.context_menu.clone().unwrap();
    assert!(!before.tree.levels["root:upstream"].items.iter().find(|entry|entry.id.ends_with(":delete")).unwrap().enabled);
    state.receive_menu_eligibility(before.id,BTreeMap::from([
        ("delete:refs/remotes/origin/main".into(),"protected remote".into()),
        ("rename:refs/heads/main".into(),"protected local".into()),
    ]));
    let after=state.context_menu.as_ref().unwrap();
    assert_eq!(after.target,before.target);
    let remote=after.tree.levels["root:upstream"].items.iter().find(|entry|entry.id.ends_with(":delete")).unwrap();
    assert_eq!(remote.disabled_reason.as_deref(),Some("protected remote"));
    assert!(!remote.enabled);
    let local=after.tree.levels["root"].items.iter().find(|entry|entry.id=="root:rename").unwrap();
    assert_eq!(local.disabled_reason.as_deref(),Some("protected local"));
}

#[test]
fn rewritten_commit_selection_is_restored_beyond_the_first_page() {
    let mut state=state();
    let commit=|index:usize| Commit{oid:format!("{index:040x}"),subject:index.to_string(),message:String::new(),author:String::new(),time:String::new(),references:String::new(),parents:vec![]};
    state.page=Page::History;
    state.focus("history");
    let old=commit(9999).oid;
    state.selected.insert("history".into(),old.clone());
    let mut snapshot=snapshot();snapshot.head=Some(commit(0).oid);
    let target=commit(150).oid;
    let operation=deliver(&mut state,&json!({"kind":"rewrite"}),Reply::Updated{snapshot,message:String::new(),commit:None,recovery_required:false,rewritten:BTreeMap::from([(old,target.clone())])},None).unwrap();
    assert_eq!(operation["kind"],"history_delta");
    let commits=(0..100).map(commit).collect::<Vec<_>>();
    let entries=commits.iter().map(|c|HistoryEntry{oid:c.oid.clone(),parents:vec![],references:String::new()}).collect();
    let next=deliver(&mut state,&operation,Reply::HistoryDelta{entries,commits,more:true},None).unwrap();
    assert_eq!(next["skip"],100);
    assert!(deliver(&mut state,&next,Reply::History{commits:(100..200).map(commit).collect(),more:true},None).is_none());
    assert_eq!(state.selected["history"],target);
    assert!(state.rewritten_selection.is_none());
}

#[test]
fn reference_form_keeps_menu_oid_and_cancel_never_runs_helper() {
    let mut state=state();
    state.handle(input(PluginEvent::Ui{action:"menu".into(),argument:json!({"pane":"local","id":"refs/heads/topic"})},""));
    let menu=state.panel().context_menu.unwrap();
    let entry=menu.tree.levels["root"].items.iter().find(|entry|entry.id=="root:create-branch").unwrap();
    let panel::MenuKind::Action{action,argument:payload}=&entry.kind else{panic!()};
    state.handle(input(PluginEvent::Ui{action:action.clone(),argument:json!({"menu_instance":menu.id,"menu_target":menu.target,"menu_entry":entry.id,"menu_payload":payload})},""));
    assert_eq!(state.prompt.as_ref().unwrap().operation["start"],"b".repeat(40));
    state.handle(input(PluginEvent::Ui{action:"prompt-toggle".into(),argument:json!({"field":"checkout"})},""));
    assert_eq!(state.prompt.as_ref().unwrap().operation["checkout"],false);
    let output=state.handle(input(PluginEvent::Ui{action:"prompt-cancel".into(),argument:json!({})},""));
    assert!(output.services.is_empty()); assert!(state.prompt.is_none());
}

#[test]
fn comparison_keeps_rows_until_data_then_restores_paged_origin() {
    let mut state=state();
    let original=Commit{oid:"a".repeat(40),subject:"origin".into(),message:String::new(),author:"author".into(),time:String::new(),references:String::new(),parents:vec![]};
    state.history_ref="refs/heads/main".into();
    state.receive_history(&json!({"skip":0}),vec![original.clone()],false);
    state.selected.insert("history".into(),original.oid.clone());
    state.compare_range("a".repeat(40),"b".repeat(40),"main".into(),"topic".into());
    assert_eq!(state.history[0].oid,original.oid);
    let mut selected=original.clone();selected.oid="b".repeat(40);
    state.receive_history_delta(vec![HistoryEntry{oid:selected.oid.clone(),references:String::new(),parents:vec![]}],vec![selected],false);
    assert_eq!(state.history_tip.as_deref(),Some(state.history_ref.as_str()));
    assert!(state.panel().validate().is_ok());
    state.handle(input(PluginEvent::Ui{action:"range-swap".into(),argument:Value::Null},""));
    assert_eq!(state.history[0].oid,"b".repeat(40));
    state.handle(input(PluginEvent::Ui{action:"escape".into(),argument:Value::Null},""));
    state.receive_snapshot(snapshot());
    assert_eq!(state.history_ref,"refs/heads/main");
    assert_eq!(state.history[0].oid,original.oid);
    assert_eq!(state.selected["history"],original.oid);
}

#[test]
fn complete_revision_tree_opens_children_lazily_and_keeps_snapshot_read_only() {
    let mut state=state();let revision="a".repeat(40);
    state.browse_revision(revision.clone());
    state.receive_tree(&revision,String::new(),vec![TreeEntry{path:"dir".into(),kind:"tree".into(),mode:"040000".into(),oid:"b".repeat(40)}],false,0);
    assert!(state.revision_action("revision-select","dir").is_none());
    assert_eq!(state.revision_action("revision-open","dir").unwrap()["path"],"dir");
    state.receive_tree(&revision,"dir".into(),vec![TreeEntry{path:"dir/a.rs".into(),kind:"blob".into(),mode:"100644".into(),oid:"c".repeat(40)}],false,0);
    assert_eq!(state.revision_action("revision-select","dir/a.rs").unwrap()["kind"],"revision_blob");
    deliver(&mut state,&json!({}),Reply::RevisionBlob{revision,path:"dir/a.rs".into(),mode:"100644".into(),text:"fn snapshot() {}".into(),binary:None},None);
    let panel=state.panel();panel.validate().unwrap();
    let Content::Text{document}=&panel.panes.iter().find(|pane|pane.id=="revision-preview").unwrap().content else{panic!()};
    assert!(document.read_only);assert_eq!(document.path.as_deref(),Some("dir/a.rs"));
    state.revision_action("revision-open","dir/a.rs");assert_eq!(state.focus,"revision-preview");
    state.handle(input(PluginEvent::Ui{action:"escape".into(),argument:Value::Null},""));assert_eq!(state.focus,"revision-tree");
}

#[test]
fn menu_classification_uses_checkout_identity_not_selection_or_tracking_marker() {
    let mut state = state();
    for (pane, row, class) in [("local", "refs/heads/main", "current"),
        ("local", "refs/heads/topic", "local"), ("remote", "refs/remotes/origin/main", "remote"),
        ("tags", "refs/tags/v1", "tag")] {
        let output = state.handle(input(PluginEvent::Ui { action: "menu".into(),
            argument: json!({"pane":pane,"id":row}) }, ""));
        let panel = output.surface.unwrap().panel.unwrap();
        let menu = panel.context_menu.expect("Git must publish a fixed-target menu");
        assert_eq!(menu.target["class"], class);
        assert_eq!(menu.target["reference"]["name"], row);
        menu.validate().unwrap();
    }
    state.snapshot.as_mut().unwrap().branch = None;
    state.handle(input(PluginEvent::Ui { action: "menu".into(), argument: json!({"pane":"local","id":"refs/heads/main"}) }, ""));
    assert_eq!(state.panel().context_menu.unwrap().target["class"], "local");
    state.handle(input(PluginEvent::Ui { action: "menu".into(), argument: json!({"pane":"remote","id":"dir:origin"}) }, ""));
    assert!(state.panel().context_menu.is_none(), "directory is not a branch");
}

#[test]
fn menu_pointer_and_caret_capture_same_target_without_copying_text() {
    let mut state = state();
    state.draft = "large draft".repeat(10000);
    state.handle(input(PluginEvent::Ui { action: "menu".into(), argument: json!({"pane":"local","id":"refs/heads/topic"}) }, ""));
    let first = state.panel().context_menu.unwrap();
    let output = state.handle(input(PluginEvent::Ui { action: "menu".into(), argument: json!({
        "pane":"local","id":"refs/heads/topic", "menu_anchor":{"type":"pointer","column":42,"row":17}}) }, ""));
    assert!(output.services.iter().all(|service|matches!(&service.operation,Service::RunToolInput{stdin,..}
        if serde_json::from_str::<Request>(stdin).is_ok_and(|request|matches!(request.operation,Operation::MenuEligibility{..})))));
    let second = state.panel().context_menu.unwrap();
    assert_ne!(first.id, second.id);
    assert_eq!(first.target, second.target);
    assert!(serde_json::to_vec(&second).unwrap().len() < 20_000);
    assert!(matches!(second.anchor, panel::MenuAnchor::Pointer { column: 42, row: 17 }));
}

#[test]
fn fixed_menu_survives_repaint_and_rejects_replaced_reference_or_replayed_action() {
    let mut state=state();
    state.handle(input(PluginEvent::Ui{action:"menu".into(),argument:json!({"pane":"local","id":"refs/heads/topic"})},""));
    let menu=state.panel().context_menu.unwrap();
    let entry=menu.tree.levels["root"].items.iter().find(|entry|entry.id=="root:checkout").unwrap();
    let panel::MenuKind::Action{action,argument:payload}=&entry.kind else{panic!()};
    let argument=json!({"menu_instance":menu.id,"menu_target":menu.target,"menu_entry":entry.id,"menu_payload":payload});
    state.handle(input(PluginEvent::Ui{action:"select".into(),argument:json!({"pane":"local","id":"refs/heads/main"})},""));
    assert_eq!(state.panel().context_menu.unwrap().target,menu.target,"cursor does not retarget menu");
    let output=state.handle(input(PluginEvent::Ui{action:action.clone(),argument:argument.clone()},""));
    let Service::RunRepositoryTool{stdin,..}=&output.services[0].operation else{panic!("checkout must pass host save barrier")};
    let request:Request=serde_json::from_str(stdin).unwrap();
    let Operation::ExecutePlan{plan}=request.operation else {panic!("typed operation plan")};
    assert!(matches!(plan.operation,Operation::Checkout{branch} if branch=="topic"));
    assert_eq!(plan.expected.target.unwrap().reference.unwrap().name,"refs/heads/topic");
    let duplicate=state.handle(input(PluginEvent::Ui{action:action.clone(),argument},""));
    assert!(duplicate.services.is_empty(),"one invocation cannot execute twice");
    state.pending.clear();
    state.handle(input(PluginEvent::Ui{action:"menu".into(),argument:json!({"pane":"local","id":"refs/heads/topic"})},""));
    let menu=state.panel().context_menu.unwrap();
    let entry=menu.tree.levels["root"].items.iter().find(|entry|entry.id=="root:checkout").unwrap();
    let panel::MenuKind::Action{action,argument:payload}=&entry.kind else{panic!()};
    state.snapshot.as_mut().unwrap().references.retain(|reference|reference.name!="refs/heads/topic");
    let output=state.handle(input(PluginEvent::Ui{action:action.clone(),argument:json!({
        "menu_instance":menu.id,"menu_target":menu.target,"menu_entry":entry.id,"menu_payload":payload})},""));
    assert!(output.services.is_empty());
    assert!(state.notice.as_ref().is_some_and(|notice|notice.message.contains("菜单目标")));
}
