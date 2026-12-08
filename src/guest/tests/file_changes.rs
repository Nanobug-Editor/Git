use super::*;

/// Git's loose/packed object refreshes cannot repeatedly re-run a failed clean filter.
#[test]
fn object_only_notifications_do_not_restart_preview_but_refs_still_refresh() {
    use nanobug_plugin_sdk::files::{Batch,Change,Kind};
    let mut state=State{opened:true,..Default::default()};
    state.update_snapshot(snapshot());
    for path in [".git/objects/aa/blob",".git/objects/pack/pack-example.pack",r".git\objects\aa\blob",r".git\objects\pack\example.pack"] {
        let output=state.handle(input(PluginEvent::FilesChanged{batch:Batch{sequence:1,rescan:false,
            changes:vec![Change{path:path.into(),kind:Kind::Changed}]}},""));
        assert!(output.services.is_empty());
        assert!(!state.disk_refresh);
    }
    let output=state.handle(input(PluginEvent::FilesChanged{batch:Batch{sequence:2,rescan:false,
        changes:vec![Change{path:".git/refs/heads/main".into(),kind:Kind::Changed}]}},""));
    assert!(output.services.is_empty(), "file notifications have no native-tool authority");
    assert!(state.disk_refresh);
}

/// An observed live snapshot lets section entry read one file, while invalidated/restored data is refreshed.
#[test]
fn working_entry_reuses_only_a_live_observed_snapshot() {
    for (cached, invalidated, expected) in [(false, false, "diff"), (true, false, "work_preview"), (false, true, "work_preview")] {
        let mut state = State { opened:true, ..Default::default() };
        let mut snapshot = snapshot();
        snapshot.files = vec![PendingFile { path:"src/a.rs".into(), source:DiffSource::Unstaged,
            status:"M".into(), version:"v".into() }];
        state.update_snapshot(snapshot);
        state.cached_mutable = cached;
        state.disk_refresh = invalidated;
        let mut entry = input(PluginEvent::Ui { action:"section".into(), argument:json!({"section":"commit"}) }, "draft");
        entry.file_changes_contract = Some(nanobug_plugin_sdk::files::CONTRACT.into());
        let output = state.handle(entry);
        let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) = &output.services[0].operation else { panic!("Git read"); };
        let request: Value = serde_json::from_str(stdin).unwrap();
        assert_eq!(request["operation"]["kind"], expected);
        assert_eq!(state.focus, "work-files");
    }
}

#[test]
fn disk_invalidations_only_requery_and_keep_drafts_and_focus() {
    let mut state = State { opened: true, ..Default::default() };
    let mut next = input(PluginEvent::FilesChanged { batch: nanobug_plugin_sdk::files::Batch { sequence: 1, rescan: true, changes: vec![] } }, "unsaved commit message");
    next.file_changes_contract = Some(nanobug_plugin_sdk::files::CONTRACT.into());
    let focus = state.focus_revision;
    let output = state.handle(next);
    assert!(output.services.is_empty(), "passive invalidation only marks the snapshot dirty");
    assert!(state.disk_refresh);
    assert_eq!(output.file_subscriptions.as_ref().unwrap().len(), 1);
    let output = state.handle(input(PluginEvent::Ui { action:"select".into(), argument:json!({"pane":"local","id":"refs/heads/main"}) }, "unsaved commit message"));
    assert_eq!(output.services.len(), 1, "the next gesture coalesces the repository query");
    let (Service::RunToolInput { stdin, .. } | Service::CaptureComparison { stdin, .. }) = &output.services[0].operation else { panic!("repository query"); };
    let request: Value = serde_json::from_str(stdin).unwrap();
    assert!(!work::is_write(&request["operation"]));
    assert!(output.draft_edit.is_none());
    assert_eq!(state.draft, "unsaved commit message");
    assert_eq!(state.focus_revision, focus);
    let legacy = state.handle(input(PluginEvent::Layout, "draft"));
    assert!(legacy.file_subscriptions.is_none());
}

/// A denied or unrelated callback cannot turn retained disk invalidation into a tool loop.
#[test]
fn rejected_and_unknown_callbacks_keep_invalidation_for_the_next_gesture() {
    let mut state = State { opened: true, ..Default::default() };
    let output = state.handle(input(PluginEvent::Ui { action:"refresh".into(), argument:Value::Null }, "draft"));
    let token = output.services[0].token;
    state.disk_refresh = true;
    for (token, value) in [(token, Err("native tool authority expired".into())),
        (token + 100, Ok(json!({"code":0,"stdout":"","stderr":""})))]
    {
        let output = state.handle(input(PluginEvent::ServiceResult {
            result: nanobug_plugin_sdk::ServiceResult { token, value }
        }, "draft"));
        assert!(output.services.is_empty());
        assert!(state.pending.is_empty());
        assert!(state.disk_refresh);
    }
    let layout = state.handle(input(PluginEvent::Layout, "draft"));
    assert!(layout.services.is_empty());
    assert!(state.disk_refresh);
}

/// Continuous file writes must not consume an entire service chain while the user is idle.
#[test]
fn successful_refresh_keeps_later_invalidations_for_the_next_gesture() {
    let mut state = State { opened: true, page: Page::History, ..Default::default() };
    state.update_snapshot(snapshot());
    for sequence in 1..=24 {
        let output = state.handle(input(PluginEvent::Ui { action: "refresh".into(), argument: Value::Null }, "draft"));
        assert_eq!(output.services.len(), 1, "a gesture refreshes the latest state");
        let token = output.services[0].token;
        let changed = state.handle(input(PluginEvent::FilesChanged { batch: nanobug_plugin_sdk::files::Batch {
            sequence, rescan: false, changes: vec![nanobug_plugin_sdk::files::Change {
                path: "build.log".into(), kind: nanobug_plugin_sdk::files::Kind::Changed,
            }],
        } }, "draft"));
        assert!(changed.services.is_empty());
        let completed = state.handle(input(PluginEvent::ServiceResult { result: nanobug_plugin_sdk::ServiceResult {
            token, value: Ok(json!({"code": 0, "truncated": false, "stderr": "",
                "stdout": serde_json::to_string(&Response { result: Ok(Reply::Snapshot { snapshot: snapshot() }) }).unwrap()})),
        } }, "draft"));
        assert!(completed.services.is_empty(), "successful reads cannot repeatedly renew file refreshes");
        assert!(state.disk_refresh, "changes arriving during the read remain pending");
        assert!(state.pending.is_empty());
        assert!(state.handle(input(PluginEvent::Layout, "draft")).services.is_empty());
    }
    let next = state.handle(input(PluginEvent::Ui { action: "select".into(), argument: json!({"pane":"local","id":"refs/heads/main"}) }, "draft"));
    assert_eq!(next.services.len(), 1, "the next gesture coalesces pending notifications");
    assert!(!state.disk_refresh);
    assert_eq!(state.draft, "draft");
}
