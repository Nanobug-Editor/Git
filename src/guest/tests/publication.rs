//! Actual Git business actions publish sparse UI transactions across the public model boundary.
use super::*;
use nanobug_plugin_sdk::ui::*;
use nanobug_plugin_sdk::panel::Content;
use nanobug_ui_model::{OwnerContext, SceneStore, panel::NativeResourceAdapter};
use nanobug_plugin_sdk::panel;

fn granted(event: PluginEvent, handle: SurfaceHandle) -> Input {
    let mut value = input(event, "commit description");
    value.ui = Some(Grant { contract:CONTRACT.into(), session:42, surfaces:vec![handle], guards:vec![] });
    value
}

/// Drive host receipts and finite UI slices without another key being needed to refresh marks.
fn settle(state: &mut State, store: &mut SceneStore, handle: SurfaceHandle, output: Output) {
    let mut outputs = std::collections::VecDeque::from([output]);
    let mut turns = 0;
    while let Some(output) = outputs.pop_front() {
        turns += 1;
        assert!(turns < 2048, "checkbox update did not settle");
        assert!(output.message.is_empty(), "{}", output.message);
        assert!(output.services.is_empty());
        if let Some(publication) = output.ui {
            if state.opened && state.page == Page::Work {
                assert!(publication.transaction.resources.is_empty(), "checks must retain the row baseline");
            }
            let receipt = store.apply(OwnerContext::new(42, 1), &publication.transaction);
            assert!(matches!(receipt, UiReceipt::Accepted { .. }), "{receipt:?}");
            outputs.push_back(state.handle(granted(PluginEvent::UiPublication { notice:Notice::Receipt { receipt } }, handle)));
        }
        if output.ui_maintenance && outputs.is_empty() {
            outputs.push_back(state.handle(granted(PluginEvent::UiPublication { notice:Notice::Maintenance }, handle)));
        }
    }
}

#[test]
fn pending_directory_checks_keep_toggle_order_and_never_reopen_on_close() {
    let mut snapshot = snapshot();
    snapshot.files = (0..160).map(|index| PendingFile { path:format!("src/nested/file{index:04}.rs"),
        status:"M".into(), source:DiffSource::Unstaged, version:"v1".into() }).collect();
    let mut state = State { opened:true, page:Page::Work, section:"commit".into(), commit_expanded:true, ..Default::default() };
    state.update_snapshot(snapshot);
    let owner = OwnerContext::new(42, 1);
    let mut store = SceneStore::default();
    let handle = store.open(owner, 1).unwrap();
    let initial = state.handle(granted(PluginEvent::Open, handle));
    let receipt = store.apply(owner, &initial.ui.unwrap().transaction);
    state.handle(granted(PluginEvent::UiPublication { notice:Notice::Receipt { receipt } }, handle));
    let check = || PluginEvent::Ui { action:"check-file".into(), argument:json!({"pane":"work-files","id":"group:unstaged"}) };
    let first = state.handle(granted(check(), handle));
    let receipt = store.apply(owner, &first.ui.unwrap().transaction);
    state.handle(granted(PluginEvent::UiPublication { notice:Notice::Receipt { receipt } }, handle));
    assert!(state.selection_jobs.pending());
    let panel = state.panel();
    let Content::Buttons { items } = &panel.panes.iter().find(|pane| pane.id == "commit-buttons").unwrap().content else { panic!() };
    assert!(items.iter().all(|button| button.disabled), "partial batch must not become a partial commit");
    let commit = state.handle(granted(PluginEvent::Ui { action:"commit".into(), argument:json!({"pane":"commit"}) }, handle));
    assert!(commit.services.is_empty());
    if let Some(publication) = commit.ui {
        let receipt = store.apply(owner, &publication.transaction);
        state.handle(granted(PluginEvent::UiPublication { notice:Notice::Receipt { receipt } }, handle));
    }
    let second = state.handle(granted(check(), handle));
    if let Some(publication) = second.ui {
        let receipt = store.apply(owner, &publication.transaction);
        state.handle(granted(PluginEvent::UiPublication { notice:Notice::Receipt { receipt } }, handle));
    }
    let closed = state.handle(granted(PluginEvent::Ui { action:"close".into(), argument:json!({"pane":"work-files"}) }, handle));
    settle(&mut state, &mut store, handle, closed);
    assert!(!state.opened);
    assert!(!state.selection_jobs.pending());
    assert!(state.selections.is_empty(), "two ordered toggles must cancel, even when q intervenes");
}

