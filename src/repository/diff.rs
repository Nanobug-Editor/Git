//! Text versions and line mappings; alignment never changes actual documents.

use super::{Git, failure, history};
use crate::protocol::{Change, ChangeKind, DiffRow, DiffSource, Failure, FileDiff, TextVersion};
use sha2::{Digest, Sha256};
use similar::{DiffTag, TextDiff};
use std::path::{Component, Path, PathBuf};

/// Read the requested old/new pair and attach a freshness fingerprint for selections.
pub(super) fn read(git: &Git, source: DiffSource, path: &str) -> Result<FileDiff, Failure> {
    checked_path(git, path)?;
    let (old, new, version) = match &source {
        DiffSource::History { commit, parent } => {
            let (oid, baseline) = history::pair(git, commit, *parent)?;
            let old = match &baseline {
                Some(parent) => tree(git, parent, path)?,
                None => absent(),
            };
            // Historical sources are immutable; pending work cannot invalidate their display.
            let mut hash = Sha256::new();
            hash.update(oid.as_bytes());
            hash.update([0]);
            hash.update(baseline.as_deref().unwrap_or("").as_bytes());
            hash.update([0]);
            hash.update(path.as_bytes());
            (
                old,
                tree(git, &oid, path)?,
                format!("{:x}", hash.finalize()),
            )
        }
        DiffSource::Staged => (head(git, path)?, index(git, path)?, fingerprint(git, path)?),
        DiffSource::Unstaged => (
            index(git, path)?,
            worktree(git, path)?,
            fingerprint(git, path)?,
        ),
    };
    let (rows, changes) = align(&old.text, &new.text);
    Ok(FileDiff {
        path: path.into(),
        source,
        new,
        old,
        version,
        rows,
        changes,
    })
}

/// Permit only repository-relative paths and reject access through escaping parents.
pub(super) fn checked_path(git: &Git, path: &str) -> Result<PathBuf, Failure> {
    let relative = Path::new(path);
    if relative.as_os_str().is_empty()
        || relative
            .components()
            .any(|item| !matches!(item, Component::Normal(_)))
        || relative
            .components()
            .next()
            .is_some_and(|item| item.as_os_str().eq_ignore_ascii_case(".git"))
    {
        return Err(failure("文件路径必须位于当前仓库内"));
    }
    let full = git.root().join(relative);
    if let Some(parent) = full.parent() {
        let mut existing = parent;
        while !existing.exists() {
            existing = existing.parent().ok_or_else(|| failure("文件目录不存在"))?;
        }
        let canonical = existing
            .canonicalize()
            .map_err(|error| failure(error.to_string()))?;
        let root = git
            .root()
            .canonicalize()
            .map_err(|error| failure(error.to_string()))?;
        if !canonical.starts_with(root) {
            return Err(failure("文件路径越过仓库边界"));
        }
    }
    Ok(full)
}

/// An empty pane for versions in which the path does not exist.
pub(super) fn absent() -> TextVersion {
    TextVersion {
        text: String::new(),
        exists: false,
        mode: "100644".into(),
    }
}

/// Read a blob using the actual tree entry and its stored file mode.
pub(super) fn tree(git: &Git, revision: &str, path: &str) -> Result<TextVersion, Failure> {
    let output = git.text(&["ls-tree", "-z", revision, "--", path])?;
    if output.is_empty() {
        return Ok(absent());
    }
    let metadata = output
        .split_once('\t')
        .ok_or_else(|| failure("Git 树条目无效"))?
        .0;
    let fields: Vec<_> = metadata.split_whitespace().collect();
    if fields.len() != 3 || fields[1] != "blob" {
        return Err(failure("此路径不是可显示的文本文件"));
    }
    version(
        git.run(&["cat-file", "blob", fields[2]], &[], None)?,
        fields[0],
    )
}

/// Unborn HEAD has an empty baseline.
pub(super) fn head(git: &Git, path: &str) -> Result<TextVersion, Failure> {
    match git.head()? {
        Some(oid) => tree(git, &oid, path),
        None => Ok(absent()),
    }
}

/// Index reads reject unmerged stages until the three-way resolver is used.
pub(super) fn index(git: &Git, path: &str) -> Result<TextVersion, Failure> {
    let output = git.text(&["ls-files", "--stage", "-z", "--", path])?;
    if output.is_empty() {
        return Ok(absent());
    }
    let metadata = output
        .split_once('\t')
        .ok_or_else(|| failure("Git 暂存条目无效"))?
        .0;
    let fields: Vec<_> = metadata.split_whitespace().collect();
    if fields.len() != 3 || fields[2] != "0" {
        return Err(failure("文件存在合并冲突，请使用三栏解决界面"));
    }
    version(
        git.run(&["cat-file", "blob", fields[1]], &[], None)?,
        fields[0],
    )
}

