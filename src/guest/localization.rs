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
        for pane in &mut panel.panes {
            if let Content::Buttons { items } = &mut pane.content {
                for item in items {
                    if let Some((key, original)) = chinese.iter().find(|(_, value)| **value == item.label) {
                        item.label = if language == Language::English { english.get(key).unwrap_or(original) } else { original }.clone();
                    }
                }
            }
        }
    });
}
