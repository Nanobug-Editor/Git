//! Git interaction state; native controls and Vim documents remain owned by the host.

mod view;
mod graph;
mod history_switch;
mod refs;
mod work;
mod branches;
mod merge;
mod localization;
mod persistence;
mod publication;
#[cfg(test)]
mod tests;

use crate::protocol::*;
use nanobug_plugin_sdk::{GridSurface, Input, Output, PluginEvent, Service, ServiceRequest};
use nanobug_plugin_sdk::panel::{self, Menu, MenuItem};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}};

thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

/// One isolated module instance belongs to one project, including its browsing state.
pub fn handle(input: Input) -> Output {
    STATE.with(|state| state.borrow_mut().handle(input))
}

/// Right-hand content is independent from the actual checked-out branch.
#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
enum Page { #[default] References, History, Detail, Work, Merge }

/// A pending helper result carries the view request epoch that created it.
struct Pending {
    epoch: u64,
    operation: Value,
    editor_revision: Option<u64>,
    /// Mutable previews are bound to a path, staging side and snapshot version.
    work_file: Option<work::Preview>,
    /// Immutable historical file previews share the navigation epoch but match their own target.
    history_file: Option<HistoryFile>,
}

/// Exact immutable comparison requested by a historical file-tree selection.
#[derive(Clone, PartialEq, Eq)]
struct HistoryFile {
    /// Commit whose changed content appears on the left.
    commit: String,
    /// Actual parent index used for the right side.
    parent: usize,
    /// Repository-relative changed file path.
    path: String,
}

impl HistoryFile {
    /// Identify a historical comparison read without copying any document text.
    fn operation(operation: &Value) -> Option<Self> {
        if !matches!(operation.get("kind")?.as_str()?, "diff" | "refresh") { return None; }
        let source = operation.get("source")?;
        if source.get("kind")?.as_str()? != "history" { return None; }
        Some(Self { commit: source.get("commit")?.as_str()?.into(),
            parent: source.get("parent")?.as_u64()? as usize,
            path: operation.get("path")?.as_str()?.into() })
    }

