//! Convert Git state into ordinary native panes without drawing or owning editor buffers.

use super::*;
use nanobug_plugin_sdk::panel::{self, *};
use nanobug_plugin_sdk::comparison::{self, ComparisonPane};

impl State {
    /// Complete composition keeps project tabs and the contextual host footer outside its area.
    pub(super) fn panel(&self) -> Panel {
        let mut panes = Vec::new();
        let mut sections = Vec::new();
        for (id, title) in [("tags", "[1] 标签"), ("local", "[2] 本地分支"), ("remote", "[3] 远程分支"), ("commit", "[4] 提交")] {
            let content = if id == "commit" {
                Content::Text { document: TextDocument { id: "commit-message".into(), revision: self.draft_revision, text: self.draft.clone(), draft: true, ..Default::default() } }
            } else {
                let tree = self.references.get(id).unwrap();
                let rows = if !self.references.ready || tree.published == Some(tree.revision) { Vec::new() } else { tree.all.clone() };
                // Retained wire rows are empty; validate the cursor against the actual visible baseline.
                let selected = self.selected.get(id).filter(|selected| self.references.ready && tree.rows.iter().any(|row| &row.id == *selected)).cloned();
                Content::List { rows, header: vec![], selected, on_select: Some("select".into()), on_activate: Some("enter-reference".into()), on_reach_end: None }
            };
            panes.push(Pane { id: id.into(), title: title.into(), content,
                on_focus: Some("section".into()), bindings: self.bindings(id) });
            let node = if id == "commit" && self.commit_expanded {
                panes.push(Pane { id: "commit-buttons".into(), title: String::new(), on_focus: None,
                    content: Content::Buttons { items: vec![
                        MenuItem { label: "提交(&C)".into(), action: "commit".into(), argument: Value::Null, disabled: self.recovery_required || self.selections.is_empty() || self.draft.trim().is_empty() },
                        MenuItem { label: "提交并推送(&P)".into(), action: "commit-push".into(), argument: Value::Null, disabled: self.recovery_required || self.selections.is_empty() || self.draft.trim().is_empty() },
                    ] }, bindings: vec![] });
                Layout::PaneWithFooter { id: id.into(), footer: "commit-buttons".into(), rows: 2 }
            } else { leaf(id) };
            // Every compact pane keeps four content rows; borders and draft actions are additional.
            let footer_rows = if id == "commit" && self.commit_expanded { 2 } else { 0 };
            let size = if id == self.section { Size::Flex(1) } else { Size::Fixed(4 + 2 + footer_rows) };
            sections.push(LayoutItem { size, node });
        }
        let right = if self.prompt.is_some() { self.prompt_layout(&mut panes) } else { match self.page {
            Page::History | Page::Detail => self.history_layout(&mut panes),
            Page::Work => self.work_layout(&mut panes),
            Page::Merge => self.merge_layout(&mut panes),
            _ => {
                panes.push(label("welcome", "Git", ""));
                leaf("welcome")
            }
        }};
        let mut list_snapshots = self.references.snapshots();
        if self.prompt.is_none() && matches!(self.page, Page::History | Page::Detail) && self.history_publish_ready && !self.history.is_empty() {
            list_snapshots.insert("history".into(), ListSnapshot { revision: self.history_revision,
                retain_rows: self.published_history_revision == Some(self.history_revision),
                append_from: self.history_append.filter(|(revision, _)| self.published_history_revision == Some(*revision)).map(|(revision, _)| revision),
                ..Default::default() });
        }
        Panel {
            id: "git".into(), revision: self.revision, closed: !self.opened,
            layout: split(Axis::Horizontal, vec![(Size::Fixed(30), Layout::Split { axis: Axis::Vertical, children: sections }), (Size::Flex(1), right)]),
            focus: panes.iter().any(|pane| pane.id == self.focus).then(|| self.focus.clone()),
            focus_revision: self.focus_revision, panes,
            retained_selections: ["tags", "local", "remote"].contains(&self.section.as_str())
                .then(|| self.section.clone()).into_iter().collect(),
            hints: if self.section == "commit" { "返回: Esc | 切换窗口: Tab | 插入: i | 菜单: m".into() }
                else { format!("返回: Esc | 移动: j/k | 进入: Enter/l | 菜单: m | 切换窗口: Tab | 区域: 1/2/3/4{}", if self.page == Page::History && self.history_more { " | 更多历史: L" } else { "" }) },
            menu: self.menu.clone(), on_escape: Some("escape".into()),
            notice: self.notice.clone(),
            svg_icons: BTreeMap::from([
                ("tag".into(), include_str!("../../assets/icons/tag.svg").replace("currentColor", "#e7bd6f")),
                ("branch".into(), include_str!("../../assets/icons/git-branch.svg").replace("currentColor", "#8ddac0")),
            ]),
            list_snapshots,
            open_file: self.open_file.clone(),
            action_locks: if self.prompt.is_none() && self.page == Page::Merge && self.merge_file.is_some() { BTreeMap::from([("merge-apply".into(), vec!["merge-result".into()]), ("merge-save-close".into(), vec!["merge-result".into()])]) } else { BTreeMap::new() },
            locked_panes: if self.prompt.is_none() && self.page == Page::Merge && self.merge_file.is_some() && self.pending.values().any(|pending| pending.operation.get("kind").and_then(Value::as_str) == Some("save_merge_file")) { vec!["merge-result".into()] } else { vec![] },
        }
    }

