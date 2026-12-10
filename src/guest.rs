//! Git interaction state; native controls and Vim documents remain owned by the host.

mod view;
mod graph;
mod history_switch;
mod query;
mod query_filters;
mod query_paths;
mod line_history;
mod blame;
mod blame_trace;
mod query_jump;
mod query_graph;
mod graph_folds;
mod linear_folds;
mod range;
mod revision_tree;
mod links;
mod local_compare;
mod media;
mod refs;
mod work;
mod branches;
mod rewrite;
mod worktree;
mod preservation;
mod menus;
mod merge;
mod merge_groups;
mod history_merge;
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
enum Page { #[default] References, History, Detail, Work, Merge, Revision, Local, Blame }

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

/// Navigation reads are replaceable; writes and their continuations are never coalesced.
fn navigation_read(operation: &Value) -> bool {
    matches!(operation["kind"].as_str(), Some("history_delta" | "query_history" | "diff"
        | "commit_preview" | "history_preview" | "work_preview"))
}

/// Menu eligibility and host bindings do not change the accepted history/query target.
fn auxiliary_read(operation: &Value) -> bool {
    matches!(operation["kind"].as_str(), Some("menu_eligibility" | "bind_document" | "annotate_document"))
}

/// Exact immutable comparison requested by a historical file-tree selection.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
/// Transient reviews are excluded from durable state and cannot auto-execute after restart.
struct Review {title:String,lines:Vec<String>,operation:Value}

/// Detached detail documents wait for the next data callback's destruction budget.
/// The accepted history itself remains visible and reusable during branch reads.
struct RetiredHistory {
    _detail: Option<CommitDetail>,
    _diff: Option<FileDiff>,
}

/// Drafts remain host-owned; an explicit checkpoint persists safe browsing data and navigation.
struct State {
    /// A presentation preference, independent from history data and Git queries.
    dim_merges: bool,
    file_operations:Vec<nanobug_plugin_sdk::FileOperation>,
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
    /// The last accepted multi-root traversal and an optional request awaiting its first page.
    history_query: Option<HistorySnapshot>,
    /// Absolute query position of the first retained row after a direct deep-history jump.
    history_offset:usize,
    history_stale:bool,
    query_anchor:Option<String>,
    query_anchor_validated:bool,
    /// One cold return may need its immutable body; failed reads never retry indefinitely.
    resume_pending:bool,
    query_request: Option<HistoryQuery>,
    /// Unapplied multi-branch choices never alter the accepted query or repository.
    query_picker: Option<BTreeSet<String>>,
    /// Form drafts are not accepted query identities and never trigger per-keystroke Git work.
    query_filter_draft: Option<(u64,HistoryFilters)>,
    query_filter_selection: Option<String>,
    /// OID-specific file names from a recognized rename chain, never inferred from today's path.
    history_paths:BTreeMap<String,String>,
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
    /// Display-only projections are rebuilt on data or explicit options, never during scrolling.
    graph_folds:graph_folds::View,
    linear_folds:linear_folds::View,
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
    /// A temporary directional comparison parks its original history only on a data callback.
    range: Option<range::Page>,
    revision_tree: Option<revision_tree::Browser>,
    /// Immutable first-page tip prevents moving branch names from shifting subsequent pages.
    history_tip: Option<String>,
    detail: Option<CommitDetail>,
    /// Lazy immutable file sets for the actual ordered parents of the current merge.
    merge_groups: merge_groups::Groups,
    /// Optional immutable three-column review, independent from live merge/conflict state.
    history_review: Option<history_merge::Review>,
    /// Mutable source identity is never persisted or reused for another document revision.
    line_guard: Option<(u64,u64)>,
    blame:Option<blame::View>,
    clear_blame_panes:BTreeSet<String>,
    blame_trace:blame_trace::Trace,
    /// Immutable changed-file rows are republished only when a detail response replaces them.
    files_revision: u64,
    /// The host keeps this full tree while cursor/focus/folding events send only its identity.
    published_files_revision: Option<u64>,
    /// Valid directory IDs for the current detail; stale folds from other commits stay off the wire.
    files_directories: BTreeSet<String>,
    diff: Option<FileDiff>,
    bound_paths:BTreeMap<String,u64>,
    local_compare:Option<local_compare::Comparison>,
    /// User-pinned A endpoint; branches moving later cannot change a comparison baseline.
    comparison_base:Option<String>,
    /// Setting-derived choice; every operation captures its strategy before leaving the menu.
    preserve_strategy:String,
    update_rebase:bool,
    review:Option<Review>,
    rewrite:Option<rewrite::Editor>,
    /// A rewritten selection may lie beyond the first page; locate it with bounded page reads.
    rewritten_selection:Option<String>,
    worktree_form:Option<Value>,
    worktree_form_revision:u64,
    worktree_parent:String,
    last_worktree:Option<String>,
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
    /// Captured successful deletion, retained while this plugin session lives; objects also have recovery refs.
    last_deleted: Option<Value>,
    /// Fixed invocation metadata survives unrelated list publications, never a new open.
    context_menu: Option<panel::ContextMenu>,
    menu_sequence: u64,
    /// Host-bound cursor and visual range captured when an action menu opens.
    menu_context: Value,
    next_token: u32,
    epoch: u64,
    pending: BTreeMap<u32, Pending>,
    /// At most two navigation reads run; a newer selection replaces this not-yet-started read.
    deferred_read: Option<Pending>,
    /// Coalesce disk invalidations until a user gesture or its live service chain can requery.
    disk_refresh: bool,
    /// Persistent selections are separate from the native cursor and Visual mode.
    selections: BTreeMap<String, Selection>,
    /// Large directory checks finish in bounded UI maintenance turns, preserving input order.
    selection_jobs: work::SelectionJobs,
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
            history_query:None,history_offset:0,history_stale:false,query_anchor:None,query_anchor_validated:false,resume_pending:false, query_request:None, query_picker:None, query_filter_draft:None, query_filter_selection:None,history_paths:BTreeMap::new(),
            dim_merges: true,
            last_deleted:None, range:None, revision_tree:None, merge_groups:merge_groups::Groups::default(),history_review:None,line_guard:None,blame:None,clear_blame_panes:BTreeSet::new(),blame_trace:Default::default(),
            worktree_form:None,worktree_form_revision:0,worktree_parent:String::new(),last_worktree:None,
            publication: None,
            persistent_ui: false, persisted_navigation: None, persisted_diff: None, persisted_repository: None, persist_data: false, cached_mutable: false,
            snapshot_fingerprint: String::new(),
            opened: false, revision: 0, focus_revision: 0, focus: "local".into(),
            section: "local".into(), reference_section: "local".into(), commit_expanded: false,
            page: Page::References, snapshot: None, references: refs::Trees::default(),
            selected: BTreeMap::new(), collapsed: BTreeSet::new(), history: vec![], retired_history: None,
            history_switch: None, history_cache: history_switch::Cache::default(), history_indices: BTreeMap::new(),
            history_graph: vec![], graph_folds:Default::default(),linear_folds:Default::default(),history_builder: Some(graph::Builder::default()), history_append: None,
            history_checkpoint_len: 0, history_checkpoint_chunks: 0, history_checkpoint_sizes: vec![], history_cache_full: false,
            history_graph_overflow: false,
            history_revision: 0, published_history_revision: None, history_publish_ready: true,
            history_more: false, history_ref: String::new(), history_tip: None, detail: None,
            files_revision: 1, published_files_revision: None, files_directories: BTreeSet::new(), diff: None, bound_paths:BTreeMap::new(),local_compare:None,comparison_base:None,preserve_strategy:"shelve".into(),update_rebase:false,review:None,rewrite:None,rewritten_selection:None,history_file: None, work_file: None,
            work_tree: work::Tree::default(),
            message: String::new(), notice: None, notice_revision: 0, published_documents: BTreeMap::new(), draft: String::new(),
            menu: None, context_menu: None, menu_sequence: 0, menu_context: Value::Null, next_token: 1, epoch: 0, pending: BTreeMap::new(), deferred_read: None, disk_refresh: false,
            selections: BTreeMap::new(), selection_jobs: Default::default(), draft_edit: None,
            draft_revision: 0, prompt: None, open_file: None, merge_file: None,file_operations:vec![],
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
        self.preserve_strategy=if input.settings.get("shelve-local-changes").and_then(Value::as_bool).unwrap_or(true){"shelve"}else{"stash"}.into();
        self.update_rebase=input.settings.get("update-with-rebase").and_then(Value::as_bool).unwrap_or(false);
        if let PluginEvent::UiPublication { notice } = &input.event {
            return self.receive_publication(notice);
        }
        let state_only = self.publication.is_some() && self.page == Page::Work && self.menu.is_none()
            && matches!(&input.event, PluginEvent::Ui { action, .. } if matches!(action.as_str(), "check-file" | "check-directory"));
        self.message.clear();
        self.draft = input.draft.clone();
        self.validate_line_source(&input);
        self.validate_blame_source(&input);
        let mut operation = None;
        // Passive file/layout notifications carry no native-tool authority. A known successful
        // reply can continue its original user chain; rejected or unrelated replies cannot.
        let user_gesture = matches!(input.event, PluginEvent::Command { .. } | PluginEvent::Ui { .. });
        let mut can_refresh = user_gesture;
        match &input.event {
            PluginEvent::FilesChanged { batch } => {
                // Object creation/freshening alone does not change refs, index or working files.
                // In particular a failing external clean filter must not restart its own preview.
                self.disk_refresh |= batch.rescan || batch.changes.iter().any(|change| {
                    // The WASM guest parses POSIX paths even when the host sends Windows paths.
                    let path = change.path.to_string_lossy().replace('\\', "/");
                    path != ".git/objects" && !path.starts_with(".git/objects/")
                });
            }
            PluginEvent::Command { id,argument } if id=="line-history" => {
                operation=self.start_line_history(argument,&input,false);
            }
            PluginEvent::Command { id,argument } if id=="blame" => {operation=self.toggle_blame(argument,&input,false);}
            PluginEvent::Command { id,argument } if id=="blame-investigate" => {self.open_blame_menu(argument,false);}
            PluginEvent::Command { id,argument } if id=="file-history" => {
                self.opened=true;self.open_file=None;
                operation=self.file_history(argument,false);
            }
            PluginEvent::Command { id,.. } if id=="jump-history" => {self.opened=true;self.open_jump();}
            PluginEvent::Command { .. } => {
                self.open_file = None;
                self.opened = !self.opened;
                if self.opened && self.resume_investigation().is_some(){
                    operation=self.resume_investigation();
                }else if self.opened && self.next_document_binding().is_some(){
                    operation=self.next_document_binding();
                }else if self.opened && self.page==Page::Local {
                    operation=self.local_compare.as_ref().map(local_compare::Comparison::files_operation);
                }else if self.opened && self.page == Page::Work {
                    operation = Some(self.work_preview_operation());
                } else if self.opened && self.history_switch.is_some() {
                    operation = Some(self.history_switch_operation());
                } else if self.opened && self.page == Page::Detail && self.diff.is_none() {
                    // Closing may retire an in-flight preview; resume only the missing detail data.
                    let commit = self.detail.as_ref().map(|detail| &detail.commit.oid).or_else(|| self.selected.get("history"));
                    operation = commit.map(|commit| json!({"kind":"commit_preview","commit":commit,
                        "parent":self.detail.as_ref().map_or(0, |detail| detail.parent),
                        "path":self.history_file.as_ref().map(|file| &file.path)}));
                } else if self.opened && (!self.persistent_ui || self.snapshot.is_none()) {
                    operation = Some(self.refresh_operation());
                } else if self.opened && self.history_query.is_some() {
                    operation=Some(json!({"kind":"snapshot"}));
                } else if self.opened {
                    operation = Some(json!({"kind":"check","snapshot_fingerprint":self.snapshot_fingerprint,
                        "reference":(!self.history_ref.is_empty()).then_some(&self.history_ref),
                        "tip":self.history_tip,"limit":self.history.len().max(200)}));
                }
            }
            PluginEvent::Ui { action, argument } => {
                operation = if action=="line-history" {self.start_line_history(&self.menu_context.clone(),&input,true)}
                    else if action=="blame"{self.toggle_blame(&self.menu_context.clone(),&input,true)}
                    else if action=="blame-investigate"{self.open_blame_menu(&self.menu_context.clone(),true);None}else{self.action(action, argument)};
                // A live watched snapshot is already current; section entry needs only its first diff.
                // Restored/invalidated metadata and legacy hosts still request a complete refresh.
                if action == "section" && self.snapshot.is_some() && !self.cached_mutable && !self.disk_refresh
                    && input.file_changes_contract.as_deref() == Some(nanobug_plugin_sdk::files::CONTRACT)
                    && operation.as_ref().is_some_and(|operation| operation["kind"] == "work_preview")
                {
                    operation = self.next_work_preview();
                }
            }
            PluginEvent::ServiceResult { result } => {
                if let Some(pending) = self.pending.remove(&result.token) {
                    can_refresh = result.value.is_ok();
                    let current_preview = pending.history_file.as_ref().is_none_or(|file|
                        self.opened && self.page == Page::Detail && self.history_file.as_ref() == Some(file))
                        && pending.work_file.as_ref().is_none_or(|file|
                            self.opened && self.page == Page::Work && self.work_file.as_ref() == Some(file))
                        && (pending.operation["source"]["kind"]!="local" || self.opened && self.page==Page::Local && self.local_compare.as_ref().is_some_and(|comparison|
                            pending.operation["source"]["revision"]==comparison.revision && pending.operation["path"].as_str()==comparison.selected.as_deref()))
                        && (pending.operation["source"]["kind"]!="trees" || self.opened&&self.page==Page::Local&&self.local_compare.as_ref().is_some_and(|comparison|
                            pending.operation["source"]["tip"]==comparison.revision&&pending.operation["source"]["base"].as_str()==comparison.base.as_deref()&&pending.operation["path"].as_str()==comparison.selected.as_deref()));
                    if (pending.epoch == self.epoch && current_preview) || work::is_write(&pending.operation) {
                        self.history_publish_ready = true;
                        operation = self.receive(&pending.operation, &result.value, pending.editor_revision);
                        if pending.operation["kind"]=="query_history" {self.query_request=None;}
                        if pending.operation.get("kind").and_then(Value::as_str) == Some("history_delta") {
                            self.cancel_history_switch();
                        }
                    }
                    // A successful admitted request retains user authority for the latest read.
                    // Stale replies release capacity without restoring their obsolete selection.
                    if can_refresh && self.opened
                        && self.pending.values().filter(|read| navigation_read(&read.operation)).count() < 2
                        && self.deferred_read.as_ref().is_some_and(|read| read.epoch == self.epoch && self.deferred_read_current(read)) {
                        operation = self.deferred_read.take().map(|read| read.operation);
                    } else if !can_refresh && !self.pending.values().any(|read| navigation_read(&read.operation)) && self.deferred_read.take().is_some() {
                        // A rejected service cannot authorize a retry. Release navigation gates
                        // so the next explicit Enter/refresh can try again instead of hanging.
                        self.query_request = None;
                        self.cancel_history_switch();
                        self.message = result.value.as_ref().err().cloned().unwrap_or_default();
                    }
                }
            }
            PluginEvent::SettingsChanged => {
                self.message = "Git 路径已应用；按刷新读取仓库。".into();
            }
            _ => {}
        }
        // Coalesce watched writes on the next gesture. A successful service reply may continue
        // its explicit operation, but must not start an unbounded file-refresh callback chain.
        if user_gesture && self.disk_refresh && self.opened && self.pending.is_empty() && operation.is_none() {
            // Fixed historical comparisons and editable merge results retain their captured content.
            operation = Some(if self.merge_file.is_some() || self.page == Page::Detail {
                json!({"kind":"snapshot"})
            } else if self.page==Page::Local {self.local_compare.as_ref().map_or_else(||json!({"kind":"snapshot"}),local_compare::Comparison::files_operation)}
            else { self.refresh_operation() });
            self.disk_refresh = false;
        }
        if can_refresh&&operation.is_none(){operation=self.resume_annotations();}
        if operation.is_some() && matches!(&input.event, PluginEvent::ServiceResult { .. }) {
            // Completed warnings survive the next passive read, whose loading state has no message.
            self.publish_message();
            self.message.clear();
        }
        let services: Vec<ServiceRequest> = operation.into_iter().filter_map(|mut operation| {
            if operation["kind"]=="compare_local"&&operation["path"].is_null(){
                let documents:BTreeMap<_,_>=input.document.iter().chain(&input.open_documents).filter_map(|doc|
                    doc.path.as_ref().map(|path|(path.to_string_lossy().replace('\\',"/"),crate::protocol::text_stamp(&doc.text)))).take(128).collect();
                operation["documents"]=json!(documents);
            }
            // Menu plans keep their original write context through forms and delayed callbacks.
            let expected = operation.as_object_mut().and_then(|value| value.remove("_expected"));
            if self.cached_mutable && work::is_write(&operation) {
                self.message = "已恢复上次浏览状态；请先按 r 刷新仓库，再执行写操作。".into();
                return None;
            }
            if self.selection_jobs.pending() && work::is_write(&operation) {
                self.message = "文件勾选尚未完成，请稍后重试。".into();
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
            if history_file.is_none() && work_file.is_none() && !auxiliary_read(&operation) {
                self.epoch += 1;
                if operation["kind"] != "query_history" { self.query_request = None; }
                if operation.get("kind").and_then(Value::as_str) != Some("history_delta") {
                    self.cancel_history_switch();
                }
            }
            let token = self.next_token;
            self.next_token = self.next_token.wrapping_add(1).max(1);
            let editor_revision = matches!(operation.get("kind").and_then(Value::as_str), Some("transform_merge" | "save_merge_file")).then_some(self.merge_native_revision);
            let mut pending_operation=operation.clone();
            if pending_operation.get("previous_draft").is_none(){pending_operation["previous_draft"]=json!(self.draft);}
            if let Some(expected)=&expected {pending_operation["_expected"]=expected.clone();}
            let mut pending = Pending { epoch: self.epoch, operation: pending_operation, editor_revision, work_file, history_file };
            if !auxiliary_read(&operation) { self.deferred_read = None; }
            if navigation_read(&operation) && self.pending.values().filter(|read| navigation_read(&read.operation)).count() >= 2 {
                // Unissued reads retain the wire operation, not callback-only draft metadata.
                pending.operation = operation;
                self.deferred_read = Some(pending);
                return None;
            }
            self.pending.insert(token, pending);
            // Menu identity belongs to the pending UI request, never the strict helper protocol.
            if let Some(fields) = operation.as_object_mut() { fields.remove("menu_id"); }
            if operation["kind"]=="bind_document" {
                return Some(ServiceRequest{token,operation:Service::BindProjectDocument{path:operation["path"].as_str().unwrap_or("").into()}});
            }
            if operation["kind"]=="annotate_document" {
                let annotations=serde_json::from_value(operation["annotations"].clone()).ok()?;
                return Some(ServiceRequest{token,operation:Service::SetDocumentAnnotations{annotations}});
            }
            if operation["kind"]=="workspace_choose"||operation["kind"]=="workspace_open"{
                let request=if operation["kind"]=="workspace_choose"{nanobug_plugin_sdk::WorkspaceRequest::ChooseDirectory{initial:operation["path"].as_str().map(str::to_owned)}}else{nanobug_plugin_sdk::WorkspaceRequest::OpenProject{path:operation["path"].as_str().unwrap_or("").into()}};
                return Some(ServiceRequest{token,operation:Service::Workspace{request}});
            }
            // Loading keeps the content geometry stable; completed feedback uses a passive toast.
            self.message.clear();
            let expected=if work::is_write(&operation) || operation["kind"]=="reset_review" {expected.or_else(||self.snapshot.as_ref().map(|snapshot|
                json!({"head":snapshot.head,"branch":snapshot.branch})))}else{None};
            let save_first=matches!(operation["kind"].as_str(),Some("checkout"|"checkout_remote"|"checkout_revision"|"create_reference"|"rename_reference"|"delete_reference"|"restore_reference"|"smart"|"restore_preserved"|"start_merge"|"finish_merge"|"abort_merge"|"rebase"|"checkout_rebase"|"continue_operation"|"commit_replay"|"update"|"push_exact"|"reset_review"|"reset"|"amend_paused_review"|"amend_paused"|"undo_commit"|"replay"|"rewrite"|"fixup"|"resume_fixup"|"create_worktree"));
            let mut operation=if save_first {json!({"kind":"execute_plan","plan":{
                "id":format!("{}-{token}",input.ui.as_ref().map_or(0,|grant|grant.session)),
                "expected":expected,"operation":operation}})}else{operation};
            // Navigation flags are retained on Pending, not part of the strict helper protocol.
            if let Some(fields)=operation.as_object_mut(){fields.remove("_resume");fields.remove("_window");}
            let capture=matches!(operation["kind"].as_str(),Some("diff"|"work_preview"|"commit_preview"|"history_preview"|"refresh"))
                || operation["kind"]=="compare_local" && operation["path"].is_string();
            let stdin=json!({"git_path":path,"expected":if save_first {None}else{expected},"operation":operation}).to_string();
            Some(ServiceRequest {token,operation:if save_first {
                Service::RunRepositoryTool {root:self.snapshot.as_ref().map_or(String::new(),|snapshot|snapshot.root.clone()),
                    tool:"git-helper".into(),args:vec![],stdin,operation_id_field:"/operation/plan/id".into()}
            }else if capture{Service::CaptureComparison{tool:"git-helper".into(),args:vec!["--host-comparison".into()],stdin,pair_pointer:"/result/Ok/diff".into()}}
            else{Service::RunToolInput {tool:"git-helper".into(),args:vec![],stdin}}})
        }).collect();
        let ui_state = self.checkpoint_patch();
        if state_only && self.message.is_empty() && services.is_empty() {
            return self.publish_row_states(ui_state);
        }
        self.publish_message();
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
                notice:self.notice.clone(),
                layout: nanobug_plugin_sdk::panel::Layout::Pane { id: "closed".into() },
                panes: vec![view::label("closed", "Git", "")], ..Default::default() }
        };
        if panel.closed && !self.persistent_ui {
            self.references.close();
            if let Some(tree)=&mut self.revision_tree {tree.published=None;}
            self.published_history_revision = None;
            self.published_files_revision = None;
            self.work_tree.published = None;
            self.work_tree.ready = false;
            self.history_publish_ready = false;
        }
        self.references.acknowledge(&panel.list_snapshots);
        if let Some(comparison)=&mut self.local_compare {if panel.list_snapshots.get("local-files").is_some_and(|snapshot|!snapshot.retain_rows){comparison.published=Some(comparison.version);}}
        if let Some(tree)=&mut self.revision_tree {
            if panel.list_snapshots.get("revision-tree").is_some_and(|snapshot|!snapshot.retain_rows) {tree.published=Some(tree.version);}
        }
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
        self.publish_blame_annotations(&mut panel);
        self.reveal_blame_target(&mut panel);
        localization::panel(&mut panel, input.viewport.and_then(|viewport| viewport.appearance).map(|appearance| appearance.language).unwrap_or(nanobug_plugin_sdk::canvas::Language::SimplifiedChinese));
        let mut output = Output {
            file_operations:std::mem::take(&mut self.file_operations),
            file_subscriptions: (input.file_changes_contract.as_deref() == Some(nanobug_plugin_sdk::files::CONTRACT)).then(|| {
                if self.opened { vec![nanobug_plugin_sdk::files::Watch {
                    path: ".".into(), recursive: true, kinds: vec![], exclude: vec![".git/objects".into()],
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

    /// Returning from a page cancels its queued preview even when no newer read advanced the epoch.
    fn deferred_read_current(&self, read: &Pending) -> bool {
        match read.operation["kind"].as_str() {
            Some("history_delta" | "query_history") => self.page == Page::History,
            Some("commit_preview" | "history_preview") => self.page == Page::Detail,
            Some("work_preview") => self.page == Page::Work,
            Some("diff") => read.history_file.as_ref().is_some_and(|file|
                self.page == Page::Detail && self.history_file.as_ref() == Some(file))
                || read.work_file.as_ref().is_some_and(|file|
                    self.page == Page::Work && self.work_file.as_ref() == Some(file))
                || self.page == Page::Local && self.local_compare.as_ref().is_some_and(|comparison|
                    read.operation["path"].as_str() == comparison.selected.as_deref()
                        && match read.operation["source"]["kind"].as_str() {
                            Some("local") => comparison.base.is_none() && read.operation["source"]["revision"] == comparison.revision,
                            Some("trees") => read.operation["source"]["tip"] == comparison.revision
                                && read.operation["source"]["base"].as_str() == comparison.base.as_deref(),
                            _ => false,
                        }),
            _ => false,
        }
    }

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
        if self.history_query.is_some() {return self.query_page();}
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
        if self.history_query.is_some() && matches!(self.page,Page::History|Page::Detail) {return json!({"kind":"snapshot"});}
        if self.page == Page::Work { return self.work_preview_operation(); }
        if self.history_switch.is_some() { return self.history_switch_operation(); }
        if self.page == Page::History { return json!({"kind":"check","snapshot_fingerprint":self.snapshot_fingerprint,"reference":self.history_ref,"tip":self.history.first().map(|commit|&commit.oid),"limit":HISTORY_PAGE_SIZE}); }
        self.diff.as_ref().map_or_else(|| if self.page == Page::References {
            json!({"kind":"browse","reference":self.selected.get("local"),"limit":200})
        } else { json!({"kind":"snapshot"}) }, |diff| json!({"kind":"refresh","source":diff.source,"path":diff.path}))
    }

    /// Reference movement selects only; historical file movement previews and Enter moves inward.
    fn action(&mut self, action: &str, argument: &Value) -> Option<Value> {
        if action.starts_with("blame-"){return self.blame_action(action,argument);}
        if action.starts_with("history-merge-"){return self.history_merge_action(action,argument);}
        if self.query_filter_draft.is_some() && action=="escape" {
            self.query_filter_draft=None;self.focus("history");return None;
        }
        if action.starts_with("query-filter-") {return self.query_filter_action(action,argument);}
        if action=="file-history" {return self.file_history(argument,true);}
        if action.starts_with("history-jump") {return self.jump_action(action,argument);}
        if action.starts_with("history-graph") {return self.graph_action(action,argument);}
        if self.query_picker.is_some() && action == "escape" {
            self.query_picker=None; self.focus("history"); return None;
        }
        if action.starts_with("query-pick-") { return self.query_picker_action(action,argument); }
        if self.worktree_form.is_some()&&action=="escape"{self.worktree_form=None;let section=self.section.clone();self.focus(&section);return None;}
        if action.starts_with("worktree-"){return self.worktree_action(action,argument);}
        if self.rewrite.is_some()&&action=="escape"{self.rewrite=None;self.focus("history");return None;}
        if action.starts_with("rewrite-"){return self.rewrite_action(action,argument);}
        if self.review.is_some()&&action=="escape"{self.review=None;let section=self.section.clone();self.focus(&section);return None;}
        if matches!(action, "context-command" | "close-context-menu") {
            return self.context_action(action, argument);
        }
        let pane = argument.get("pane").and_then(Value::as_str).unwrap_or("");
        let row = argument.get("id").or_else(|| argument.get("selected")).and_then(Value::as_str)
            .or_else(|| self.selected.get(pane).map(String::as_str)).unwrap_or("").to_owned();
        match action {
            "history-scope"=>self.scope_menu(),
            "history-scope-apply"=>return self.apply_scope(argument),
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
                let (loaded,last_id)=self.history_display_frontier();
                if argument.get("loaded").and_then(Value::as_u64) == Some(loaded as u64)
                    && argument.get("last_id").and_then(Value::as_str) == last_id {
                    return self.next_history_operation();
                }
            }
            "collapse-commit" if self.page == Page::Detail && pane == "history-summary"
                && self.selected.get("history") == Some(&row) => self.return_to_history(),
            "open-commit" if !row.is_empty() => {
                if row.starts_with("history-fold:"){return self.expand_linear(&row);}
                // Retained rows belong to the last accepted branch until reconciliation completes.
                if self.history_switch.is_some() || self.query_request.is_some() || self.history_position(&row).is_none() { return None; }
                self.reveal_linear_oid(&row);
                self.selected.insert("history".into(), row.clone());
                self.detail = None; self.diff = None; self.history_file = None;
                self.history_review=None;
                // The complete empty composition exists immediately; data arrives in the background.
                self.page = Page::Detail; self.focus("files");
                // Fetch ahead when the current page cannot fill the three-row history footer.
                if self.history_query.is_none() && self.history_more && self.history_position(&row)
                    .is_some_and(|index| self.history.len() - index - 1 < panel::MAX_EXPANDED_NEXT_ROWS) {
                    return Some(json!({"kind":"history_preview","reference":self.history_tip.as_deref().unwrap_or(&self.history_ref),
                        "skip":self.history.len(),"limit":200,"commit":row,"parent":0,"path":null}));
                }
                return Some(json!({"kind":"commit_preview","commit":row,"parent":0,"path":self.history_paths.get(&row)}));
            }
            "open-file" if !row.is_empty() => {
                if row.starts_with("history-parent:") { return self.toggle_parent_group(&row); }
                if row.starts_with("history-dir:") {
                    if !self.collapsed.remove(&row) { self.collapsed.insert(row); }
                    return None;
                }
                if self.opened && self.page == Page::Detail && self.history_row_file(&row).is_some() {
                    self.selected.insert("files".into(), row.clone());
                    let operation = self.preview_history_file(&row);
                    // The comparison panes already exist, so pending reads never need to steal focus later.
                    self.focus("new");
                    return operation;
                }
            }
            "parent" => {
                self.menu = None;
                return self.choose_parent_group(argument.get("parent").and_then(Value::as_u64).unwrap_or(0) as usize);
            }
            "menu" => {
                self.context_menu = None;
                self.menu = None;
                if !self.open_context_menu(pane, &row, argument) {
                    self.menu_context = argument.clone(); self.menu(pane, &row);
                }
                if let Some(menu)=&self.context_menu {
                    let mut references=BTreeSet::new();
                    if let Some(name)=menu.target["reference"]["name"].as_str(){references.insert(name.to_owned());}
                    for level in menu.tree.levels.values(){for entry in &level.items{
                        if let panel::MenuKind::Action{argument,..}=&entry.kind
                            && let Some(name)=argument["target"]["reference"]["name"].as_str(){references.insert(name.to_owned());}
                    }}
                    return Some(json!({"kind":"menu_eligibility","head":menu.target["head"].as_str().unwrap_or(""),"commits":menu.target["commits"],"references":references,"menu_id":menu.id}));
                }
            }
            "close-menu" => self.menu = None,
            "close" => {
                self.context_menu = None;
                // Dismiss without unwinding the page, selection, documents or durable checkpoint.
                if let Some(focus) = argument.get("focus").and_then(Value::as_str).filter(|focus| !focus.is_empty()) {
                    if self.focus != focus { self.focus(focus); }
                }
                self.opened = false;
            }
            "refresh" => {
                self.menu = None;
                if let Some(snapshot)=&self.history_query {return self.request_query(snapshot.query.clone());}
                return Some(self.refresh_operation());
            }
            "range-swap" => return self.swap_range(),
            "compare-swap"=>return self.swap_tree_compare(),
            "local-select"|"local-open" => return self.local_compare_action(action,&row),
            "file-local"=>return self.start_file_compare(argument["revision"].as_str()?.into(),argument["path"].as_str().map(str::to_owned),argument["historical_path"].as_str().map(str::to_owned)),
            "range-return" => return self.return_range(),
            "revision-select" | "revision-open" => return self.revision_action(action,&row),
            "escape" => {
                if self.context_menu.take().is_some() { return None; }
                if self.menu.take().is_some() { return None; }
                if self.page==Page::Blame {return self.return_blame();}
                if let Some(prompt)=self.prompt.take() {if prompt.operation["kind"]=="locate_history"{self.focus("history");}else{let section=self.section.clone();self.focus(&section);}return None;}
                if self.page==Page::Local {if ["new","old"].contains(&self.focus.as_str()){self.focus("local-files");return None;}else{return self.return_local_compare();}}
                if self.page==Page::Revision {
                    if self.focus=="revision-preview" {self.focus("revision-tree");}else{
                        self.page=self.revision_tree.as_ref().map_or(Page::History,|tree|tree.origin);
                        let focus=self.revision_tree.as_ref().map(|tree|tree.origin_focus.clone()).filter(|focus|!focus.is_empty()).unwrap_or_else(||"history".into());self.focus(&focus);
                    }
                    return None;
                }
                if self.page==Page::History && self.range.is_some() {return self.return_range();}
                let focus = argument.get("focus").and_then(Value::as_str).unwrap_or(&self.focus);
                match self.page {
                    Page::Work if ["new", "old"].contains(&focus) => self.focus("work-files"),
                    Page::Work if focus != "commit" => self.focus("commit"),
                    Page::Detail if ["new", "old","review-left","review-result","review-right"].contains(&focus) => self.focus("files"),
                    Page::Detail if self.history_review.is_some()=>return self.history_merge_action("history-merge-close",&Value::Null),
                    Page::Detail => self.return_to_history(),
                    Page::History if focus != self.section => { let section = self.section.clone(); self.focus(&section); }
                    // At the navigation root Escape stays in Git; q owns panel dismissal.
                    _ => {}
                }
            }
            "comparison-file-plan"=>return Some(argument["operation"].clone()),
            "open-actual-file" => {
                if let Some(diff) = &self.diff {
                    let path = self.snapshot.as_ref().map(|snapshot| format!("{}/{}", snapshot.root.trim_end_matches(['/', '\\']), diff.path)).unwrap_or_else(|| diff.path.clone());
                    self.open_file = Some(nanobug_plugin_sdk::panel::OpenFileRequest { id: self.revision + 1, path });
                    self.opened = false; self.menu = None;
                }
            }
            _ => {
                if action.starts_with("preserve-"){return self.preservation_action(action,argument);}
                if action.starts_with("branch-") || action.starts_with("remote-") || action.starts_with("prompt-") || action.starts_with("review-") { return self.branch_action(action, argument); }
                if action.starts_with("merge-") { return self.merge_action(action, argument); }
                return self.work_action(action, argument, pane, &row);
            }
        }
        None
    }

    /// Decode only complete, successful transport replies; never present truncated JSON as data.
    fn receive(&mut self, operation: &Value, value: &Result<Value, String>, editor_revision: Option<u64>) -> Option<Value> {
        if operation["kind"]=="annotate_document" {if let Err(error)=value{self.message=error.clone();}return None;}
        if operation["kind"]=="workspace_choose"||operation["kind"]=="workspace_open"{
            match value{Ok(value)=>{if operation["kind"]=="workspace_choose"{if let Some(path)=value["path"].as_str(){if let Some(form)=&mut self.worktree_form{form["parent"]=path.into();self.worktree_form_revision+=1;self.worktree_parent=path.into();self.focus("worktree-parent");}}}},Err(error)=>{self.message=format!("{error}；已创建的工作树不会删除，可在菜单中重新打开。");}}return None;
        }
        if operation["kind"]=="bind_document" {
            match value {Ok(value)=>{if let Some(handle)=value["handle"].as_u64(){self.bound_paths.insert(operation["path"].as_str().unwrap_or("").into(),handle);}},Err(error)=>self.message=error.clone()}
            if self.opened && self.cached_mutable {return Some(json!({"kind":"check","snapshot_fingerprint":self.snapshot_fingerprint,"reference":self.history_ref,"tip":self.history_tip,"limit":self.history.len().max(200)}));}
            return None;
        }
        let reply = value.as_ref().map_err(Clone::clone).and_then(|value| {
            if value.get("code").and_then(Value::as_i64) != Some(0) || value.get("truncated").and_then(Value::as_bool) != Some(false) {
                return Err(format!("Git helper 执行失败或输出超限：{}", value.get("stderr").and_then(Value::as_str).unwrap_or("未收到完整结果")));
            }
            serde_json::from_str::<Response>(value.get("stdout").and_then(Value::as_str).unwrap_or(""))
                .map_err(|error| format!("Git 返回无效结果：{error}"))?
                .result.map_err(|error| format!("{}\n{}{}", error.message, error.stderr,
                    if error.dependencies.is_empty() { String::new() } else { format!("\n需要明确选择的关联改动：{}", error.dependencies.join("、")) }))
        });
        let successful = reply.is_ok();
        self.persist_data |= match &reply {
            Ok(Reply::Checked { snapshot, commits, .. }) => snapshot.is_some() || commits.is_some(),
            Ok(Reply::Probe { .. } | Reply::HistoryLocation{..} | Reply::MenuEligibility{..} | Reply::Choices{..}) | Err(_) => false,
            Ok(_) => true,
        };
        match reply {
            Ok(Reply::HistoryLocation{candidates,visible})=>return self.receive_location(candidates,visible),
            Ok(Reply::MenuEligibility{disabled})=>self.receive_menu_eligibility(operation["menu_id"].as_u64().unwrap_or(0),disabled),
            Ok(Reply::WorktreeCreated{path,message})=>{self.last_worktree=Some(path.clone());self.message=message;return Some(json!({"kind":"workspace_open","path":path}));}
            Ok(Reply::RewritePlan{plan})=>{self.rewrite=Some(rewrite::Editor::new(plan,operation.get("_expected").cloned()));self.focus("rewrite-plan");}
            Ok(Reply::Choices{title,choices})=>{
                self.menu=Some(Menu{title,on_close:Some(if operation["kind"]=="blame_previous"{"blame-menu-close"}else{"close-menu"}.into()),items:choices.into_iter().map(|choice|{
                    let mut next=json!(choice.operation);if let Some(expected)=operation.get("_expected"){next["_expected"]=expected.clone();}
                    MenuItem{label:choice.label,action:"branch-execute".into(),argument:json!({"operation":next}),disabled:false}
                }).collect()});
            }
            Ok(Reply::LocalChanges{snapshot,draft})=>{
                let expected=operation["previous_draft"].as_str().unwrap_or(&self.draft).to_owned();
                self.draft_edit=Some(nanobug_plugin_sdk::DraftEdit{expected:expected.clone(),text:draft.clone()});
                if self.draft==expected{self.draft=draft;self.draft_revision+=1;}
                self.update_snapshot(snapshot);self.section="commit".into();self.commit_expanded=true;self.page=Page::Work;self.focus("work-files");
                return Some(self.work_preview_operation());
            }
            Ok(Reply::Review{title,lines,operation:review_operation})=>{
                let mut review_operation=json!(review_operation);
                if let Some(expected)=operation.get("_expected"){review_operation["_expected"]=expected.clone();}
                self.review=Some(Review{title,lines,operation:review_operation});self.focus("operation-review");
            }
            Ok(Reply::Blocked{operation:blocked,paths,untracked,force_allowed})=>self.blocked_operation(*blocked,paths,untracked,force_allowed,operation.get("_expected").cloned()),
            Ok(Reply::Preservations{records})=>self.preservation_records(records),
            Ok(Reply::FilePlan{file_operation})=>{
                self.review=Some(Review{title:"确认本地文件操作".into(),lines:vec![format!("文件：{}",operation["path"].as_str().unwrap_or("")),"将使用所比较版本的完整文件；磁盘版本变化时会拒绝。".into()],operation:json!({"kind":"host_file_plan","file_operation":file_operation})});
                self.focus("operation-review");
            }
            Ok(Reply::LocalFiles{revision,files})=>{if self.local_compare.as_ref().is_some_and(|comparison|comparison.base.is_none()){return self.receive_local_files(revision,files);}},
            Ok(Reply::TreeFiles{base,tip,files})=>{if self.page==Page::Local&&self.local_compare.as_ref().is_some_and(|comparison|comparison.base.as_deref()==Some(&base)&&comparison.revision==tip){return self.receive_local_files(tip,files);}},
            Ok(Reply::Patch{text}) => {
                if operation["destination"].is_string(){self.message="补丁已导出。".into();}
                else if text.len()>120*1024 {self.message="补丁超过剪贴板菜单的 120 KiB 上限，请导出为文件。".into();}
                else {self.menu=Some(Menu{title:"补丁已准备好".into(),on_close:Some("close-menu".into()),items:vec![MenuItem{label:"复制补丁".into(),action:"@clipboard".into(),argument:json!({"text":text}),disabled:false}]});}
            }
            Ok(Reply::RevisionTree{revision,path,entries,more}) => self.receive_tree(&revision,path,entries,more,operation["skip"].as_u64().unwrap_or(0) as usize),
            Ok(Reply::Related{targets}) => {
                if targets.is_empty(){self.message="没有可到达的关联提交。".into();}
                else if targets.len()==1{return self.navigate_commit(targets.into_iter().next().unwrap());}
                else {self.menu=Some(Menu{title:if operation["children"]==true{"选择子提交"}else{"选择父提交"}.into(),on_close:Some("close-menu".into()),
                    items:targets.into_iter().map(|oid|MenuItem{label:oid.clone(),action:"branch-navigate".into(),argument:json!({"oid":oid}),disabled:false}).collect()});}
            }
            Ok(Reply::RevisionBlob{revision,path,mode,text,binary}) => {
                if let Some(tree)=self.revision_tree.as_mut().filter(|tree|tree.revision==revision && tree.preview_path.as_deref()==Some(path.as_str())) {tree.text=Some((path,TextVersion{text,binary,mode,exists:true}));}
            }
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
                if let Some(operation)=self.finish_blame_jump(){return Some(operation);}
                if self.history_stale&&self.page==Page::History{return self.request_query(self.accepted_query());}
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
            Ok(Reply::Blame{blame})=>{if blame.traced&&operation["_resume"]!=true{self.receive_blame_trace(blame);}else{return self.receive_blame(blame);}},
            Ok(Reply::PreparedHistory{query})=>return self.request_query(query),
            Ok(Reply::HistoryMergeReview{review})=>self.receive_history_review(review),
            Ok(Reply::QueryHistory {history_snapshot,commits,more,projection,boundaries,file_paths})=>{
                let offset=operation["skip"].as_u64().unwrap_or(0) as usize;
                let window=operation["_window"]==true;
                // Explain identity limits on an accepted explicit query; append/restore stays quiet.
                if offset==0 && !window && self.query_request.is_some() && history_snapshot.query.filters().follow_renames {
                    self.message="文件历史仅沿 Git 已识别的改名追踪；新增、复制和同名重建视为独立起点。".into();
                }
                if window {self.receive_history_projected(&json!({"skip":0}),commits,more,&projection);self.history_offset=offset;}
                else {self.receive_history_projected(operation,commits,more,&projection);if offset==0{self.history_offset=0;}}
                self.history_paths.extend(file_paths);
                for oid in boundaries {if let Some(index)=self.history_indices.get(&oid).copied()&&let Some(row)=self.history_graph.get_mut(index){row.shallow=true;row.omitted=false;}}
                self.rebuild_graph_folds();
                self.history_query=Some(history_snapshot);
                self.history_stale=false;
                self.query_request=None;
                if self.selected.get("history").is_none_or(|id|!self.history_indices.contains_key(id)) {
                    if let Some(first)=self.history.first(){self.selected.insert("history".into(),first.oid.clone());}else{self.selected.remove("history");}
                }
                self.restore_range();
                self.rebuild_linear();
                if self.snapshot.is_none(){return Some(json!({"kind":"snapshot"}));}
                if let Some(anchor)=self.query_anchor.clone(){
                    if self.history_indices.contains_key(&anchor){self.reveal_linear_oid(&anchor);self.selected.insert("history".into(),anchor);self.query_anchor=None;}
                    else if self.history_more&&self.history.len()<20_000{
                        if self.query_anchor_validated{return self.query_page();}
                        return Some(json!({"kind":"locate_history","value":anchor,"query":self.accepted_query(),"snapshot":self.history_query}));
                    }
                    else {self.query_anchor=None;self.message="原选中提交不在当前已加载结果中，请使用定位继续查看。".into();}
                }
                if let Some(operation)=self.finish_blame_jump(){return Some(operation);}
            }
            Ok(Reply::History { commits, more }) => {
                self.receive_history(operation, commits, more);
                self.restore_range();
                if let Some(operation)=self.resume_history_anchor(){return Some(operation);}
                if let Some(operation)=self.locate_rewritten_selection() {return Some(operation);}
            }
            Ok(Reply::HistoryDelta { entries, commits, more }) => {
                self.receive_history_delta(entries, commits, more);
                self.restore_range();
                if let Some(operation)=self.resume_history_anchor(){return Some(operation);}
                if let Some(operation)=self.locate_rewritten_selection() {return Some(operation);}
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
                self.focus_blame_target();
                if self.history_query.is_some()&&self.selected.get("history").and_then(|id|self.history_position(id))
                    .is_some_and(|index|self.history.len()-index-1<panel::MAX_EXPANDED_NEXT_ROWS){return self.query_page();}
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
            Ok(Reply::Updated { snapshot, message, commit, rewritten, recovery_required }) => {
                let changed_head=self.snapshot.as_ref().is_some_and(|old|old.head!=snapshot.head||old.branch!=snapshot.branch);
                let refresh_history=changed_head&&snapshot.merge.is_none()&&matches!(self.page,Page::History|Page::Detail|Page::Merge);
                let next_reference=snapshot.branch.as_ref().map(|branch|format!("refs/heads/{branch}")).or_else(||snapshot.head.clone());
                let next_selection=self.selected.get("history").and_then(|oid|rewritten.get(oid)).cloned().or_else(||snapshot.head.clone());
                if operation["kind"]=="delete_reference" {self.last_deleted=Some(json!({"kind":"restore_reference","reference":operation["reference"],"oid":operation["oid"]}));}
                if operation["kind"]=="restore_reference" {self.last_deleted=None;}
                self.recovery_required |= recovery_required;
                if commit.is_some() { self.commit_succeeded(operation); }
                if matches!(operation.get("kind").and_then(Value::as_str),Some("start_merge"|"smart"|"rebase"|"checkout_rebase"|"continue_operation"|"commit_replay"|"update"|"replay"|"rewrite"|"fixup"|"resume_fixup"|"create_worktree")) && snapshot.merge.is_some() { self.page = Page::Merge; self.focus("conflicts"); }
                if operation.get("kind").and_then(Value::as_str) == Some("finish_merge") { self.page = Page::References; self.merge_file = None; self.focus("local"); }
                self.update_snapshot(snapshot); self.message = message;
                if self.page == Page::Work { self.diff = None; }
                if refresh_history && let Some(reference)=next_reference {
                    if let Some(oid)=&next_selection {self.selected.insert("history".into(),oid.clone());}
                    let source_focus=self.focus.clone();
                    let operation=self.start_history(reference);
                    if !rewritten.is_empty() {self.rewritten_selection=next_selection;}
                    if matches!(source_focus.as_str(),"tags"|"local"|"remote"|"commit") {self.focus(&source_focus);} else {self.focus("history");}
                    return Some(operation);
                }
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
        if std::mem::take(&mut self.resume_pending)&&let Some(operation)=self.resume_investigation(){return Some(operation);}
        if let Some(binding) = self.next_document_binding() { return Some(binding); }
        // Restored detail/branch reads refresh immutable content first. Check mutable refs and
        // status once afterwards, without replacing the user's restored history or selection.
        if successful && self.opened && self.cached_mutable {
            return Some(json!({"kind":"check","snapshot_fingerprint":self.snapshot_fingerprint,
                "reference":null,"tip":null,"limit":HISTORY_PAGE_SIZE}));
        }
        None
    }

    /// Preserve a valid browsing selection while synchronizing `snapshot` with current references.
    fn receive_snapshot(&mut self, snapshot: Snapshot) {
        self.restore_range();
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
        self.history_query=None;self.history_stale=false;self.query_anchor=None;self.query_request=None;
        self.rewritten_selection=None;
        if self.history_switch.is_none() { self.history_switch = Some(self.history_ref.clone()); }
        self.history_ref = reference;
        self.retire_history();
        self.detail = None; self.diff = None; self.history_file = None;
        self.page = Page::History;
        self.history_switch_operation()
    }

    /// The rewrite limit is 1024 commits. Page at most that prefix, retaining normal 100-row
    /// messages and incremental topology work instead of publishing one oversized first page.
    fn locate_rewritten_selection(&mut self) -> Option<Value> {
        let target=self.rewritten_selection.as_ref()?;
        if self.history_position(target).is_some() {
            let target=self.rewritten_selection.take().unwrap();
            self.selected.insert("history".into(),target);
            return None;
        }
        if !self.history_more || self.history.len()>=1100 {
            self.rewritten_selection=None;
            return None;
        }
        Some(json!({"kind":"history","reference":self.history_tip.as_ref().unwrap_or(&self.history_ref),"skip":self.history.len(),"limit":HISTORY_PAGE_SIZE}))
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

    /// Restore the retained list without changing its selection or starting another Git read.
    /// Clearing the preview target prevents late file results from restoring the closed detail.
    fn return_to_history(&mut self) {
        self.history_review=None;
        self.page = Page::History;
        self.history_file = None;
        self.focus("history");
    }

    /// Preview a real changed `path`, reusing cached content or an identical in-flight read.
    /// Directories and stale rows do not issue requests or replace the latest actual-file preview.
    fn preview_history_file(&mut self, path: &str) -> Option<Value> {
        let (parent, path) = self.history_row_file(path)?;
        let detail = self.detail.as_mut()?;
        if detail.parent != parent {
            self.epoch += 1;
            detail.parent = parent;
            detail.files = self.merge_groups.files.get(&parent)?.clone();
        }
        self.merge_groups.selected.insert(parent, path.clone());
        let target = HistoryFile { commit: detail.commit.oid.clone(), parent, path };
        let loaded = self.diff.as_ref().is_some_and(|diff| target.matches(diff));
        self.history_file = Some(target.clone());
        if self.history_review.is_some(){return self.refresh_history_review();}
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
        self.cache_parent_group(&detail);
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
            self.collapsed.remove(&format!("history-parent:{}",detail.parent));
            for (slash, _) in path.match_indices('/') {self.collapsed.remove(&format!("history-dir:{}:{}",detail.parent,&path[..slash]));}
            let id=if detail.commit.parents.len()>1 {format!("history-file:{}:{path}",detail.parent)}else{path.clone()};
            self.selected.insert("files".into(), id);
            self.merge_groups.selected.insert(detail.parent,path.clone());
            self.history_file = Some(HistoryFile { commit: detail.commit.oid.clone(), parent: detail.parent, path });
        } else { self.selected.remove("files"); self.history_file = None; }
        self.detail = Some(detail);
        self.files_directories=self.history_file_rows().into_iter().filter(|row|row.expanded.is_some()).map(|row|row.id).collect();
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
        self.receive_history_projected(operation,commits,more,&BTreeMap::new());
        if operation["skip"]==0{self.history_offset=0;}
    }

    /// Display parent cuts never modify the true ordered parents retained in commit metadata.
    fn receive_history_projected(&mut self, operation: &Value, commits: Vec<Commit>, more: bool, projection:&BTreeMap<String,Vec<String>>) {
        if operation.get("skip").and_then(Value::as_u64)==Some(0){self.park_range();}
        // A bundled Browse result may call start_history and complete the replacement together.
        self.retired_history = None;
        for commit in commits.iter().take(HISTORY_PAGE_SIZE) { self.history_cache.remember(commit); }
        if self.history_switch.is_some() || operation.get("skip").and_then(Value::as_u64) == Some(0) {
            self.history_switch = None;
            self.history.clear();
            self.history_paths.clear();
            self.history_indices.clear();
            self.history_graph.clear();
            self.history_builder = Some(graph::Builder::default());
            self.history_checkpoint_len = 0;
            self.history_cache_full = false;
            self.history_tip = if self.history_ref.starts_with("range:"){Some(self.history_ref.clone())}else{commits.first().map(|commit| commit.oid.clone())};
            self.history_graph_overflow = false;
        }
        self.history_append = (self.published_history_revision == Some(self.history_revision) && !self.history.is_empty())
            .then_some((self.history_revision, self.history.len()));
        if !self.history_graph_overflow {
            if self.history_builder.is_none() {
                let mut builder = graph::Builder::default();
                if builder.append(&self.history).is_ok() { self.history_builder = Some(builder); }
            }
            let projected:Vec<_>=commits.iter().map(|commit|{
                let mut display=commit.clone();if let Some(parents)=projection.get(&commit.oid){display.parents=parents.clone();}display
            }).collect();
            let graph = self.history_builder.as_mut().ok_or(graph::GraphOverflow).and_then(|builder| builder.append(&projected));
            match graph {
                Ok(mut rows) => {
                    for (row,commit) in rows.iter_mut().zip(&commits){row.omitted=projection.contains_key(&commit.oid);}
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
        self.rebuild_graph_folds();
        self.rebuild_linear();
        self.history_revision += 1;
        if self.history.is_empty() { self.message = "此引用暂无提交。".into(); }
    }

    /// Menus expose explicit operations; selecting a row alone never invokes a write.
    fn menu(&mut self, pane: &str, _row: &str) {
        let mut items = vec![MenuItem { label: "刷新".into(), action: "refresh".into(), argument: Value::Null, disabled: false }];
        if self.immutable_text_source(pane).is_some(){items.push(MenuItem{label:"Git 行／选区历史".into(),action:"line-history".into(),argument:Value::Null,disabled:self.menu_context["fold_placeholder"]==true});}
        if self.immutable_text_source(pane).is_some(){items.push(MenuItem{label:"切换 Git Blame".into(),action:"blame".into(),argument:Value::Null,disabled:false});}
        if self.immutable_text_source(pane).is_some(){items.push(MenuItem{label:"调查当前行的 Blame".into(),action:"blame-investigate".into(),argument:Value::Null,disabled:self.menu_context["fold_placeholder"]==true});}
        let source=if pane=="files"{self.detail.as_ref().and_then(|detail|self.history_row_file(_row).map(|(_,path)|(detail.commit.oid.clone(),path)))}else{self.immutable_text_source(pane)};
        if let Some((revision,path))=source {
            let local=self.history_query.as_ref().filter(|query|query.query.filters().paths.len()==1)
                .map(|query|query.query.filters().paths[0].clone()).or_else(||self.diff.as_ref().map(|diff|diff.path.clone())).unwrap_or_else(||path.clone());
            items.push(MenuItem{label:"Git 文件历史".into(),action:"file-history".into(),argument:json!({"revision":revision,"context":{"paths":[path]}}),disabled:false});
            items.push(MenuItem{label:"与本地文件比较".into(),action:"file-local".into(),argument:json!({"revision":revision,"path":local,"historical_path":path}),disabled:false});
        }
        if ["new", "old", "files","review-left","review-result","review-right"].contains(&pane) {
            if self.diff.is_some() { items.push(MenuItem { label: "在编辑区打开实际文件".into(), action: "open-actual-file".into(), argument: Value::Null, disabled: false }); }
            if let Some(detail) = &self.detail {
                if detail.commit.parents.len()>1&&self.history_file.is_some(){
                    if self.history_review.is_some(){
                        items.push(MenuItem{label:"返回双栏比较".into(),action:"history-merge-close".into(),argument:Value::Null,disabled:false});
                        items.push(MenuItem{label:"选择两侧父提交…".into(),action:"history-merge-parents".into(),argument:Value::Null,disabled:false});
                    }else{items.push(MenuItem{label:"三栏审阅合并结果".into(),action:"history-merge-open".into(),argument:Value::Null,disabled:false});}
                }
                for (index, parent) in detail.commit.parents.iter().enumerate() {
                    items.push(MenuItem { label: format!("比较父提交 {} {}", index + 1, &parent[..parent.len().min(8)]), action: "parent".into(), argument: json!({"parent":index}), disabled: false });
                }
            }
        }
        self.menu = Some(Menu { title: "Git 操作".into(), items, on_close: Some("close-menu".into()) });
        self.work_menu(pane, _row);
        self.branch_menu(pane, _row);
        if matches!(pane,"new"|"old"|"work-files"|"local-files") && let Some(diff)=self.diff.as_ref().filter(|diff|matches!(diff.source,DiffSource::Unstaged|DiffSource::Local{..}))
            && let Some(menu)=self.menu.as_mut(){
            for (delete,label,enabled) in [(false,"用对比版本恢复整个本地文件…",diff.old.exists),(true,"删除本地文件（移入回收站）…",diff.new.exists)] {
                menu.items.push(MenuItem{label:label.into(),action:"comparison-file-plan".into(),argument:json!({"operation":{"kind":"file_plan","source":diff.source,"path":diff.path,"version":diff.version,"delete":delete}}),disabled:!enabled||diff.old.mode=="120000"||diff.new.mode=="120000"});
            }
        }
    }
}