    /// Match cached paired content without serializing or cloning either large text document.
    fn matches(&self, diff: &FileDiff) -> bool {
        diff.path == self.path && matches!(&diff.source, DiffSource::History { commit, parent }
            if commit == &self.commit && *parent == self.parent)
    }
}

/// A short native text form for branch names and explicit push destinations.
struct Prompt { title: String, text: String, operation: Value, field: String, id: u64 }

/// Detached detail documents wait for the next data callback's destruction budget.
/// The accepted history itself remains visible and reusable during branch reads.
struct RetiredHistory {
    _detail: Option<CommitDetail>,
    _diff: Option<FileDiff>,
}

/// Drafts remain host-owned; an explicit checkpoint persists safe browsing data and navigation.
struct State {
    /// Negotiated single publication backend, separate from durable business and navigation state.
    publication: Option<(u64, nanobug_plugin_sdk::panel::PanelPublisher)>,
    /// Host-acknowledged durable UI support; legacy hosts retain the previous close behavior.
    persistent_ui: bool,
    /// Small last-published navigation avoids writing unchanged checkpoints on layout events.
    persisted_navigation: Option<Value>,
    /// Last checkpointed immutable pair; metadata refreshes never serialize its large body again.
    persisted_diff: Option<String>,
    /// Repository metadata is checkpointed only when its already-computed fingerprint changes.
    persisted_repository: Option<String>,
    /// Large immutable data is checkpointed only after accepted helper data, never on row movement.
    persist_data: bool,
    /// A restored mutable snapshot is display-only until an explicit repository refresh succeeds.
    cached_mutable: bool,
    /// Computed only on repository data changes; background checks send this small fingerprint.
    snapshot_fingerprint: String,
    opened: bool,
    revision: u64,
    focus_revision: u64,
    focus: String,
    /// The selected sidebar section owns the remaining height, including while focus is on the right.
    section: String,
    /// Last reference section used to restore navigation independently of sidebar sizing.
    reference_section: String,
    /// Keep draft actions visible after the first activation, including in its four-row preview.
    commit_expanded: bool,
    page: Page,
    snapshot: Option<Snapshot>,
    /// Reference rows are derived once per snapshot and reused during ordinary UI actions.
    references: refs::Trees,
    /// Full working-tree rows are shared with the host across ordinary navigation.
    work_tree: work::Tree,
    selected: BTreeMap<String, String>,
    collapsed: BTreeSet<String>,
    history: Vec<Commit>,
    /// At most one detached detail pair; branch switching never destroys it on a key event.
    retired_history: Option<RetiredHistory>,
    /// Previous accepted reference while `history_ref` requests another; prevents stale paging.
    history_switch: Option<String>,
    /// Bounded immutable summaries shared by recently visited references.
    history_cache: history_switch::Cache,
    /// Immutable commit positions are maintained with data, never rebuilt during scrolling.
    history_indices: BTreeMap<String, usize>,
    /// Derived once per history response; ordinary navigation reuses the same graph lanes.
    history_graph: Vec<nanobug_plugin_sdk::panel::GraphRow>,
    /// Incremental topology frontier; absent only when migrating a legacy checkpoint.
    history_builder: Option<graph::Builder>,
    /// A published prefix permits sending only the new suffix to the host's immutable list cache.
    history_append: Option<(u64, usize)>,
    /// Already persisted prefix and chunk count bound each data checkpoint to its changed tail.
    history_checkpoint_len: usize,
    history_checkpoint_chunks: usize,
    history_checkpoint_sizes: Vec<usize>,
    history_cache_full: bool,
    /// A graph too wide for the native contract is hidden without changing commit data.
    history_graph_overflow: bool,
    /// Monotonic list snapshot identity, changed only when history data is replaced or extended.
    history_revision: u64,
    /// The host retains this immutable list while details temporarily hide its pane.
    published_history_revision: Option<u64>,
    /// Reopening republishes cached rows on the data callback, never on a small-budget UI event.
    history_publish_ready: bool,
    history_more: bool,
    history_ref: String,
    /// Immutable first-page tip prevents moving branch names from shifting subsequent pages.
    history_tip: Option<String>,
    detail: Option<CommitDetail>,
    /// Immutable changed-file rows are republished only when a detail response replaces them.
    files_revision: u64,
    /// The host keeps this full tree while cursor/focus/folding events send only its identity.
    published_files_revision: Option<u64>,
    /// Valid directory IDs for the current detail; stale folds from other commits stay off the wire.
    files_directories: BTreeSet<String>,
    diff: Option<FileDiff>,
    /// Latest actual historical file selection; directory movement retains this preview target.
    history_file: Option<HistoryFile>,
    /// Latest working-file cursor; rapid movement coalesces behind one outstanding preview.
    work_file: Option<work::Preview>,
    message: String,
    /// Passive feedback is revisioned independently from content and ordinary focus updates.
    notice: Option<nanobug_plugin_sdk::panel::Notice>,
    notice_revision: u64,
    /// Read-only documents acknowledged by the immediately preceding panel publication.
    published_documents: BTreeMap<String, (String, u64)>,
    draft: String,
    menu: Option<Menu>,
    /// Host-bound cursor and visual range captured when an action menu opens.
    menu_context: Value,
    next_token: u32,
    epoch: u64,
    pending: BTreeMap<u32, Pending>,
    /// Retain one repair request while an existing read or explicit write is outstanding.
    disk_refresh: bool,
    /// Persistent selections are separate from the native cursor and Visual mode.
    selections: BTreeMap<String, Selection>,
    /// Only successful local commits propose clearing the exact submitted draft.
    draft_edit: Option<nanobug_plugin_sdk::DraftEdit>,
    draft_revision: u64,
    prompt: Option<Prompt>,
    open_file: Option<nanobug_plugin_sdk::panel::OpenFileRequest>,
    merge_file: Option<MergeFile>,
    merge_revision: u64,
    merge_native_revision: u64,
    merge_expected_revision: Option<u64>,
    merge_block: usize,
    merge_reveal: u64,
    /// A partially published index requires explicit recovery before any further repository writes.
    recovery_required: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            publication: None,
            persistent_ui: false, persisted_navigation: None, persisted_diff: None, persisted_repository: None, persist_data: false, cached_mutable: false,
            snapshot_fingerprint: String::new(),
            opened: false, revision: 0, focus_revision: 0, focus: "local".into(),
            section: "local".into(), reference_section: "local".into(), commit_expanded: false,
            page: Page::References, snapshot: None, references: refs::Trees::default(),
            selected: BTreeMap::new(), collapsed: BTreeSet::new(), history: vec![], retired_history: None,
            history_switch: None, history_cache: history_switch::Cache::default(), history_indices: BTreeMap::new(),
            history_graph: vec![], history_builder: Some(graph::Builder::default()), history_append: None,
            history_checkpoint_len: 0, history_checkpoint_chunks: 0, history_checkpoint_sizes: vec![], history_cache_full: false,
            history_graph_overflow: false,
            history_revision: 0, published_history_revision: None, history_publish_ready: true,
            history_more: false, history_ref: String::new(), history_tip: None, detail: None,
            files_revision: 1, published_files_revision: None, files_directories: BTreeSet::new(), diff: None, history_file: None, work_file: None,
            work_tree: work::Tree::default(),
            message: String::new(), notice: None, notice_revision: 0, published_documents: BTreeMap::new(), draft: String::new(),
            menu: None, menu_context: Value::Null, next_token: 1, epoch: 0, pending: BTreeMap::new(), disk_refresh: false,
            selections: BTreeMap::new(), draft_edit: None,
            draft_revision: 0, prompt: None, open_file: None, merge_file: None,
            merge_revision: 0, merge_native_revision: 0, merge_expected_revision: None, merge_block: 0,
            merge_reveal: 0,
            recovery_required: false,
        }
    }
}

