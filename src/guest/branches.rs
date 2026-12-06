//! Explicit branch operations and destination selection; browsing never changes checkout.

use super::*;
use nanobug_plugin_sdk::panel::*;
use super::view::{leaf, split};

impl State {
    /// The remote picker carries the original menu plan through the destination name form.
    pub(super) fn choose_destination(&mut self,operation:Value){
        let Some(snapshot)=&self.snapshot else{return};
        if snapshot.remotes.is_empty(){self.message="当前仓库没有配置远端。".into();return;}
        self.menu=Some(Menu{title:"选择远端".into(),on_close:Some("close-menu".into()),items:snapshot.remotes.iter().map(|remote|{
            let mut operation=operation.clone();operation["remote"]=remote.clone().into();
            MenuItem{label:remote.clone(),action:"branch-name".into(),argument:json!({"title":format!("{remote} / 目标分支"),"text":snapshot.branch,"field":"branch","operation":operation}),disabled:false}
        }).collect()});
    }
    /// Show targets from the current repository before any commit or push is attempted.
    pub(super) fn choose_remote(&mut self, intent: &str) {
        let remotes = self.snapshot.as_ref().map(|snapshot| snapshot.remotes.clone()).unwrap_or_default();
        if remotes.is_empty() { self.message = "当前仓库没有远端；请先配置远端。".into(); return; }
        self.menu = Some(Menu { title: "选择远端".into(), on_close: Some("close-menu".into()), items: remotes.into_iter().map(|remote|
            MenuItem { label: remote.clone(), action: "remote-select".into(), argument: json!({"remote":remote,"intent":intent}), disabled: false }).collect() });
    }

    /// Names are entered in a native editor; the helper remains responsible for Git validation.
    pub(super) fn prompt(&mut self, title: String, text: String, operation: Value, field: &str) {
        self.menu = None;
        self.prompt = Some(Prompt { title, text, operation, field: field.into(), id: self.revision + 1 });
        self.focus("prompt");
    }

