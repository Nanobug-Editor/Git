//! Explicit branch operations and destination selection; browsing never changes checkout.

use super::*;
use nanobug_plugin_sdk::panel::*;
use super::view::{leaf, split};

impl State {
    /// Show targets from the current repository before any commit or push is attempted.
    pub(super) fn choose_remote(&mut self, intent: &str) {
        let remotes = self.snapshot.as_ref().map(|snapshot| snapshot.remotes.clone()).unwrap_or_default();
        if remotes.is_empty() { self.message = "当前仓库没有远端；请先配置远端。".into(); return; }
        self.menu = Some(Menu { title: "选择远端".into(), on_close: Some("close-menu".into()), items: remotes.into_iter().map(|remote|
            MenuItem { label: remote.clone(), action: "remote-select".into(), argument: json!({"remote":remote,"intent":intent}), disabled: false }).collect() });
    }

    /// Names are entered in a native editor; the helper remains responsible for Git validation.
    fn prompt(&mut self, title: String, text: String, operation: Value, field: &str) {
        self.menu = None;
        self.prompt = Some(Prompt { title, text, operation, field: field.into(), id: self.revision + 1 });
        self.focus("prompt");
    }

    /// Convert one declared menu/form choice into a single helper operation.
    pub(super) fn branch_action(&mut self, action: &str, argument: &Value) -> Option<Value> {
        match action {
            "branch-execute" => { self.menu = None; return argument.get("operation").cloned(); }
            "branch-name" => {
                let operation = argument.get("operation").cloned().unwrap_or(Value::Null);
                let title = argument.get("title").and_then(Value::as_str).unwrap_or("分支名称").to_owned();
                let text = argument.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
                let field = argument.get("field").and_then(Value::as_str).unwrap_or("name");
                self.prompt(title, text, operation, field);
            }
            "prompt-change" => { if let Some(prompt) = &mut self.prompt { if let Some(text) = argument.get("text").and_then(Value::as_str) { prompt.text = text.into(); } } }
            "prompt-cancel" => { self.prompt = None; let section = self.section.clone(); self.focus(&section); }
            "prompt-confirm" => {
                if let Some(prompt) = self.prompt.take() {
                    let value = prompt.text.trim();
                    if value.is_empty() || value.contains(['\n', '\r']) { self.message = "请输入一个非空的单行分支名称。".into(); self.prompt = Some(prompt); return None; }
                    let mut operation = prompt.operation;
                    if prompt.field == "upstream.branch" { operation["upstream"]["branch"] = json!(value); }
                    else { operation[&prompt.field] = json!(value); }
                    let section = self.section.clone(); self.focus(&section);
                    return Some(operation);
                }
            }
            "remote-fetch" => self.choose_remote("fetch"),
            "remote-upstream" => self.choose_remote("upstream"),
            "remote-push" => {
                self.menu = None;
                if self.snapshot.as_ref().is_some_and(|snapshot| snapshot.upstream.is_some()) { return Some(json!({"kind":"push"})); }
                self.choose_remote("push");
            }
            "remote-pull" => { self.menu = None; return Some(json!({"kind":"pull_fast_forward"})); }
            "remote-select" => {
                let remote = argument.get("remote").and_then(Value::as_str).unwrap_or("");
                let intent = argument.get("intent").and_then(Value::as_str).unwrap_or("");
                if intent == "fetch" { self.menu = None; return Some(json!({"kind":"fetch","remote":remote})); }
                let branch = self.snapshot.as_ref().and_then(|snapshot| snapshot.branch.clone()).unwrap_or_default();
                let (operation, field) = if intent == "commit-push" {
                    (json!({"kind":"commit_and_push","message":self.draft,"selections":self.selections.values().collect::<Vec<_>>(),"expected_head":self.snapshot.as_ref().and_then(|snapshot| snapshot.head.clone()),"upstream":{"remote":remote,"branch":branch}}), "upstream.branch")
                } else { (json!({"kind":if intent == "push" {"push_to"} else {"set_upstream"},"remote":remote,"branch":branch}), "branch") };
                self.prompt(format!("目标：{remote} / 分支"), branch, operation, field);
            }
            _ => {}
        }
        None
    }

