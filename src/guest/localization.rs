//! Character-button translations retain the shared host mnemonic syntax in every language.

use nanobug_plugin_sdk::{canvas::Language, panel::{Content, Panel}};
use std::collections::BTreeMap;

thread_local! {
    static LABELS: (BTreeMap<String, String>, BTreeMap<String, String>) = (
        toml::from_str(include_str!("../../assets/i18n/zh-CN.toml")).expect("bundled Chinese labels"),
        toml::from_str(include_str!("../../assets/i18n/en.toml")).expect("bundled English labels"),
    );
}

/// Translate button labels before publication; rendering and key matching parse the same string.
pub(super) fn panel(panel: &mut Panel, language: Language) {
    LABELS.with(|(chinese, english)| {
        if let Some(notice) = &mut panel.notice {
            if let Some((key, original)) = chinese.iter().find(|(_, value)| **value == notice.message) {
                notice.message = if language == Language::English { english.get(key).unwrap_or(original) } else { original }.clone();
            }
        }
        if let Some(menu) = &mut panel.context_menu {
            for level in menu.tree.levels.values_mut() {
                for item in &mut level.items {
                    if let Some((key, original)) = chinese.iter().find(|(_, value)| **value == item.label) {
                        item.label = if language == Language::English { english.get(key).unwrap_or(original) } else { original }.clone();
                    }
                }
            }
        }
        for pane in &mut panel.panes {
            if let Content::Buttons { items } = &mut pane.content {
                for item in items {
                    // The range contains a captured ref name; translate only the UI prefix.
                    if language == Language::English && let Some(scope) = item.label.strip_prefix("范围(&R): ") {
                        let scope = scope.replace("缓存待更新 · ", "Cached · ").replace("全部引用", "All references").replace(" 个引用", " references");
                        item.label = format!("{}{scope}", english["history_scope"]);
                        continue;
                    }
                    if let Some((key, original)) = chinese.iter().find(|(_, value)| **value == item.label) {
                        item.label = if language == Language::English { english.get(key).unwrap_or(original) } else { original }.clone();
                    }
                }
            }
        }
        if let Some(menu) = &mut panel.menu {
            for item in &mut menu.items {
                if let Some((key, original)) = chinese.iter().find(|(_, value)| **value == item.label) {
                    item.label = if language == Language::English { english.get(key).unwrap_or(original) } else { original }.clone();
                }
            }
        }
    });
}
