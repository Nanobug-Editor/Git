//! One negotiated backend; control callbacks never rerun Git commands or persistence.
use super::*;
use nanobug_plugin_sdk::ui::{Grant, Notice, Publication, UiTransaction, CONTRACT};

impl State {
    pub(super) fn configure_publication(&mut self, grant: Option<&Grant>) {
        let Some(grant) = grant.filter(|grant| grant.contract == CONTRACT) else { return; };
        if self.publication.as_ref().is_none_or(|(session, _)| *session != grant.session) {
            if let Some(handle) = grant.surfaces.first() {
                self.publication = Some((grant.session, panel::PanelPublisher::new(*handle)));
            }
        }
        if let Some((_, publisher)) = &mut self.publication { publisher.set_guards(grant.guards.clone()); }
    }

    pub(super) fn receive_publication(&mut self, notice: &Notice) -> Output {
        if matches!(notice, Notice::Maintenance) && self.selection_jobs.pending() {
            self.advance_selections();
            if (self.opened || self.persistent_ui) && self.publication.is_some() {
                return self.publish_row_states(BTreeMap::new());
            }
        }
        let result = match (&mut self.publication, notice) {
            (Some((_, publisher)), Notice::Receipt { receipt }) => publisher.acknowledge(receipt),
            (Some((_, publisher)), Notice::Maintenance) => { publisher.maintain(); Ok(None) },
            (Some((_, publisher)), Notice::Ready { id }) => Ok(publisher.ready(*id)),
            _ => Ok(None),
        };
        let mut output = publication_output(result);
        output.ui_maintenance = self.selection_jobs.pending() || self.publication.as_ref().is_some_and(|(_, publisher)| publisher.maintenance_pending());
        output
    }

    pub(super) fn publish_output(&mut self, output: &mut Output) {
        let Some((_, publisher)) = &mut self.publication else { return; };
        let Some(mut panel) = output.surface.take().and_then(|surface| surface.panel) else { return; };
        // Navigation remains an ordered user result even when the visual publisher is Busy.
        output.open_file = panel.open_file.take().map(|request| request.path);
        let changes = self.work_tree.take_delta();
        let result = publisher.update_current_with_row_states(panel, &[("work-files", &changes)]);
        let publication = publication_output(result);
        output.ui = publication.ui;
        output.ui_maintenance = self.selection_jobs.pending() || publisher.maintenance_pending();
        if !publication.message.is_empty() { output.message = publication.message; }
    }

    pub(super) fn publish_row_states(&mut self, ui_state: BTreeMap<String, Value>) -> Output {
        let changes = self.work_tree.take_delta();
        let enabled = !self.recovery_required && !self.selection_jobs.pending() && !self.selections.is_empty() && !self.draft.trim().is_empty();
        let push_enabled=enabled && self.snapshot.as_ref().is_none_or(|snapshot|snapshot.merge.is_none());
        let buttons = BTreeMap::from([("button:commit-buttons/0".into(), enabled), ("button:commit-buttons/1".into(), push_enabled)]);
        let (_, publisher) = self.publication.as_mut().expect("state-only update has a negotiated publisher");
        let mut output = publication_output(publisher.patch_row_states("work-files", self.work_tree.revision, &changes, &buttons));
        output.ui_state = ui_state;
        output.ui_maintenance = self.selection_jobs.pending() || publisher.maintenance_pending();
        output
    }
}

fn publication_output(result: Result<Option<UiTransaction>, String>) -> Output {
    match result {
        Ok(transaction) => Output { ui:transaction.map(|transaction| Publication { transaction, observe_presented:false }), ..Default::default() },
        Err(reason) => Output { message:format!("Git 视图更新失败：{reason}"), ..Default::default() },
    }
}
