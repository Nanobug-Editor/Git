//! Git interaction state; native controls and Vim documents remain owned by the host.

mod view;
mod work;
mod branches;
mod merge;
mod localization;
#[cfg(test)]
mod tests;

use crate::protocol::*;
use nanobug_plugin_sdk::{GridSurface, Input, Output, PluginEvent, Service, ServiceRequest};
use nanobug_plugin_sdk::panel::{Menu, MenuItem};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}};

thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }

/// One isolated module instance belongs to one project, including its browsing state.
pub fn handle(input: Input) -> Output {
    STATE.with(|state| state.borrow_mut().handle(input))
}

/// Right-hand content is independent from the actual checked-out branch.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page { #[default] References, History, Detail, Work, Merge }

/// A pending helper result carries the view request epoch that created it.
struct Pending { epoch: u64, operation: Value, editor_revision: Option<u64> }

/// A short native text form for branch names and explicit push destinations.
struct Prompt { title: String, text: String, operation: Value, field: String, id: u64 }

/// Durable text is supplied by Input.draft; this state only retains same-run navigation.
struct State {
    opened: bool,
    revision: u64,
    focus_revision: u64,
    focus: String,
    section: String,
    /// The one expanded reference list stays visible while the draft has focus.
    reference_section: String,
    /// Once opened, the bounded draft stays visible alongside the reference accordion.
    commit_expanded: bool,
    page: Page,
    snapshot: Option<Snapshot>,
    selected: BTreeMap<String, String>,
    collapsed: BTreeSet<String>,
    history: Vec<Commit>,
    history_more: bool,
    history_ref: String,
    detail: Option<CommitDetail>,
    diff: Option<FileDiff>,
    message: String,
    draft: String,
    menu: Option<Menu>,
    /// Host-bound cursor and visual range captured when an action menu opens.
    menu_context: Value,
    next_token: u32,
    epoch: u64,
    pending: BTreeMap<u32, Pending>,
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
            opened: false, revision: 0, focus_revision: 0, focus: "local".into(),
            section: "local".into(), reference_section: "local".into(), commit_expanded: false,
            page: Page::References, snapshot: None,
            selected: BTreeMap::new(), collapsed: BTreeSet::new(), history: vec![],
            history_more: false, history_ref: String::new(), detail: None, diff: None,
            message: "在设置 → Git 中选择本机 Git 程序。".into(), draft: String::new(),
            menu: None, menu_context: Value::Null, next_token: 1, epoch: 0, pending: BTreeMap::new(),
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
    fn handle(&mut self, input: Input) -> Output {
        self.draft = input.draft.clone();
        let mut operation = None;
        match &input.event {
            PluginEvent::Command { .. } => {
                self.open_file = None;
                self.opened = !self.opened;
                if self.opened { operation = Some(self.refresh_operation()); }
            }
            PluginEvent::Ui { action, argument } => operation = self.action(action, argument),
            PluginEvent::ServiceResult { result } => {
                if let Some(pending) = self.pending.remove(&result.token) {
                    if pending.epoch == self.epoch || work::is_write(&pending.operation) {
                        operation = self.receive(&pending.operation, &result.value, pending.editor_revision);
                    }
                }
            }
            PluginEvent::SettingsChanged => {
                self.message = "Git 路径已应用；按刷新读取仓库。".into();
            }
            _ => {}
        }
        let services = operation.into_iter().filter_map(|operation| {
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
                return None;
            }
            self.epoch += 1;
            let token = self.next_token;
            self.next_token = self.next_token.wrapping_add(1).max(1);
            let editor_revision = matches!(operation.get("kind").and_then(Value::as_str), Some("transform_merge" | "save_merge_file")).then_some(self.merge_native_revision);
            self.pending.insert(token, Pending { epoch: self.epoch, operation: operation.clone(), editor_revision });
            // Detail panes load in place without reserving a status row; failures still publish below.
            self.message = if self.page == Page::Detail { String::new() } else { "正在读取 Git…".into() };
            Some(ServiceRequest {
                token,
                operation: Service::RunToolInput {
                    tool: "git-helper".into(), args: vec![],
                    stdin: json!({"git_path":path,"expected":if work::is_write(&operation) { self.snapshot.as_ref().map(|snapshot| json!({"head":snapshot.head,"branch":snapshot.branch})) } else { None },"operation":operation}).to_string(),
                },
            })
        }).collect();
        self.revision += 1;
        let mut panel = self.panel();
        localization::panel(&mut panel, input.viewport.and_then(|viewport| viewport.appearance).map(|appearance| appearance.language).unwrap_or(nanobug_plugin_sdk::canvas::Language::SimplifiedChinese));
        Output {
            surface: Some(GridSurface { title: "Git".into(), panel: Some(panel), ..Default::default() }),
            services,
            draft_edit: self.draft_edit.take(),
            ..Default::default()
        }
    }

    /// Request focus only on explicit navigation, never on ordinary data refresh.
    fn focus(&mut self, pane: &str) { self.focus = pane.into(); self.focus_revision += 1; }

    /// Refresh the displayed comparison together with file versions after ordinary-file editing.
    fn refresh_operation(&self) -> Value {
        self.diff.as_ref().map_or_else(|| json!({"kind":"snapshot"}), |diff| json!({"kind":"refresh","source":diff.source,"path":diff.path}))
    }

    /// List movement updates selection only; Enter is the explicit transition to history/diff.
    fn action(&mut self, action: &str, argument: &Value) -> Option<Value> {
        let pane = argument.get("pane").and_then(Value::as_str).unwrap_or("");
        let row = argument.get("id").or_else(|| argument.get("selected")).and_then(Value::as_str)
            .or_else(|| self.selected.get(pane).map(String::as_str)).unwrap_or("").to_owned();
        match action {
            "section" => {
                let section = argument.get("section").and_then(Value::as_str).unwrap_or(pane);
                if ["tags", "local", "remote", "commit"].contains(&section) {
                    self.section = section.into();
                    self.focus(section);
                    self.menu = None;
                    if section == "commit" {
                        self.commit_expanded = true;
                        self.page = Page::Work;
                        self.detail = None;
                        self.diff = None;
                        return Some(json!({"kind":"snapshot"}));
                    }
                    self.reference_section = section.into();
                }
            }
            "select" => { self.selected.insert(pane.into(), row); }
            "enter-reference" => {
                if row.starts_with("dir:") {
                    if !self.collapsed.remove(&row) { self.collapsed.insert(row); }
                } else if !row.is_empty() {
                    self.history_ref = row;
                    self.history.clear(); self.detail = None; self.diff = None;
                    self.page = Page::History; self.focus("history");
                    return Some(json!({"kind":"history","reference":self.history_ref,"skip":0,"limit":200}));
                }
            }
            "more-history" if self.history_more => return Some(json!({"kind":"history","reference":self.history_ref,"skip":self.history.len(),"limit":200})),
            "open-commit" if !row.is_empty() => {
                self.selected.insert("history".into(), row.clone());
                self.detail = None; self.diff = None;
                // The selected row exists immediately; files arrive with the asynchronous detail.
                self.page = Page::Detail; self.focus("history-summary");
                return Some(json!({"kind":"commit_detail","commit":row,"parent":0}));
            }
            "open-file" if !row.is_empty() => {
                if row.starts_with("history-dir:") {
                    if !self.collapsed.remove(&row) { self.collapsed.insert(row); }
                    return None;
                }
                if let Some(detail) = &self.detail {
                    self.selected.insert("files".into(), row.clone());
                    return Some(json!({"kind":"diff","path":row,"source":{"kind":"history","commit":detail.commit.oid,"parent":detail.parent}}));
                }
            }
            "parent" => {
                self.menu = None;
                if let Some(detail) = &self.detail {
                    let parent = argument.get("parent").and_then(Value::as_u64).unwrap_or(0);
                    return Some(json!({"kind":"commit_detail","commit":detail.commit.oid,"parent":parent}));
                }
            }
            "menu" => { self.menu_context = argument.clone(); self.menu(pane, &row); }
            "close-menu" => self.menu = None,
            "refresh" => { self.menu = None; return Some(self.refresh_operation()); }
            "escape" => {
                if self.menu.take().is_some() { return None; }
                if self.prompt.take().is_some() { return None; }
                match self.page {
                    Page::Detail => { self.page = Page::History; self.focus("history"); }
                    Page::History if argument.get("focus").and_then(Value::as_str).unwrap_or(&self.focus) != self.section => { let section = self.section.clone(); self.focus(&section); }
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
        match reply {
            Ok(Reply::Completed { message, commit, refresh_error, recovery_required, push_error }) => {
                self.recovery_required |= recovery_required;
                if commit.is_some() { self.commit_succeeded(operation); }
                self.message = format!("{message}\n{refresh_error}{}{}",
                    if recovery_required { "\n需要恢复仓库状态，请勿重复执行本次操作。" } else { "\n操作已完成，请刷新仓库。" },
                    push_error.map_or(String::new(), |error| format!("\n推送失败：{}；仅重试推送。", error.message)));
            }
            Ok(Reply::Refreshed { snapshot, diff, diff_error }) => {
                self.update_snapshot(snapshot); self.diff = diff;
                self.message = diff_error.unwrap_or_default();
            }
            Ok(Reply::Snapshot { snapshot }) => {
                if self.snapshot.is_none() {
                    if let Some(current) = snapshot.references.iter().find(|reference| reference.current) {
                        self.selected.insert("local".into(), current.name.clone());
                    }
                }
                self.message = format!("当前分支：{}", snapshot.branch.as_deref().unwrap_or("分离 HEAD"));
                self.update_snapshot(snapshot);
            }
            Ok(Reply::Probe { version, .. }) => self.message = version,
            Ok(Reply::History { commits, more }) => {
                if operation.get("skip").and_then(Value::as_u64) == Some(0) { self.history.clear(); }
                self.history.extend(commits); self.history_more = more;
                self.message = if self.history.is_empty() { "此引用暂无提交。".into() } else { String::new() };
            }
            Ok(Reply::CommitDetail { detail }) => {
                let path = self.diff.take().map(|diff| diff.path).filter(|path| detail.files.iter().any(|file| &file.path == path));
                let next = path.map(|path| json!({"kind":"diff","path":path,"source":{"kind":"history","commit":detail.commit.oid,"parent":detail.parent}}));
                self.detail = Some(detail); self.message.clear();
                if self.page == Page::Detail && self.focus == "history-summary" { self.focus("files"); }
                if next.is_some() { return next; }
            }
            Ok(Reply::Diff { diff }) => { self.diff = Some(diff); self.message.clear(); self.focus("new"); }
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
