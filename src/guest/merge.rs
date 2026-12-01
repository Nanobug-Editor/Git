//! IDEA-style horizontal sources/result and explicit per-file merge completion.

use super::*;
use nanobug_plugin_sdk::panel::*;
use super::view::{leaf, split, label};

impl State {
    /// New files reset the host document; transformations replace only the revision they read.
    pub(super) fn receive_merge_file(&mut self, file: MergeFile, operation: &Value) {
        let same = self.merge_file.as_ref().is_some_and(|old| old.path == file.path && old.version == file.version);
        self.merge_expected_revision = same.then_some(self.merge_native_revision);
        self.merge_revision += 1;
        if !same { self.merge_native_revision = 0; self.merge_block = 0; }
        self.merge_block = self.merge_block.min(file.blocks.len().saturating_sub(1));
        self.message = file.marker_error.clone().unwrap_or_default();
        self.merge_file = Some(file);
        self.merge_reveal += 1;
        self.page = Page::Merge;
        if operation.get("kind").and_then(Value::as_str) != Some("transform_merge") { self.focus("merge-result"); }
    }

    /// Each mutation includes the exact repository and native text version it was based on.
    pub(super) fn merge_action(&mut self, action: &str, argument: &Value) -> Option<Value> {
        self.menu = None;
        match action {
            "merge-list" => { self.page = Page::Merge; self.merge_file = None; self.focus("conflicts"); }
            "merge-open" => {
                let path = argument.get("id").and_then(Value::as_str)?;
                return Some(json!({"kind":"merge_file","path":path}));
            }
            "merge-change" => {
                let revision = argument.get("document_revision").or_else(|| argument.get("revision")).and_then(Value::as_u64).unwrap_or(self.merge_native_revision + 1);
                if revision < self.merge_native_revision { return None; }
                if let Some(file) = &mut self.merge_file {
                    if let Some(text) = argument.get("text").and_then(Value::as_str) {
                        file.result = text.into();
                        match crate::conflict::parse(text) {
                            Ok(blocks) => { file.blocks = blocks; self.merge_block = self.merge_block.min(file.blocks.len().saturating_sub(1)); }
                            Err(error) => self.message = error.message,
                        }
                        self.merge_native_revision = revision;
                    }
                }
            }
            "merge-previous" => { self.merge_block = self.merge_block.saturating_sub(1); self.merge_reveal += 1; self.focus("merge-result"); }
            "merge-next" => { self.merge_block = (self.merge_block + 1).min(self.merge_file.as_ref().map_or(0, |file| file.blocks.len().saturating_sub(1))); self.merge_reveal += 1; self.focus("merge-result"); }
            "merge-transform" => {
                let file = self.merge_file.as_ref()?;
                let transform = argument.get("transform").and_then(Value::as_str)?;
                let block = (!matches!(transform, "apply_non_conflicting" | "resolve_simple")).then_some(self.merge_block);
                return Some(json!({"kind":"transform_merge","path":file.path,"version":file.version,"result":file.result,"action":transform,"block":block}));
            }
            "merge-apply" | "merge-save-close" => {
                let file = self.merge_file.as_ref()?;
                return Some(json!({"kind":"save_merge_file","path":file.path,"version":file.version,"result":file.result,"advance":action=="merge-apply"}));
            }
            "merge-finish" => return Some(json!({"kind":"finish_merge"})),
            "merge-abort" => return Some(json!({"kind":"abort_merge"})),
            _ => {}
        }
        None
    }

