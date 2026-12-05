use super::*;

#[test]
fn disk_invalidations_only_requery_and_keep_drafts_and_focus() {
    let mut state = State { opened: true, ..Default::default() };
    let mut next = input(PluginEvent::FilesChanged { batch: nanobug_plugin_sdk::files::Batch { sequence: 1, rescan: true, changes: vec![] } }, "unsaved commit message");
    next.file_changes_contract = Some(nanobug_plugin_sdk::files::CONTRACT.into());
    let focus = state.focus_revision;
    let output = state.handle(next);
    assert_eq!(output.services.len(), 1, "disk invalidation reuses the repository query");
    let Service::RunToolInput { stdin, .. } = &output.services[0].operation else { panic!("repository query"); };
    let request: Value = serde_json::from_str(stdin).unwrap();
    assert!(!work::is_write(&request["operation"]));
    assert!(output.draft_edit.is_none());
    assert_eq!(state.draft, "unsaved commit message");
    assert_eq!(state.focus_revision, focus);
    assert_eq!(output.file_subscriptions.as_ref().unwrap().len(), 1);
    let legacy = state.handle(input(PluginEvent::Layout, "draft"));
    assert!(legacy.file_subscriptions.is_none());
}
