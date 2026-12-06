//! Cross-feature navigation and passive-feedback regressions at the guest input contract.
use super::*;

/// Identity limits are explained once after accepting a file query, not on every appended page.
#[test]
fn file_history_explains_identity_boundaries_without_repeating_on_pagination() {
    let query=HistoryQuery::References{references:vec!["main".into()],filters:HistoryFilters{
        paths:vec!["copied 中文.txt".into()],follow_renames:true,..Default::default()}};
    let mut state=State{snapshot:Some(snapshot()),opened:true,..Default::default()};
    let operation=state.request_query(query.clone()).unwrap();
    let reply=|commits|Reply::QueryHistory{history_snapshot:HistorySnapshot{repository:"/repo".into(),roots:vec!["a".repeat(40)],query:query.clone()},
        commits,more:true,projection:Default::default(),boundaries:vec![],file_paths:Default::default()};
    let birth=Commit{oid:"a".repeat(40),subject:"file birth".into(),message:String::new(),author:String::new(),time:String::new(),references:String::new(),parents:vec![]};
    deliver(&mut state,&operation,reply(vec![birth]),None);
    assert!(state.message.contains("复制")&&state.message.contains("同名重建"));
    state.message.clear();
    deliver(&mut state,&json!({"skip":100}),reply(vec![]),None);
    assert!(state.message.is_empty(),"pagination must not repeat the identity explanation");
}

/// The passive boundary explanation uses the current UI language without changing notice identity.
#[test]
fn file_identity_notice_is_localized_without_changing_its_delivery_id() {
    for (language, expected) in [(nanobug_plugin_sdk::canvas::Language::English,"copies"),(nanobug_plugin_sdk::canvas::Language::SimplifiedChinese,"复制")] {
        let mut panel=panel::Panel{notice:Some(panel::Notice{id:23,message:"文件历史仅沿 Git 已识别的改名追踪；新增、复制和同名重建视为独立起点。".into()}),..Default::default()};
        localization::panel(&mut panel,language);
        let notice=panel.notice.unwrap();assert_eq!(notice.id,23);assert!(notice.message.contains(expected));
    }
}

#[test]
fn restored_navigation_pushes_a_new_origin_before_the_next_deep_jump() {
    let mut state=State{opened:true,page:Page::History,history_ref:"main".into(),..Default::default()};
    state.selected.insert("history".into(),"a".repeat(40));
    assert!(state.ensure_window_origin());state.park_range();
    let saved=serde_json::to_value(&state.range).unwrap();
    state.range=serde_json::from_value(saved).unwrap();
    state.selected.insert("history".into(),"b".repeat(40));
    assert!(state.ensure_window_origin());state.park_range();
    state.selected.insert("history".into(),"c".repeat(40));
    state.return_range();state.restore_range();
    assert_eq!(state.selected.get("history"),Some(&"b".repeat(40)));
    state.return_range();state.restore_range();
    assert_eq!(state.selected.get("history"),Some(&"a".repeat(40)));
}

#[test]
fn blame_labels_are_byte_bounded_and_rebind_only_the_exact_document() {
    let mut state=State{snapshot:Some(snapshot()),..Default::default()};
    let mut event=input(PluginEvent::Open,"");
    event.document=Some(nanobug_plugin_sdk::DocumentSnapshot{path:Some("C:/repos/project/a.rs".into()),opening:1,revision:2,text:"same\n".into()});
    let context=json!({"context":{"paths":["C:/repos/project/a.rs"],"document":{"opening":1,"revision":2}}});
    assert!(state.toggle_blame(&context,&event,false).is_some());
    let data=crate::protocol::BlameData{revision:"a".repeat(40),path:"a.rs".into(),text:"same\n".into(),traced:false,focus_line:0,
        rows:vec![crate::protocol::BlameRow{oid:Some("a".repeat(40)),author:"中文🙂".repeat(30),date:"2026-12-07".into(),path:"a.rs".into(),original:0,uncommitted:false}]};
    let operation=state.receive_blame(data).unwrap();
    let label=operation["annotations"]["rows"][0].as_str().unwrap();assert!(label.len()<=256&&label.ends_with('…'));
    let toggled=state.toggle_blame(&context,&event,false).unwrap();assert_eq!(toggled["kind"],"annotate_document");assert_eq!(toggled["annotations"]["rows"],json!([]));
    state.blame.as_mut().unwrap().enabled=true;state.blame.as_mut().unwrap().needs_rebind=true;
    let mut nested=event.document.clone().unwrap();nested.path=Some("C:/repos/project/sub/a.rs".into());nested.opening=99;
    event.open_documents.push(event.document.take().unwrap());event.document=Some(nested);
    state.validate_blame_source(&event);assert_eq!(state.blame.as_ref().unwrap().guard,Some((1,2)));
    state.blame.as_mut().unwrap().needs_rebind=true;event.open_documents.clear();state.validate_blame_source(&event);
    assert!(!state.blame.as_ref().unwrap().enabled);
}

