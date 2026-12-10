//! Convert Git state into ordinary native panes without drawing or owning editor buffers.

use super::*;
use nanobug_plugin_sdk::panel::{self, *};
use nanobug_plugin_sdk::comparison::{self, ComparisonPane};

/// Package-owned comparison key declaration; the host handles it without a guest callback.
pub(super) fn comparison_folding() -> &'static UnchangedFolding {
    static KEYS: std::sync::OnceLock<UnchangedFolding> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| toml::from_str(include_str!("../../comparison-keymap.toml")).expect("bundled comparison keymap"))
}

impl State {
    /// Complete composition keeps project tabs and the contextual host footer outside its area.
    pub(super) fn panel(&self) -> Panel {
        let mut panes = Vec::new();
        let mut sections = Vec::new();
        for (id, title) in [("tags", "[1] 标签"), ("local", "[2] 本地分支"), ("remote", "[3] 远程分支"), ("commit", "[4] 提交")] {
            let content = if id == "commit" {
                Content::Text { document: TextDocument { id: "commit-message".into(), revision: self.draft_revision, text: self.draft.clone(), draft: true, normal_mode: NormalMode::Navigation,
                    // Unknown repository state must not imply a clean working tree.
                    placeholder: self.snapshot.as_ref().map_or("", |snapshot| if snapshot.files.is_empty() { "暂无文件更改" } else { "请输入描述" }).into(),
                    presentation: TextPresentation { gutter: GutterSide::Hidden, ..Default::default() }, ..Default::default() }.into() }
            } else {
                let tree = self.references.get(id).unwrap();
                let rows = if !self.references.ready || tree.published == Some(tree.revision) { Vec::new() } else { tree.all.clone() };
                // Retained wire rows are empty; validate the cursor against the actual visible baseline.
                let selected = self.selected.get(id).filter(|selected| self.references.ready && tree.rows.iter().any(|row| &row.id == *selected)).cloned();
                Content::List { rows:rows.into(), header: vec![], selected, on_select: Some("select".into()), on_activate: Some("enter-reference".into()), on_reach_end: None }
            };
            panes.push(Pane { id: id.into(), title: title.into(), content,
                on_focus: Some("section".into()), bindings: self.bindings(id) });
            let node = if id == "commit" && self.commit_expanded {
                panes.push(Pane { id: "commit-buttons".into(), title: String::new(), on_focus: None,
                    content: Content::Buttons { items: vec![
                        MenuItem { label: "提交(&C)".into(), action: "commit".into(), argument: Value::Null, disabled: self.recovery_required || self.selection_jobs.pending() || self.selections.is_empty() || self.draft.trim().is_empty() },
                        MenuItem { label: "提交并推送(&P)".into(), action: "commit-push".into(), argument: Value::Null, disabled: self.recovery_required || self.selection_jobs.pending() || self.selections.is_empty() || self.draft.trim().is_empty() || self.snapshot.as_ref().is_some_and(|snapshot|snapshot.merge.is_some()) },
                    ] }, bindings: vec![] });
                Layout::PaneWithFooter { id: id.into(), footer: "commit-buttons".into(), rows: 2 }
            } else { leaf(id) };
            // Every compact pane keeps four content rows; borders and draft actions are additional.
            let footer_rows = if id == "commit" && self.commit_expanded { 2 } else { 0 };
            let size = if id == self.section { Size::Flex(1) } else { Size::Fixed(4 + 2 + footer_rows) };
            sections.push(LayoutItem { size, node });
        }
        let overlay=self.query_filter_draft.is_some()||self.query_picker.is_some()||self.review.is_some()||self.rewrite.is_some()||self.prompt.is_some()||self.worktree_form.is_some();
        let right = if self.query_filter_draft.is_some(){self.query_filter_layout(&mut panes)}else if self.query_picker.is_some(){self.query_picker_layout(&mut panes)}else if self.worktree_form.is_some(){self.worktree_layout(&mut panes)}else if self.rewrite.is_some(){self.rewrite_layout(&mut panes)}else if self.review.is_some(){self.review_layout(&mut panes)}else if self.prompt.is_some() { self.prompt_layout(&mut panes) } else { match self.page {
            Page::History | Page::Detail => self.history_layout(&mut panes),
            Page::Work => self.work_layout(&mut panes),
            Page::Merge => self.merge_layout(&mut panes),
            Page::Revision => self.revision_layout(&mut panes),
            Page::Local => self.local_compare_layout(&mut panes),
            Page::Blame => self.blame_layout(&mut panes),
            _ => {
                panes.push(label("welcome", "Git", ""));
                leaf("welcome")
            }
        }};
        // Prime the hidden working tree on data callbacks so entering it never serializes all files.
        if self.page != Page::Work || overlay { panes.push(self.work_pane()); }
        let mut list_snapshots = self.references.snapshots();
        if self.page==Page::Local && !overlay && let Some(comparison)=&self.local_compare {list_snapshots.insert("local-files".into(),comparison.snapshot(&self.collapsed));}
        if self.page==Page::Revision && !overlay && let Some(tree)=&self.revision_tree {list_snapshots.insert("revision-tree".into(),tree.snapshot());}
        if self.work_tree.ready {
            list_snapshots.insert("work-files".into(), self.work_tree.snapshot_with_marks(&self.collapsed, self.publication.is_some()));
        }
        if !overlay && self.page == Page::Detail && self.detail.is_some() {
            list_snapshots.insert("files".into(), ListSnapshot {
                revision: self.files_revision,
                retain_rows: self.published_files_revision == Some(self.files_revision),
                collapsed: self.collapsed.intersection(&self.files_directories).cloned().collect(),
                ..Default::default()
            });
        }
        if !overlay && matches!(self.page, Page::History | Page::Detail) && self.history_publish_ready && !self.history.is_empty() {
            list_snapshots.insert("history".into(), ListSnapshot { revision: self.history_revision,
                retain_rows: self.published_history_revision == Some(self.history_revision),
                append_from: self.history_append.filter(|(revision, _)| self.published_history_revision == Some(*revision)).map(|(revision, _)| revision),
                ..Default::default() });
        }
        // Pane bindings run outside text entry; every Git window can dismiss without navigating back.
        for pane in &mut panes {
            pane.bindings.push(KeyBinding { key: "q".into(), action: "close".into(), argument: Value::Null });
        }
        Panel {
            dim_column_styles: self.dim_merges,
            context_menu: self.context_menu.clone(),
            selection_groups: panes.iter().filter(|pane|matches!(pane.id.as_str(),"history"|"history-summary"|"history-next"))
                .map(|pane|(pane.id.clone(),"history".into())).collect(),
            row_overlays: BTreeMap::new(),
            row_appends: BTreeMap::new(),
            id: "git".into(), revision: self.revision, closed: !self.opened,
            layout: split(Axis::Horizontal, vec![(Size::Fixed(30), Layout::Split { axis: Axis::Vertical, children: sections }), (Size::Flex(1), right)]),
            focus: panes.iter().any(|pane| pane.id == self.focus).then(|| self.focus.clone()),
            focus_revision: self.focus_revision, panes,
            retained_selections: ["tags", "local", "remote"].contains(&self.section.as_str())
                .then(|| self.section.clone()).into_iter()
                // Keep the preview's source row visible without retaining its cursor or border focus.
                .chain(if !overlay { match self.page {
                    Page::Detail => Some("files".into()),
                    Page::Work => Some("work-files".into()),
                    _ => None,
                } } else { None }).collect(),
            hints: {
                let mut hints = if self.section == "commit" { match self.focus.as_str() {
                    "work-files" => "返回: Esc | 移动: j/k | 进入差异: Enter | 选择: s | 目录全选/取消: S | 暂存: a | 菜单: m | 区域: 1/2/3/4",
                    "new" | "old" => "返回文件: Esc | 移动: j/k | 菜单: m | 切换窗口: Tab",
                    _ => "返回: Esc | 进入文件: Enter | 插入: i | 切换窗口: Tab | 区域: 1/2/3/4",
                }.into() }
                    else { format!("返回: Esc | 移动: j/k | 进入: Enter/l | 菜单: m | 切换窗口: Tab | 区域: 1/2/3/4{}", if self.page == Page::History && self.history_more { " | 更多历史: L" } else { "" }) };
                if self.diff.is_some() && matches!(self.page, Page::Detail | Page::Work | Page::Local) {
                    hints.push_str(&format!(" | 折叠未更改: {}", comparison_folding().key));
                }
                hints.push_str(" | 关闭: q");
                if self.diff.as_ref().is_some_and(|diff|self.diff_binding(diff).is_some()){hints.push_str(" | 追加当前块: Alt+a");}
                hints
            },
            menu: self.menu.clone().map(|mut menu| {
                menu.items.push(MenuItem { label: "关闭 Git(&Q)".into(), action: "close".into(), argument: Value::Null, disabled: false });
                menu
            }), on_escape: Some("escape".into()),
            metadata_actions: vec!["close".into(), "collapse-commit".into(), "menu".into()],
            notice: self.notice.clone(),
            svg_icons: BTreeMap::from([
                ("tag".into(), include_str!("../../assets/icons/tag.svg").replace("currentColor", "#e7bd6f")),
                ("branch".into(), include_str!("../../assets/icons/git-branch.svg").replace("currentColor", "#8ddac0")),
            ]),
            list_snapshots,
            open_file: self.open_file.clone(),
            action_locks: if !overlay && self.page == Page::Merge && self.merge_file.is_some() { BTreeMap::from([("merge-apply".into(), vec!["merge-result".into()]), ("merge-save-close".into(), vec!["merge-result".into()])]) } else { BTreeMap::new() },
            locked_panes: if !overlay && self.page == Page::Merge && self.merge_file.is_some() && self.pending.values().any(|pending| pending.operation.get("kind").and_then(Value::as_str) == Some("save_merge_file")) { vec!["merge-result".into()] } else { vec![] },
        }
    }