    /// Convert one declared menu/form choice into a single helper operation.
    pub(super) fn branch_action(&mut self, action: &str, argument: &Value) -> Option<Value> {
        match action {
            "review-message"=>{if let Some(review)=&mut self.review{if review.operation["kind"]=="fixup"&&review.operation["squash"]==true{review.operation["plan"]["entries"][0]["message"]=argument["text"].clone();}else if review.operation["kind"]=="amend_paused"{review.operation["message"]=argument["text"].clone();}}}
            "review-confirm"=>{
                let review=self.review.take()?;
                if review.operation["kind"]=="host_file_plan" {
                    if let Ok(operation)=serde_json::from_value(review.operation["file_operation"].clone()){self.file_operations.push(operation);}
                    return None;
                }
                return Some(review.operation);
            }
            "review-cancel"=>{self.review=None;let section=self.section.clone();self.focus(&section);}
            "review-force"=>{
                let review=self.review.take()?;
                let mut operation=json!({"kind":"push_review","source":review.operation["source"],"remote":review.operation["remote"],"branch":review.operation["branch"],"force":true});
                if let Some(expected)=review.operation.get("_expected"){operation["_expected"]=expected.clone();}return Some(operation);
            }
            "branch-navigate" => {self.menu=None;return self.navigate_commit(argument["oid"].as_str().unwrap_or("").into());}
            "branch-execute" => { self.menu = None; return argument.get("operation").cloned(); }
            "branch-name" => {
                let operation = argument.get("operation").cloned().unwrap_or(Value::Null);
                let title = argument.get("title").and_then(Value::as_str).unwrap_or("分支名称").to_owned();
                let text = argument.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
                let field = argument.get("field").and_then(Value::as_str).unwrap_or("name");
                self.prompt(title, text, operation, field);
            }
            "prompt-change" => { if let Some(prompt) = &mut self.prompt { if let Some(text) = argument.get("text").and_then(Value::as_str) { prompt.text = text.into(); } } }
            "prompt-change-set"=>{if let Some(prompt)=&mut self.prompt{prompt.text=argument["id"].as_str().unwrap_or("").into();prompt.id+=1;self.focus("prompt");}}
            "prompt-toggle" => { if let Some(prompt)=&mut self.prompt {
                let field=argument["field"].as_str().unwrap_or("");
                if ["checkout","unset_upstream","reverse","overwrite","_clipboard"].contains(&field) {prompt.operation[field]=json!(!prompt.operation[field].as_bool().unwrap_or(false));}
            } }
            "prompt-base" => {if let Some(prompt)=&mut self.prompt {prompt.operation["base"]=argument["text"].clone();}}
            "prompt-encoding" => {if let Some(prompt)=&mut self.prompt {prompt.operation["encoding"]=json!(match prompt.operation["encoding"].as_str(){Some("UTF-8")=>"UTF-16LE",Some("UTF-16LE")=>"UTF-16BE",_=>"UTF-8"});}}
            "prompt-message" => {if let Some(prompt)=&mut self.prompt {prompt.operation["message"]=argument["text"].clone();}}
            "prompt-cancel" => {let jump=self.prompt.as_ref().is_some_and(|prompt|prompt.operation["kind"]=="locate_history");self.prompt = None;let target=if jump{"history".into()}else{self.section.clone()};self.focus(&target);}
            "prompt-confirm" => {
                if let Some(prompt) = self.prompt.take() {
                    let value = prompt.text.trim();
                    if value.is_empty() || value.contains(['\n', '\r']) { self.message = "请输入一个非空的单行分支名称。".into(); self.prompt = Some(prompt); return None; }
                    let mut operation = prompt.operation;
                    if prompt.field == "upstream.branch" { operation["upstream"]["branch"] = json!(value); }
                    else { operation[&prompt.field] = json!(value); }
                    if operation["kind"]=="export_patch" {
                        if operation["_clipboard"]==true {operation["destination"]=Value::Null;}
                        operation.as_object_mut().unwrap().remove("_clipboard");
                    }
                    let section = if operation["kind"]=="locate_history" {"history".into()}else{self.section.clone()}; self.focus(&section);
                    return Some(operation);
                }
            }
            "remote-fetch" => self.choose_remote("fetch"),
            "remote-upstream" => self.choose_remote("upstream"),
            "remote-push" => {
                self.menu = None;
                let snapshot=self.snapshot.as_ref()?;
                let operation=json!({"kind":"push_review","source":snapshot.head,"remote":null,"branch":null,"force":false,
                    "_expected":{"head":snapshot.head,"branch":snapshot.branch}});
                if snapshot.upstream.is_some(){return Some(operation);}
                self.choose_destination(operation);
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
    pub(super) fn review_layout(&self,panes:&mut Vec<Pane>)->Layout{
        let review=self.review.as_ref().unwrap();
        panes.push(Pane{id:"operation-review".into(),title:review.title.clone(),on_focus:None,bindings:vec![],content:Content::List{rows:review.lines.iter().enumerate().map(|(index,text)|Row{id:index.to_string(),text:text.clone(),..Default::default()}).collect(),header:vec![],selected:None,on_select:None,on_activate:None,on_reach_end:None}});
        let mut items=vec![MenuItem{label:"执行(&Y)".into(),action:"review-confirm".into(),argument:Value::Null,disabled:false},MenuItem{label:"取消(&N)".into(),action:"review-cancel".into(),argument:Value::Null,disabled:false}];
        if review.operation["kind"]=="push_exact"&&review.operation["force"]==false{items.push(MenuItem{label:"审阅强制推送…(&F)".into(),action:"review-force".into(),argument:Value::Null,disabled:false});}
        panes.push(Pane{id:"review-actions".into(),title:String::new(),on_focus:None,bindings:vec![],content:Content::Buttons{items}});
        let mut layout=vec![(Size::Flex(1),leaf("operation-review"))];
        if review.operation["kind"]=="fixup"&&review.operation["squash"]==true{
            panes.push(Pane{id:"review-message".into(),title:"合并后的提交消息".into(),on_focus:None,bindings:vec![],content:Content::Text{document:TextDocument{id:format!("fixup-message:{}",review.operation["plan"]["head"]),text:review.operation["plan"]["entries"][0]["message"].as_str().unwrap_or("").into(),on_change:Some("review-message".into()),..Default::default()}.into()}});
            layout.push((Size::Flex(2),leaf("review-message")));
        }
        if review.operation["kind"]=="amend_paused" {
            panes.push(Pane{id:"review-message".into(),title:"提交消息".into(),on_focus:None,bindings:vec![],content:Content::Text{document:TextDocument{id:format!("amend-message:{}",review.operation["head"]),text:review.operation["message"].as_str().unwrap_or("").into(),on_change:Some("review-message".into()),..Default::default()}.into()}});
            layout.push((Size::Flex(2),leaf("review-message")));
        }
        layout.push((Size::Fixed(3),leaf("review-actions")));split(Axis::Vertical,layout)
    }

    /// Native text forms retain their captured operation until explicit confirmation.
    pub(super) fn prompt_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        let prompt = self.prompt.as_ref().unwrap();
        let mut layout=vec![(Size::Fixed(5),leaf("prompt"))];
        if prompt.operation["kind"]=="undo_commit" && let Some(snapshot)=&self.snapshot {
            if !snapshot.change_sets.is_empty(){
                panes.push(Pane{id:"existing-change-sets".into(),title:"已有本地改动集".into(),on_focus:None,bindings:vec![],content:Content::List{rows:snapshot.change_sets.iter().map(|set|Row{id:set.name.clone(),text:set.name.clone(),..Default::default()}).collect(),header:vec![],selected:None,on_select:Some("prompt-change-set".into()),on_activate:Some("prompt-change-set".into()),on_reach_end:None}});
                layout.push((Size::Flex(1),leaf("existing-change-sets")));
            }
        }
        panes.push(Pane { id: "prompt".into(), title: prompt.title.clone(), on_focus: None, bindings: vec![KeyBinding { key: "Enter".into(), action: "prompt-confirm".into(), argument: Value::Null }], content: Content::Text { document: TextDocument { id: format!("prompt:{}", prompt.id), text: prompt.text.clone(), on_change: Some("prompt-change".into()), ..Default::default() }.into() } });
        panes.push(Pane { id: "prompt-buttons".into(), title: String::new(), on_focus: None, bindings: vec![], content: Content::Buttons { items: vec![MenuItem { label: "确定(&Y)".into(), action: "prompt-confirm".into(), argument: Value::Null, disabled: prompt.text.trim().is_empty() }, MenuItem { label: "取消(&N)".into(), action: "prompt-cancel".into(), argument: Value::Null, disabled: false }] } });
        let option=if prompt.operation["kind"]=="create_reference" && prompt.operation["tag"]==false {Some(("checkout","创建后签出"))}
            else if prompt.operation["kind"]=="rename_reference" {Some(("unset_upstream","取消跟踪上游分支"))}else{None};
        if let Some((field,label))=option {
            panes.push(Pane {id:"prompt-options".into(),title:String::new(),on_focus:None,bindings:vec![],content:Content::Buttons{items:vec![MenuItem{
                label:format!("{} {label}",if prompt.operation[field]==true {"☑"}else{"☐"}),action:"prompt-toggle".into(),argument:json!({"field":field}),disabled:false}]}});
            layout.push((Size::Fixed(3),leaf("prompt-options")));
        }
        if prompt.operation["kind"]=="create_reference" && prompt.operation["tag"]==true {
            panes.push(Pane {id:"prompt-annotation".into(),title:"标签说明（可选；填写后创建附注标签）".into(),on_focus:None,bindings:vec![],content:Content::Text{document:TextDocument{
                id:format!("prompt-annotation:{}",prompt.id),text:prompt.operation["message"].as_str().unwrap_or("").into(),on_change:Some("prompt-message".into()),..Default::default()}.into()}});
            layout.push((Size::Flex(1),leaf("prompt-annotation")));
        }
        if prompt.operation["kind"]=="export_patch" {
            panes.push(Pane{id:"patch-base".into(),title:"基准目录（相对仓库根目录，可留空）".into(),on_focus:None,bindings:vec![],content:Content::Text{document:TextDocument{id:format!("patch-base:{}",prompt.id),text:prompt.operation["base"].as_str().unwrap_or("").into(),on_change:Some("prompt-base".into()),..Default::default()}.into()}});
            layout.push((Size::Fixed(4),leaf("patch-base")));
            let mut items=Vec::new();
            for (field,label) in [("_clipboard","复制到剪贴板"),("reverse","反向补丁"),("overwrite","允许覆盖现有输出文件")] {
                items.push(MenuItem{label:format!("{} {label}",if prompt.operation[field]==true{"☑"}else{"☐"}),action:"prompt-toggle".into(),argument:json!({"field":field}),disabled:false});
            }
            items.push(MenuItem{label:format!("编码: {}",prompt.operation["encoding"].as_str().unwrap_or("UTF-8")),action:"prompt-encoding".into(),argument:Value::Null,disabled:false});
            panes.push(Pane{id:"patch-options".into(),title:String::new(),on_focus:None,bindings:vec![],content:Content::Buttons{items}});
            layout.push((Size::Fixed(5),leaf("patch-options")));
        }
        layout.push((Size::Fixed(3),leaf("prompt-buttons")));
        split(Axis::Vertical,layout)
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
