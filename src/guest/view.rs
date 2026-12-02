//! Convert Git state into ordinary native panes without drawing or owning editor buffers.

use super::*;
use nanobug_plugin_sdk::panel::{self, *};

impl State {
    /// Complete composition keeps project tabs and the contextual host footer outside its area.
    pub(super) fn panel(&self) -> Panel {
        let mut panes = Vec::new();
        let mut sections = Vec::new();
        for (id, title, kind) in [("tags", "标签", Some(ReferenceKind::Tag)), ("local", "本地分支", Some(ReferenceKind::Local)), ("remote", "远程分支", Some(ReferenceKind::Remote)), ("commit", "提交", None)] {
            let count = self.snapshot.as_ref().map_or(0, |snapshot| snapshot.references.iter().filter(|reference| Some(reference.kind) == kind).count());
            let content = if id == "commit" {
                Content::Text { document: TextDocument { id: "commit-message".into(), revision: self.draft_revision, text: self.draft.clone(), draft: true, ..Default::default() } }
            } else {
                let rows = self.reference_rows(id, kind.unwrap());
                let selected = self.selected.get(id).filter(|selected| rows.iter().any(|row| &row.id == *selected)).cloned();
                Content::List { rows, header: vec![], selected, on_select: Some("select".into()), on_activate: Some("enter-reference".into()) }
            };
            panes.push(Pane { id: id.into(), title: if id == "commit" { title.into() } else { format!("{title} ({count})") }, content,
                on_focus: Some("section".into()), bindings: self.bindings(id) });
            let node = if id == "commit" && self.commit_expanded {
                panes.push(Pane { id: "commit-buttons".into(), title: String::new(), on_focus: None,
                    content: Content::Buttons { items: vec![
                        MenuItem { label: "提交(&C)".into(), action: "commit".into(), argument: Value::Null, disabled: self.recovery_required || self.selections.is_empty() || self.draft.trim().is_empty() },
                        MenuItem { label: "提交并推送(&P)".into(), action: "commit-push".into(), argument: Value::Null, disabled: self.recovery_required || self.selections.is_empty() || self.draft.trim().is_empty() },
                    ] }, bindings: vec![] });
                Layout::PaneWithFooter { id: id.into(), footer: "commit-buttons".into(), rows: 2 }
            } else { leaf(id) };
            // Twelve total rows include the draft border and internal actions; the list gets the rest.
            let size = if id == "commit" && self.commit_expanded { Size::Fixed(12) }
                else if id == self.reference_section { Size::Flex(1) } else { Size::Fixed(2) };
            sections.push(LayoutItem { size, node });
        }
        let right = if self.prompt.is_some() { self.prompt_layout(&mut panes) } else { match self.page {
            Page::History | Page::Detail => self.history_layout(&mut panes),
            Page::Work => self.work_layout(&mut panes),
            Page::Merge => self.merge_layout(&mut panes),
            _ => {
                panes.push(label("welcome", "Git", &self.message));
                leaf("welcome")
            }
        }};
        Panel {
            id: "git".into(), revision: self.revision, closed: !self.opened,
            layout: split(Axis::Horizontal, vec![(Size::Fixed(30), Layout::Split { axis: Axis::Vertical, children: sections }), (Size::Flex(1), right)]),
            focus: panes.iter().any(|pane| pane.id == self.focus).then(|| self.focus.clone()),
            focus_revision: self.focus_revision, panes,
            hints: if self.section == "commit" { "返回: Esc | 切换窗口: Tab | 插入: i | 菜单: m".into() }
                else { format!("返回: Esc | 移动: j/k | 进入: Enter/l | 菜单: m | 切换窗口: Tab | 区域: 1/2/3/4{}", if self.page == Page::History && self.history_more { " | 更多历史: L" } else { "" }) },
            menu: self.menu.clone(), on_escape: Some("escape".into()),
            open_file: self.open_file.clone(),
            action_locks: if self.prompt.is_none() && self.page == Page::Merge && self.merge_file.is_some() { BTreeMap::from([("merge-apply".into(), vec!["merge-result".into()]), ("merge-save-close".into(), vec!["merge-result".into()])]) } else { BTreeMap::new() },
            locked_panes: if self.prompt.is_none() && self.page == Page::Merge && self.merge_file.is_some() && self.pending.values().any(|pending| pending.operation.get("kind").and_then(Value::as_str) == Some("save_merge_file")) { vec!["merge-result".into()] } else { vec![] },
        }
    }