/// Snapshot the actual disk file, preserving a symlink's text instead of following it.
pub(super) fn worktree(git: &Git, path: &str) -> Result<TextVersion, Failure> {
    let full = checked_path(git, path)?;
    let metadata = match std::fs::symlink_metadata(&full) {
        Ok(value) => value,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(absent()),
        Err(error) => return Err(failure(error.to_string())),
    };
    if metadata.file_type().is_symlink() {
        return version(
            std::fs::read_link(&full)
                .map_err(|error| failure(error.to_string()))?
                .to_string_lossy()
                .as_bytes()
                .to_vec(),
            "120000",
        );
    }
    if !metadata.is_file() || metadata.len() > 60 * 1024 {
        return Err(failure("文件过大或不是普通文本文件，无法显示行差异"));
    }
    let mode = index(git, path)
        .map(|value| value.mode)
        .unwrap_or_else(|_| "100644".into());
    let bytes = std::fs::read(full).map_err(|error| failure(error.to_string()))?;
    // Apply the repository's clean filters and EOL policy, just as an ordinary Git diff does.
    let oid = String::from_utf8(git.run(
        &["hash-object", "-w", &format!("--path={path}"), "--stdin"],
        &bytes,
        None,
    )?)
    .map_err(|_| failure("工作区对象ID无效"))?;
    version(
        git.run(&["cat-file", "blob", oid.trim()], &[], None)?,
        &mode,
    )
}

/// Validate displayable text before feeding it into the native editing model.
pub(super) fn version(bytes: Vec<u8>, mode: &str) -> Result<TextVersion, Failure> {
    if bytes.len() > 60 * 1024 || bytes.contains(&0) {
        return Err(failure("二进制文件或文件过大，无法显示行差异"));
    }
    let text =
        String::from_utf8(bytes).map_err(|_| failure("文件不是 UTF-8 文本，无法显示行差异"))?;
    if text.lines().count() > 1500 {
        return Err(failure("文件行数过多，无法显示完整行差异"));
    }
    Ok(TextVersion {
        text,
        exists: true,
        mode: mode.into(),
    })
}

/// Selections expire if any relevant version changes, even when another view is active.
pub(super) fn fingerprint(git: &Git, path: &str) -> Result<String, Failure> {
    let mut hash = Sha256::new();
    let head = git.head()?;
    if let Some(head) = head {
        hash.update(git.run(&["ls-tree", "-z", &head, "--", path], &[], None)?);
    }
    hash.update([0]);
    hash.update(git.run(&["ls-files", "--stage", "-z", "--", path], &[], None)?);
    hash.update([0]);
    let full = checked_path(git, path)?;
    match std::fs::symlink_metadata(&full) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => hash.update(b"absent"),
        Err(error) => return Err(failure(error.to_string())),
        Ok(metadata) if metadata.file_type().is_symlink() => hash.update(
            std::fs::read_link(full)
                .map_err(|error| failure(error.to_string()))?
                .to_string_lossy()
                .as_bytes(),
        ),
        Ok(metadata) if metadata.is_file() => {
            use std::io::Read;
            let mut file = std::fs::File::open(full).map_err(|error| failure(error.to_string()))?;
            let mut block = [0u8; 65536];
            loop {
                let count = file
                    .read(&mut block)
                    .map_err(|error| failure(error.to_string()))?;
                if count == 0 {
                    break;
                }
                hash.update(&block[..count]);
            }
        }
        Ok(_) => hash.update(b"directory"),
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// Emit paired replacements and individually selectable pure additions/deletions.
pub(super) fn align(old: &str, new: &str) -> (Vec<DiffRow>, Vec<Change>) {
    let diff = TextDiff::from_lines(old, new);
    let mut rows = Vec::new();
    let mut changes = Vec::new();
    for operation in diff.ops() {
        let (tag, old_range, new_range) = operation.as_tag_tuple();
        let (old_start, old_len, new_start, new_len) = (
            old_range.start,
            old_range.len(),
            new_range.start,
            new_range.len(),
        );
        match tag {
            DiffTag::Equal => {
                for offset in 0..old_len {
                    rows.push(DiffRow {
                        old: Some(old_start + offset),
                        new: Some(new_start + offset),
                        kind: ChangeKind::Equal,
                        change: None,
                    });
                }
            }
            DiffTag::Replace => {
                let id = changes.len();
                changes.push(Change {
                    id,
                    old_start,
                    old_end: old_start + old_len,
                    new_start,
                    new_end: new_start + new_len,
                    kind: ChangeKind::Modification,
                });
                for offset in 0..old_len.max(new_len) {
                    rows.push(DiffRow {
                        old: (offset < old_len).then_some(old_start + offset),
                        new: (offset < new_len).then_some(new_start + offset),
                        kind: ChangeKind::Modification,
                        change: Some(id),
                    });
                }
            }
            DiffTag::Delete => {
                for offset in 0..old_len {
                    let id = changes.len();
                    changes.push(Change {
                        id,
                        old_start: old_start + offset,
                        old_end: old_start + offset + 1,
                        new_start,
                        new_end: new_start,
                        kind: ChangeKind::Deletion,
                    });
                    rows.push(DiffRow {
                        old: Some(old_start + offset),
                        new: None,
                        kind: ChangeKind::Deletion,
                        change: Some(id),
                    });
                }
            }
            DiffTag::Insert => {
                for offset in 0..new_len {
                    let id = changes.len();
                    changes.push(Change {
                        id,
                        old_start,
                        old_end: old_start,
                        new_start: new_start + offset,
                        new_end: new_start + offset + 1,
                        kind: ChangeKind::Addition,
                    });
                    rows.push(DiffRow {
                        old: None,
                        new: Some(new_start + offset),
                        kind: ChangeKind::Addition,
                        change: Some(id),
                    });
                }
            }
        }
    }
    (rows, changes)
}