impl State {
    /// Interpret one authorized input and publish a complete bounded native panel.
    fn handle(&mut self, mut input: Input) -> Output {
        // Even failed, unknown or stale results have the data budget. Release old allocations
        // before decoding new helper data; accepted history remains available for reconciliation.
        if matches!(input.event, PluginEvent::ServiceResult { .. }) {
            self.retired_history = None;
        }
        self.persistent_ui = input.ui_state_enabled;
        let restored_panel = if matches!(input.event, PluginEvent::Open) {
            input.ui_state.take().and_then(|saved| self.restore_checkpoint(saved.values))
        } else { None };
        self.configure_publication(input.ui.as_ref());
        if let PluginEvent::UiPublication { notice } = &input.event {
            return self.receive_publication(notice);
        }
        let state_only = self.publication.is_some() && self.page == Page::Work && self.menu.is_none()
            && matches!(&input.event, PluginEvent::Ui { action, .. } if matches!(action.as_str(), "check-file" | "check-directory"));
        self.message.clear();
        self.draft = input.draft.clone();
        let mut operation = None;
        match &input.event {
            PluginEvent::FilesChanged { .. } => self.disk_refresh = true,
            PluginEvent::Command { .. } => {
                self.open_file = None;
                self.opened = !self.opened;
                if self.opened && self.page == Page::Work {
                    operation = Some(self.work_preview_operation());
                } else if self.opened && self.history_switch.is_some() {
                    operation = Some(self.history_switch_operation());
                } else if self.opened && (!self.persistent_ui || self.snapshot.is_none()) {
                    operation = Some(self.refresh_operation());
                } else if self.opened {
                    operation = Some(json!({"kind":"check","snapshot_fingerprint":self.snapshot_fingerprint,
                        "reference":(!self.history_ref.is_empty()).then_some(&self.history_ref),
                        "tip":self.history_tip,"limit":self.history.len().max(200)}));
                }
            }
            PluginEvent::Ui { action, argument } => operation = self.action(action, argument),
            PluginEvent::ServiceResult { result } => {
                if let Some(pending) = self.pending.remove(&result.token) {
                    let current_preview = pending.history_file.as_ref().is_none_or(|file|
                        self.opened && self.page == Page::Detail && self.history_file.as_ref() == Some(file))
                        && pending.work_file.as_ref().is_none_or(|file|
                            self.opened && self.page == Page::Work && self.work_file.as_ref() == Some(file));
                    if (pending.epoch == self.epoch && current_preview) || work::is_write(&pending.operation) {
                        self.history_publish_ready = true;
                        operation = self.receive(&pending.operation, &result.value, pending.editor_revision);
                        if pending.operation.get("kind").and_then(Value::as_str) == Some("history_delta") {
                            self.cancel_history_switch();
                        }
                    }
                    // Passive replies only publish data. Further reads belong to user navigation.
                }
            }
            PluginEvent::SettingsChanged => {
                self.message = "Git 路径已应用；按刷新读取仓库。".into();
            }
            _ => {}
        }
        if self.disk_refresh && self.opened && self.pending.is_empty() && operation.is_none() {
            // Fixed historical comparisons and editable merge results retain their captured content.
            operation = Some(if self.merge_file.is_some() || self.page == Page::Detail {
                json!({"kind":"snapshot"})
            } else { self.refresh_operation() });
            self.disk_refresh = false;
        }
        if operation.is_some() && matches!(&input.event, PluginEvent::ServiceResult { .. }) {
            // Completed warnings survive the next passive read, whose loading state has no message.
            self.publish_message();
            self.message.clear();
        }
        let services: Vec<ServiceRequest> = operation.into_iter().filter_map(|operation| {
            if self.cached_mutable && work::is_write(&operation) {
                self.message = "已恢复上次浏览状态；请先按 r 刷新仓库，再执行写操作。".into();
                return None;
            }
            if self.recovery_required && work::is_write(&operation) {
                self.message = "暂存区需要恢复，已暂停写操作。请按错误提示恢复 index.lock 后重新加载插件。".into();
                return None;
            }
            if self.pending.values().any(|pending| work::is_write(&pending.operation)) {
                self.message = "Git 操作尚未完成，请等待结果。".into();
                return None;
            }
            let path = input.settings.get("git-path").and_then(Value::as_str).unwrap_or("");
            if path.is_empty() {
                self.message = "请先在设置 → Git 中选择 Git 程序，或点击自动识别。".into();
                if operation.get("kind").and_then(Value::as_str) == Some("history_delta") { self.cancel_history_switch(); }
                return None;
            }
            let history_file = (operation.get("kind").and_then(Value::as_str) == Some("diff"))
                .then(|| HistoryFile::operation(&operation)).flatten();
            let work_file = self.work_file.as_ref().filter(|file|
                operation.get("kind").and_then(Value::as_str) == Some("diff") && file.operation_matches(&operation)).cloned();
            // Cursor previews do not invalidate an unrelated in-flight snapshot or parent read.
            if history_file.is_none() && work_file.is_none() {
                self.epoch += 1;
                if operation.get("kind").and_then(Value::as_str) != Some("history_delta") {
                    self.cancel_history_switch();
                }
            }
            let token = self.next_token;
            self.next_token = self.next_token.wrapping_add(1).max(1);
            let editor_revision = matches!(operation.get("kind").and_then(Value::as_str), Some("transform_merge" | "save_merge_file")).then_some(self.merge_native_revision);
            self.pending.insert(token, Pending { epoch: self.epoch, operation: operation.clone(), editor_revision, work_file, history_file });
            // Loading keeps the content geometry stable; completed feedback uses a passive toast.
            self.message.clear();
            Some(ServiceRequest {
                token,
                operation: Service::RunToolInput {
                    tool: "git-helper".into(), args: vec![],
                    stdin: json!({"git_path":path,"expected":if work::is_write(&operation) { self.snapshot.as_ref().map(|snapshot| json!({"head":snapshot.head,"branch":snapshot.branch})) } else { None },"operation":operation}).to_string(),
                },
            })
        }).collect();
        let ui_state = self.checkpoint_patch();
        if state_only && self.message.is_empty() && services.is_empty() {
            return self.publish_row_states(ui_state);
        }
        self.publish_message();
        if !self.opened { self.notice = None; }
        self.revision += 1;
        let mut panel = if let Some(mut restored) = restored_panel {
            // Cold hydration already validated complete rows; update only this Open input's envelope.
            restored.revision = self.revision;
            if let Some(pane) = restored.panes.iter_mut().find(|pane| pane.id == "commit") {
                if let panel::Content::Text { document } = &mut pane.content {
                    document.text = self.draft.clone(); document.revision = self.draft_revision;
                    document.normal_mode = panel::NormalMode::Navigation;
                }
            }
            restored
        } else if self.opened || self.open_file.is_some() || (self.persistent_ui && self.snapshot.is_some()) { self.panel() } else {
            // Closing releases the host's immutable list cache without serializing hidden history.
            self.published_history_revision = None;
            self.history_publish_ready = false;
            nanobug_plugin_sdk::panel::Panel { id: "git".into(), revision: self.revision, closed: true,
                layout: nanobug_plugin_sdk::panel::Layout::Pane { id: "closed".into() },
                panes: vec![view::label("closed", "Git", "")], ..Default::default() }
        };
        if panel.closed && !self.persistent_ui {
            self.references.close();
            self.published_history_revision = None;
            self.published_files_revision = None;
            self.work_tree.published = None;
            self.work_tree.ready = false;
            self.history_publish_ready = false;
        }
        self.references.acknowledge(&panel.list_snapshots);
        if panel.list_snapshots.get("work-files").is_some_and(|snapshot| !snapshot.retain_rows) {
            self.work_tree.published = Some(self.work_tree.revision);
        }
        if panel.list_snapshots.get("files").is_some_and(|snapshot| !snapshot.retain_rows) {
            self.published_files_revision = Some(self.files_revision);
        }
        if panel.list_snapshots.get("history").is_some_and(|snapshot| !snapshot.retain_rows) {
            self.published_history_revision = Some(self.history_revision);
        }
        self.published_documents = if panel.closed && !self.persistent_ui { BTreeMap::new() } else {
            panel.panes.iter().filter_map(|pane| match &pane.content {
                nanobug_plugin_sdk::panel::Content::Text { document } if document.read_only =>
                    Some((pane.id.clone(), (document.id.clone(), document.revision))),
                _ => None,
            }).collect()
        };
        localization::panel(&mut panel, input.viewport.and_then(|viewport| viewport.appearance).map(|appearance| appearance.language).unwrap_or(nanobug_plugin_sdk::canvas::Language::SimplifiedChinese));
        let mut output = Output {
            file_subscriptions: (input.file_changes_contract.as_deref() == Some(nanobug_plugin_sdk::files::CONTRACT)).then(|| {
                if self.opened { vec![nanobug_plugin_sdk::files::Watch {
                    path: ".".into(), recursive: true, kinds: vec![], exclude: vec![],
                }] } else { vec![] }
            }),
            surface: Some(GridSurface { title: "Git".into(), panel: Some(panel), ..Default::default() }),
            services,
            draft_edit: self.draft_edit.take(),
            ui_state,
            ..Default::default()
        };
        self.publish_output(&mut output);
        output
    }

