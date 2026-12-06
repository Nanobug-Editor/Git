//! Lazily retained parent-relative file groups; row identities never stand in for Git paths.
use super::*;
use nanobug_plugin_sdk::panel::{FileRow, HostIcon, Row};

/// Only changed-file metadata is cached; file bodies remain a single selected preview.
#[derive(Default,serde::Serialize,serde::Deserialize)]
pub(super) struct Groups {
    commit: String,
    pub(super) files: BTreeMap<usize, Vec<ChangedFile>>,
    pub(super) selected: BTreeMap<usize, String>,
}

impl State {
    /// A fresh immutable merge starts with just its first requested parent expanded.
    pub(super) fn cache_parent_group(&mut self, detail: &CommitDetail) {
        if detail.commit.parents.len() < 2 { self.merge_groups = Groups::default(); return; }
        if self.merge_groups.commit != detail.commit.oid {
            self.merge_groups = Groups { commit: detail.commit.oid.clone(), ..Default::default() };
            for parent in 0..detail.commit.parents.len() {
                let id = format!("history-parent:{parent}");
                if parent == detail.parent { self.collapsed.remove(&id); } else { self.collapsed.insert(id); }
            }
        }
        self.merge_groups.files.insert(detail.parent, detail.files.clone());
    }

    /// Encode the parent into list identity because a path can appear in several groups.
    pub(super) fn history_file_row(&self, parent: usize, path: &str) -> String {
        if self.detail.as_ref().is_some_and(|detail| detail.commit.parents.len() > 1) {
            format!("history-file:{parent}:{path}")
        } else { path.into() }
    }

    /// Decode only existing file rows; directory IDs never become file operands.
    pub(super) fn history_row_file(&self, row: &str) -> Option<(usize, String)> {
        let detail = self.detail.as_ref()?;
        if detail.commit.parents.len() > 1 {
            let (parent, path) = row.strip_prefix("history-file:")?.split_once(':')?;
            let parent = parent.parse::<usize>().ok()?;
            self.merge_groups.files.get(&parent)?.iter().any(|file| file.path == path)
                .then(|| (parent, path.into()))
        } else { detail.files.iter().any(|file| file.path == row).then(|| (detail.parent, row.into())) }
    }

    /// Rebuild metadata only after a parent arrives, never during cursor movement or painting.
    pub(super) fn history_file_rows(&self) -> Vec<Row> {
        let Some(detail) = &self.detail else { return vec![]; };
        let group = detail.commit.parents.len() > 1;
        let mut rows = Vec::new();
        for parent in 0..if group { detail.commit.parents.len() } else { 1 } {
            if group {
                let oid = &detail.commit.parents[parent];
                rows.push(Row { id: format!("history-parent:{parent}"), text: format!("父提交 {} · {}", parent + 1, &oid[..oid.len().min(8)]),
                    icon: Some(HostIcon::Folder), expanded: Some(true), ..Default::default() });
            }
            let files = if group { self.merge_groups.files.get(&parent).map(Vec::as_slice).unwrap_or(&[]) } else { &detail.files };
            let renamed: BTreeMap<_, _> = files.iter().filter_map(|file| file.old_path.as_ref().map(|old| (file.path.as_str(), old))).collect();
            let prefix = if group { format!("history-dir:{parent}:") } else { "history-dir:".into() };
            rows.extend(view::file_tree_rows(files.iter().map(|file| (file.path.as_str(), file.status.as_str())).collect(), &prefix,
                usize::from(group), &BTreeSet::new(), |path, status, depth| Row {
                    id: self.history_file_row(parent, path), depth,
                    file: Some(FileRow { path: path.into(), decoration: renamed.get(path).map_or_else(|| status.into(), |old| format!("{status} · {old} → {path}")) }),
                    ..Default::default()
                }));
        }
        rows
    }

    /// Parent selection preserves a shared filename and reads only the requested group if uncached.
    pub(super) fn choose_parent_group(&mut self, parent: usize) -> Option<Value> {
        let detail = self.detail.as_ref()?;
        if parent >= detail.commit.parents.len() { return None; }
        let commit = detail.commit.clone();
        let path = self.merge_groups.selected.get(&parent).cloned()
            .or_else(|| self.history_file.as_ref().map(|file| file.path.clone()))
            .or_else(||self.diff.as_ref().map(|diff|diff.path.clone()));
        self.collapsed.remove(&format!("history-parent:{parent}"));
        self.epoch += 1;
        self.diff = None;
        self.history_file = path.clone().map(|path| HistoryFile { commit: commit.oid.clone(), parent, path });
        if let Some(files) = self.merge_groups.files.get(&parent).cloned() {
            self.receive_detail(CommitDetail { commit, parent, files });
            let row = self.selected.get("files").cloned()?;
            self.preview_history_file(&row)
        } else {
            self.detail.as_mut()?.parent = parent;
            Some(json!({"kind":"commit_preview","commit":commit.oid,"parent":parent,"path":path}))
        }
    }

    /// Activating a group expands/collapses it, with no repository work for a loaded group.
    pub(super) fn toggle_parent_group(&mut self, row: &str) -> Option<Value> {
        let parent = row.strip_prefix("history-parent:")?.parse::<usize>().ok()?;
        if self.collapsed.remove(row) { self.choose_parent_group(parent) }
        else { self.collapsed.insert(row.into()); None }
    }
}