    /// Keep the history frame and table columns stable while one commit expands inside it.
    fn history_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        let header: Vec<_> = ["哈希", "提交描述", "标签", "提交者", "提交时间"].into_iter().zip([1, 5, 3, 2, 3])
            .map(|(text, weight)| ListColumn { text: text.into(), weight }).collect();
        let retained = self.published_history_revision == Some(self.history_revision);
        let rows = if !self.history_publish_ready || retained { Vec::new() } else {
            let start = self.history_append.filter(|(revision, _)| self.published_history_revision == Some(*revision)).map_or(0, |(_, start)| start);
            self.history_display_rows(start)
        };
        let mut history = list("history", "", rows,
            self.selected.get("history").filter(|id| self.history_row_visible(id)).cloned(), "open-commit", self.bindings("history"));
        if let Content::List { header: columns, selected, on_reach_end, .. } = &mut history.content {
            *columns = header.clone();
            *on_reach_end = (self.history_more && self.history_switch.is_none()).then(|| "history-reach-end".into());
            if self.history_publish_ready {
                *selected = self.selected.get("history").filter(|id| self.history_row_visible(id)).cloned();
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
                    content: Content::List { rows: next.into(), header: vec![],
                        selected, on_select: None, on_activate: Some("open-commit".into()), on_reach_end: None },
                    on_focus: None, bindings: self.bindings("history-next") });
            }
            let details = self.detail_layout(panes);
            Layout::ExpandedRow { row: "history-summary".into(), next: has_next.then(|| "history-next".into()), child: Box::new(details) }
        } else {
            inline("history")
        };
        let title = self.history_switch.as_ref().filter(|reference| !reference.is_empty())
            .map(|reference| format!("提交历史 · {reference}"));
        {
            let mut items=vec![MenuItem{label:format!("范围(&R): {}",self.query_label()),action:"history-scope".into(),argument:Value::Null,disabled:false},
                MenuItem{label:if self.accepted_query().filters().active(){"筛选: 已应用(&F)"}else{"筛选(&F)"}.into(),action:"query-filter-open".into(),argument:Value::Null,disabled:false},
                MenuItem{label:"提交时间: UTC".into(),action:"query-filter-open".into(),argument:Value::Null,disabled:false}];
            if let Some(range)=&self.range {
                if !range.base.is_empty(){items.push(MenuItem{label:"交换方向(&S)".into(),action:"range-swap".into(),argument:Value::Null,disabled:range.returning});}
                items.push(MenuItem{label:"返回(&B)".into(),action:"range-return".into(),argument:Value::Null,disabled:range.returning});
            }
            panes.push(Pane{id:"history-tools".into(),title:String::new(),on_focus:None,bindings:self.bindings("history-tools"),
                content:Content::Buttons{items}});
            frame(title.as_deref().unwrap_or("提交历史"),split(Axis::Vertical,vec![(Size::Fixed(1),inline("history-tools")),(Size::Flex(1),content)]))
        }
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
        // Build and transmit the complete tree only on a new detail; directory folds are host projections.
        let rows = if self.published_files_revision == Some(self.files_revision) { Vec::new() } else { self.history_file_rows() };
        let selected = detail.and_then(|_| self.selected.get("files")).cloned();
        let mut files = list("files", "改动文件", rows, selected.clone(), "open-file", self.bindings("files"));
        if self.published_files_revision == Some(self.files_revision)
            && let Content::List { selected: current, .. } = &mut files.content
        {
            // Retained rows are intentionally absent here; validate against the accepted detail,
            // not the empty wire suffix, so entering and leaving the diff preserves the selection.
            *current = selected.filter(|id| {
                let decoded=self.history_row_file(id);
                let path=decoded.as_ref().map(|(_,path)|path.as_str()).unwrap_or(id);
                let hidden = self.collapsed.iter().filter_map(|fold| fold.strip_prefix("history-dir:"))
                    .any(|folder| path.strip_prefix(folder).is_some_and(|tail| tail.starts_with('/')));
                !hidden && (self.files_directories.contains(id)
                    || decoded.is_some())
            });
        }
        panes.push(files);
        // Read-only documents update by identity/revision: cached metadata cannot impersonate the
        // completed message, even when both versions belong to the same selected commit.
        let message_id = format!("{}:{}", if detail.is_some() { "message" } else { "pending-message" },
            commit.map_or("", |commit| commit.oid.as_str()));
        panes.push(Pane { id: "message".into(), title: "提交完整信息".into(), on_focus: None,
            content: Content::Text { document: TextDocument { id: message_id, text: commit.map_or_else(String::new, |commit| commit.message.clone()), read_only: true,
                presentation: TextPresentation { gutter: GutterSide::Hidden, soft_wrap: true, ..Default::default() }, ..Default::default() }.into() }, bindings: self.bindings("message") });
        let comparison = if self.history_review.is_some(){self.history_review_layout(panes)}else{self.diff_panes(panes)};
        for pane in panes.iter_mut() {
            if pane.id == "new" { pane.title = "当前提交文件".into(); }
            if pane.id == "old" { pane.title = self.diff.as_ref().and_then(|diff|diff.old_path.as_ref()).map_or_else(||base.clone(),|path|format!("{base} · {path}")); }
        }
        let content = split(Axis::Horizontal, vec![(Size::Flex(1), split(Axis::Vertical,
            vec![(Size::Flex(2), leaf("files")), (Size::Flex(1), leaf("message"))])),
            (Size::Flex(4), comparison)]);
        content
    }

    /// Delegate both native layout and view-only projections to the editor's public comparison builder.
    pub(super) fn diff_panes(&self, panes: &mut Vec<Pane>) -> Layout {
        let source = |id: &str, title: &str, new: bool| {
            let version=self.diff.as_ref().map(|diff|if new {&diff.new}else{&diff.old});
            let path=self.diff.as_ref().map_or("",|diff|diff.path.as_str());
            let title=super::media::title(title,version,path);
            let document = if let Some(diff) = &self.diff {
                let binding=if new {self.diff_binding(diff)}else{None};
                let identity = if new && matches!(diff.source,DiffSource::Unstaged|DiffSource::Local{..}) {format!("shared:{}",diff.path)}else{format!("{id}:{}:{}:{}", serde_json::to_string(&diff.source).unwrap_or_default(), diff.path, diff.version)};
                let retain = self.published_documents.get(id).is_some_and(|(previous, revision)| previous == &identity && *revision == 0);
                let image=if retain {None}else{super::media::image(if new {&diff.new}else{&diff.old},&diff.path)};
                TextDocument { id: identity, revision: 0, retain_content: retain && binding.is_none(),binding,
                    snapshot:diff.comparison.map(|handle|nanobug_plugin_sdk::panel::ComparisonSnapshot{handle,side:if new{0}else{1}}),
                    text: if retain || binding.is_some() || image.is_some() { String::new() } else if new { diff.new.text.clone() } else { diff.old.text.clone() },image,
                    read_only: binding.is_none(), path: Some(if new {diff.path.clone()}else{diff.old_path.clone().unwrap_or_else(||diff.path.clone())}), ..Default::default() }
            } else { TextDocument { id: format!("empty-{id}"), read_only: true, ..Default::default() } };
            let mut pane = ComparisonPane::new(id, title, document);
            pane.bindings = self.bindings(id);
            pane
        };
        comparison::two_way(source("new", "当前内容", true), source("old", "对比内容", false),
            self.diff.as_ref().map_or(&[], |diff| if super::media::image_path(&diff.path){&[]}else{diff.rows.as_slice()}), "diff")
            .with_unchanged_folding(&comparison_folding().key, comparison_folding().context).append_to(panes)
    }
    /// The host runs pane bindings only outside text entry, preserving Enter for draft newlines.
    pub(super) fn bindings(&self, pane: &str) -> Vec<KeyBinding> {
        if ["new", "old", "message"].contains(&pane) {
            let mut bindings=vec![KeyBinding { key: "m".into(), action: "menu".into(), argument: Value::Null }];
            if pane!="message" && self.diff.as_ref().is_some_and(|diff|self.diff_binding(diff).is_some()) {
                bindings.push(KeyBinding{key:"Alt+a".into(),action:"@comparison-append".into(),argument:Value::Null});
            }
            return bindings;
        }
        let mut bindings = ["tags", "local", "remote", "commit"].iter().enumerate().map(|(index, section)| KeyBinding { key: (index + 1).to_string(), action: "section".into(), argument: json!({"section":section}) }).collect::<Vec<_>>();
        if pane == "commit" {
            bindings.push(KeyBinding { key: "Enter".into(), action: "enter-work-files".into(), argument: Value::Null });
            return bindings;
        }
        bindings.push(KeyBinding { key: "m".into(), action: "menu".into(), argument: Value::Null });
        bindings.push(KeyBinding { key: "ContextMenu".into(), action: "menu".into(), argument: Value::Null });
        bindings.push(KeyBinding { key: "r".into(), action: "refresh".into(), argument: Value::Null });
        if pane == "history" {
            #[derive(serde::Deserialize)]struct HistoryBindings {bindings:Vec<KeyBinding>}
            static KEYS:std::sync::OnceLock<Vec<KeyBinding>>=std::sync::OnceLock::new();
            bindings.extend(KEYS.get_or_init(||toml::from_str::<HistoryBindings>(include_str!("../../history-keymap.toml")).expect("history keymap").bindings).iter().cloned().map(|mut binding| {
                // Keyboard pagination shares the wheel's immutable-tail identity so a
                // selection repaint cannot silently discard a queued load-more key.
                if binding.action == "history-reach-end" {
                    let (loaded, last_id) = self.history_display_frontier();
                    binding.argument = json!({"loaded":loaded,"last_id":last_id});
                }
                binding
            }));
        }
        if matches!(pane, "history" | "history-next") {
            bindings.push(KeyBinding { key: "DoubleClick".into(), action: "open-commit".into(), argument: Value::Null });
        }
        if pane == "history-summary" {
            bindings.push(KeyBinding { key: "DoubleClick".into(), action: "collapse-commit".into(), argument: Value::Null });
        }
        if matches!(pane, "tags" | "local" | "remote") {
            bindings.push(KeyBinding { key: "DoubleClick".into(), action: "enter-reference".into(), argument: Value::Null });
        }
        if matches!(pane, "files" | "work-files") {
            bindings.push(KeyBinding { key: "DoubleClick".into(), action: if pane == "files" { "open-file" } else { "open-working-file" }.into(), argument: Value::Null });
        }
        if pane == "work-files" {
            bindings.push(KeyBinding { key: "s".into(), action: "check-file".into(), argument: Value::Null });
            bindings.push(KeyBinding { key: "S".into(), action: "check-directory".into(), argument: Value::Null });
            bindings.push(KeyBinding { key: "Checkbox".into(), action: "check-file".into(), argument: Value::Null });
            bindings.push(KeyBinding { key: "a".into(), action: "stage-file".into(), argument: Value::Null });
        }
        bindings
    }

    /// The working view reuses the expanded detail composition without history metadata.
    fn work_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        panes.push(self.work_pane());
        let comparison = self.diff_panes(panes);
        split(Axis::Horizontal, vec![(Size::Fixed(30), leaf("work-files")), (Size::Flex(2), comparison)])
    }

    /// Retained trees publish only their cursor and folds during ordinary input.
    fn work_pane(&self) -> Pane {
        let rows = if !self.work_tree.ready || self.work_tree.published == Some(self.work_tree.revision) { vec![] } else { self.work_tree.all.clone() };
        let mut pane = list("work-files", "待提交改动", rows, None, "open-working-file", self.bindings("work-files"));
        if let Some(snapshot)=&self.snapshot && let Some(active)=snapshot.change_sets.iter().find(|set|Some(&set.id)==snapshot.active_change_set.as_ref()){
            pane.title=format!("待提交改动 · {}",active.name);
        }
        if let Content::List { selected, .. } = &mut pane.content {
            *selected = self.selected.get("work-files").filter(|id| self.work_tree.ready && self.work_tree.indices.contains_key(*id)).cloned();
        }
        pane
    }
}

/// Emit visible paths in lexical preorder, building shared directory rows only once.
/// `directory_prefix` preserves callback identities, and `base_depth` leaves room for group headings.
/// The caller supplies leaf metadata through `leaf`; `collapsed` controls both directory visibility and descendants.
pub(super) fn file_tree_rows(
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

/// Index directory identities once per accepted `files` set for bounded fold projection messages.
pub(super) fn file_directories(files: &[ChangedFile]) -> BTreeSet<String> {
    files.iter().flat_map(|file| file.path.match_indices('/').map(|(slash, _)|
        format!("history-dir:{}", &file.path[..slash]))).collect()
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
pub(super) fn commit_row(commit: &Commit, graph: Option<&GraphRow>) -> Row {
    let hash: String = commit.oid.chars().take(8).collect();
    Row { id: commit.oid.clone(),
        dimmed_columns: if commit.parents.len() > 1 { vec![1] } else { vec![] },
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
    Pane { id: id.into(), title: title.into(), content: Content::List { rows:rows.into(), header: vec![], selected, on_select: Some("select".into()), on_activate: Some(action.into()), on_reach_end: None }, bindings, on_focus: None }
}