    /// Three real editors preserve source immutability while the result supports native editing.
    pub(super) fn merge_layout(&self, panes: &mut Vec<Pane>) -> Layout {
        let merge = self.snapshot.as_ref().and_then(|snapshot| snapshot.merge.as_ref());
        let rows = merge.into_iter().flat_map(|merge| &merge.conflicts).map(|path| Row { id: path.clone(), text: path.clone(), ..Default::default() }).collect();
        panes.push(Pane { id: "conflicts".into(), title: "冲突文件".into(), on_focus: None, bindings: vec![], content: Content::List { rows, header: vec![], selected: None, on_select: Some("select".into()), on_activate: Some("merge-open".into()) } });
        let mut columns = vec![(Size::Fixed(24), leaf("conflicts"))];
        if let Some(file) = &self.merge_file {
            for (id, title, text, editable) in [("merge-current", "当前版本", &file.current.text, false), ("merge-result", "合并结果", &file.result, true), ("merge-incoming", "合入版本", &file.incoming.text, false)] {
                let document = TextDocument { id: format!("{id}:{}:{}", file.path, file.version),
                    revision: if editable { self.merge_revision } else { 0 }, expected_revision: if editable { self.merge_expected_revision } else { None },
                    text: text.clone(), read_only: !editable, path: Some(file.path.clone()),
                    reveal_line: if editable { file.blocks.get(self.merge_block).map(|block| file.result[..block.start.min(file.result.len())].bytes().filter(|byte| *byte == b'\n').count()) } else { None },
                    reveal_revision: self.merge_reveal,
                    on_change: editable.then(|| "merge-change".into()), ..Default::default() };
                panes.push(Pane { id: id.into(), title: title.into(), content: Content::Text { document }, on_focus: None, bindings: vec![] });
                let button_id = format!("{id}-actions");
                let items = match id {
                    "merge-current" => vec![transform("接受当前(&A)", "accept_current", false), transform("忽略当前(&I)", "ignore_current", false)],
                    "merge-incoming" => vec![transform("接受合入(&A)", "accept_incoming", false), transform("忽略合入(&I)", "ignore_incoming", false)],
                    _ => vec![transform("使用当前(&L)", "use_current", false), transform("使用合入(&R)", "use_incoming", false), transform("保留双方(&B)", "use_both", false)],
                };
                panes.push(buttons(&button_id, items));
                columns.push((Size::Flex(1), split(Axis::Vertical, vec![(Size::Flex(1), leaf(id)), (Size::Fixed(3), leaf(&button_id))])));
            }
        } else {
            panes.push(label("merge-empty", "合并", if merge.is_some_and(|merge| merge.conflicts.is_empty()) { "所有冲突文件已处理，可接受并完成本次合并。" } else { "选择冲突文件并按 Enter，打开三栏手动解决。" }));
            columns.push((Size::Flex(1), leaf("merge-empty")));
        }
        let count = self.merge_file.as_ref().map_or(0, |file| file.blocks.len());
        panes.push(label("merge-status", "", &if self.message.is_empty() { self.merge_file.as_ref().map_or_else(|| "关闭界面会保留合并状态；中止是独立操作。".into(), |file| format!("{} · 当前冲突 {}/{}", file.path, (self.merge_block + 1).min(count), count)) } else { self.message.clone() }));
        panes.push(buttons("merge-tools", vec![transform("应用无冲突更改(&N)", "apply_non_conflicting", self.merge_file.is_none()), transform("解决简单冲突(&S)", "resolve_simple", self.merge_file.is_none()),
            item("上个冲突(&P)", "merge-previous", count == 0), item("下个冲突(&X)", "merge-next", count == 0)]));
        panes.push(buttons("merge-actions", vec![item("应用更改(&A)", "merge-apply", self.merge_file.is_none()), item("保存并关闭(&S)", "merge-save-close", self.merge_file.is_none()),
            item("接受并完成(&F)", "merge-finish", !merge.is_some_and(|merge| merge.plugin_started && merge.conflicts.is_empty())), item("返回文件列表(&B)", "merge-list", false)]));
        split(Axis::Vertical, vec![(Size::Fixed(2), leaf("merge-status")), (Size::Fixed(3), leaf("merge-tools")), (Size::Flex(1), split(Axis::Horizontal, columns)), (Size::Fixed(3), leaf("merge-actions"))])
    }
}

/// One action is shared by the visible character button, its mnemonic and pointer hit target.
fn item(label: &str, action: &str, disabled: bool) -> MenuItem { MenuItem { label: label.into(), action: action.into(), argument: Value::Null, disabled } }
/// A transformation names its exact semantics; auto-resolution never chooses a complex side.
fn transform(label: &str, action: &str, disabled: bool) -> MenuItem { MenuItem { label: label.into(), action: "merge-transform".into(), argument: json!({"transform":action}), disabled } }
/// Lay out ordinary shared native character buttons without plugin drawing code.
fn buttons(id: &str, items: Vec<MenuItem>) -> Pane { Pane { id: id.into(), title: String::new(), on_focus: None, bindings: vec![], content: Content::Buttons { items } } }
