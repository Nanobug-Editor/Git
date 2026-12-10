//! Pending changes, persistent selections and explicit local commit operations.

use super::*;
mod tree;
mod selection;
pub(super) use tree::Tree;
pub(super) use selection::SelectionJobs;

/// A mutable comparison belongs to one snapshot side and version, independently of commit marks.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Preview {
    path: String,
    source: DiffSource,
    version: String,
}

impl Preview {
    /// Bind a read to the small file metadata rather than cloning its text.
    fn from_file(file: &PendingFile) -> Self {
        Self { path: file.path.clone(), source: file.source.clone(), version: file.version.clone() }
    }

    /// Refreshes and ordinary previews address the same pair; only previews are coalesced.
    pub(super) fn operation_matches(&self, operation: &Value) -> bool {
        matches!(operation.get("kind").and_then(Value::as_str), Some("diff" | "refresh"))
            && operation.get("path").and_then(Value::as_str) == Some(self.path.as_str())
            && operation.get("source") == Some(&json!(self.source))
    }

    fn matches(&self, diff: &FileDiff) -> bool {
        diff.path == self.path && diff.source == self.source && diff.version == self.version
    }
}

/// Any mutation holds the interaction against a second command until its outcome is known.
pub(super) fn is_write(operation: &Value) -> bool {
    if matches!(operation["kind"].as_str(),Some("query_history"|"locate_history"|"compare_trees"|"history_merge_review"|"prepare_line_history"|"blame"|"blame_at"|"blame_previous"|"annotate_document")) {return false;}
    if matches!(operation["kind"].as_str(),Some("menu_eligibility"|"file_plan"|"bind_document"|"compare_local"|"export_patch"|"preservations"|"push_review"|"reset_review"|"replay_review"|"prepare_rewrite"|"prepare_fixup"|"prepare_worktree"|"workspace_choose"|"workspace_open")){return false;}
    !matches!(operation.get("kind").and_then(Value::as_str), Some("probe" | "snapshot" | "work_preview" | "check" | "browse" | "refresh" | "history" | "history_delta" | "history_detail" | "history_preview" | "commit_detail" | "commit_preview" | "diff" | "merge_file" | "revision_tree" | "revision_blob" | "related"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Visual removals split a whole-file selection, and later additions keep unrelated selected lines.
    #[test]
    fn visual_ranges_merge_with_whole_and_partial_selections() {
        let mut state = State::default();
        let version = "v".to_string();
        state.diff = Some(FileDiff { change_runs:Vec::new(), comparison: None, old_path:None, path:"file".into(), source:DiffSource::Unstaged,
            new:TextVersion { binary: None, text:"0\n1\n2\n3\n4\n5\n".into(), exists:true, mode:"100644".into() },
            old:TextVersion { binary: None, text:String::new(), exists:false, mode:"100644".into() },
            version:version.clone(), rows:vec![], changes:(0..6).map(|id| Change { id, old_start:0, old_end:0,
                new_start:id, new_end:id + 1, kind:ChangeKind::Addition }).collect() });
        state.selections.insert("unstaged:file".into(), Selection { path:"file".into(), source:DiffSource::Unstaged,
            version, changes:None });
        state.work_action("remove-lines", &json!({"lines":[1,3]}), "new", "");
        assert_eq!(state.selections["unstaged:file"].changes, Some(vec![0,3,4,5]));
        state.work_action("add-lines", &json!({"lines":[2,5]}), "new", "");
        assert_eq!(state.selections["unstaged:file"].changes, Some(vec![0,2,3,4,5]));
        state.work_action("remove-lines", &json!({"lines":[0,6]}), "new", "");
        assert!(state.selections.is_empty());
    }
}

/// A single path can have independent staged and unstaged selections.
pub(super) fn file_id(source: &DiffSource, path: &str) -> String {
    format!("{}:{path}", if *source == DiffSource::Staged { "staged" } else { "unstaged" })
}

impl State {
    /// Only changed files lose their saved selections on a new repository snapshot.
    pub(super) fn update_snapshot(&mut self, snapshot: Snapshot) {
        if self.history_query.is_some()&&self.snapshot.as_ref().is_some_and(|old|old.head!=snapshot.head||
            !old.references.iter().map(|reference|(&reference.name,&reference.oid)).eq(snapshot.references.iter().map(|reference|(&reference.name,&reference.oid)))){
            self.history_stale=true;
        }
        self.cached_mutable = false;
        self.snapshot_fingerprint = snapshot_fingerprint(&snapshot);
        // Reconcile selected versions once; checking every selection against every file is quadratic.
        let versions: std::collections::HashMap<_, _> = snapshot.files.iter()
            .map(|file| (file_id(&file.source, &file.path), &file.version)).collect();
        self.selections.retain(|id, selection| versions.get(id).is_some_and(|version| **version == selection.version));
        self.references.rebuild(&snapshot.references, &self.collapsed);
        self.work_tree.rebuild(&snapshot.files, &self.selections);
        self.selection_jobs.rebase(&self.work_tree);
        self.snapshot = Some(snapshot);
        if self.page == Page::Work { self.choose_work_file(false); }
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
        self.work_tree.update_marks(&self.selections);
    }

    /// Resolve the file cursor independently of persistent commit marks.
    fn pending_file(&self, row: &str) -> Option<&PendingFile> {
        if let Some(index) = self.work_tree.file_indices.get(row) { return self.snapshot.as_ref()?.files.get(*index); }
        let (source, path) = if let Some(path) = row.strip_prefix("staged:") { (DiffSource::Staged, path) }
            else { (DiffSource::Unstaged, row.strip_prefix("unstaged:")?) };
        self.snapshot.as_ref()?.files.iter().find(|file| file.source == source && file.path == path)
    }

    /// Reconcile the preview after snapshots; entry explicitly chooses the first visible file order.
    pub(super) fn choose_work_file(&mut self, first: bool) {
        let files = self.snapshot.as_ref().map_or(&[][..], |snapshot| snapshot.files.as_slice());
        let selected = self.selected.get("work-files");
        // A directory owns its cursor and folding state while an older file read completes.
        let retain_directory = !first && selected.and_then(|id| self.work_tree.indices.get(id))
            .is_some_and(|index| self.work_tree.all[*index].expanded.is_some());
        let candidate = (!first).then(|| selected.and_then(|row| self.pending_file(row)))
            .flatten().or_else(|| retain_directory.then(|| self.work_file.as_ref().and_then(|preview|
                self.pending_file(&file_id(&preview.source, &preview.path)))).flatten())
            .or_else(|| self.work_tree.first_file.and_then(|index| files.get(index)))
            .map(Preview::from_file);
        if let Some(file) = &candidate && !retain_directory {
            let group = if file.source == DiffSource::Staged { "staged" } else { "unstaged" };
            self.selected.insert("work-files".into(), file_id(&file.source, &file.path));
            self.collapsed.remove(group);
            for (slash, _) in file.path.match_indices('/') {
                self.collapsed.remove(&format!("file-dir:{group}:{}", &file.path[..slash]));
            }
        } else if !retain_directory { self.selected.remove("work-files"); }
        if !candidate.as_ref().is_some_and(|file| self.diff.as_ref().is_some_and(|diff| file.matches(diff))) {
            self.retire_history();
        }
        self.work_file = candidate;
    }

    /// Cursor movement owns its read request; passive service callbacks cannot execute native tools.
    pub(super) fn preview_work_file(&mut self, row: &str) -> Option<Value> {
        if !self.opened || self.page != Page::Work { return None; }
        let target = Preview::from_file(self.pending_file(row)?);
        if !self.diff.as_ref().is_some_and(|diff| target.matches(diff)) { self.retire_history(); }
        self.work_file = Some(target);
        self.next_work_preview()
    }

    /// Reuse a loaded or identical in-flight preview; old targets cannot block the newest cursor.
    pub(super) fn next_work_preview(&self) -> Option<Value> {
        if !self.opened || self.page != Page::Work { return None; }
        let file = self.work_file.as_ref()?;
        if self.pending.values().any(|pending| work::is_write(&pending.operation)
            || pending.epoch == self.epoch && (pending.work_file.as_ref() == Some(file)
                || pending.operation.get("kind").and_then(Value::as_str) == Some("work_preview")
                    && pending.operation.get("path").and_then(Value::as_str) == Some(file.path.as_str())
                    && pending.operation.get("source") == Some(&json!(file.source)))) { return None; }
        if self.diff.as_ref().is_some_and(|diff| file.matches(diff)) { return None; }
        Some(json!({"kind":"diff","source":file.source,"path":file.path}))
    }

    /// Bundle the current file (or the first fresh file) with the entry snapshot in one helper call.
    pub(super) fn work_preview_operation(&self) -> Value {
        let file = self.selected.get("work-files").and_then(|row| self.pending_file(row));
        json!({"kind":"work_preview","source":file.map(|file| &file.source),"path":file.map(|file| &file.path)})
    }

    /// Fresh metadata reconciles the cursor before accepting its bundled content, without focus changes.
    pub(super) fn receive_work_preview(&mut self, snapshot: Snapshot, diff: Option<FileDiff>) {
        self.receive_snapshot(snapshot);
        if self.opened && self.page == Page::Work && diff.as_ref().is_some_and(|diff|
            self.work_file.as_ref().is_some_and(|file| file.matches(diff))) { self.diff = diff; }
    }

    /// Toggle a whole subtree on its staging side, including files hidden by collapsed nodes.
    /// A partial file selection counts as incomplete, so the first toggle selects every change.
    fn toggle_directory_selection(&mut self, row: &str) -> Vec<String> {
        let scope = self.pending_file(row).map(|file| (file.source.clone(), file.path.rsplit_once('/').map_or("", |(parent, _)| parent).to_owned()))
            .or_else(|| row.strip_prefix("file-dir:").and_then(|row| row.split_once(':'))
                .map(|(group, directory)| (if group == "staged" { DiffSource::Staged } else { DiffSource::Unstaged }, directory.to_owned())))
            .or_else(|| row.strip_prefix("group:").map(|group|
                (if group == "staged" { DiffSource::Staged } else { DiffSource::Unstaged }, String::new())));
        let Some((source, directory)) = scope else { return vec![]; };
        let prefix = format!("{directory}/");
        let mut selected: BTreeMap<_, _> = self.snapshot.iter().flat_map(|snapshot| &snapshot.files).filter(|file|
            file.source == source && (directory.is_empty() || file.path.starts_with(&prefix)))
            .map(|file| (file_id(&file.source, &file.path), Selection {
                path: file.path.clone(), source: file.source.clone(), version: file.version.clone(), changes: None })).collect();
        // Merge ordered keys to keep long shared path prefixes out of repeated tree lookups.
        let mut existing = self.selections.iter().peekable();
        let complete = selected.iter().all(|(id, file)| {
            while existing.peek().is_some_and(|(candidate, _)| *candidate < id) { existing.next(); }
            existing.peek().is_some_and(|(candidate, selection)|
                *candidate == id && selection.version == file.version && selection.changes.is_none())
        });
        let changed = selected.keys().cloned().collect();
        if complete {
            self.selections.retain(|_, selection| selection.source != source
                || !(directory.is_empty() || selection.path.starts_with(&prefix)));
        } else {
            self.selections.append(&mut selected);
        }
        changed
    }

    /// File actions are explicit; staging never toggles commit marks implicitly.
    pub(super) fn work_action(&mut self, action: &str, argument: &Value, pane: &str, row: &str) -> Option<Value> {
        self.menu = None;
        let mut changed = Vec::new();
        match action {
            "enter-work-files" if self.page == Page::Work => {
                self.focus("work-files");
                self.choose_work_file(false);
                return self.next_work_preview();
            }
            "open-working-file" => {
                if row.starts_with("group:") || row.starts_with("file-dir:") {
                    let id = row.strip_prefix("group:").unwrap_or(row).to_owned();
                    if !self.collapsed.remove(&id) { self.collapsed.insert(id); }
                    return None;
                }
                if self.page == Page::Work && self.pending_file(row).is_some() {
                    self.selected.insert("work-files".into(), row.into());
                    let operation = self.preview_work_file(row);
                    self.focus("new");
                    return operation;
                }
            }
            "check-file" => {
                self.check_selection(false, row);
            }
            "check-directory" => self.check_selection(true, row),
            "stage-file" | "toggle-stage-file" => {
                let file = self.pending_file(row).or_else(|| (pane != "work-files").then_some(())
                    .and_then(|_| self.diff.as_ref()).and_then(|diff|
                    self.snapshot.as_ref()?.files.iter().find(|file| file.path == diff.path && file.source == diff.source)))?;
                if action == "stage-file" && file.source == DiffSource::Staged { return None; }
                return Some(json!({"kind":if file.source == DiffSource::Staged {"unstage"} else {"stage"},"path":file.path,"version":file.version}));
            }
            "add-lines" | "remove-lines" => {
                if self.selection_jobs.pending() { self.message = "文件勾选尚未完成，请稍后重试。".into(); return None; }
                let Some(diff) = self.diff.as_ref().filter(|diff| matches!(diff.source, DiffSource::Staged|DiffSource::Unstaged)) else { return None; };
                let range = argument.get("lines").and_then(Value::as_array);
                let Some(range) = range.filter(|range| range.len() == 2) else {
                    self.message = "先在差异内容中用 V 选择改动行，再打开菜单。".into(); return None;
                };
                let start = range[0].as_u64().unwrap_or(0) as usize;
                let end = range[1].as_u64().unwrap_or(start as u64) as usize;
                let old = argument.get("side").and_then(Value::as_str).unwrap_or(pane) == "old";
                let id = file_id(&diff.source, &diff.path);
                changed.push(id.clone());
                let previous = self.selections.get(&id).filter(|selection| selection.version == diff.version);
                let previous_ids = previous.and_then(|selection| selection.changes.as_deref()).unwrap_or_default();
                let whole = previous.is_some_and(|selection| selection.changes.is_none());
                let (mut cursor, mut chosen) = (0, false);
                // IDs and source ranges are ordered: merge the visual range in one scan, without a tree per line.
                let selected: Vec<_> = diff.selectable_changes().filter_map(|change| {
                    while cursor < previous_ids.len() && previous_ids[cursor] < change.id { cursor += 1; }
                    let was_selected = whole || previous_ids.get(cursor) == Some(&change.id);
                    let (from, to) = if old { (change.old_start, change.old_end) } else { (change.new_start, change.new_end) };
                    let in_range = from < end && to > start;
                    chosen |= in_range;
                    (if in_range { action == "add-lines" } else { was_selected }).then_some(change.id)
                }).collect();
                if !chosen { self.message = "所选行没有可加入的改动。".into(); return None; }
                if selected.is_empty() { self.selections.remove(&id); }
                else { self.selections.insert(id, Selection { path: diff.path.clone(), source: diff.source.clone(), version: diff.version.clone(), changes: Some(selected) }); }
            }
            "commit" | "commit-push" => {
                if self.selection_jobs.pending() { self.message = "文件勾选尚未完成，请稍后重试。".into(); return None; }
                if self.selections.is_empty() || self.draft.trim().is_empty() { self.message = "请填写提交说明并明确勾选文件或改动行。".into(); return None; }
                if let Some(merge)=self.snapshot.as_ref().and_then(|snapshot|snapshot.merge.as_ref()) {
                    if action=="commit-push" {self.message="请先完成当前 Git 操作，再推送。".into();return None;}
                    if merge.plugin_started && matches!(merge.operation.as_str(),"cherry-pick"|"revert")
                        && let Some(stopped)=&merge.stopped {
                        return Some(json!({"kind":"commit_replay","stopped":stopped,"message":self.draft,"selections":self.selections.values().collect::<Vec<_>>(),"expected_head":self.snapshot.as_ref().and_then(|snapshot|snapshot.head.clone())}));
                    }
                    self.message="请通过当前操作的继续流程确认提交。".into();return None;
                }
                if action == "commit-push" && self.snapshot.as_ref().is_none_or(|snapshot| snapshot.upstream.is_none()) {
                    self.choose_remote("commit-push");
                    return None;
                }
                self.menu = None;
                return Some(json!({"kind":if action == "commit" {"commit"} else {"commit_and_push"},"message":self.draft,"selections":self.selections.values().collect::<Vec<_>>(),"expected_head":self.snapshot.as_ref().and_then(|snapshot| snapshot.head.clone())}));
            }
            _ => {}
        }
        if matches!(action, "add-lines" | "remove-lines") {
            self.work_tree.update_changed(&self.selections, &changed);
        }
        if pane == "work-files" && matches!(action, "check-file" | "check-directory") {
            // Checkbox clicks can move the native cursor without a separate selection callback.
            self.selected.insert(pane.into(), row.into());
            self.focus("work-files");
            return None;
        }
        None
    }

    /// Menu actions carry the exact file or visual range displayed when the menu opened.
    pub(super) fn work_menu(&mut self, pane: &str, row: &str) {
        if self.page != Page::Work { return; }
        let Some(menu) = &mut self.menu else { return; };
        if pane == "work-files" && !row.is_empty() {
            menu.items.push(MenuItem { label: "勾选 / 取消提交文件".into(), action: "check-file".into(), argument: json!({"id":row}), disabled: false });
            menu.items.push(MenuItem { label: "切换当前目录全选".into(), action: "check-directory".into(), argument: json!({"id":row}), disabled: false });
            menu.items.push(MenuItem { label: "暂存 / 取消暂存".into(), action: "toggle-stage-file".into(), argument: json!({"id":row}), disabled: false });
        }
        if ["new", "old"].contains(&pane) {
            let mut context = self.menu_context.clone();
            if let Some(fields) = context.as_object_mut() { fields.insert("side".into(), json!(pane)); }
            let disabled = context.get("lines").is_none();
            menu.items.push(MenuItem { label: "加入所选改动行".into(), action: "add-lines".into(), argument: context.clone(), disabled });
            menu.items.push(MenuItem { label: "移除所选改动行".into(), action: "remove-lines".into(), argument: context, disabled });
        }
        let disabled = self.recovery_required || self.selection_jobs.pending() || self.selections.is_empty() || self.draft.trim().is_empty();
        menu.items.push(MenuItem { label: "提交".into(), action: "commit".into(), argument: Value::Null, disabled });
        menu.items.push(MenuItem { label: "提交并推送".into(), action: "commit-push".into(), argument: Value::Null, disabled:disabled || self.snapshot.as_ref().is_some_and(|snapshot|snapshot.merge.is_some()) });
    }
}