    /// Keep the history frame and table columns stable while one commit expands inside it.
    fn history_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        let header: Vec<_> = ["哈希", "提交描述", "标签", "提交者", "提交时间"].into_iter().zip([1, 5, 3, 2, 3])
            .map(|(text, weight)| ListColumn { text: text.into(), weight }).collect();
        let retained = self.published_history_revision == Some(self.history_revision);
        let rows = if !self.history_publish_ready || retained { Vec::new() } else {
            let start = self.history_append.filter(|(revision, _)| self.published_history_revision == Some(*revision)).map_or(0, |(_, start)| start);
            self.history.iter().enumerate().skip(start)
                .map(|(index, commit)| commit_row(commit, self.history_graph.get(index))).collect()
        };
        let mut history = list("history", "", rows,
            self.selected.get("history").filter(|id| self.history_position(id).is_some()).cloned(), "open-commit", self.bindings("history"));
        if let Content::List { header: columns, selected, on_reach_end, .. } = &mut history.content {
            *columns = header.clone();
            *on_reach_end = self.history_more.then(|| "history-reach-end".into());
            if self.history_publish_ready {
                *selected = self.selected.get("history").filter(|id| self.history_position(id).is_some()).cloned();
            }
        }
        // Keep the hidden baseline current on data callbacks so Escape never republishes all rows.
        panes.push(history);
        let content = if self.page == Page::Detail {
            let index = self.selected.get("history").and_then(|id| self.history_position(id));
            let commit = index.and_then(|index| self.history.get(index))
                .or_else(|| self.detail.as_ref().map(|detail| &detail.commit));
            let graph = index.and_then(|index| self.history_graph.get(index));
            // A separate summary pane leaves the hidden history viewport untouched for Escape.
            panes.push(Pane { id: "history-summary".into(), title: String::new(),
                content: Content::List { rows: commit.map(|commit| commit_row(commit, graph)).into_iter().collect(), header,
                    selected: commit.map(|commit| commit.oid.clone()), on_select: None, on_activate: None, on_reach_end: None },
                on_focus: None, bindings: self.bindings("history-summary") });
            let next: Vec<_> = index.into_iter().flat_map(|index| self.history.iter().enumerate().skip(index + 1)
                .take(panel::MAX_EXPANDED_NEXT_ROWS)
                .map(|(index, commit)| commit_row(commit, self.history_graph.get(index)))).collect();
            let has_next = !next.is_empty();
            if has_next {
                let selected = next.first().map(|row| row.id.clone());
                panes.push(Pane { id: "history-next".into(), title: String::new(),
                    content: Content::List { rows: next, header: vec![],
                        selected, on_select: None, on_activate: Some("open-commit".into()), on_reach_end: None },
                    on_focus: None, bindings: self.bindings("history-next") });
            }
            let details = self.detail_layout(panes);
            Layout::ExpandedRow { row: "history-summary".into(), next: has_next.then(|| "history-next".into()), child: Box::new(details) }
        } else {
            inline("history")
        };
        frame("提交历史", content)
    }

    /// Publish the complete composition before data arrives, then fill its stable pane identities.
    fn detail_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        let detail = self.detail.as_ref();
        let commit = detail.map(|detail| &detail.commit).or_else(|| self.selected.get("history")
            .and_then(|id| self.history_position(id)).and_then(|index| self.history.get(index)));
        let parent = detail.map_or(0, |detail| detail.parent);
        let base = commit.and_then(|commit| commit.parents.get(parent))
            .map(|oid| format!("父提交 {} · {}", parent + 1, &oid[..oid.len().min(8)]))
            .unwrap_or_else(|| "初始提交 · 空树基准".into());
        let rows = file_tree_rows(
            detail.into_iter().flat_map(|detail| &detail.files)
                .map(|file| (file.path.as_str(), file.status.as_str())).collect(),
            "history-dir:", 0, &self.collapsed,
            |path, status, depth| Row { id: path.into(), depth, file: Some(FileRow { path: path.into(), decoration: status.into() }), ..Default::default() },
        );
        let selected = detail.and_then(|_| self.selected.get("files")).cloned();
        panes.push(list("files", "改动文件", rows, selected, "open-file", self.bindings("files")));
        // Read-only documents update by identity/revision: cached metadata cannot impersonate the
        // completed message, even when both versions belong to the same selected commit.
        let message_id = format!("{}:{}", if detail.is_some() { "message" } else { "pending-message" },
            commit.map_or("", |commit| commit.oid.as_str()));
        panes.push(Pane { id: "message".into(), title: "提交完整信息".into(), on_focus: None,
            content: Content::Text { document: TextDocument { id: message_id, text: commit.map_or_else(String::new, |commit| commit.message.clone()), read_only: true,
                presentation: TextPresentation { soft_wrap: true, ..Default::default() }, ..Default::default() } }, bindings: self.bindings("message") });
        let comparison = self.diff_panes(panes);
        for pane in panes.iter_mut() {
            if pane.id == "new" { pane.title = "当前提交文件".into(); }
            if pane.id == "old" { pane.title = base.clone(); }
        }
        let content = split(Axis::Horizontal, vec![(Size::Flex(1), split(Axis::Vertical,
            vec![(Size::Flex(2), leaf("files")), (Size::Flex(1), leaf("message"))])),
            (Size::Flex(4), comparison)]);
        content
    }

    /// Delegate both native layout and view-only projections to the editor's public comparison builder.
    pub(super) fn diff_panes(&self, panes: &mut Vec<Pane>) -> Layout {
        let source = |id: &str, title: &str, new: bool| {
            let document = if let Some(diff) = &self.diff {
                let identity = format!("{id}:{}:{}:{}", serde_json::to_string(&diff.source).unwrap_or_default(), diff.path, diff.version);
                let retain = self.published_documents.get(id).is_some_and(|(previous, revision)| previous == &identity && *revision == 0);
                TextDocument { id: identity, revision: 0, retain_content: retain,
                    text: if retain { String::new() } else if new { diff.new.text.clone() } else { diff.old.text.clone() },
                    read_only: true, path: Some(diff.path.clone()), ..Default::default() }
            } else { TextDocument { id: format!("empty-{id}"), read_only: true, ..Default::default() } };
            let mut pane = ComparisonPane::new(id, title, document);
            pane.bindings = self.bindings(id);
            pane
        };
        comparison::two_way(source("new", "当前内容", true), source("old", "对比内容", false),
            self.diff.as_ref().map_or(&[], |diff| diff.rows.as_slice()), "diff").append_to(panes)
    }
    /// Numeric section keys and explicit menus are consistent across native command panes.
    fn bindings(&self, pane: &str) -> Vec<KeyBinding> {
        if pane == "commit" { return vec![]; }
        if ["new", "old", "message"].contains(&pane) {
            return vec![KeyBinding { key: "m".into(), action: "menu".into(), argument: Value::Null }];
        }
        let mut bindings = ["tags", "local", "remote", "commit"].iter().enumerate().map(|(index, section)| KeyBinding { key: (index + 1).to_string(), action: "section".into(), argument: json!({"section":section}) }).collect::<Vec<_>>();
        bindings.push(KeyBinding { key: "m".into(), action: "menu".into(), argument: Value::Null });
        bindings.push(KeyBinding { key: "r".into(), action: "refresh".into(), argument: Value::Null });
        if pane == "history" {
            bindings.push(KeyBinding { key: "L".into(), action: "more-history".into(), argument: Value::Null });
        }
        if matches!(pane, "history" | "history-next") {
            bindings.push(KeyBinding { key: "DoubleClick".into(), action: "open-commit".into(), argument: Value::Null });
        }
        if matches!(pane, "tags" | "local" | "remote") {
            bindings.push(KeyBinding { key: "DoubleClick".into(), action: "enter-reference".into(), argument: Value::Null });
        }
        if pane == "work-files" {
            bindings.push(KeyBinding { key: "Space".into(), action: "check-file".into(), argument: Value::Null });
            bindings.push(KeyBinding { key: "s".into(), action: "stage-file".into(), argument: Value::Null });
        }
        bindings
    }

    /// The working view reuses the expanded detail composition without history metadata.
    fn work_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        let mut rows = Vec::new();
        for (group, title, source) in [("unstaged", "未暂存", DiffSource::Unstaged), ("staged", "已暂存", DiffSource::Staged)] {
            let files: Vec<_> = self.snapshot.iter().flat_map(|snapshot| &snapshot.files).filter(|file| file.source == source).collect();
            rows.push(Row { id: format!("group:{group}"), text: format!("{title} ({})", files.len()), expanded: Some(!self.collapsed.contains(group)), ..Default::default() });
            if self.collapsed.contains(group) { continue; }
            rows.extend(file_tree_rows(
                files.iter().map(|file| (file.path.as_str(), file.status.as_str())).collect(),
                &format!("file-dir:{group}:"), 1, &self.collapsed,
                |path, status, depth| {
                let id = super::work::file_id(&source, path);
                let selected = self.selections.get(&id);
                let suffix = selected.and_then(|selection| selection.changes.as_ref()).map(|changes| format!(" [{}处]", changes.len())).unwrap_or_default();
                Row { id, depth, checked: Some(selected.is_some()), file: Some(FileRow { path: path.into(), decoration: format!("{status}{suffix}") }), ..Default::default() }
                },
            ));
        }
        panes.push(list("work-files", "待提交改动", rows, self.selected.get("work-files").cloned(), "open-working-file", self.bindings("work-files")));
        let comparison = self.diff_panes(panes);
        split(Axis::Horizontal, vec![(Size::Fixed(30), leaf("work-files")), (Size::Flex(2), comparison)])
    }
}