    /// Request focus only on explicit navigation, never on ordinary data refresh.
    fn focus(&mut self, pane: &str) { self.focus = pane.into(); self.focus_revision += 1; }

    /// Preserve completed feedback even when a successful data callback schedules another read.
    fn publish_message(&mut self) {
        if !self.message.trim().is_empty() {
            self.message.truncate(self.message.floor_char_boundary(8192));
            self.notice_revision = self.notice_revision.wrapping_add(1).max(1);
            self.notice = Some(nanobug_plugin_sdk::panel::Notice { id: self.notice_revision, message: self.message.clone() });
        }
    }

    /// Read the next immutable-tip page once; an already active request supplies the same rows.
    fn next_history_operation(&self) -> Option<Value> {
        if self.history_switch.is_some() || !self.history_more || self.pending.values().any(|pending| pending.epoch == self.epoch
            && pending.operation.get("kind").and_then(Value::as_str) == Some("history")
            && pending.operation.get("skip").and_then(Value::as_u64) == Some(self.history.len() as u64)) {
            return None;
        }
        Some(json!({"kind":"history","reference":self.history_tip.as_deref().unwrap_or(&self.history_ref),"skip":self.history.len(),"limit":200}))
    }

    /// Resolve row identities without scanning a long loaded history on every cursor movement.
    fn history_position(&self, id: &str) -> Option<usize> {
        self.history_indices.get(id).copied().or_else(|| {
            // Directly constructed test states may predate their first received data baseline.
            (self.history_indices.len() != self.history.len()).then(|| self.history.iter().position(|commit| commit.oid == id)).flatten()
        })
    }

    /// Rebuild the transient index only when loading a durable checkpoint or replacing its data.
    fn index_history(&mut self) {
        self.history_indices = self.history.iter().enumerate().map(|(index, commit)| (commit.oid.clone(), index)).collect();
    }

    /// Refresh the displayed comparison together with file versions after ordinary-file editing.
    fn refresh_operation(&self) -> Value {
        if self.page == Page::Work { return self.work_preview_operation(); }
        if self.history_switch.is_some() { return self.history_switch_operation(); }
        self.diff.as_ref().map_or_else(|| if self.page == Page::References {
            json!({"kind":"browse","reference":self.selected.get("local"),"limit":200})
        } else { json!({"kind":"snapshot"}) }, |diff| json!({"kind":"refresh","source":diff.source,"path":diff.path}))
    }

