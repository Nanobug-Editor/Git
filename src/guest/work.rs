//! Pending changes, persistent selections and explicit local commit operations.

use super::*;

/// Any mutation holds the interaction against a second command until its outcome is known.
pub(super) fn is_write(operation: &Value) -> bool {
    !matches!(operation.get("kind").and_then(Value::as_str), Some("probe" | "snapshot" | "refresh" | "history" | "commit_detail" | "diff" | "merge_file"))
}

/// A single path can have independent staged and unstaged selections.
pub(super) fn file_id(source: &DiffSource, path: &str) -> String {
    format!("{}:{path}", if *source == DiffSource::Staged { "staged" } else { "unstaged" })
}

impl State {
    /// Only changed files lose their saved selections on a new repository snapshot.
    pub(super) fn update_snapshot(&mut self, snapshot: Snapshot) {
        self.selections.retain(|_, selection| snapshot.files.iter().any(|file|
            file.path == selection.path && file.source == selection.source && file.version == selection.version));
        self.snapshot = Some(snapshot);
    }

    /// Remove the submitted ranges only after Git returned an actual new commit object.
    pub(super) fn commit_succeeded(&mut self, operation: &Value) {
        if let Some(message) = operation.get("message").and_then(Value::as_str) {
            self.draft_revision += 1;
            self.draft_edit = Some(nanobug_plugin_sdk::DraftEdit { expected: message.into(), text: String::new() });
            if self.draft == message { self.draft.clear(); }
        }
        if let Some(selections) = operation.get("selections").and_then(Value::as_array) {
            for value in selections {
                if let Ok(selection) = serde_json::from_value::<Selection>(value.clone()) {
                    self.selections.remove(&file_id(&selection.source, &selection.path));
                }
            }
        }
    }

    /// Resolve the file cursor independently of persistent checkboxes.
    fn pending_file(&self, row: &str) -> Option<&PendingFile> {
        self.snapshot.as_ref()?.files.iter().find(|file| file_id(&file.source, &file.path) == row)
    }

    /// File actions are explicit; staging never toggles the commit checkbox implicitly.
    pub(super) fn work_action(&mut self, action: &str, argument: &Value, pane: &str, row: &str) -> Option<Value> {
        self.menu = None;
        match action {
            "open-working-file" => {
                if row.starts_with("group:") || row.starts_with("file-dir:") {
                    let id = row.strip_prefix("group:").unwrap_or(row).to_owned();
                    if !self.collapsed.remove(&id) { self.collapsed.insert(id); }
                    return None;
                }
                if let Some(file) = self.pending_file(row) {
                    let operation = json!({"kind":"diff","source":file.source,"path":file.path});
                    self.selected.insert("work-files".into(), row.into());
                    return Some(operation);
                }
            }
            "check-file" => {
                if let Some(file) = self.pending_file(row).cloned() {
                    let id = file_id(&file.source, &file.path);
                    if self.selections.remove(&id).is_none() {
                        self.selections.insert(id, Selection { path: file.path, source: file.source, version: file.version, changes: None });
                    }
                }
            }
            "stage-file" => {
                let file = self.pending_file(row).or_else(|| self.diff.as_ref().and_then(|diff|
                    self.snapshot.as_ref()?.files.iter().find(|file| file.path == diff.path && file.source == diff.source)))?;
                return Some(json!({"kind":if file.source == DiffSource::Staged {"unstage"} else {"stage"},"path":file.path,"version":file.version}));
            }
            "add-lines" | "remove-lines" => {
                let Some(diff) = self.diff.as_ref().filter(|diff| !matches!(diff.source, DiffSource::History { .. })) else { return None; };
                let range = argument.get("lines").and_then(Value::as_array);
                let Some(range) = range.filter(|range| range.len() == 2) else {
                    self.message = "先在差异内容中用 V 选择改动行，再打开菜单。".into(); return None;
                };
                let start = range[0].as_u64().unwrap_or(0) as usize;
                let end = range[1].as_u64().unwrap_or(start as u64) as usize;
                let old = argument.get("side").and_then(Value::as_str).unwrap_or(pane) == "old";
                let chosen: BTreeSet<_> = diff.changes.iter().filter(|change| {
                    let (from, to) = if old { (change.old_start, change.old_end) } else { (change.new_start, change.new_end) };
                    from < end && to > start
                }).map(|change| change.id).collect();
                if chosen.is_empty() { self.message = "所选行没有可加入的改动。".into(); return None; }
                let id = file_id(&diff.source, &diff.path);
                let mut selected: BTreeSet<_> = self.selections.get(&id).map(|selection| selection.changes.clone()
                    .unwrap_or_else(|| diff.changes.iter().map(|change| change.id).collect())).unwrap_or_default().into_iter().collect();
                if action == "add-lines" { selected.extend(chosen); } else { selected.retain(|id| !chosen.contains(id)); }
                if selected.is_empty() { self.selections.remove(&id); }
                else { self.selections.insert(id, Selection { path: diff.path.clone(), source: diff.source.clone(), version: diff.version.clone(), changes: Some(selected.into_iter().collect()) }); }
            }
            "commit" | "commit-push" => {
                if self.selections.is_empty() || self.draft.trim().is_empty() { self.message = "请填写提交说明并明确勾选文件或改动行。".into(); return None; }
                if action == "commit-push" && self.snapshot.as_ref().is_none_or(|snapshot| snapshot.upstream.is_none()) {
                    self.choose_remote("commit-push");
                    return None;
                }
                self.menu = None;
                return Some(json!({"kind":if action == "commit" {"commit"} else {"commit_and_push"},"message":self.draft,"selections":self.selections.values().collect::<Vec<_>>(),"expected_head":self.snapshot.as_ref().and_then(|snapshot| snapshot.head.clone())}));
            }
            _ => {}
        }
        None
    }

    /// Menu actions carry the exact file or visual range displayed when the menu opened.
    pub(super) fn work_menu(&mut self, pane: &str, row: &str) {
        if self.page != Page::Work { return; }
        let Some(menu) = &mut self.menu else { return; };
        if pane == "work-files" && !row.is_empty() {
            menu.items.push(MenuItem { label: "勾选 / 取消提交文件".into(), action: "check-file".into(), argument: json!({"id":row}), disabled: false });
            menu.items.push(MenuItem { label: "暂存 / 取消暂存".into(), action: "stage-file".into(), argument: json!({"id":row}), disabled: false });
        }
        if ["new", "old"].contains(&pane) {
            let mut context = self.menu_context.clone();
            if let Some(fields) = context.as_object_mut() { fields.insert("side".into(), json!(pane)); }
            let disabled = context.get("lines").is_none();
            menu.items.push(MenuItem { label: "加入所选改动行".into(), action: "add-lines".into(), argument: context.clone(), disabled });
            menu.items.push(MenuItem { label: "移除所选改动行".into(), action: "remove-lines".into(), argument: context, disabled });
        }
        let disabled = self.recovery_required || self.selections.is_empty() || self.draft.trim().is_empty();
        menu.items.push(MenuItem { label: "提交".into(), action: "commit".into(), argument: Value::Null, disabled });
        menu.items.push(MenuItem { label: "提交并推送".into(), action: "commit-push".into(), argument: Value::Null, disabled });
    }
}