/// Emit visible paths in lexical preorder, building shared directory rows only once.
/// `directory_prefix` preserves callback identities, and `base_depth` leaves room for group headings.
/// The caller supplies leaf metadata through `leaf`; `collapsed` controls both directory visibility and descendants.
fn file_tree_rows(
    mut files: Vec<(&str, &str)>,
    directory_prefix: &str,
    base_depth: usize,
    collapsed: &BTreeSet<String>,
    mut leaf: impl FnMut(&str, &str, usize) -> Row,
) -> Vec<Row> {
    files.sort_unstable_by(|left, right| left.0.cmp(right.0));
    let mut rows = Vec::with_capacity(files.len());
    let mut ancestors: Vec<(&str, bool)> = Vec::new();
    for (path, status) in files {
        let mut depth = 0;
        let mut hidden = false;
        for (slash, _) in path.match_indices('/') {
            let directory = &path[..slash];
            let expanded = if let Some((previous, expanded)) = ancestors.get(depth)
                && *previous == directory {
                *expanded
            } else {
                ancestors.truncate(depth);
                let id = format!("{directory_prefix}{directory}");
                let expanded = !collapsed.contains(&id);
                ancestors.push((directory, expanded));
                rows.push(Row { id, depth: base_depth + depth, expanded: Some(expanded),
                    file: Some(FileRow { path: directory.into(), decoration: String::new() }), ..Default::default() });
                expanded
            };
            depth += 1;
            if !expanded { hidden = true; break; }
        }
        ancestors.truncate(depth);
        if !hidden { rows.push(leaf(path, status, base_depth + depth)); }
    }
    rows
}

