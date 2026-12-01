//! Pure conflict-block parsing shared by the native helper and the editable WASM view.

use crate::protocol::{Failure, MergeBlock, SideDecision};

/// Report incomplete markers without treating an invalid block as resolved.
fn failure(message: impl Into<String>) -> Failure {
    Failure {
        message: message.into(),
        code: None,
        stderr: String::new(),
        dependencies: Vec::new(),
    }
}
/// Parse complete Git conflict blocks, retaining original text around their byte ranges.
pub fn parse(text: &str) -> Result<Vec<MergeBlock>, Failure> {
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let mut offsets = vec![0];
    for line in &lines {
        offsets.push(offsets.last().unwrap() + line.len());
    }
    let mut result = Vec::new();
    let mut cursor = 0;
    while cursor < lines.len() {
        if !lines[cursor].starts_with("<<<<<<<") {
            if lines[cursor].starts_with("|||||||")
                || lines[cursor].starts_with("=======")
                || lines[cursor].starts_with(">>>>>>>")
            {
                return Err(failure("合并结果含有未配对的冲突标记"));
            }
            cursor += 1;
            continue;
        }
        let start = cursor;
        let current_decision = decision(lines[cursor]);
        cursor += 1;
        let current_start = cursor;
        while cursor < lines.len()
            && !lines[cursor].starts_with("|||||||")
            && !lines[cursor].starts_with("=======")
        {
            cursor += 1;
        }
        if cursor == lines.len() {
            return Err(failure("合并结果含有不完整冲突标记"));
        }
        let current = text[offsets[current_start]..offsets[cursor]].to_owned();
        let base = if lines[cursor].starts_with("|||||||") {
            cursor += 1;
            let begin = cursor;
            while cursor < lines.len() && !lines[cursor].starts_with("=======") {
                cursor += 1;
            }
            if cursor == lines.len() {
                return Err(failure("合并结果缺少冲突分隔符"));
            }
            Some(text[offsets[begin]..offsets[cursor]].to_owned())
        } else {
            None
        };
        cursor += 1;
        let incoming_start = cursor;
        while cursor < lines.len() && !lines[cursor].starts_with(">>>>>>>") {
            cursor += 1;
        }
        if cursor == lines.len() {
            return Err(failure("合并结果缺少冲突结束标记"));
        }
        let incoming = text[offsets[incoming_start]..offsets[cursor]].to_owned();
        let incoming_decision = decision(lines[cursor]);
        cursor += 1;
        result.push(MergeBlock {
            id: result.len(),
            start: offsets[start],
            end: offsets[cursor],
            current,
            base,
            incoming,
            current_decision,
            incoming_decision,
        });
    }
    Ok(result)
}

/// Keep a side decision in its marker label until both sides have explicit decisions.
fn decision(label: &str) -> Option<SideDecision> {
    if label.contains("[nanobug:accept]") {
        Some(SideDecision::Accept)
    } else if label.contains("[nanobug:ignore]") {
        Some(SideDecision::Ignore)
    } else {
        None
    }
}

/// Merge deterministic character edits inside a Git line conflict without choosing overlapping text.
pub fn resolve_simple(block: &MergeBlock) -> Option<String> {
    if block.current_decision.is_some() || block.incoming_decision.is_some() {
        return None;
    }
    if block.current == block.incoming {
        return Some(block.current.clone());
    }
    let base = block.base.as_ref()?;
    if &block.current == base {
        return Some(block.incoming.clone());
    }
    if &block.incoming == base {
        return Some(block.current.clone());
    }
    if base.chars().count() > 8192
        || block.current.chars().count() > 8192
        || block.incoming.chars().count() > 8192
    {
        return None;
    }
    let current = character_edits(base, &block.current);
    let incoming = character_edits(base, &block.incoming);
    if current.iter().any(|left| {
        incoming
            .iter()
            .any(|right| left != right && overlap(left, right))
    }) {
        return None;
    }
    let mut edits = current;
    for edit in incoming {
        if !edits.contains(&edit) {
            edits.push(edit);
        }
    }
    edits.sort_by_key(|edit| (edit.start, edit.end));
    let source: Vec<_> = base.chars().collect();
    let mut output = String::new();
    let mut cursor = 0;
    for edit in edits {
        output.extend(source[cursor..edit.start].iter());
        output.push_str(&edit.text);
        cursor = edit.end;
    }
    output.extend(source[cursor..].iter());
    Some(output)
}

/// One replacement in a shared base coordinate space (characters or lines for the caller).
#[derive(Clone, PartialEq, Eq)]
struct Edit {
    start: usize,
    end: usize,
    text: String,
}

