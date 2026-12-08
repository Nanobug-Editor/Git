//! Text versions and line mappings; alignment never changes actual documents.

use super::{Git, failure, history};
use crate::protocol::{Change, CommitDetail, DiffRow, DiffSource, Failure, FileDiff, TextVersion};

use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

mod fingerprint;
pub(super) use fingerprint::{fingerprint, fingerprints};

/// Full-text comparisons remain bounded independently from their compact transport encoding.
const MAX_TEXT_BYTES: usize = 64 * 1024 * 1024;
/// Avoid pathological tiny-line inputs allocating unbounded alignment and selection metadata.
const MAX_TEXT_LINES: usize = 2_000_000;

/// Read the requested old/new pair and attach a freshness fingerprint for selections.
pub(super) fn read(git: &Git, source: DiffSource, path: &str) -> Result<FileDiff, Failure> {
    read_with_pair(git, source, path, None, None)
}

/// Reuse the immutable commit/parent already read for `detail`, avoiding another Git log process.
pub(super) fn read_detail(git: &Git, detail: &CommitDetail, path: &str) -> Result<FileDiff, Failure> {
    let source = DiffSource::History { commit: detail.commit.oid.clone(), parent: detail.parent };
    let baseline = if detail.commit.parents.is_empty() { None } else {
        Some(detail.commit.parents.get(detail.parent).ok_or_else(|| failure("所选父提交不存在"))?.clone())
    };
    let old_path=detail.files.iter().find(|file|file.path==path).and_then(|file|file.old_path.clone());
    read_with_pair(git, source, path, Some((detail.commit.oid.clone(), baseline)),old_path)
}

