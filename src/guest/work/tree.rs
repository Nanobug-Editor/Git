//! Reuse the host's immutable tree snapshots on working-file cursor and focus events.

use super::*;
use panel::{CheckState, FileRow, ListRowState, ListSnapshot, Row};
use std::collections::HashMap;

/// Complete rows are derived only on repository updates; selection uses compact visual overrides.
#[derive(Default)]
pub(in crate::guest) struct Tree {
    pub ready: bool,
    pub all: Vec<Row>,
    pub indices: HashMap<String, usize>,
    pub revision: u64,
    pub published: Option<u64>,
    directories: BTreeSet<String>,
    marks: BTreeMap<usize, ListRowState>,
    /// Parent baseline indices and full subtree file counts, computed only when geometry changes.
    parents: Vec<Option<usize>>,
    /// Preorder subtree bounds let a check resume without rescanning paths or hidden children.
    ends: Vec<usize>,
    totals: Vec<usize>,
    selected_counts: Vec<usize>,
    whole_counts: Vec<usize>,
    /// Source offsets avoid scanning the repository list for a single s key.
    pub file_indices: HashMap<String, usize>,
    /// First file in visible tree order, derived with repository data rather than each entry key.
    pub first_file: Option<usize>,
    /// Only differences since the last view publication, including explicit removals.
    delta: BTreeMap<usize, nanobug_plugin_sdk::ui::Property<ListRowState>>,
}

impl Tree {
    /// A full baseline is published on a data callback, even while the working view is hidden.
    pub fn rebuild(&mut self, files: &[PendingFile], selections: &BTreeMap<String, Selection>) {
        self.ready = true;
        self.file_indices = files.iter().enumerate().map(|(index, file)| (file_id(&file.source, &file.path), index)).collect();
        self.all.clear();
        for (group, title, source) in [("unstaged", "未暂存", DiffSource::Unstaged), ("staged", "已暂存", DiffSource::Staged)] {
            let files: Vec<_> = files.iter().filter(|file| file.source == source).collect();
            self.all.push(Row { id: format!("group:{group}"), text: format!("{title} ({})", files.len()),
                expanded: Some(true), ..Default::default() });
            self.all.extend(view::file_tree_rows(files.iter().map(|file| (file.path.as_str(), file.status.as_str())).collect(),
                &format!("file-dir:{group}:"), 1, &BTreeSet::new(), |path, status, depth| {
                    let id = file_id(&source, path);
                    Row { id, depth,
                        file: Some(FileRow { path: path.into(), decoration: status.into() }), ..Default::default() }
                }));
        }
        self.indices = self.all.iter().enumerate().map(|(index, row)| (row.id.clone(), index)).collect();
        self.first_file = self.all.iter().find(|row| row.expanded.is_none())
            .and_then(|row| self.file_indices.get(&row.id)).copied();
        self.directories = self.all.iter().filter(|row| row.expanded.is_some()).map(|row| row.id.clone()).collect();
        self.parents.clear();
        self.totals.clear();
        let mut ancestors = Vec::new();
        for (index, row) in self.all.iter_mut().enumerate() {
            ancestors.truncate(row.depth);
            self.parents.push(ancestors.last().copied());
            self.totals.push(usize::from(row.expanded.is_none()));
            row.checkbox = Some(CheckState::Unchecked);
            ancestors.push(index);
        }
        for index in (0..self.all.len()).rev() {
            if let Some(parent) = self.parents[index] { self.totals[parent] += self.totals[index]; }
        }
        self.ends = (1..=self.all.len()).collect();
        for index in (0..self.all.len()).rev() {
            if let Some(parent) = self.parents[index] { self.ends[parent] = self.ends[parent].max(self.ends[index]); }
        }
        self.revision += 1;
        self.update_marks(selections);
    }