#[cfg(test)]
mod file_tree_tests {
    use super::*;

    /// Sorting files must retain the old directory/leaf order and hide only collapsed descendants.
    #[test]
    fn lexical_tree_preserves_sibling_names_collapsed_directories_and_unicode() {
        let files = [("a0.rs", "M"), ("a/x.rs", "M"), ("a.txt", "M"),
            ("目录/子目录/中文.rs", "A"), ("a/nested/b.rs", "M")];
        for base_depth in [0, 1] {
            for collapsed in [false, true] {
                let collapsed_ids = if collapsed {
                    BTreeSet::from(["dir:a".into(), "dir:目录/子目录".into()])
                } else { BTreeSet::new() };
                let rows = file_tree_rows(files.to_vec(), "dir:", base_depth, &collapsed_ids,
                    |path, status, depth| Row { id: path.into(), depth,
                        file: Some(FileRow { path: path.into(), decoration: status.into() }), ..Default::default() });
                let expected = if collapsed {
                    vec![("a.txt", 0), ("dir:a", 0), ("a0.rs", 0), ("dir:目录", 0), ("dir:目录/子目录", 1)]
                } else {
                    vec![("a.txt", 0), ("dir:a", 0), ("dir:a/nested", 1), ("a/nested/b.rs", 2),
                        ("a/x.rs", 1), ("a0.rs", 0), ("dir:目录", 0), ("dir:目录/子目录", 1), ("目录/子目录/中文.rs", 2)]
                };
                assert_eq!(rows.iter().map(|row| (row.id.as_str(), row.depth)).collect::<Vec<_>>(),
                    expected.into_iter().map(|(id, depth)| (id, depth + base_depth)).collect::<Vec<_>>());
                for row in &rows {
                    assert_eq!(row.expanded, row.id.starts_with("dir:").then(|| !collapsed_ids.contains(&row.id)));
                    assert_eq!(row.file.as_ref().unwrap().path, row.id.strip_prefix("dir:").unwrap_or(&row.id));
                    assert!(row.text.is_empty(), "semantic paths supply the displayed filename");
                }
            }
        }
    }
}