    /// Reference movement selects only; historical file movement previews and Enter moves inward.
    fn action(&mut self, action: &str, argument: &Value) -> Option<Value> {
        let pane = argument.get("pane").and_then(Value::as_str).unwrap_or("");
        let row = argument.get("id").or_else(|| argument.get("selected")).and_then(Value::as_str)
            .or_else(|| self.selected.get(pane).map(String::as_str)).unwrap_or("").to_owned();
        match action {
            "section" => {
                let section = argument.get("section").and_then(Value::as_str).unwrap_or(pane);
                if ["tags", "local", "remote", "commit"].contains(&section) {
                    let entering_work = self.page != Page::Work || self.section != "commit" || argument.get("section").is_some();
                    self.section = section.into();
                    self.focus(section);
                    self.menu = None;
                    if section == "commit" {
                        self.commit_expanded = true;
                        if !entering_work { return None; }
                        self.retire_history();
                        self.page = Page::Work;
                        self.history_file = None;
                        self.choose_work_file(true);
                        if argument.get("section").is_some() && self.selections.is_empty() { self.focus("work-files"); }
                        return Some(self.work_preview_operation());
                    }
                    self.reference_section = section.into();
                }
            }
            "select" => {
                self.selected.insert(pane.into(), row.clone());
                if pane == "history" && self.opened && self.page == Page::History
                    && self.history_position(&row).is_some_and(|index| self.history.len() - index - 1 <= 20) {
                    return self.next_history_operation();
                }
                if pane == "files" && self.page == Page::Detail {
                    if self.focus != "files" { self.focus("files"); }
                    return self.preview_history_file(&row);
                }
                if pane == "work-files" && self.page == Page::Work {
                    if self.focus != "work-files" { self.focus("work-files"); }
                    return self.preview_work_file(&row);
                }
            }
            "enter-reference" => {
                if row.starts_with("dir:") {
                    if !self.collapsed.remove(&row) { self.collapsed.insert(row); }
                    self.references.fold(pane, &self.collapsed);
                } else if !row.is_empty() {
                    if ["local", "remote", "tags"].contains(&pane) {
                        // Activation can arrive without a separate select callback (for example after Tab).
                        self.selected.insert(pane.into(), row.clone());
                        self.section = pane.into();
                        self.reference_section = pane.into();
                    }
                    let operation = self.start_history(row);
                    self.focus("history");
                    return Some(operation);
                }
            }
            "more-history" if self.history_more => return self.next_history_operation(),
            "history-reach-end" if pane == "history" && self.opened && self.page == Page::History => {
                // Old viewport events cannot load a page for a replaced or already appended list.
                if argument.get("loaded").and_then(Value::as_u64) == Some(self.history.len() as u64)
                    && argument.get("last_id").and_then(Value::as_str) == self.history.last().map(|commit| commit.oid.as_str()) {
                    return self.next_history_operation();
                }
            }
            "open-commit" if !row.is_empty() => {
                // Retained rows belong to the last accepted branch until reconciliation completes.
                if self.history_switch.is_some() || self.history_position(&row).is_none() { return None; }
                self.selected.insert("history".into(), row.clone());
                self.detail = None; self.diff = None; self.history_file = None;
                // The complete empty composition exists immediately; data arrives in the background.
                self.page = Page::Detail; self.focus("files");
                // Fetch ahead when the current page cannot fill the three-row history footer.
                if self.history_more && self.history_position(&row)
                    .is_some_and(|index| self.history.len() - index - 1 < panel::MAX_EXPANDED_NEXT_ROWS) {
                    return Some(json!({"kind":"history_preview","reference":self.history_tip.as_deref().unwrap_or(&self.history_ref),
                        "skip":self.history.len(),"limit":200,"commit":row,"parent":0,"path":null}));
                }
                return Some(json!({"kind":"commit_preview","commit":row,"parent":0,"path":null}));
            }
            "open-file" if !row.is_empty() => {
                if row.starts_with("history-dir:") {
                    if !self.collapsed.remove(&row) { self.collapsed.insert(row); }
                    return None;
                }
                if self.opened && self.page == Page::Detail && self.detail.as_ref()
                    .is_some_and(|detail| detail.files.iter().any(|file| file.path == row)) {
                    self.selected.insert("files".into(), row.clone());
                    let operation = self.preview_history_file(&row);
                    // The comparison panes already exist, so pending reads never need to steal focus later.
                    self.focus("new");
                    return operation;
                }
            }
            "parent" => {
                self.menu = None;
                if let Some(detail) = &mut self.detail {
                    let parent = argument.get("parent").and_then(Value::as_u64).unwrap_or(0);
                    let path = self.history_file.as_ref().map(|file| file.path.clone())
                        .or_else(|| self.diff.as_ref().map(|diff| diff.path.clone()));
                    let operation = json!({"kind":"commit_preview","commit":detail.commit.oid,"parent":parent,"path":path});
                    // Subsequent cursor reads use the requested parent while its new file list arrives.
                    detail.parent = parent as usize;
                    self.history_file = path.map(|path| HistoryFile { commit: detail.commit.oid.clone(), parent: detail.parent, path });
                    self.diff = None;
                    return Some(operation);
                }
            }
            "menu" => { self.menu_context = argument.clone(); self.menu(pane, &row); }
            "close-menu" => self.menu = None,
            "refresh" => {
                self.menu = None;
                return Some(self.refresh_operation());
            }
            "escape" => {
                if self.menu.take().is_some() { return None; }
                if self.prompt.take().is_some() { return None; }
                let focus = argument.get("focus").and_then(Value::as_str).unwrap_or(&self.focus);
                match self.page {
                    Page::Work if ["new", "old"].contains(&focus) => self.focus("work-files"),
                    Page::Work if focus != "commit" => self.focus("commit"),
                    Page::Detail if ["new", "old"].contains(&focus) => self.focus("files"),
                    Page::Detail => { self.page = Page::History; self.history_file = None; self.focus("history"); }
                    Page::History if focus != self.section => { let section = self.section.clone(); self.focus(&section); }
                    _ => self.opened = false,
                }
            }
            "open-actual-file" => {
                if let Some(diff) = &self.diff {
                    let path = self.snapshot.as_ref().map(|snapshot| format!("{}/{}", snapshot.root.trim_end_matches(['/', '\\']), diff.path)).unwrap_or_else(|| diff.path.clone());
                    self.open_file = Some(nanobug_plugin_sdk::panel::OpenFileRequest { id: self.revision + 1, path });
                    self.opened = false; self.menu = None;
                }
            }
            _ => {
                if action.starts_with("branch-") || action.starts_with("remote-") || action.starts_with("prompt-") { return self.branch_action(action, argument); }
                if action.starts_with("merge-") { return self.merge_action(action, argument); }
                return self.work_action(action, argument, pane, &row);
            }
        }
        None
    }

