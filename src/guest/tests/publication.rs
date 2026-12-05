//! Actual Git business actions publish sparse UI transactions across the public model boundary.
use super::*;
use nanobug_plugin_sdk::ui::*;
use nanobug_plugin_sdk::panel::{NativeResourceAdapter, Content};
use nanobug_plugin_sdk::panel;

fn granted(event: PluginEvent, handle: SurfaceHandle) -> Input {
    let mut value = input(event, "commit description");
    value.ui = Some(Grant { contract:CONTRACT.into(), session:42, surfaces:vec![handle], guards:vec![] });
    value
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
                assert!(output.message.is_empty(), "{}", output.message);
                assert_eq!(state.selections.len(), if selected { count } else { 0 });
                let publication = output.ui.unwrap();
                let receipt = store.apply(owner, &publication.transaction);
                assert!(matches!(receipt, UiReceipt::Accepted { .. }), "{receipt:?}");
                state.handle(granted(PluginEvent::UiPublication { notice:Notice::Receipt { receipt } }, handle));
            }
        }
    }
}
