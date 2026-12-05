//! Derived reference trees are rebuilt on repository data changes, not cursor movement.

use crate::protocol::{Reference, ReferenceKind};
use nanobug_plugin_sdk::panel::{HostIcon, ListSnapshot, Row};
use std::collections::{BTreeMap, BTreeSet};

/// Three independent sidebar trees retain their visible rows and immutable publication identity.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Trees {
    /// Initial/reopened baseline is published only after the repository data continuation.
    pub ready: bool,
    /// Tags keep slash-containing names as leaves.
    tags: Tree,
    /// Checked-out and other local branches.
    local: Tree,
    /// Remote names and nested topic branches.
    remote: Tree,
}

/// A cached directory tree separates complete repository leaves from collapsed visibility.
#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Tree {
    /// Full sorted tree, built only when repository references change.
    pub all: Vec<Row>,
    /// Visible rows after applying the guest's persisted collapsed directory IDs.
    pub rows: Vec<Row>,
    /// Original reference count excludes synthetic directory rows.
    pub count: usize,
    /// Monotonically increasing identity of the full immutable row set; folding is only a projection.
    pub revision: u64,
    /// Last row set sent to the host, reset whenever the panel is closed.
    pub published: Option<u64>,
    /// Directory IDs projected as folded by the host, including nested folds under hidden parents.
    collapsed: Vec<String>,
}

impl Trees {
    /// Restore baselines and derive current markers from cached repository facts, not old UI flags.
    pub fn restore(&mut self, collapsed: &BTreeSet<String>, references: &[Reference]) {
        self.ready = true;
        for (kind, tree) in [(ReferenceKind::Tag, &mut self.tags),
            (ReferenceKind::Local, &mut self.local), (ReferenceKind::Remote, &mut self.remote)] {
            let current = current_reference(references, kind);
            for row in &mut tree.all { row.current = current == Some(row.id.as_str()); }
            tree.published = None;
            tree.revision = tree.revision.max(1);
            tree.project(collapsed);
        }
    }
    /// Return the tree owned by a reference `section`, excluding the commit editor.
    pub fn get(&self, section: &str) -> Option<&Tree> {
        match section { "tags" => Some(&self.tags), "local" => Some(&self.local), "remote" => Some(&self.remote), _ => None }
    }

    /// Replace all three source trees from `references`, preserving directory folds in `collapsed`.
    pub fn rebuild(&mut self, references: &[Reference], collapsed: &BTreeSet<String>) {
        for (section, kind, tree) in [("tags", ReferenceKind::Tag, &mut self.tags),
            ("local", ReferenceKind::Local, &mut self.local), ("remote", ReferenceKind::Remote, &mut self.remote)] {
            tree.count = references.iter().filter(|reference| reference.kind == kind).count();
            tree.all = rows(references, section, kind);
            tree.revision = tree.revision.wrapping_add(1).max(1);
            tree.project(collapsed);
        }
        self.ready = true;
    }

    /// Declare every reference pane, including folded sidebar sections, to preserve host baselines.
    pub fn snapshots(&self) -> BTreeMap<String, ListSnapshot> {
        if !self.ready { return BTreeMap::new(); }
        ["tags", "local", "remote"].into_iter().map(|id| {
            let tree = self.get(id).unwrap();
            (id.into(), ListSnapshot { revision: tree.revision, retain_rows: tree.published == Some(tree.revision), collapsed: tree.collapsed.clone(), ..Default::default() })
        }).collect()
    }

    /// A closed panel releases host baselines; reopening must wait for a fresh data publication.
    pub fn close(&mut self) {
        self.ready = false;
        for tree in [&mut self.tags, &mut self.local, &mut self.remote] { tree.published = None; }
    }

    /// Record exactly the immutable row revisions included in the completed panel publication.
    pub fn acknowledge(&mut self, snapshots: &BTreeMap<String, ListSnapshot>) {
        for (id, tree) in [("tags", &mut self.tags), ("local", &mut self.local), ("remote", &mut self.remote)] {
            if snapshots.get(id).is_some_and(|snapshot| !snapshot.retain_rows) {
                tree.published = Some(tree.revision);
            }
        }
    }

    /// Reproject only the `section` whose directory fold changed; other snapshots remain reusable.
    pub fn fold(&mut self, section: &str, collapsed: &BTreeSet<String>) {
        let tree = match section { "tags" => &mut self.tags, "local" => &mut self.local, "remote" => &mut self.remote, _ => return };
        tree.project(collapsed);
    }
}

impl Tree {
    /// Filter cached rows by `collapsed`, retaining stable IDs, depth, icons and current-branch flags.
    fn project(&mut self, collapsed: &BTreeSet<String>) {
        self.rows.clear();
        self.collapsed = self.all.iter().filter(|row| row.expanded.is_some() && collapsed.contains(&row.id)).map(|row| row.id.clone()).collect();
        let mut hidden_depth = None;
        for row in &self.all {
            if hidden_depth.is_some_and(|depth| row.depth > depth) { continue; }
            hidden_depth = None;
            let mut row = row.clone();
            if row.expanded.is_some() {
                let expanded = !collapsed.contains(&row.id);
                row.expanded = Some(expanded);
                if !expanded { hidden_depth = Some(row.depth); }
            }
            self.rows.push(row);
        }
    }
}

/// Resolve the current local branch or its exact remote upstream, including renamed tracking refs.
fn current_reference(references: &[Reference], kind: ReferenceKind) -> Option<&str> {
    let local = references.iter()
        .find(|reference| reference.kind == ReferenceKind::Local && reference.current)?;
    match kind {
        ReferenceKind::Local => Some(local.name.as_str()),
        ReferenceKind::Remote => local.upstream.as_deref(),
        ReferenceKind::Tag => None,
    }
}

/// Build the complete sorted `kind` tree; host tree controls receive only true reference leaves.
fn rows(references: &[Reference], section: &str, kind: ReferenceKind) -> Vec<Row> {
    let mut tree = BTreeMap::<String, Row>::new();
    let current = current_reference(references, kind);
    for reference in references.iter().filter(|reference| reference.kind == kind) {
        let parts: Vec<_> = if kind == ReferenceKind::Tag { vec![reference.display.as_str()] } else { reference.display.split('/').collect() };
        for depth in 0..parts.len().saturating_sub(1) {
            let path = parts[..=depth].join("/");
            tree.entry(format!("{path}/")).or_insert_with(|| Row { id: format!("dir:{section}:{path}"), text: parts[depth].into(), icon: Some(HostIcon::Folder), depth, expanded: Some(true), ..Default::default() });
        }
        tree.insert(reference.display.clone(), Row { id: reference.name.clone(), text: parts.last().unwrap_or(&"").to_string(), svg_icon: Some(if kind == ReferenceKind::Tag { "tag" } else { "branch" }.into()), depth: parts.len().saturating_sub(1), current: current == Some(reference.name.as_str()), ..Default::default() });
    }
    tree.into_values().collect()
}