    /// A directory is its own row; only complete branch leaves can load history.
    fn reference_rows(&self, section: &str, kind: ReferenceKind) -> Vec<Row> {
        let mut tree = BTreeMap::<String, Row>::new();
        for reference in self.snapshot.iter().flat_map(|snapshot| &snapshot.references).filter(|reference| reference.kind == kind) {
            let parts: Vec<_> = if kind == ReferenceKind::Tag { vec![reference.display.as_str()] } else { reference.display.split('/').collect() };
            let mut hidden = false;
            for depth in 0..parts.len().saturating_sub(1) {
                let path = parts[..=depth].join("/");
                let id = format!("dir:{section}:{path}");
                if !hidden {
                    tree.entry(format!("{path}/")).or_insert_with(|| Row { id: id.clone(), text: parts[depth].into(), depth, expanded: Some(!self.collapsed.contains(&id)), ..Default::default() });
                }
                hidden |= self.collapsed.contains(&id);
            }
            if !hidden {
                tree.insert(reference.display.clone(), Row { id: reference.name.clone(), text: parts.last().unwrap_or(&"").to_string(), depth: parts.len().saturating_sub(1), current: reference.current, ..Default::default() });
            }
        }
        tree.into_values().collect()
    }

    /// Keep the history frame and table columns stable while one commit expands inside it.
    fn history_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        let header = ["提交描述", "标签", "提交者", "提交时间"].into_iter().zip([5, 3, 2, 3])
            .map(|(text, weight)| ListColumn { text: text.into(), weight }).collect();
        let content = if self.page == Page::Detail {
            let commit = self.selected.get("history").and_then(|id| self.history.iter().find(|commit| &commit.oid == id))
                .or_else(|| self.detail.as_ref().map(|detail| &detail.commit));
            // A separate summary pane leaves the hidden history viewport untouched for Escape.
            panes.push(Pane { id: "history-summary".into(), title: String::new(),
                content: Content::List { rows: commit.map(commit_row).into_iter().collect(), header,
                    selected: commit.map(|commit| commit.oid.clone()), on_select: None, on_activate: None },
                on_focus: None, bindings: self.bindings("history-summary") });
            let details = self.detail_layout(panes);
            split(Axis::Vertical, vec![(Size::Fixed(2), inline("history-summary")), (Size::Flex(1), details)])
        } else {
            let mut history = list("history", "", self.history.iter().map(commit_row).collect(),
                self.selected.get("history").cloned(), "open-commit", self.bindings("history"));
            if let Content::List { header: columns, .. } = &mut history.content { *columns = header; }
            panes.push(history);
            self.with_status(panes, inline("history"))
        };
        frame("提交历史", content)
    }

    /// Publish asynchronous status inside its owning window without moving the outer frame.
    fn with_status(&self, panes: &mut Vec<Pane>, content: Layout) -> Layout {
        if self.message.is_empty() { return content; }
        panes.push(label("operation-status", "", &self.message));
        split(Axis::Vertical, vec![(Size::Fixed(2), inline("operation-status")), (Size::Flex(1), content)])
    }

    /// Nest the file/message column and equal comparison panes below the selected history row.
    fn detail_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        let Some(detail) = &self.detail else {
            panes.push(label("loading", "提交", &self.message));
            return frame("提交详情", inline("loading"));
        };
        let base = detail.commit.parents.get(detail.parent).map(|oid| format!("父提交 {} · {}", detail.parent + 1, &oid[..oid.len().min(8)])).unwrap_or_else(|| "初始提交 · 空树基准".into());
        let rows = file_tree_rows(
            detail.files.iter().map(|file| (file.path.as_str(), file.status.as_str())).collect(),
            "history-dir:", 0, &self.collapsed,
            |path, status, depth| Row { id: path.into(), depth, file: Some(FileRow { path: path.into(), decoration: status.into() }), ..Default::default() },
        );
        panes.push(list("files", "改动文件", rows, self.selected.get("files").cloned(), "open-file", self.bindings("files")));
        panes.push(Pane { id: "message".into(), title: "提交完整信息".into(), on_focus: None,
            content: Content::Text { document: TextDocument { id: format!("message:{}", detail.commit.oid), text: detail.commit.message.clone(), read_only: true, ..Default::default() } }, bindings: self.bindings("message") });
        self.diff_panes(panes);
        for pane in panes.iter_mut() {
            if pane.id == "new" { pane.title = "当前提交文件".into(); }
            if pane.id == "old" { pane.title = base.clone(); }
        }
        let content = split(Axis::Horizontal, vec![(Size::Flex(1), split(Axis::Vertical,
            vec![(Size::Flex(2), leaf("files")), (Size::Flex(1), leaf("message"))])),
            (Size::Flex(2), leaf("new")), (Size::Flex(2), leaf("old"))]);
        frame("提交详情", self.with_status(panes, content))
    }

    /// Spacer rows are view mappings only; both sides retain their real document line numbers.
    pub(super) fn diff_panes(&self, panes: &mut Vec<Pane>) {
        for (id, title, new) in [("new", "当前内容", true), ("old", "对比内容", false)] {
            let document = if let Some(diff) = &self.diff {
                let rows = diff.rows.iter().map(|row| if new { row.new } else { row.old }).collect();
                let marks = diff.rows.iter().filter_map(|row| {
                    let line = if new { row.new } else { row.old }?;
                    let kind = match row.kind {
                        crate::protocol::ChangeKind::Equal => return None,
                        crate::protocol::ChangeKind::Addition => panel::ChangeKind::Added,
                        crate::protocol::ChangeKind::Deletion => panel::ChangeKind::Deleted,
                        crate::protocol::ChangeKind::Modification => panel::ChangeKind::Modified,
                    };
                    Some(LineMark { start: line, end: line + 1, kind })
                }).fold(Vec::<LineMark>::new(), |mut marks, mark| {
                    // Native marks support ranges: avoid republishing one object per colored line.
                    if let Some(last) = marks.last_mut().filter(|last| last.end == mark.start
                        && std::mem::discriminant(&last.kind) == std::mem::discriminant(&mark.kind)) {
                        last.end = mark.end;
                    } else { marks.push(mark); }
                    marks
                });
                TextDocument { id: format!("{id}:{}:{}:{}", serde_json::to_string(&diff.source).unwrap_or_default(), diff.path, diff.version), revision: 0,
                    text: if new { diff.new.text.clone() } else { diff.old.text.clone() }, read_only: true,
                    path: Some(diff.path.clone()), presentation: TextPresentation { gutter: if new { GutterSide::Right } else { GutterSide::Left }, rows, marks, scroll_group: Some("diff".into()) }, ..Default::default() }
            } else { TextDocument { id: format!("empty-{id}"), read_only: true, ..Default::default() } };
            panes.push(Pane { id: id.into(), title: title.into(), content: Content::Text { document }, on_focus: None, bindings: self.bindings(id) });
        }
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
            bindings.push(KeyBinding { key: "Click".into(), action: "open-commit".into(), argument: Value::Null });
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
        panes.push(label("work-status", "", &if self.message.is_empty() { format!("已选择 {} 个文件差异", self.selections.len()) } else { self.message.clone() }));
        self.diff_panes(panes);
        split(Axis::Vertical, vec![(Size::Fixed(2), leaf("work-status")), (Size::Flex(1), split(Axis::Horizontal,
            vec![(Size::Fixed(30), leaf("work-files")), (Size::Flex(1), leaf("new")), (Size::Flex(1), leaf("old"))]))])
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

/// Use the same weighted columns for a history row and its expanded summary.
fn commit_row(commit: &Commit) -> Row {
    Row { id: commit.oid.clone(), text: format!("{}    {}    {}    {}", commit.subject, commit.references, commit.author, commit.time),
        columns: [(&commit.subject, 5), (&commit.references, 3), (&commit.author, 2), (&commit.time, 3)]
            .into_iter().map(|(text, weight)| ListColumn { text: text.clone(), weight }).collect(), ..Default::default() }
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
    Pane { id: id.into(), title: title.into(), content: Content::List { rows, header: vec![], selected, on_select: Some("select".into()), on_activate: Some(action.into()) }, bindings, on_focus: None }
}
