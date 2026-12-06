//! Reconcile branch history by object identity without rereading cached commit summaries.

use super::{Git, failure, history, parse_commits, single_revision};
use crate::protocol::{Failure, HISTORY_PAGE_SIZE, HistoryEntry, MAX_HISTORY_KNOWN, Reply};
use std::collections::BTreeSet;

/// Read a bounded authoritative page; at most one extra Git process supplies all cache misses.
pub(in crate::repository) fn switch(
    git: &Git,
    reference: &str,
    known: &[String],
) -> Result<Reply, Failure> {
    if known.len() > MAX_HISTORY_KNOWN
        || known.iter().any(|id| {
            !matches!(id.len(), 40 | 64) || !id.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    {
        return Err(failure("提交缓存标识无效或超出上限"));
    }
    if known.is_empty() {
        let Reply::History { commits, more } = history(git, reference, 0, HISTORY_PAGE_SIZE)?
        else {
            unreachable!()
        };
        let entries = commits
            .iter()
            .map(|commit| HistoryEntry {
                oid: commit.oid.clone(),
                references: commit.references.clone(),
                parents: commit.parents.clone(),
            })
            .collect();
        return Ok(Reply::HistoryDelta {
            entries,
            commits,
            more,
        });
    }
    let revision = single_revision(reference)?;
    let output = git.text(&[
        "log",
        "--topo-order",
        "-z",
        "--no-show-signature",
        "--format=%H%x00%D%x00%P",
        &format!("--max-count={}", HISTORY_PAGE_SIZE + 1),
        "--end-of-options",
        &revision,
        "--",
    ])?;
    let fields: Vec<_> = output.split('\0').collect();
    let mut entries = Vec::new();
    for row in fields.chunks(3) {
        if row == [""] {
            break;
        }
        if row.len() != 3 {
            return Err(failure("Git 提交顺序不完整"));
        }
        entries.push(HistoryEntry {
            oid: row[0].into(),
            references: row[1].into(),
            parents: row[2].split_whitespace().map(str::to_owned).collect(),
        });
    }
    let more = entries.len() > HISTORY_PAGE_SIZE;
    entries.truncate(HISTORY_PAGE_SIZE);
    let actual=git.commit_parents(&entries.iter().map(|entry|entry.oid.clone()).collect::<Vec<_>>())?;
    for entry in &mut entries {entry.parents=actual.get(&entry.oid).cloned().ok_or_else(||failure("提交缺少父关系"))?;}
    let known: BTreeSet<_> = known.iter().map(String::as_str).collect();
    let missing: Vec<_> = entries
        .iter()
        .filter(|entry| !known.contains(entry.oid.as_str()))
        .map(|entry| entry.oid.as_str())
        .collect();
    let mut commits = if missing.is_empty() {
        vec![]
    } else {
        // OIDs come from Git above: branch movement cannot redirect this second read.
        let mut args = vec![
            "log",
            "--no-walk=unsorted",
            "-z",
            "--no-show-signature",
            "--date=format-local:%Y-%m-%d %H:%M:%S",
            "--format=%H%x00%s%x00%x00%an%x00%cd%x00%D%x00%P",
            "--end-of-options",
        ];
        args.extend(missing);
        args.push("--");
        parse_commits(&git.history_text(&args)?)?
    };
    for commit in &mut commits {commit.parents=actual.get(&commit.oid).cloned().ok_or_else(||failure("提交缺少父关系"))?;}
    Ok(Reply::HistoryDelta {
        entries,
        commits,
        more,
    })
}