    /// Decode only complete, successful transport replies; never present truncated JSON as data.
    fn receive(&mut self, operation: &Value, value: &Result<Value, String>, editor_revision: Option<u64>) -> Option<Value> {
        let reply = value.as_ref().map_err(Clone::clone).and_then(|value| {
            if value.get("code").and_then(Value::as_i64) != Some(0) || value.get("truncated").and_then(Value::as_bool) != Some(false) {
                return Err(format!("Git helper 执行失败或输出超限：{}", value.get("stderr").and_then(Value::as_str).unwrap_or("未收到完整结果")));
            }
            serde_json::from_str::<Response>(value.get("stdout").and_then(Value::as_str).unwrap_or(""))
                .map_err(|error| format!("Git 返回无效结果：{error}"))?
                .result.map_err(|error| format!("{}\n{}{}", error.message, error.stderr,
                    if error.dependencies.is_empty() { String::new() } else { format!("\n需要明确选择的关联改动：{}", error.dependencies.join("、")) }))
        });
        self.persist_data |= match &reply {
            Ok(Reply::Checked { snapshot, commits, .. }) => snapshot.is_some() || commits.is_some(),
            Ok(Reply::Probe { .. }) | Err(_) => false,
            Ok(_) => true,
        };
        match reply {
            Ok(Reply::Checked { fingerprint, snapshot, commits, more, history_error }) => {
                if let Some(snapshot) = snapshot { self.receive_snapshot(snapshot); }
                self.snapshot_fingerprint = fingerprint;
                self.cached_mutable = false;
                if self.page == Page::Work { self.choose_work_file(false); }
                if operation.get("reference").and_then(Value::as_str) == Some(self.history_ref.as_str()) {
                    if let Some(commits) = commits { self.receive_history(&json!({"skip":0}), commits, more); }
                    if let Some(error) = history_error { self.message = error; }
                }
            }
            Ok(Reply::Completed { message, commit, refresh_error, recovery_required, push_error }) => {
                self.recovery_required |= recovery_required;
                if commit.is_some() { self.commit_succeeded(operation); }
                self.message = format!("{message}\n{refresh_error}{}{}",
                    if recovery_required { "\n需要恢复仓库状态，请勿重复执行本次操作。" } else { "\n操作已完成，请刷新仓库。" },
                    push_error.map_or(String::new(), |error| format!("\n推送失败：{}；仅重试推送。", error.message)));
            }
            Ok(Reply::Refreshed { snapshot, diff, diff_error }) => {
                let current = HistoryFile::operation(operation).is_none_or(|file|
                    self.opened && self.page == Page::Detail && self.history_file.as_ref().is_none_or(|target| target == &file))
                    && (self.page != Page::Work || self.work_file.as_ref().is_some_and(|file| file.operation_matches(operation)));
                self.update_snapshot(snapshot);
                if current { self.diff = diff; }
                self.message = diff_error.unwrap_or_default();
            }
            Ok(Reply::Snapshot { snapshot }) => {
                self.receive_snapshot(snapshot);
            }
            Ok(Reply::WorkPreview { snapshot, diff, diff_error, message }) => {
                self.receive_work_preview(snapshot, diff);
                self.message = message;
                if let Some(error) = diff_error {
                    if !self.message.is_empty() { self.message.push('\n'); }
                    self.message.push_str(&error);
                }
            }
            Ok(Reply::Browse { snapshot, reference, commits, more, history_error }) => {
                self.receive_snapshot(snapshot);
                if let Some(reference) = reference {
                    self.start_history(reference);
                    if let Some(commits) = commits { self.receive_history(&json!({"skip":0}), commits, more); }
                }
                if let Some(error) = history_error { self.message = error; }
            }
            Ok(Reply::Probe { version, .. }) => self.message = version,
            Ok(Reply::History { commits, more }) => {
                self.receive_history(operation, commits, more);
            }
            Ok(Reply::HistoryDelta { entries, commits, more }) => {
                self.receive_history_delta(entries, commits, more);
            }
            Ok(Reply::HistoryDetail { commits, more, history_error, detail }) => {
                if let Some(commits) = commits { self.receive_history(operation, commits, more); }
                if let Some(error) = history_error { self.message = error; }
                self.receive_detail(detail);
            }
            Ok(Reply::CommitDetail { detail }) => {
                self.message.clear();
                self.receive_detail(detail);
            }
            Ok(Reply::CommitPreview { detail, diff, diff_error }) => {
                self.receive_preview(detail, diff);
                self.message = diff_error.unwrap_or_default();
            }
            Ok(Reply::HistoryPreview { commits, more, history_error, detail, diff, diff_error }) => {
                if let Some(commits) = commits { self.receive_history(operation, commits, more); }
                self.receive_preview(detail, diff);
                for error in [history_error, diff_error].into_iter().flatten() {
                    if !self.message.is_empty() { self.message.push('\n'); }
                    self.message.push_str(&error);
                }
            }
            Ok(Reply::Diff { diff }) => {
                if matches!(&diff.source, DiffSource::History { .. }) &&
                    (!self.opened || self.page != Page::Detail || self.history_file.as_ref().is_none_or(|file| !file.matches(&diff))) {
                    return None;
                }
                self.diff = Some(diff); self.message.clear();
            }
            Ok(Reply::Updated { snapshot, message, commit, recovery_required }) => {
                self.recovery_required |= recovery_required;
                if commit.is_some() { self.commit_succeeded(operation); }
                if operation.get("kind").and_then(Value::as_str) == Some("start_merge") && snapshot.merge.is_some() { self.page = Page::Merge; self.focus("conflicts"); }
                if operation.get("kind").and_then(Value::as_str) == Some("finish_merge") { self.page = Page::References; self.merge_file = None; self.focus("local"); }
                self.update_snapshot(snapshot); self.message = message;
                if self.page == Page::Work { self.diff = None; }
            }
            Ok(Reply::MergeFile { file }) => {
                if editor_revision.is_none_or(|revision| revision == self.merge_native_revision) { self.receive_merge_file(file, operation); }
                else { self.message = "结果已继续编辑；已忽略过期的自动处理结果。".into(); }
            }
            Ok(Reply::MergeSaved { snapshot, next, message }) => {
                self.update_snapshot(snapshot); self.message = message;
                if editor_revision.is_some_and(|revision| revision != self.merge_native_revision) {
                    self.message.push_str("\n较新的手动文本仍保留在中栏，未跳转或覆盖；请检查后继续处理。");
                    return None;
                }
                self.merge_file = None;
                if let Some(file) = next { self.receive_merge_file(file, operation); }
                else { self.focus("conflicts"); }
            }
            Ok(Reply::CommitAndPush { snapshot, message, commit: _, push_error, .. }) => {
                self.commit_succeeded(operation);
                self.update_snapshot(snapshot);
                self.message = match push_error { Some(error) => format!("{message}\n推送失败：{}\n本地提交已保留，请在菜单中重试推送。", error.message), None => message };
                self.diff = None;
            }
            Err(error) => self.message = error,
        }
        None
    }