/// Insertions at the same point or inside another replacement require an explicit choice.
fn overlap(left: &Edit, right: &Edit) -> bool {
    if left.start == left.end {
        return right.start <= left.start && left.start <= right.end;
    }
    if right.start == right.end {
        return left.start <= right.start && right.start <= left.end;
    }
    left.start < right.end && right.start < left.end
}

/// Unicode scalar boundaries avoid cutting a multibyte character during automatic combination.
fn character_edits(base: &str, version: &str) -> Vec<Edit> {
    let diff = similar::TextDiff::from_chars(base, version);
    let characters: Vec<_> = version.chars().collect();
    diff.ops()
        .iter()
        .filter_map(|operation| {
            let (tag, old, new) = operation.as_tag_tuple();
            (tag != similar::DiffTag::Equal).then(|| Edit {
                start: old.start,
                end: old.end,
                text: characters[new].iter().collect(),
            })
        })
        .collect()
}

/// Reapply only source changes whose base-line ranges do not compete with the other source.
/// Replacements must still contain the base text or the exact source edit, so manual text is never overwritten.
pub fn apply_non_conflicting(
    base: &str,
    current: &str,
    incoming: &str,
    result: &str,
) -> Result<String, Failure> {
    let current = line_edits(base, current);
    let incoming = line_edits(base, incoming);
    let mut wanted = Vec::new();
    for (ours, theirs) in [(&current, &incoming), (&incoming, &current)] {
        for edit in ours {
            if !theirs
                .iter()
                .any(|other| other != edit && overlap(edit, other))
                && !wanted.contains(edit)
            {
                wanted.push(edit.clone());
            }
        }
    }
    let mapping = similar::TextDiff::from_lines(base, result);
    let base_lines: Vec<_> = base.split_inclusive('\n').collect();
    let mut offsets = vec![0];
    for line in result.split_inclusive('\n') {
        offsets.push(offsets.last().unwrap() + line.len());
    }
    let mut replacements = Vec::new();
    for edit in wanted {
        let (start, end) = map_interval(&mapping, &edit).ok_or_else(|| {
            failure("无冲突来源更改与当前手改范围交织，无法独立应用；请保留当前文本并手动处理该处")
        })?;
        let existing = &result[offsets[start]..offsets[end]];
        if existing != edit.text && existing != base_lines[edit.start..edit.end].concat() {
            return Err(failure(
                "无冲突来源更改的目标范围已有手改，无法安全分离；已保留当前文本，请手动处理该处",
            ));
        }
        replacements.push((offsets[start], offsets[end], edit.text));
    }
    replacements.sort_by_key(|item| (item.0, item.1));
    let mut output = result.to_owned();
    for (start, end, text) in replacements.into_iter().rev() {
        output.replace_range(start..end, &text);
    }
    Ok(output)
}

/// Line-level competition belongs to the non-conflicting action; finer same-line edits are separate.
fn line_edits(base: &str, version: &str) -> Vec<Edit> {
    let diff = similar::TextDiff::from_lines(base, version);
    let lines: Vec<_> = version.split_inclusive('\n').collect();
    diff.ops()
        .iter()
        .filter_map(|operation| {
            let (tag, old, new) = operation.as_tag_tuple();
            (tag != similar::DiffTag::Equal).then(|| Edit {
                start: old.start,
                end: old.end,
                text: lines[new].concat(),
            })
        })
        .collect()
}

/// Map a source interval only when a manual replacement does not cross its boundaries.
fn map_interval(
    mapping: &similar::TextDiff<'_, '_, '_, str>,
    edit: &Edit,
) -> Option<(usize, usize)> {
    for operation in mapping.ops() {
        let (tag, old, _) = operation.as_tag_tuple();
        if tag == similar::DiffTag::Equal {
            continue;
        }
        let touches = if edit.start == edit.end {
            old.start < edit.start && edit.start < old.end
        } else {
            old.start < edit.end && edit.start < old.end
        };
        if touches && (old.start < edit.start || old.end > edit.end) {
            return None;
        }
    }
    let point = |position: usize, end: bool| -> Option<usize> {
        for operation in mapping.ops() {
            let (tag, old, new) = operation.as_tag_tuple();
            if tag == similar::DiffTag::Equal {
                continue;
            }
            if old.is_empty() && old.start == position {
                return Some(if edit.start == edit.end {
                    if end { new.end } else { new.start }
                } else if end {
                    new.start
                } else {
                    new.end
                });
            }
            if old.start == position {
                return Some(new.start);
            }
            if old.end == position {
                return Some(new.end);
            }
        }
        for operation in mapping.ops() {
            let (tag, old, new) = operation.as_tag_tuple();
            if tag == similar::DiffTag::Equal && old.start <= position && position <= old.end {
                return Some(new.start + position - old.start);
            }
        }
        (position == 0 && mapping.ops().is_empty()).then_some(0)
    };
    Some((point(edit.start, false)?, point(edit.end, true)?))
}
