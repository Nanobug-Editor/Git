//! Assign stable commit lanes before the host paints graph rows in the native history list.

use crate::protocol::Commit;
use nanobug_plugin_sdk::panel::{GraphEdge, GraphRow};

/// SDK graph rows cannot describe more than this many simultaneous branches.
const MAX_LANES: usize = 64;
/// Branch colors index the host's theme-aware palette.
const COLORS: u8 = 8;

/// The complete graph must be omitted when its topology exceeds the SDK's lane budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GraphOverflow;

impl std::fmt::Display for GraphOverflow {
    /// Describe why callers should retain the history table without a misleading partial graph.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("提交拓扑超过 64 条并行分支，已隐藏拓扑图")
    }
}

/// A live edge owns its ancestor ID so the frontier survives after a page has been published.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct Lane {
    /// Next ancestor that will consume this lane, even if it is beyond the loaded page.
    target: String,
    /// Palette index kept unchanged until this lane merges into an existing one.
    color: u8,
}

/// Build one graph row per topologically ordered `commits`, retaining off-page parent edges.
/// A complete one-shot graph shares a width; incrementally published rows retain their own bounds.
/// Return `GraphOverflow` instead of combining unrelated lanes when the full topology cannot fit.
pub(super) fn rows(commits: &[Commit]) -> Result<Vec<GraphRow>, GraphOverflow> {
    Builder::default().append(commits)
}

/// Only live ancestor lanes and palette state are needed to extend a previously computed graph.
#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
pub(super) struct Builder {
    /// Live off-page parent edges, in their current left-to-right order.
    active: Vec<Lane>,
    /// Next palette candidate, including colors already consumed on prior pages.
    next_color: u8,
    /// Largest lane bound observed before the next append.
    width: usize,
}

impl Builder {
    /// Fixed ancestor identities still outside the loaded window, in bottom-boundary lane order.
    pub(super) fn targets(&self)->Vec<String>{self.active.iter().map(|lane|lane.target.clone()).collect()}
    /// Reject corrupt persisted palette or lane bounds before they can index the palette array.
    pub(super) fn valid(&self) -> bool {
        self.next_color < COLORS
            && self.width <= MAX_LANES
            && self.active.len() <= MAX_LANES
            && self
                .active
                .iter()
                .all(|lane| lane.color < COLORS && !lane.target.is_empty())
    }

    /// Append the next immutable-tip page without revisiting any previously computed commit.
    pub(super) fn append(&mut self, commits: &[Commit]) -> Result<Vec<GraphRow>, GraphOverflow> {
        let mut active = self.active.clone();
        let mut result = Vec::with_capacity(commits.len());
        let mut next_color = self.next_color;
        let mut width = self.width.max(1);

        for commit in commits {
            let existing = active.iter().position(|lane| lane.target == commit.oid);
            let node = existing.unwrap_or(active.len());
            if node >= MAX_LANES {
                return Err(GraphOverflow);
            }
            let color = existing
                .map(|index| active[index].color)
                .unwrap_or_else(|| allocate_color(&mut next_color, &active, &[], None));
            let incoming = active
                .iter()
                .enumerate()
                .map(|(index, lane)| GraphEdge {
                    from: index,
                    to: index,
                    color: lane.color,
                })
                .collect();

            let mut after = active.clone();
            if let Some(index) = existing {
                after.remove(index);
            }
            // Ordered parents keep the first-parent line at this node whenever it is not already live.
            // New secondary lanes are inserted beside it; outgoing edges connect any shifted survivors.
            let mut insertion = node.min(after.len());
            let mut parents = Vec::<&str>::new();
            for parent in &commit.parents {
                if parents.contains(&parent.as_str()) {
                    continue;
                }
                if !after.iter().any(|lane| lane.target == *parent) {
                    if after.len() == MAX_LANES {
                        return Err(GraphOverflow);
                    }
                    let parent_color = if parents.is_empty() {
                        color
                    } else {
                        allocate_color(&mut next_color, &active, &after, Some(color))
                    };
                    after.insert(
                        insertion,
                        Lane {
                            target: parent.clone(),
                            color: parent_color,
                        },
                    );
                    insertion += 1;
                }
                parents.push(parent);
            }

            let mut outgoing = Vec::with_capacity(active.len().saturating_sub(1) + parents.len());
            for (index, lane) in active.iter().enumerate() {
                if Some(index) != existing {
                    let to = after
                        .iter()
                        .position(|after| after.target == lane.target)
                        .expect("unconsumed ancestor remains live");
                    outgoing.push(GraphEdge {
                        from: index,
                        to,
                        color: lane.color,
                    });
                }
            }
            for parent in parents {
                let to = after
                    .iter()
                    .position(|lane| lane.target == parent)
                    .expect("every parent has one live lane");
                outgoing.push(GraphEdge {
                    from: node,
                    to,
                    color: after[to].color,
                });
            }
            width = width.max(active.len()).max(after.len()).max(node + 1);
            result.push(GraphRow {
                cuts:vec![],reserved_lanes:0,
                omitted: false, shallow:false,
                lanes: 1,
                node,
                color,
                incoming,
                outgoing,
            });
            active = after;
        }

        for row in &mut result {
            row.lanes = width;
        }
        self.active = active;
        self.next_color = next_color;
        self.width = width;
        Ok(result)
    }
}