    /// Baseline indices keep batch marks compact even for long repository-relative paths.
    pub fn update_marks(&mut self, selections: &BTreeMap<String, Selection>) {
        self.marks.clear();
        let mut selected_counts = vec![0; self.all.len()];
        let mut whole_counts = vec![0; self.all.len()];
        // Row order lives in `all`; lookup indices need no second path sort or prefix comparisons.
        for (id, selected) in selections {
            let Some(&index) = self.indices.get(id) else { continue; };
            let Some(file) = &self.all[index].file else { continue; };
            selected_counts[index] = 1;
            whole_counts[index] = usize::from(selected.changes.is_none());
            self.marks.insert(index, ListRowState { checkbox: Some(if selected.changes.is_none() {
                CheckState::Checked } else { CheckState::Mixed }),
                decoration: selected.changes.as_ref().map(|changes| format!("{} [{}处]", file.decoration, changes.len())),
                ..Default::default() });
        }
        // Full-tree reverse preorder aggregates hidden descendants once, with no path rescans.
        for index in (0..self.all.len()).rev() {
            if self.all[index].expanded.is_some() && selected_counts[index] > 0 {
                self.marks.insert(index, ListRowState { checkbox: Some(if whole_counts[index] == self.totals[index] {
                    CheckState::Checked } else { CheckState::Mixed }), ..Default::default() });
            }
            if let Some(parent) = self.parents[index] {
                selected_counts[parent] += selected_counts[index];
                whole_counts[parent] += whole_counts[index];
            }
        }
        self.selected_counts = selected_counts;
        self.whole_counts = whole_counts;
        self.delta.clear();
    }

    /// Update only touched files and their ancestors; folded children remain in the same baseline.
    pub fn update_changed(&mut self, selections: &BTreeMap<String, Selection>, changed: &[String]) {
        let mut affected = BTreeSet::new();
        for id in changed {
            let Some(&index) = self.indices.get(id) else { continue; };
            let selected = selections.get(id);
            let count = usize::from(selected.is_some());
            let whole = usize::from(selected.is_some_and(|selection| selection.changes.is_none()));
            let previous = self.selected_counts[index];
            let previous_whole = self.whole_counts[index];
            self.selected_counts[index] = count;
            self.whole_counts[index] = whole;
            let mut parent = self.parents[index];
            while let Some(index) = parent {
                self.selected_counts[index] = self.selected_counts[index] + count - previous;
                self.whole_counts[index] = self.whole_counts[index] + whole - previous_whole;
                affected.insert(index);
                parent = self.parents[index];
            }
            let state = selected.map(|selection| ListRowState {
                checkbox: Some(if selection.changes.is_none() { CheckState::Checked } else { CheckState::Mixed }),
                decoration: selection.changes.as_ref().and_then(|changes| self.all[index].file.as_ref().map(|file| format!("{} [{}处]", file.decoration, changes.len()))),
                ..Default::default()
            });
            self.set_mark(index, state);
        }
        for index in affected {
            self.set_mark(index, (self.selected_counts[index] > 0).then(|| ListRowState {
                checkbox:Some(if self.whole_counts[index] == self.totals[index] { CheckState::Checked } else { CheckState::Mixed }),
                ..Default::default()
            }));
        }
    }
    fn set_mark(&mut self, index: usize, state: Option<ListRowState>) {
        use nanobug_plugin_sdk::ui::Property;
        if self.marks.get(&index) == state.as_ref() { return; }
        if let Some(state) = state { self.marks.insert(index, state.clone()); self.delta.insert(index, Property::Set(state)); }
        else { self.marks.remove(&index); self.delta.insert(index, Property::Reset); }
    }
    pub fn take_delta(&mut self) -> BTreeMap<usize, nanobug_plugin_sdk::ui::Property<ListRowState>> { std::mem::take(&mut self.delta) }

    /// S on a file addresses its parent; a directory check includes every collapsed descendant.
    pub fn check_range(&self, row: &str, directory: bool) -> Option<(usize, usize, bool)> {
        let mut index = *self.indices.get(row)?;
        if directory && self.all[index].expanded.is_none() { index = self.parents[index]?; }
        Some((index, self.ends[index], self.totals[index] > 0 && self.whole_counts[index] == self.totals[index]))
    }

    /// Group IDs retain compatibility with older navigation checkpoints.
    #[cfg(test)]
    pub fn snapshot(&self, collapsed: &BTreeSet<String>) -> ListSnapshot {
        self.snapshot_with_marks(collapsed, false)
    }

    /// Negotiated publishers already own the sparse marks; navigation only supplies their delta.
    pub fn snapshot_with_marks(&self, collapsed: &BTreeSet<String>, retained: bool) -> ListSnapshot {
        ListSnapshot { revision: self.revision, retain_rows: self.published == Some(self.revision),
            row_states: if retained && self.published == Some(self.revision) { BTreeMap::new() } else { self.marks.clone() },
            collapsed: collapsed.iter().map(|id| if matches!(id.as_str(), "unstaged" | "staged") {
                format!("group:{id}")
            } else { id.clone() }).filter(|id| self.directories.contains(id)).collect(), ..Default::default() }
    }
}
