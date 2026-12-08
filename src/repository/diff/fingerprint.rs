//! Freshness identities share bounded Git metadata queries without weakening write checks.

use super::{Digest, Failure, Git, Sha256, checked_path, failure};
use std::collections::{BTreeMap, BTreeSet};

/// Bound Windows command-line size and each metadata response independently of repository size.
const BATCH_PATHS: usize = 256;
// Leave room below Windows' 32K UTF-16 command limit for Git, its arguments and path quoting.
const BATCH_BYTES: usize = 24 * 1024;

/// Read one `path` afresh for a guarded write or individual comparison in `git`.
pub(in crate::repository) fn fingerprint(git: &Git, path: &str) -> Result<String, Failure> {
    let head = git.head()?;
    let tree = head
        .map(|head| git.run(&["ls-tree", "-z", &head, "--", path], &[], None))
        .transpose()?
        .unwrap_or_default();
    let index = git.run(&["ls-files", "--stage", "-z", "--", path], &[], None)?;
    combine(git, path, &tree, &index)
}

/// Fingerprint all distinct pending `paths`, preserving the scalar HEAD/index/worktree encoding.
/// Metadata is captured once per bounded batch; write-time checks still reread each selected path.
pub(in crate::repository) fn fingerprints<'a>(
    git: &Git,
    paths: impl IntoIterator<Item = &'a str>,
) -> Result<BTreeMap<String, String>, Failure> {
    let mut result = BTreeMap::new();
    let mut ordinary = Vec::new();
    let paths = paths.into_iter().collect::<BTreeSet<_>>();
    let mut ancestors = BTreeSet::new();
    for path in &paths {
        for (offset, _) in path.match_indices('/') {
            ancestors.insert(&path[..offset]);
        }
    }
    for path in paths {
        // Preserve existing pathspec/directory semantics for unusual names rather than guessing
        // how records from several matches belonged to one scalar query. Querying both a tree
        // and its child also changes ls-tree traversal, even when the disk tree became a file.
        if path.contains(['*', '?', '[', ':'])
            || ancestors.contains(path)
            || checked_path(git, path)?.is_dir()
        {
            result.insert(path.to_owned(), fingerprint(git, path)?);
        } else {
            ordinary.push(path);
        }
    }
    if ordinary.is_empty() {
        return Ok(result);
    }
    let head = git.head()?;
    let mut offset = 0;
    while offset < ordinary.len() {
        let mut end = offset;
        let mut bytes = 0;
        while end < ordinary.len() && end - offset < BATCH_PATHS {
            let next = ordinary[end].len() + 3;
            if end > offset && bytes + next > BATCH_BYTES {
                break;
            }
            bytes += next;
            end += 1;
        }
        let paths = &ordinary[offset..end];
        let tree = if let Some(head) = &head {
            records(git, &["ls-tree", "-z", head, "--"], paths)?
        } else {
            BTreeMap::new()
        };
        let index = records(git, &["ls-files", "--stage", "-z", "--"], paths)?;
        for path in paths {
            // Deleted/replaced disk directories can still match descendants in HEAD or index.
            // Keep those complete scalar records, including when no child was requested.
            if has_descendant(&tree, path) || has_descendant(&index, path) {
                result.insert((*path).to_owned(), fingerprint(git, path)?);
                continue;
            }
            result.insert(
                (*path).to_owned(),
                combine(
                    git,
                    path,
                    tree.get(*path).map_or(&[], Vec::as_slice),
                    index.get(*path).map_or(&[], Vec::as_slice),
                )?,
            );
        }
        offset = end;
    }
    Ok(result)
}

/// Detect pathspec directory matches that cannot be represented by an exact record lookup.
fn has_descendant(records: &BTreeMap<String, Vec<u8>>, path: &str) -> bool {
    let prefix = format!("{path}/");
    records
        .range(prefix.clone()..)
        .next()
        .is_some_and(|(record, _)| record.starts_with(&prefix))
}

/// Group complete NUL-terminated Git `prefix` records by their exact UTF-8 path in `paths`.
fn records(
    git: &Git,
    prefix: &[&str],
    paths: &[&str],
) -> Result<BTreeMap<String, Vec<u8>>, Failure> {
    let args: Vec<_> = prefix.iter().chain(paths).copied().collect();
    let data = git.run(&args, &[], None)?;
    let mut grouped = BTreeMap::<String, Vec<u8>>::new();
    for row in data.split(|byte| *byte == 0).filter(|row| !row.is_empty()) {
        let separator = row
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(|| failure("Git 文件版本记录缺少路径"))?;
        let path = std::str::from_utf8(&row[separator + 1..])
            .map_err(|_| failure("Git 文件版本路径不是 UTF-8"))?;
        let entry = grouped.entry(path.to_owned()).or_default();
        entry.extend_from_slice(row);
        entry.push(0);
    }
    Ok(grouped)
}