/// Create a leaf referencing one uniquely identified pane.
pub(super) fn leaf(id: &str) -> Layout { Layout::Pane { id: id.into() } }

/// Present a component directly inside its owning frame rather than adding another pane border.
fn inline(id: &str) -> Layout { Layout::Inline { id: id.into() } }

/// The ordinary native frame owns the border and inner spacing for its child layout.
fn frame(title: &str, child: Layout) -> Layout { Layout::Frame { title: title.into(), child: Box::new(child) } }

/// Keep weighted columns and cached graphs identical in each history view; tables need no fallback text.
fn commit_row(commit: &Commit, graph: Option<&GraphRow>) -> Row {
    let hash: String = commit.oid.chars().take(8).collect();
    Row { id: commit.oid.clone(),
        columns: [(&hash, 1), (&commit.subject, 5), (&commit.references, 3), (&commit.author, 2), (&commit.time, 3)]
            .into_iter().map(|(text, weight)| ListColumn { text: text.clone(), weight }).collect(),
        graph: graph.cloned(), ..Default::default() }
}

/// Allocate native cells using fixed sidebar widths and flexible editor space.
pub(super) fn split(axis: Axis, children: Vec<(Size, Layout)>) -> Layout {
    Layout::Split { axis, children: children.into_iter().map(|(size, node)| LayoutItem { size, node }).collect() }
}

/// Non-editing text has no cursor and does not acquire input-method composition.
pub(super) fn label(id: &str, title: &str, text: &str) -> Pane {
    Pane { id: id.into(), title: title.into(), content: Content::Label { text: text.into() }, bindings: vec![], on_focus: None }
}

/// Common list behavior keeps cursor changes separate from activation.
fn list(id: &str, title: &str, rows: Vec<Row>, selected: Option<String>, action: &str, bindings: Vec<KeyBinding>) -> Pane {
    let selected = selected.filter(|selected| rows.iter().any(|row| &row.id == selected));
    Pane { id: id.into(), title: title.into(), content: Content::List { rows, header: vec![], selected, on_select: Some("select".into()), on_activate: Some(action.into()), on_reach_end: None }, bindings, on_focus: None }
}