/// Select a palette entry for a new line, avoiding colors live `before`, `after`, or at `node`.
/// `next` rotates reused colors once all eight entries are occupied, without recoloring survivors.
fn allocate_color(next: &mut u8, before: &[Lane], after: &[Lane], node: Option<u8>) -> u8 {
    let mut occupied = [false; COLORS as usize];
    for lane in before.iter().chain(after) {
        occupied[lane.color as usize] = true;
    }
    if let Some(node) = node {
        occupied[node as usize] = true;
    }
    let color = (0..COLORS)
        .map(|offset| (*next + offset) % COLORS)
        .find(|color| !occupied[*color as usize])
        .unwrap_or(*next);
    *next = (color + 1) % COLORS;
    color
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Produce only the object identity and ordered parents consumed by the lane algorithm.
    fn commit(id: &str, parents: &[&str]) -> Commit {
        Commit {
            oid: id.into(),
            subject: id.into(),
            message: String::new(),
            author: String::new(),
            time: String::new(),
            references: String::new(),
            parents: parents.iter().map(|parent| (*parent).into()).collect(),
        }
    }

    /// Turn edges into comparable lane/color triples without adding traits to the SDK.
    fn edges(edges: &[GraphEdge]) -> Vec<(usize, usize, u8)> {
        edges
            .iter()
            .map(|edge| (edge.from, edge.to, edge.color))
            .collect()
    }

    /// Verify SDK bounds and every continuous lane/color at boundaries between adjacent rows.
    fn assert_continuous(rows: &[GraphRow]) {
        let Some(first) = rows.first() else {
            return;
        };
        for row in rows {
            assert_eq!(row.lanes, first.lanes);
            assert!((1..=MAX_LANES).contains(&row.lanes));
            assert!(row.node < row.lanes);
            assert!(row.color < COLORS);
            for half in [&row.incoming, &row.outgoing] {
                assert!(half.len() <= 128);
                for edge in half {
                    assert!(edge.from < row.lanes && edge.to < row.lanes && edge.color < COLORS);
                }
            }
        }
        for pair in rows.windows(2) {
            let bottom: BTreeSet<_> = pair[0]
                .outgoing
                .iter()
                .map(|edge| (edge.to, edge.color))
                .collect();
            let top: BTreeSet<_> = pair[1]
                .incoming
                .iter()
                .map(|edge| (edge.from, edge.color))
                .collect();
            assert_eq!(bottom, top);
        }
    }

    /// Follow node edges through later rows and verify that each reaches its real loaded parent.
    fn assert_loaded_parents(commits: &[Commit], graph: &[GraphRow]) {
        for (index, row) in graph.iter().enumerate() {
            let mut reached = BTreeSet::new();
            for edge in row.outgoing.iter().filter(|edge| edge.from == row.node) {
                let mut lane = edge.to;
                for next in index + 1..graph.len() {
                    let middle = graph[next]
                        .incoming
                        .iter()
                        .find(|edge| edge.from == lane)
                        .expect("a pending parent edge continues into the next row")
                        .to;
                    if middle == graph[next].node {
                        reached.insert(commits[next].oid.as_str());
                        break;
                    }
                    lane = graph[next]
                        .outgoing
                        .iter()
                        .find(|edge| edge.from == middle)
                        .expect("a pass-through lane continues until its parent")
                        .to;
                }
            }
            let expected: BTreeSet<_> = commits[index]
                .parents
                .iter()
                .map(String::as_str)
                .filter(|parent| {
                    commits[index + 1..]
                        .iter()
                        .any(|commit| commit.oid == *parent)
                })
                .collect();
            assert_eq!(
                reached, expected,
                "wrong parent targets for {}",
                commits[index].oid
            );
        }
    }

    #[test]
    fn linear_history_roots_and_unloaded_parents_keep_real_endpoints() {
        assert!(rows(&[]).unwrap().is_empty());
        let commits = [commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])];
        let graph = rows(&commits).unwrap();
        assert!(graph[0].incoming.is_empty());
        assert_eq!(edges(&graph[0].outgoing), [(0, 0, 0)]);
        assert_eq!(edges(&graph[1].incoming), [(0, 0, 0)]);
        assert_eq!(edges(&graph[1].outgoing), [(0, 0, 0)]);
        assert!(graph[2].outgoing.is_empty());
        assert!(
            graph
                .iter()
                .all(|row| row.node == 0 && row.lanes == 1 && row.color == 0)
        );
        let page = rows(&commits[..2]).unwrap();
        assert_eq!(
            edges(&page[1].outgoing),
            [(0, 0, 0)],
            "off-page parent is not a root"
        );
        assert_continuous(&graph);
        assert_loaded_parents(&commits, &graph);
    }

    #[test]
    fn diamond_preserves_first_parent_color_and_joins_the_shared_ancestor() {
        let graph = rows(&[
            commit("m", &["l", "r"]),
            commit("l", &["a"]),
            commit("r", &["a"]),
            commit("a", &[]),
        ])
        .unwrap();
        assert_eq!(
            graph.iter().map(|row| row.node).collect::<Vec<_>>(),
            [0, 0, 1, 0]
        );
        assert_eq!(
            graph.iter().map(|row| row.color).collect::<Vec<_>>(),
            [0, 0, 1, 0]
        );
        assert_eq!(edges(&graph[0].outgoing), [(0, 0, 0), (0, 1, 1)]);
        assert_eq!(edges(&graph[2].outgoing), [(0, 0, 0), (1, 0, 0)]);
        assert!(graph[3].outgoing.is_empty());
        assert_continuous(&graph);
    }

    #[test]
    fn octopus_releases_lanes_without_breaking_surviving_branches() {
        let graph = rows(&[
            commit("m", &["a", "b", "c"]),
            commit("a", &["r"]),
            commit("b", &["r"]),
            commit("c", &["r"]),
            commit("r", &[]),
        ])
        .unwrap();
        assert_eq!(graph[0].lanes, 3);
        assert_eq!(graph[0].outgoing.len(), 3);
        assert_eq!(
            graph.iter().map(|row| row.node).collect::<Vec<_>>(),
            [0, 0, 1, 1, 0]
        );
        assert!(
            graph[2]
                .outgoing
                .iter()
                .any(|edge| edge.from == 2 && edge.to == 1 && edge.color == 2)
        );
        assert_eq!(
            graph[3].incoming.len(),
            2,
            "merged branch no longer reserves a lane"
        );
        assert_continuous(&graph);
    }

    #[test]
    fn existing_parents_duplicate_links_and_multiple_roots_do_not_create_false_lanes() {
        let graph = rows(&[
            commit("m", &["a", "b", "b"]),
            commit("b", &["r"]),
            commit("a", &["r", "r"]),
            commit("r", &[]),
            commit("other-root", &[]),
        ])
        .unwrap();
        assert_eq!(graph[0].outgoing.len(), 2);
        assert_eq!(graph[0].lanes, 2);
        assert_eq!(
            graph[2].outgoing.len(),
            2,
            "one pass-through plus one actual parent edge"
        );
        assert_eq!(
            graph[3].color, graph[1].color,
            "already-live ancestor retains its color"
        );
        assert!(graph[3].outgoing.is_empty());
        assert!(graph[4].incoming.is_empty() && graph[4].outgoing.is_empty());
        assert_continuous(&graph);
    }

    #[test]
    fn every_appended_page_preserves_all_preceding_coordinates_and_edges() {
        let commits = [
            commit("tip", &["m"]),
            commit("m", &["a", "b"]),
            commit("b", &["r", "c"]),
            commit("c", &["r"]),
            commit("a", &["r"]),
            commit("r", &[]),
        ];
        let full = rows(&commits).unwrap();
        let mut incremental = Builder::default();
        for count in 1..=commits.len() {
            let page = rows(&commits[..count]).unwrap();
            assert_continuous(&page);
            for (before, after) in page.iter().zip(&full) {
                assert_eq!(before.node, after.node);
                assert_eq!(before.color, after.color);
                assert_eq!(edges(&before.incoming), edges(&after.incoming));
                assert_eq!(edges(&before.outgoing), edges(&after.outgoing));
                assert!(before.lanes <= after.lanes);
            }
            let next = incremental.append(&commits[count - 1..count]).unwrap();
            assert_eq!(next[0].node, full[count - 1].node);
            assert_eq!(next[0].color, full[count - 1].color);
            assert_eq!(edges(&next[0].incoming), edges(&full[count - 1].incoming));
            assert_eq!(edges(&next[0].outgoing), edges(&full[count - 1].outgoing));
            // A cold module continues the exact palette and frontier instead of rebuilding history.
            incremental =
                serde_json::from_str(&serde_json::to_string(&incremental).unwrap()).unwrap();
            assert!(incremental.valid());
        }
        assert_continuous(&full);
        assert_loaded_parents(&commits, &full);
    }

    #[test]
    fn sixty_four_lanes_fit_but_overflow_never_combines_unrelated_parents() {
        let ids: Vec<_> = (0..65).map(|index| format!("p{index}")).collect();
        let parents: Vec<_> = ids.iter().map(String::as_str).collect();
        let graph = rows(&[commit("m", &parents[..64])]).unwrap();
        assert_eq!(graph[0].lanes, 64);
        assert_eq!(graph[0].outgoing.len(), 64);
        assert_continuous(&graph);
        assert!(matches!(rows(&[commit("m", &parents)]), Err(GraphOverflow)));
    }

    #[test]
    fn ten_thousand_commit_merges_have_bounded_linear_output() {
        let mut commits = Vec::with_capacity(10_000);
        for index in 0..2_500 {
            let root = format!("m{}", index + 1);
            let left = format!("l{index}");
            let right = format!("r{index}");
            let base = format!("b{index}");
            commits.push(commit(&format!("m{index}"), &[&left, &right]));
            commits.push(commit(&left, &[&base]));
            commits.push(commit(&right, &[&base]));
            commits.push(commit(&base, &[&root]));
        }
        let start = std::time::Instant::now();
        let graph = rows(&commits).unwrap();
        eprintln!("10,000 commit topology rows: {:?}", start.elapsed());
        assert_eq!(graph.len(), 10_000);
        assert_eq!(graph[0].lanes, 2);
        assert!(
            graph
                .iter()
                .all(|row| row.incoming.len() <= 2 && row.outgoing.len() <= 2)
        );
        assert!(!graph.last().unwrap().outgoing.is_empty());
        assert_continuous(&graph);
    }
}
