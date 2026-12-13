//! Bounded directory checkbox work, scheduled through the negotiated UI control channel.
use super::*;
use std::collections::VecDeque;

/// At most 32 tree rows are visited per interactive/control callback, independent of file count.
const ROWS_PER_TURN: usize = 32;

struct Batch {
    row: String,
    checked: bool,
    next: usize,
    end: usize,
}

/// Selection work never owns focus, starts Git commands, or restores a closed panel.
#[derive(Default)]
pub(in crate::guest) struct SelectionJobs {
    active: Option<Batch>,
    queued: VecDeque<(bool, String)>,
}

impl SelectionJobs {
    pub fn pending(&self) -> bool { self.active.is_some() || !self.queued.is_empty() }

    /// Snapshot replacement invalidates row indices; replay the desired mark on current versions.
    pub fn rebase(&mut self, tree: &Tree) {
        if let Some(batch) = &mut self.active {
            if let Some((start, end, _)) = tree.check_range(&batch.row, false) {
                batch.next = start;
                batch.end = end;
            } else { self.active = None; }
        }
    }
}

impl State {
    /// Preserve successive s/S intents while a prior directory toggle is still being applied.
    pub(in crate::guest) fn check_selection(&mut self, directory: bool, row: &str) {
        if self.selection_jobs.pending() {
            if self.selection_jobs.queued.len() < 64 {
                self.selection_jobs.queued.push_back((directory, row.into()));
            } else { self.message = "文件勾选正在更新，请稍后继续。".into(); }
            return;
        }
        self.start_selection(directory, row);
        self.advance_selections();
    }

    fn start_selection(&mut self, directory: bool, row: &str) {
        if !directory && let Some(file) = self.pending_file(row).cloned() {
            let id = file_id(&file.source, &file.path);
            if self.selections.remove(&id).is_none() {
                self.selections.insert(id.clone(), Selection { path:file.path, source:file.source, version:file.version, changes:None });
            }
            self.work_tree.update_changed(&self.selections, &[id]);
            return;
        }
        if self.publication.is_some() && let Some((start, end, complete)) = self.work_tree.check_range(row, directory)
            && end - start > ROWS_PER_TURN {
            self.selection_jobs.active = Some(Batch { row:self.work_tree.all[start].id.clone(), checked:!complete, next:start, end });
            return;
        }
        let changed = self.toggle_directory_selection(row);
        if self.publication.is_none() && changed.len() > ROWS_PER_TURN {
            // Legacy panels send all marks in one snapshot. Aggregate each parent once
            // and avoid building per-row deltas that this host cannot consume.
            self.work_tree.update_marks(&self.selections);
        } else {
            self.work_tree.update_changed(&self.selections, &changed);
        }
    }

    /// One bounded slice; later toggles are resolved after earlier toggles have fully settled.
    pub(in crate::guest) fn advance_selections(&mut self) {
        if self.selection_jobs.active.is_none() && let Some((directory, row)) = self.selection_jobs.queued.pop_front() {
            self.start_selection(directory, &row);
        }
        let Some(batch) = &mut self.selection_jobs.active else { return; };
        let stop = batch.next.saturating_add(ROWS_PER_TURN).min(batch.end);
        let mut changed = Vec::new();
        for index in batch.next..stop {
            let row = &self.work_tree.all[index];
            if row.expanded.is_some() { continue; }
            let Some(file) = self.work_tree.file_indices.get(&row.id)
                .and_then(|index| self.snapshot.as_ref()?.files.get(*index)) else { continue; };
            if batch.checked {
                self.selections.insert(row.id.clone(), Selection { path:file.path.clone(), source:file.source.clone(), version:file.version.clone(), changes:None });
            } else { self.selections.remove(&row.id); }
            changed.push(row.id.clone());
        }
        batch.next = stop;
        let done = batch.next == batch.end;
        changed.sort_unstable();
        self.work_tree.update_changed(&self.selections, &changed);
        if done { self.selection_jobs.active = None; }
    }
}
