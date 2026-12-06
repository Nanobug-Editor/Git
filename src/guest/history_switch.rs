//! Bounded commit reuse and atomic branch-history replacement, independent of navigation frames.

use super::*;
use std::collections::VecDeque;

/// Recent summaries are shared across references; large histories remain in the active list only.
#[derive(Default)]
pub(super) struct Cache {
    /// Owned summaries keyed by full OID; decorations are replaced from each authoritative read.
    commits: BTreeMap<String, Commit>,
    /// Oldest-to-newest data-use order for eviction and bounded request selection.
    order: VecDeque<String>,
    /// Conservative current allocation estimate, including entry overhead.
    bytes: usize,
}

/// Bound auxiliary reuse memory even when a commit has an unusually long subject.
const CACHE_BYTES: usize = 2 * 1024 * 1024;

impl Cache {
    /// Remember only on data callbacks; selection/scrolling never copies commit metadata.
    pub(super) fn remember(&mut self, commit: &Commit) {
        let size = summary_bytes(commit);
        if size > CACHE_BYTES {
            return;
        }
        if let Some(old) = self.commits.remove(&commit.oid) {
            self.bytes -= summary_bytes(&old);
            self.order.retain(|id| id != &commit.oid);
        }
        while self.bytes + size > CACHE_BYTES || self.commits.len() >= MAX_HISTORY_KNOWN {
            let Some(id) = self.order.pop_front() else {
                break;
            };
            if let Some(old) = self.commits.remove(&id) {
                self.bytes -= summary_bytes(&old);
            }
        }
        self.bytes += size;
        self.order.push_back(commit.oid.clone());
        self.commits.insert(commit.oid.clone(), commit.clone());
    }
}

/// Include owned strings and conservative entry/container overhead in the cache budget.
fn summary_bytes(commit: &Commit) -> usize {
    384 + commit.oid.len()
        + commit.subject.len()
        + commit.message.len()
        + commit.author.len()
        + commit.time.len()
        + commit.references.len()
        + commit.parents.iter().map(|id| id.len() + 24).sum::<usize>()
}

impl State {
    /// Advertise only reusable records, with fixed cost regardless of the number of loaded pages.
    pub(super) fn history_switch_operation(&self) -> Value {
        let mut seen = BTreeSet::new();
        let known: Vec<_> = self
            .history
            .iter()
            .take(HISTORY_PAGE_SIZE)
            .map(|commit| &commit.oid)
            .chain(self.history_cache.order.iter().rev())
            .filter(|id| seen.insert((*id).clone()))
            .take(MAX_HISTORY_KNOWN)
            .cloned()
            .collect();
        json!({"kind":"history_delta","reference":self.history_ref,"known":known})
    }

    /// Resolve every entry before changing visible data; incomplete replies keep the old view.
    pub(super) fn receive_history_delta(
        &mut self,
        entries: Vec<HistoryEntry>,
        commits: Vec<Commit>,
        more: bool,
    ) {
        let mut missing: BTreeMap<_, _> = commits
            .into_iter()
            .map(|commit| (commit.oid.clone(), commit))
            .collect();
        let mut seen = BTreeSet::new();
        let mut resolved = Vec::with_capacity(entries.len().min(HISTORY_PAGE_SIZE));
        if entries.len() > HISTORY_PAGE_SIZE {
            self.message = "提交历史增量超出单页上限，已保留原列表。".into();
            return;
        }
        for entry in entries {
            if !seen.insert(entry.oid.clone()) {
                self.message = "提交历史增量包含重复记录，已保留原列表。".into();
                return;
            }
            let cached = || {
                self.history_position(&entry.oid)
                    .map(|index| &self.history[index])
                    .or_else(|| self.history_cache.commits.get(&entry.oid))
                    .cloned()
            };
            let Some(mut commit) = missing.remove(&entry.oid).or_else(cached) else {
                self.message = "提交历史增量不完整，已保留原列表；请重新进入分支。".into();
                return;
            };
            commit.references = entry.references;
            commit.parents = entry.parents;
            resolved.push(commit);
        }
        self.park_range();
        self.history_offset=0;
        // Matching first-page topology still belongs to the same immutable pagination tip.
        let same_prefix = !resolved.is_empty()
            && resolved.len() <= self.history.len()
            && resolved
                .iter()
                .zip(&self.history)
                .all(|(new, old)| new.oid == old.oid && new.parents == old.parents)
            && (more || resolved.len() == self.history.len());
        if same_prefix {
            let changed = resolved.iter().zip(&self.history).any(|(new, old)| {
                new.references != old.references
                    || new.subject != old.subject
                    || new.author != old.author
                    || new.time != old.time
            });
            if changed {
                for (old, new) in self.history.iter_mut().zip(&resolved) {
                    *old = new.clone();
                }
                self.history_revision += 1;
                self.history_append = None;
                self.history_checkpoint_len = 0;
                self.history_cache_full = false;
            }
            for commit in &resolved {
                self.history_cache.remember(commit);
            }
            self.history_switch = None;
        } else {
            // Keep the old first page useful for a quick return even after deep pagination.
            for commit in self.history.iter().take(HISTORY_PAGE_SIZE) {
                self.history_cache.remember(commit);
            }
            self.receive_history(&json!({"skip":0}), resolved, more);
            if self
                .selected
                .get("history")
                .is_none_or(|id| self.history_position(id).is_none())
            {
                if let Some(first) = self.history.first() {
                    self.selected.insert("history".into(), first.oid.clone());
                } else {
                    self.selected.remove("history");
                }
            }
        }
    }

    /// Failed reads cannot relabel retained rows or leave pagination permanently suspended.
    pub(super) fn cancel_history_switch(&mut self) {
        if let Some(displayed) = self.history_switch.take() {
            self.history_ref = displayed;
        }
    }
}