/// Build one comparison, optionally reusing a validated immutable history pair from the same request.
fn read_with_pair(git: &Git, source: DiffSource, path: &str, pair: Option<(String, Option<String>)>,mut old_path:Option<String>) -> Result<FileDiff, Failure> {
    checked_path(git, path)?;
    let (old, new, version) = match &source {
        DiffSource::Local{revision,historical_path} => {
            let previous=historical_path.as_deref().unwrap_or(path);checked_path(git,previous)?;
            old_path=historical_path.clone();(tree(git,&git.commit(revision)?,previous)?,worktree(git,path)?,fingerprint(git,path)?)
        },
        DiffSource::History { .. }|DiffSource::Trees{..} => {
            let (oid, baseline) = match pair {
                Some(pair) => pair,
                None => {let pair=match &source{
                    DiffSource::History{commit,parent}=>history::pair(git,commit,*parent)?,
                    DiffSource::Trees{base,tip}=>(git.commit(tip)?,Some(git.commit(base)?)),_=>unreachable!()};
                    old_path=history::previous_path(git,&pair.0,pair.1.as_deref(),path)?;pair},
            };
            let previous=old_path.as_deref().unwrap_or(path);
            checked_path(git,previous)?;
            let (old, new) = history_versions(git, &oid, baseline.as_deref(), path, previous)?;
            // Historical sources are immutable; pending work cannot invalidate their display.
            let mut hash = Sha256::new();
            hash.update(nanobug_comparison::ALGORITHM_ID.as_bytes());
            hash.update([0]);
            hash.update(oid.as_bytes());
            hash.update([0]);
            hash.update(baseline.as_deref().unwrap_or("").as_bytes());
            hash.update([0]);
            hash.update(path.as_bytes());
            hash.update([0]);hash.update(previous.as_bytes());
            (
                old,
                new,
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
    let (rows, changes) = if git.host_comparison||old.binary.is_some()||new.binary.is_some(){(vec![],vec![])}else{align(&old.text, &new.text)};
    Ok(FileDiff { change_runs:Vec::new(), comparison: None,
        old_path,
        path: path.into(),
        source,
        new,
        old,
        version,
        rows,
        changes,
    })
}

/// Immutable object reads may overlap; mutable index/worktree reads retain their existing order.
fn history_versions(git: &Git, oid: &str, baseline: Option<&str>, path: &str,previous_path:&str) -> Result<(TextVersion, TextVersion), Failure> {
    let Some(baseline) = baseline else { return Ok((absent(), tree(git, oid, path)?)); };
    std::thread::scope(|scope| {
        let previous = std::thread::Builder::new().name("git-previous-version".into())
            .spawn_scoped(scope, || tree(git, baseline, previous_path))
            .map_err(|error| failure(format!("无法读取历史文件版本: {error}")))?;
        let current = tree(git, oid, path);
        // Always join before propagating either error; preserve the previous-version error priority.
        let previous = previous.join().map_err(|_| failure("历史文件版本读取失败"))?;
        Ok((previous?, current?))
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
        binary:None,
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
    if fields.len()==3&&fields[0]=="160000"&&fields[1]=="commit" {
        return Ok(TextVersion{binary:Some(fields[2].as_bytes().to_vec()),text:String::new(),exists:true,mode:fields[0].into()});
    }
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
    if !metadata.is_file() {
        return Err(failure("此路径不是普通文本文件，无法显示行差异"));
    }
    if metadata.len() > MAX_TEXT_BYTES as u64 {
        return Err(failure("文件超过宿主完整差异预算（64 MiB）；未使用截断内容"));
    }
    let mode = index(git, path)
        .map(|value| value.mode)
        .unwrap_or_else(|_| "100644".into());
    let bytes = std::fs::read(full).map_err(|error| failure(error.to_string()))?;
    let args = ["hash-object", &format!("--path={path}"), "--stdin"];
    let expected = String::from_utf8(git.run(&args, &bytes, None)?)
        .map_err(|_| failure("工作区对象ID无效"))?;
    // Reusing an existing clean blob must stay read-only: hash-object -w freshens
    // loose objects and packs even when they are only reachable through alternates.
    let existing = git.run(&["cat-file", "--batch"], expected.as_bytes(), None)?;
    let missing = format!("{} missing\n", expected.trim());
    if existing != missing.as_bytes() {
        let header_end = existing.iter().position(|byte| *byte == b'\n')
            .ok_or_else(|| failure("Git 对象响应无效"))?;
        let header = std::str::from_utf8(&existing[..header_end]).map_err(|_| failure("Git 对象响应无效"))?;
        let fields: Vec<_> = header.split_whitespace().collect();
        let length = fields.get(2).and_then(|value| value.parse::<usize>().ok());
        if fields.first().copied()!=Some(expected.trim()) || fields.get(1) != Some(&"blob")
            || length.is_none() || length != existing.len().checked_sub(header_end + 2) {
            return Err(failure("Git 工作区对象不是完整 blob"));
        }
        return version(existing[header_end + 1..existing.len() - 1].to_vec(), &mode);
    }
    // Keep Git's clean filters/EOL policy, but never write preview blobs into the repository:
    // its watcher would invalidate this preview and repeatedly request the same diff.
    let objects = tempfile::tempdir().map_err(|error| failure(error.to_string()))?;
    let repository_objects = super::commit::git_path(git, "objects")?;
    let env = [
        ("GIT_OBJECT_DIRECTORY", objects.path().to_string_lossy().into_owned()),
        // Attributes and clean/process filters may read HEAD objects. C-style path quoting
        // also handles Windows path separators in Git's alternate directory list.
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", serde_json::to_string(&repository_objects.to_string_lossy())
            .map_err(|error| failure(error.to_string()))?),
    ];
    let oid = String::from_utf8(git.run_with_env(
        &["hash-object", "-w", &format!("--path={path}"), "--stdin"],
        &bytes,
        &env,
    )?)
    .map_err(|_| failure("工作区对象ID无效"))?;
    if oid.trim() != expected.trim() {
        return Err(failure("Git clean 过滤器对同一内容返回了不同结果，请检查过滤器配置"));
    }
    version(
        git.run_with_env(&["cat-file", "blob", oid.trim()], &[], &env)?,
        &mode,
    )
}

/// Validate displayable text before feeding it into the native editing model.
pub(super) fn version(bytes: Vec<u8>, mode: &str) -> Result<TextVersion, Failure> {
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(failure("文件超过宿主完整差异预算（64 MiB）；未使用截断内容"));
    }
    if bytes.contains(&0)||std::str::from_utf8(&bytes).is_err(){
        return Ok(TextVersion{binary:Some(bytes),text:String::new(),exists:true,mode:mode.into()});
    }
    let text = String::from_utf8(bytes).unwrap();
    if text.lines().count() > MAX_TEXT_LINES {
        return Err(failure("文件超过宿主完整差异预算（200 万行）；未使用截断内容"));
    }
    Ok(TextVersion {
        binary:None,
        text,
        exists: true,
        mode: mode.into(),
    })
}

/// Delegate preview and partial-commit line identities to the editor's shared comparison model.
pub(super) fn align(old: &str, new: &str) -> (Vec<DiffRow>, Vec<Change>) {
    nanobug_comparison::align(old, new)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ChangeKind;

    /// Complete files above the former preview limits must reach the comparison model.
    #[test]
    fn large_text_is_not_rejected_as_a_binary_preview() {
        let text = (0..20_000)
            .map(|line| format!("let value_{line} = {line}; // source\n"))
            .collect::<String>();
        assert!(text.len() > 60 * 1024);
        let result = version(text.as_bytes().to_vec(), "100644").expect("large UTF-8 file");
        assert_eq!(result.text, text);
    }

    /// Empty files, CRLF and missing terminal newlines must reconstruct exactly using selected changes.
    #[test]
    fn line_alignment_retains_exact_bytes_and_indivisible_replacements() {
        for (before, after) in [
            ("", "one\ntwo\n"),
            ("one\ntwo\n", ""),
            ("one\r\ntwo\r\n", "one\r\nchanged\r\n"),
            ("one\ntwo", "one\ntwo\n"),
            ("same\n", "same\n"),
            ("a\nb\nc\nd\n", "a\nx\ny\nz\nd\n"),
        ] {
            let (rows, changes) = align(before, after);
            let old_lines: Vec<_> = before.split_inclusive('\n').collect();
            let new_lines: Vec<_> = after.split_inclusive('\n').collect();
            assert_eq!(
                rows.iter().filter_map(|row| row.old).collect::<Vec<_>>(),
                (0..old_lines.len()).collect::<Vec<_>>()
            );
            assert_eq!(
                rows.iter().filter_map(|row| row.new).collect::<Vec<_>>(),
                (0..new_lines.len()).collect::<Vec<_>>()
            );
            let mut rebuilt = String::new();
            let mut previous = 0;
            for (id, change) in changes.iter().enumerate() {
                assert_eq!(change.id, id);
                rebuilt.push_str(&old_lines[previous..change.old_start].concat());
                rebuilt.push_str(&new_lines[change.new_start..change.new_end].concat());
                previous = change.old_end;
            }
            rebuilt.push_str(&old_lines[previous..].concat());
            assert_eq!(rebuilt, after);
            if before.starts_with("a\n") {
                assert_eq!(changes.len(), 1);
                assert_eq!(changes[0].kind, ChangeKind::Modification);
            }
        }
    }

    /// Repetitive large inputs exercise Histogram's optimized Myers fallback without discarding rows.
    #[test]
    fn repetitive_large_alignment_is_complete() {
        let before = (0..40_000)
            .map(|line| format!("value {}\n", line % 97))
            .collect::<String>();
        let after = (0..40_000)
            .map(|line| format!("value {}\n", (line + 29) % 97))
            .collect::<String>();
        let started = std::time::Instant::now();
        let (rows, changes) = align(&before, &after);
        eprintln!("gix repetitive 40000+40000 lines: {:?}", started.elapsed());
        assert_eq!(rows.iter().filter(|row| row.old.is_some()).count(), 40_000);
        assert_eq!(rows.iter().filter(|row| row.new.is_some()).count(), 40_000);
        assert!(!changes.is_empty());
    }
}