#[test]
fn local_compare_returns_to_real_merge_path_not_encoded_row_id() {
    let commit=Commit{oid:"a".repeat(40),subject:String::new(),message:String::new(),author:String::new(),time:String::new(),references:String::new(),parents:vec!["b".repeat(40),"c".repeat(40)]};
    let detail=CommitDetail{commit,parent:1,files:vec![ChangedFile{old_path:None,path:"src/b.rs".into(),status:"M".into()}]};
    let mut state=State{page:Page::Detail,detail:Some(detail.clone()),..Default::default()};state.cache_parent_group(&detail);
    state.selected.insert("files".into(),"history-file:1:src/b.rs".into());state.start_local_compare("a".repeat(40));
    let request=state.return_local_compare().unwrap();assert_eq!(request["path"],"src/b.rs");assert_eq!(request["parent"],1);
}

#[test]
fn folded_history_pages_from_visible_frontier_and_reveals_footer_activation() {
    let commits:Vec<_>=(1..30).map(|i|Commit{oid:format!("{i:040x}"),subject:format!("row {i}"),message:String::new(),author:String::new(),time:String::new(),references:String::new(),parents:vec![format!("{:040x}",i+1)]}).collect();
    let mut state=State{opened:true,page:Page::History,history_ref:"main".into(),..Default::default()};
    deliver(&mut state,&json!({"skip":0}),Reply::History{commits,more:true},None);
    state.linear_folds.enabled=true;state.rebuild_linear();
    let (loaded,last)=state.history_display_frontier();assert!(loaded<state.history.len());let last=last.unwrap().to_owned();
    let request=state.action("history-reach-end",&json!({"pane":"history","loaded":loaded,"last_id":last})).unwrap();assert_eq!(request["skip"],29);
    let target=state.history[2].oid.clone();assert!(!state.history_row_visible(&target));
    state.action("open-commit",&json!({"pane":"history-next","id":target}));
    assert!(state.history_row_visible(&target));state.return_to_history();assert_eq!(state.selected.get("history"),Some(&target));
}

#[test]
fn closed_panel_delivers_editor_blame_failure_as_a_passive_notice() {
    let mut state=State::default();
    let mut event=input(PluginEvent::Command{id:"blame".into(),argument:json!({"context":{"paths":["file.rs"],"document":{"opening":1,"revision":2}}})},"");
    event.document=Some(nanobug_plugin_sdk::DocumentSnapshot{path:Some("file.rs".into()),opening:1,revision:2,text:"x".repeat(100*1024)});
    let result=state.handle(event);assert!(result.services.is_empty());
    let panel=result.surface.unwrap().panel.unwrap();assert!(panel.closed);assert!(panel.notice.is_some());
}

#[test]
fn visible_hash_location_preserves_query_and_selects_the_requested_oid() {
    let commit=Commit{oid:"a".repeat(40),subject:"subject".into(),message:String::new(),author:String::new(),time:String::new(),references:String::new(),parents:vec![]};
    let mut state=State{opened:true,page:Page::History,history:vec![commit.clone()],..State::default()};state.index_history();
    let query=HistorySnapshot{repository:"/repo".into(),roots:vec![commit.oid.clone()],query:HistoryQuery::All{filters:HistoryFilters{message:"body".into(),..Default::default()}}};state.history_query=Some(query.clone());
    assert!(state.receive_location(vec![HistoryTarget{oid:commit.oid.clone(),label:"hash".into(),..Default::default()}],true).is_none());
    assert_eq!(state.history_query,Some(query));assert_eq!(state.selected.get("history"),Some(&commit.oid));
}

#[test]
fn cross_page_parent_navigation_captures_origin_before_loading_the_target() {
    let commit=Commit{oid:"a".repeat(40),subject:"subject".into(),message:String::new(),author:String::new(),time:String::new(),references:String::new(),parents:vec!["b".repeat(40)]};
    let mut state=State{opened:true,page:Page::Detail,history:vec![commit.clone()],history_more:true,history_ref:"refs/heads/main".into(),detail:Some(CommitDetail{commit:commit.clone(),parent:0,files:vec![]}),..State::default()};
    state.index_history();state.selected.insert("history".into(),commit.oid.clone());state.focus("files");
    state.history_query=Some(HistorySnapshot{repository:"/repo".into(),roots:vec![commit.oid.clone()],query:HistoryQuery::All{filters:HistoryFilters::default()}});
    assert_eq!(state.navigate_commit("b".repeat(40)).unwrap()["kind"],"locate_history");
    assert!(state.range.is_some());assert!(state.page==Page::History);
    let next=state.receive_location(vec![HistoryTarget{oid:"b".repeat(40),label:"parent".into(),..Default::default()}],true).unwrap();
    assert_eq!(next["kind"],"query_history");assert_eq!(next["skip"],1);assert!(state.query_anchor_validated);
}