/// Hash `tree` and `index` records followed by the current on-disk contents for `path` in `git`.
fn combine(git: &Git, path: &str, tree: &[u8], index: &[u8]) -> Result<String, Failure> {
    let mut hash = Sha256::new();
    // A new comparison algorithm invalidates retained line selections as well as source changes.
    hash.update(nanobug_comparison::ALGORITHM_ID.as_bytes());
    hash.update([0]);
    hash.update(tree);
    hash.update([0]);
    hash.update(index);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path, process::Command};

    /// Execute independent fixture setup; failures include only the local Git error.
    fn setup(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Initialize a disposable repository and resolve its real Git executable.
    fn repository() -> (tempfile::TempDir, Git) {
        let temp = tempfile::tempdir().unwrap();
        setup(temp.path(), &["init", "-b", "main"]);
        setup(temp.path(), &["config", "user.name", "Version Test"]);
        setup(
            temp.path(),
            &["config", "user.email", "version@example.invalid"],
        );
        let executable = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|path| path.join(if cfg!(windows) { "git.exe" } else { "git" }))
            .find(|path| path.is_file())
            .unwrap();
        let git = Git::new(temp.path(), &executable.to_string_lossy()).unwrap();
        (temp, git)
    }

    /// Batched metadata must preserve scalar versions across HEAD, index, disk and odd paths.
    #[test]
    fn batched_versions_match_scalar_and_detect_every_changed_layer() {
        let (temp, git) = repository();
        let root = temp.path();
        fs::create_dir(root.join("nested")).unwrap();
        let paths = [
            "nested/中文 name.txt",
            "[literal].txt",
            "deleted.txt",
            "staged.txt",
            "new.bin",
        ];
        for path in &paths[..4] {
            fs::write(root.join(path), "base\n").unwrap();
        }
        setup(root, &["add", "."]);
        setup(root, &["commit", "-m", "base"]);
        fs::write(root.join("staged.txt"), "index\n").unwrap();
        setup(root, &["add", "staged.txt"]);
        fs::write(root.join("staged.txt"), "worktree\n").unwrap();
        fs::write(root.join("new.bin"), b"new\0binary").unwrap();
        fs::remove_file(root.join("deleted.txt")).unwrap();
        let versions = fingerprints(&git, paths).unwrap();
        for path in paths {
            assert_eq!(versions[path], fingerprint(&git, path).unwrap(), "{path}");
        }

        fs::write(root.join("new.bin"), b"changed\0binary").unwrap();
        assert_ne!(
            versions["new.bin"],
            fingerprints(&git, ["new.bin"]).unwrap()["new.bin"]
        );
        setup(root, &["add", "staged.txt"]);
        assert_ne!(
            versions["staged.txt"],
            fingerprints(&git, ["staged.txt"]).unwrap()["staged.txt"]
        );
        // Committing changes HEAD while leaving this path's index and disk bytes intact.
        let head_before = fingerprint(&git, "staged.txt").unwrap();
        setup(root, &["commit", "-m", "index version"]);
        assert_ne!(
            head_before,
            fingerprints(&git, ["staged.txt"]).unwrap()["staged.txt"]
        );
    }

    /// An unborn HEAD and duplicate staged/unstaged references retain their existing identities.
    #[test]
    fn unborn_and_duplicate_paths_match_scalar() {
        let (temp, git) = repository();
        fs::write(temp.path().join("staged.txt"), "index\n").unwrap();
        setup(temp.path(), &["add", "staged.txt"]);
        fs::write(temp.path().join("staged.txt"), "disk\n").unwrap();
        fs::write(temp.path().join("other.txt"), "other\n").unwrap();
        let versions = fingerprints(&git, ["staged.txt", "other.txt", "staged.txt"]).unwrap();
        assert_eq!(versions.len(), 2);
        for path in ["staged.txt", "other.txt"] {
            assert_eq!(versions[path], fingerprint(&git, path).unwrap());
        }
    }

    /// A larger bounded batch reduces process startup without changing versions across its boundary.
    #[test]
    fn metadata_batches_cross_the_boundary_without_per_file_processes() {
        let (temp, git) = repository();
        fs::write(temp.path().join("base.txt"), "base\n").unwrap();
        setup(temp.path(), &["add", "."]);
        setup(temp.path(), &["commit", "-m", "base"]);
        let paths: Vec<_> = (0..257).map(|index| format!("file-{index:04}.txt")).collect();
        for path in &paths { fs::write(temp.path().join(path), "new\n").unwrap(); }
        let before = git.command_count();
        let versions = fingerprints(&git, paths.iter().map(String::as_str)).unwrap();
        assert_eq!(git.command_count() - before, 5, "HEAD plus two metadata pairs");
        assert_eq!(versions.len(), paths.len());
        for index in [0, 255, 256] { assert_eq!(versions[&paths[index]], fingerprint(&git, &paths[index]).unwrap()); }
    }

    /// A file replacing a tracked directory still fingerprints all scalar pathspec records.
    #[test]
    fn replaced_directory_preserves_scalar_tree_and_index_records() {
        let (temp, git) = repository();
        let root = temp.path();
        fs::create_dir(root.join("node")).unwrap();
        fs::write(root.join("node/child.txt"), "tracked\n").unwrap();
        setup(root, &["add", "."]);
        setup(root, &["commit", "-m", "tracked directory"]);
        fs::remove_file(root.join("node/child.txt")).unwrap();
        fs::remove_dir(root.join("node")).unwrap();
        fs::write(root.join("node"), "replacement\n").unwrap();
        for paths in [vec!["node"], vec!["node", "node/child.txt"]] {
            let versions = fingerprints(&git, paths.iter().copied()).unwrap();
            for path in paths {
                assert_eq!(versions[path], fingerprint(&git, path).unwrap(), "{path}");
                crate::repository::pending::check(&git, path, &versions[path]).unwrap();
            }
        }
    }
}