    /// Preserve a valid browsing selection while synchronizing `snapshot` with current references.
    fn receive_snapshot(&mut self, snapshot: Snapshot) {
        let selected_exists = self.selected.get("local").is_some_and(|selected|
            snapshot.references.iter().any(|reference| reference.kind == ReferenceKind::Local && &reference.name == selected));
        if !selected_exists {
            self.selected.remove("local");
            if let Some(current) = snapshot.references.iter().find(|reference| reference.current) {
                self.selected.insert("local".into(), current.name.clone());
            }
        }
        self.message.clear();
        self.update_snapshot(snapshot);
    }

    /// Start the first page for `reference`, retaining focus unless the caller explicitly moves it.
    fn start_history(&mut self, reference: String) -> Value {
        if self.history_switch.is_none() { self.history_switch = Some(self.history_ref.clone()); }
        self.history_ref = reference;
        self.retire_history();
        self.detail = None; self.diff = None; self.history_file = None;
        self.page = Page::History;
        self.history_switch_operation()
    }

    /// Detach detail values without spending an interactive call on their destructors.
    /// Only data callbacks populate previews, and they drain the slot before another switch.
    fn retire_history(&mut self) {
        if self.detail.is_none() && self.diff.is_none() { return; }
        debug_assert!(self.retired_history.is_none(), "data callbacks must drain the previous generation");
        self.retired_history = Some(RetiredHistory {
            _detail: self.detail.take(),
            _diff: self.diff.take(),
        });
    }

    /// Preview a real changed `path`, reusing cached content or an identical in-flight read.
    /// Directories and stale rows do not issue requests or replace the latest actual-file preview.
    fn preview_history_file(&mut self, path: &str) -> Option<Value> {
        let detail = self.detail.as_ref().filter(|detail| detail.files.iter().any(|file| file.path == path))?;
        let target = HistoryFile { commit: detail.commit.oid.clone(), parent: detail.parent, path: path.into() };
        let loaded = self.diff.as_ref().is_some_and(|diff| target.matches(diff));
        self.history_file = Some(target.clone());
        if loaded { return None; }
        self.diff = None;
        if self.pending.values().any(|pending| pending.epoch == self.epoch &&
            (pending.history_file.as_ref() == Some(&target) ||
                matches!(pending.operation.get("kind").and_then(Value::as_str), Some("commit_preview" | "history_preview")) &&
                pending.operation.get("commit").and_then(Value::as_str) == Some(target.commit.as_str()) &&
                pending.operation.get("parent").and_then(Value::as_u64) == Some(target.parent as u64) &&
                pending.operation.get("path").and_then(Value::as_str) == Some(target.path.as_str()))) {
            return None;
        }
        Some(json!({"kind":"diff","path":target.path,"source":{"kind":"history","commit":target.commit,"parent":target.parent}}))
    }