#[test]
fn git_state_patches_bound_single_file_work_and_toggle_folded_directories() {
    for count in [100, 2800, 10_000] {
        for depth in [1, 8, 32] {
            let prefix = (0..depth).map(|n| format!("d{n}/")).collect::<String>();
            let mut snapshot = snapshot();
            snapshot.files = (0..count).map(|index| PendingFile { path:format!("{prefix}file{index:05}.rs"), status:"M".into(), source:DiffSource::Unstaged, version:"v1".into() }).collect();
            let mut state = State { opened:true, page:Page::Work, section:"commit".into(), commit_expanded:true, ..Default::default() };
            state.update_snapshot(snapshot);
            let owner = OwnerContext::new(42, 1);
            let mut store = SceneStore::default();
            let handle = store.open(owner, 1).unwrap();
            let mut adapter = NativeResourceAdapter::default();
            let output = state.handle(granted(PluginEvent::Open, handle));
            assert!(output.surface.is_none());
            assert!(output.message.is_empty(), "{}", output.message);
            let transaction = output.ui.unwrap().transaction;
            let receipt = store.apply_checked(owner, &transaction, &[], |scenes| { adapter.prepare(&scenes[&handle]).map(|_| ()) });
            assert!(matches!(receipt, UiReceipt::Accepted { .. }), "{receipt:?}");
            assert!(state.handle(granted(PluginEvent::UiPublication { notice:Notice::Receipt { receipt } }, handle)).ui.is_none());
            let path = format!("unstaged:{prefix}file00000.rs");
            for step in 0..6 {
                let begin = std::time::Instant::now();
                let output = state.handle(granted(PluginEvent::Ui { action:"check-file".into(), argument:json!({"pane":"work-files","id":path}) }, handle));
                assert!(output.services.is_empty());
                assert!(output.surface.is_none());
                assert!(output.message.is_empty(), "{}", output.message);
                let publication = output.ui.unwrap();
                assert!(publication.transaction.resources.is_empty(), "checkbox must not resend any rows, history or text");
                let SurfaceChange::Patch { operations, .. } = &publication.transaction.surfaces[0].change else { panic!("checkbox sent a full snapshot"); };
                let touched: usize = operations.iter().filter_map(|op| if let UiOp::PatchRowStates { changes, .. } = op { Some(changes.len()) } else { None }).sum();
                assert_eq!(touched, depth + 2);
                let bytes = serde_json::to_vec(&publication).unwrap().len();
                assert!(bytes < 7000, "sparse patch bytes={bytes}");
                eprintln!("rows={count} depth={depth} step={step} changed={touched} bytes={bytes} guest_ms={:.3}", begin.elapsed().as_secs_f64()*1000.);
                let receipt = store.apply_checked(owner, &publication.transaction, &[], |scenes| { adapter.prepare(&scenes[&handle]).map(|_| ()) });
                assert!(matches!(receipt, UiReceipt::Accepted { .. }), "{receipt:?}");
                let panel = adapter.prepare(store.surface(owner, handle).unwrap()).unwrap();
                let Content::List { rows, .. } = &panel.panes.iter().find(|pane| pane.id == "work-files").unwrap().content else { panic!() };
                let index = rows.iter().position(|row| row.id == path).unwrap();
                let row = panel.row_overlays["work-files"].row(index, &rows[index]);
                assert_eq!(row.checkbox, Some(if step % 2 == 0 { panel::CheckState::Checked } else { panel::CheckState::Unchecked }));
                state.handle(granted(PluginEvent::UiPublication { notice:Notice::Receipt { receipt } }, handle));
            }
            state.collapsed.insert("file-dir:unstaged:d0".into());
            for selected in [true, false] {
                let output = state.handle(granted(PluginEvent::Ui { action:"check-file".into(), argument:json!({"pane":"work-files","id":"file-dir:unstaged:d0"}) }, handle));
                settle(&mut state, &mut store, handle, output);
                assert_eq!(state.selections.len(), if selected { count } else { 0 });
                let panel = adapter.prepare(store.surface(owner, handle).unwrap()).unwrap();
                let Content::List { rows, .. } = &panel.panes.iter().find(|pane| pane.id == "work-files").unwrap().content else { panic!() };
                assert!(rows.iter().enumerate().filter(|(_, row)| row.id.starts_with("unstaged:")).all(|(index, row)|
                    panel.row("work-files", index, row).checkbox == Some(if selected { panel::CheckState::Checked } else { panel::CheckState::Unchecked })));
            }
        }
    }
}