    /// Display the actual source and target names at the point where a write is selected.
    pub(super) fn branch_menu(&mut self, pane: &str, row: &str) {
        let reference = self.snapshot.as_ref().and_then(|snapshot| snapshot.references.iter().find(|reference| reference.name == row)).cloned();
        let current = self.snapshot.as_ref().and_then(|snapshot| snapshot.branch.clone()).unwrap_or_else(|| "分离 HEAD".into());
        let Some(menu) = &mut self.menu else { return; };
        if ["local", "remote", "tags"].contains(&pane) {
            if let Some(reference) = reference {
                if reference.kind == ReferenceKind::Local {
                    menu.items.push(execute_item(format!("签出 {}", reference.display), json!({"kind":"checkout","branch":reference.display}), reference.current));
                    menu.items.push(name_item("重命名分支", &reference.display, json!({"kind":"rename_branch","branch":reference.display}), "name"));
                    menu.items.push(execute_item(format!("删除 {}", reference.display), json!({"kind":"delete_branch","branch":reference.display}), reference.current));
                } else if reference.kind == ReferenceKind::Remote {
                    menu.items.push(execute_item(format!("签出跟踪分支 {}", reference.display), json!({"kind":"checkout_remote","reference":reference.name,"local_name":null}), false));
                    menu.items.push(name_item("以指定名称签出跟踪分支", "", json!({"kind":"checkout_remote","reference":reference.name}), "local_name"));
                }
                menu.items.push(name_item("创建本地分支", "", json!({"kind":"create_branch","start":reference.name}), "name"));
                if reference.kind != ReferenceKind::Tag {
                    menu.items.push(execute_item(format!("将 {} 合并到 {current}", reference.display), json!({"kind":"start_merge","reference":reference.name,"expected_head":self.snapshot.as_ref().and_then(|snapshot| snapshot.head.clone())}), reference.current));
                }
            } else { menu.items.push(name_item("创建本地分支", "", json!({"kind":"create_branch","start":"HEAD"}), "name")); }
        }
        for (label, action) in [("获取远端引用", "remote-fetch"), ("仅快进拉取当前分支", "remote-pull"), ("推送当前分支 / 重试推送", "remote-push"), ("设置当前分支推送目标", "remote-upstream")] {
            menu.items.push(MenuItem { label: label.into(), action: action.into(), argument: Value::Null, disabled: false });
        }
        if self.snapshot.as_ref().is_some_and(|snapshot| snapshot.merge.is_some()) {
            menu.items.push(MenuItem { label: "处理合并冲突".into(), action: "merge-list".into(), argument: Value::Null, disabled: false });
            menu.items.push(MenuItem { label: "中止合并".into(), action: "merge-abort".into(), argument: Value::Null, disabled: false });
        }
    }

    /// A name/destination form uses the same native Vim editor and character buttons.
    pub(super) fn prompt_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        let prompt = self.prompt.as_ref().unwrap();
        panes.push(Pane { id: "prompt".into(), title: prompt.title.clone(), on_focus: None, bindings: vec![KeyBinding { key: "Enter".into(), action: "prompt-confirm".into(), argument: Value::Null }], content: Content::Text { document: TextDocument { id: format!("prompt:{}", prompt.id), text: prompt.text.clone(), on_change: Some("prompt-change".into()), ..Default::default() }.into() } });
        panes.push(Pane { id: "prompt-buttons".into(), title: String::new(), on_focus: None, bindings: vec![], content: Content::Buttons { items: vec![MenuItem { label: "确定(&Y)".into(), action: "prompt-confirm".into(), argument: Value::Null, disabled: prompt.text.trim().is_empty() }, MenuItem { label: "取消(&N)".into(), action: "prompt-cancel".into(), argument: Value::Null, disabled: false }] } });
        split(Axis::Vertical, vec![(Size::Flex(1), leaf("prompt")), (Size::Fixed(3), leaf("prompt-buttons"))])
    }
}

/// Carry the exact selected target into a menu activation without consulting a later cursor.
fn execute_item(label: String, operation: Value, disabled: bool) -> MenuItem {
    MenuItem { label, action: "branch-execute".into(), argument: json!({"operation":operation}), disabled }
}

/// Request a text form while retaining all non-name operation arguments.
fn name_item(title: &str, text: &str, operation: Value, field: &str) -> MenuItem {
    MenuItem { label: title.into(), action: "branch-name".into(), argument: json!({"title":title,"text":text,"operation":operation,"field":field}), disabled: false }
}