    /// Select and reveal the first tree file in `detail`, or retain the file when changing parents.
    /// Its bundled comparison is passive; a late detail never reopens a closed view.
    fn receive_detail(&mut self, detail: CommitDetail) {
        self.files_revision = self.files_revision.wrapping_add(1).max(1);
        self.files_directories = view::file_directories(&detail.files);
        if !self.opened || self.page != Page::Detail {
            self.history_file = None;
            self.detail = Some(detail);
            return;
        }
        let path = self.history_file.as_ref().filter(|file| file.commit == detail.commit.oid && file.parent == detail.parent)
            .map(|file| file.path.clone()).or_else(|| self.diff.take().map(|diff| diff.path))
            .filter(|path| detail.files.iter().any(|file| &file.path == path))
            .or_else(|| detail.files.iter().min_by(|left, right| left.path.cmp(&right.path)).map(|file| file.path.clone()));
        if let Some(path) = path {
            for (slash, _) in path.match_indices('/') {
                self.collapsed.remove(&format!("history-dir:{}", &path[..slash]));
            }
            self.selected.insert("files".into(), path);
            self.history_file = self.selected.get("files").map(|path| HistoryFile {
                commit: detail.commit.oid.clone(), parent: detail.parent, path: path.clone(),
            });
        } else { self.selected.remove("files"); self.history_file = None; }
        self.detail = Some(detail);
        if self.focus == "history-summary" { self.focus("files"); }
    }

    /// Apply new detail while retaining a later cursor-selected file in the requested parent.
    /// A bundled older-file comparison cannot replace newer content or cancel its pending read.
    fn receive_preview(&mut self, detail: CommitDetail, diff: Option<FileDiff>) {
        let previous = self.diff.take();
        let target_exists = self.history_file.as_ref().is_some_and(|file|
            file.commit == detail.commit.oid && file.parent == detail.parent &&
            detail.files.iter().any(|changed| changed.path == file.path));
        if !target_exists && let Some(diff) = diff.as_ref().filter(|diff|
            matches!(&diff.source, DiffSource::History { commit, parent }
                if commit == &detail.commit.oid && *parent == detail.parent) &&
            detail.files.iter().any(|changed| changed.path == diff.path)) {
            // A removed selection falls back to the already returned valid file, without another read.
            self.history_file = Some(HistoryFile { commit: detail.commit.oid.clone(), parent: detail.parent, path: diff.path.clone() });
        }
        self.receive_detail(detail);
        self.diff = if self.opened && self.page == Page::Detail {
            diff.filter(|diff| self.history_file.as_ref().is_some_and(|file| file.matches(diff)))
                .or_else(|| previous.filter(|diff| self.history_file.as_ref().is_some_and(|file| file.matches(diff))))
        } else { None };
    }

    /// Apply a complete immutable-tip page from `operation`, rebuilding topology only on data input.
    fn receive_history(&mut self, operation: &Value, commits: Vec<Commit>, more: bool) {
        // A bundled Browse result may call start_history and complete the replacement together.
        self.retired_history = None;
        for commit in commits.iter().take(HISTORY_PAGE_SIZE) { self.history_cache.remember(commit); }
        if self.history_switch.is_some() || operation.get("skip").and_then(Value::as_u64) == Some(0) {
            self.history_switch = None;
            self.history.clear();
            self.history_indices.clear();
            self.history_graph.clear();
            self.history_builder = Some(graph::Builder::default());
            self.history_checkpoint_len = 0;
            self.history_cache_full = false;
            self.history_tip = commits.first().map(|commit| commit.oid.clone());
            self.history_graph_overflow = false;
        }
        self.history_append = (self.published_history_revision == Some(self.history_revision) && !self.history.is_empty())
            .then_some((self.history_revision, self.history.len()));
        if !self.history_graph_overflow {
            if self.history_builder.is_none() {
                let mut builder = graph::Builder::default();
                if builder.append(&self.history).is_ok() { self.history_builder = Some(builder); }
            }
            let graph = self.history_builder.as_mut().ok_or(graph::GraphOverflow).and_then(|builder| builder.append(&commits));
            match graph {
                Ok(rows) => {
                    self.history_graph.extend(rows);
                }
                Err(_) => {
                    self.history_graph.clear();
                    self.history_graph_overflow = true;
                    self.history_append = None;
                    self.history_checkpoint_len = 0;
                    self.history_cache_full = false;
                    self.message = "并行分支超过拓扑图显示范围，已保留完整提交列表。".into();
                }
            }
        }
        self.history_indices.extend(commits.iter().enumerate().map(|(index, commit)| (commit.oid.clone(), self.history.len() + index)));
        self.history.extend(commits); self.history_more = more;
        self.history_revision += 1;
        if self.history.is_empty() { self.message = "此引用暂无提交。".into(); }
    }

    /// Menus expose explicit operations; selecting a row alone never invokes a write.
    fn menu(&mut self, pane: &str, _row: &str) {
        let mut items = vec![MenuItem { label: "刷新".into(), action: "refresh".into(), argument: Value::Null, disabled: false }];
        if ["new", "old", "files"].contains(&pane) {
            if self.diff.is_some() { items.push(MenuItem { label: "在编辑区打开实际文件".into(), action: "open-actual-file".into(), argument: Value::Null, disabled: false }); }
            if let Some(detail) = &self.detail {
                for (index, parent) in detail.commit.parents.iter().enumerate() {
                    items.push(MenuItem { label: format!("比较父提交 {} {}", index + 1, &parent[..parent.len().min(8)]), action: "parent".into(), argument: json!({"parent":index}), disabled: false });
                }
            }
        }
        self.menu = Some(Menu { title: "Git 操作".into(), items, on_close: Some("close-menu".into()) });
        self.work_menu(pane, _row);
        self.branch_menu(pane, _row);
    }
}
