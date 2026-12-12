//! Pure graph algorithms from `server/graphStore.ts`: entity anchors, bridge closure, subgraph
//! projection and summary composition. They take the node and edge lists explicitly, so the
//! benchmark can call them on any graph, as the TS does.

use std::sync::OnceLock;

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde::Serialize;

use crate::jsstr::{is_js_space, js_len, js_lower, js_trim, split_on_non};
use crate::types::{MemoryEdge, MemoryNode, MemoryNodeKind};

/// Pseudo-key recorded in a revision's touchedKeys when the commit rewrote the sub-topic summary.
pub const SUMMARY_KEY: &str = "__summary__";

/// Hub nodes (workspace roots) are excluded from retrieval and bridge search: ids ending `_0`.
pub fn is_hub_node_id(id: &str) -> bool {
    id.ends_with("_0")
}

/// Port of `composeSummary`: appends `note` to `existing`, dropping the oldest sentences while the
/// result is longer than `max_chars` UTF-16 units.
pub fn compose_summary(existing: &str, note: &str, max_chars: usize) -> String {
    let joined = format!("{} {}", js_trim(existing), js_trim(note));
    let mut sentences: Vec<String> = split_sentences(&joined)
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    while sentences.len() > 1 && js_len(&sentences.join(" ")) > max_chars {
        sentences.remove(0);
    }
    sentences.join(" ")
}

/// `text.split(/(?<=[.!?])\s+/)` without a regex engine (the `regex` crate has no lookbehind).
fn split_sentences(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if is_js_space(c) {
            let start = i;
            while i < chars.len() && is_js_space(chars[i]) {
                i += 1;
            }
            let split_here = start > 0 && matches!(chars[start - 1], '.' | '!' | '?');
            if split_here {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.extend(chars[start..i].iter());
            }
            continue;
        }
        cur.push(c);
        i += 1;
    }
    out.push(cur);
    out
}

fn primary_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?-u:\b)([A-Z]{2,}-[0-9]+)(?-u:\b)").expect("valid regex"))
}

fn code_match_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?-u:\b)([0-9]+ms|[0-9]+%|p99|p95|mTLS|gRPC|FalkorDB|Redis|Kafka|Envoy|Spire|OAuth|OCC)(?-u:\b)")
            .expect("valid regex")
    })
}

fn is_title_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Port of `extractEntityAnchorsForSubtopic(subtopicId, nodesList)`.
pub fn extract_entity_anchors(subtopic_id: &str, nodes: &[MemoryNode]) -> Vec<String> {
    const STOP_WORDS: &[&str] = &[
        "the", "and", "for", "with", "from", "into", "over", "under", "module", "component", "service", "cluster",
        "partition", "system", "policy", "node", "state",
    ];
    let sub_nodes: Vec<&MemoryNode> = nodes.iter().filter(|n| n.subtopic_id == subtopic_id).collect();
    let mut anchors: IndexSet<String> = IndexSet::new();

    // Pass 1: every node contributes its primary entity id and distinctive title words.
    for n in &sub_nodes {
        let text = format!("{} {}", n.title, n.content);
        if let Some(cap) = primary_id_re().captures(&text) {
            anchors.insert(cap[1].to_string());
        }
        let title_words: Vec<&str> = split_on_non(&n.title, is_title_token_char)
            .into_iter()
            .filter(|w| js_len(w) >= 4 && !STOP_WORDS.contains(&js_lower(w).as_str()))
            .collect();
        for tw in title_words.iter().take(3) {
            anchors.insert((*tw).to_string());
        }
    }

    // Pass 2: secondary technical metrics and protocols up to a budget of 36.
    for n in &sub_nodes {
        if anchors.len() >= 36 {
            break;
        }
        let text = format!("{} {}", n.title, n.content);
        for m in code_match_re().find_iter(&text) {
            if anchors.len() < 36 {
                anchors.insert(m.as_str().to_string());
            }
        }
    }
    anchors.into_iter().collect()
}

/// Result of [`find_bridge_nodes_between_subtopics`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeClosure {
    pub bridge_nodes: Vec<MemoryNode>,
    pub bridge_edges: Vec<MemoryEdge>,
}

/// Port of `findBridgeNodesBetweenSubtopics`: bidirectional bridge closure across unmounted
/// sub-topics. `query_text` defaults to "" when `None`.
pub fn find_bridge_nodes_between_subtopics(
    mounted_subtopic_ids: &[String],
    nodes: &[MemoryNode],
    edges: &[MemoryEdge],
    query_text: Option<&str>,
) -> BridgeClosure {
    let mounted: IndexSet<&str> = mounted_subtopic_ids.iter().map(|s| s.as_str()).collect();
    if mounted.is_empty() {
        return BridgeClosure { bridge_nodes: vec![], bridge_edges: vec![] };
    }

    let mut node_by_id: IndexMap<&str, &MemoryNode> = IndexMap::new();
    let mut adj: IndexMap<&str, Vec<(&str, &MemoryEdge)>> = IndexMap::new();
    for n in nodes {
        node_by_id.insert(n.id.as_str(), n);
        adj.insert(n.id.as_str(), Vec::new());
    }
    for e in edges {
        if node_by_id.contains_key(e.source_id.as_str()) && node_by_id.contains_key(e.target_id.as_str()) {
            adj.get_mut(e.source_id.as_str()).expect("present").push((e.target_id.as_str(), e));
            adj.get_mut(e.target_id.as_str()).expect("present").push((e.source_id.as_str(), e));
        }
    }

    let mut bridge_node_map: IndexMap<&str, &MemoryNode> = IndexMap::new();
    let mut bridge_edge_map: IndexMap<&str, &MemoryEdge> = IndexMap::new();

    // Unmounted, non-hub nodes adjacent to mounted sub-topics, with the mounted topics they touch.
    let mut touch1_subs: IndexMap<&str, IndexSet<&str>> = IndexMap::new();
    let mut touch1_edges: IndexMap<&str, Vec<&MemoryEdge>> = IndexMap::new();
    for n in nodes {
        if !mounted.contains(n.subtopic_id.as_str()) || is_hub_node_id(&n.id) {
            continue;
        }
        for (nbr_id, edge) in adj.get(n.id.as_str()).map(|v| v.as_slice()).unwrap_or(&[]) {
            let Some(nbr) = node_by_id.get(nbr_id) else { continue };
            if mounted.contains(nbr.subtopic_id.as_str()) || is_hub_node_id(&nbr.id) {
                continue;
            }
            touch1_subs.entry(nbr.id.as_str()).or_default().insert(n.subtopic_id.as_str());
            touch1_edges.entry(nbr.id.as_str()).or_default().push(edge);
        }
    }

    let query_lower = js_lower(query_text.unwrap_or(""));
    let query_tokens: Vec<&str> = split_on_non(&query_lower, |c| {
        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'
    })
    .into_iter()
    .filter(|t| js_len(t) >= 3)
    .collect();

    // 1. One-node bridges (S_a -> b1 -> S_b) or query-matched boundary nodes.
    for (b1_id, connected_subs) in touch1_subs.iter() {
        let b1 = node_by_id[b1_id];
        let is_one_node_bridge = connected_subs.len() >= 2;
        let text_lower = js_lower(&format!("{} {}", b1.title, b1.content));
        let matches_query = !query_tokens.is_empty() && query_tokens.iter().any(|tok| text_lower.contains(tok));
        if is_one_node_bridge || matches_query {
            bridge_node_map.insert(b1.id.as_str(), b1);
            for e in touch1_edges.get(b1_id).map(|v| v.as_slice()).unwrap_or(&[]) {
                bridge_edge_map.insert(e.id.as_str(), e);
            }
        }
    }

    // 2. Two-node bridges (S_a -> b1 -> b2 -> S_b) with S_a != S_b.
    for (b1_id, subs_a) in touch1_subs.iter() {
        for (b2_id, mid_edge) in adj.get(b1_id).map(|v| v.as_slice()).unwrap_or(&[]) {
            let Some(subs_b) = touch1_subs.get(b2_id) else { continue };
            if b1_id == b2_id {
                continue;
            }
            let crosses = subs_a.iter().any(|sa| subs_b.iter().any(|sb| sa != sb));
            if crosses {
                let b1 = node_by_id[b1_id];
                let b2 = node_by_id[b2_id];
                bridge_node_map.insert(b1.id.as_str(), b1);
                bridge_node_map.insert(b2.id.as_str(), b2);
                bridge_edge_map.insert(mid_edge.id.as_str(), mid_edge);
                for e in touch1_edges.get(b1_id).map(|v| v.as_slice()).unwrap_or(&[]) {
                    bridge_edge_map.insert(e.id.as_str(), e);
                }
                for e in touch1_edges.get(b2_id).map(|v| v.as_slice()).unwrap_or(&[]) {
                    bridge_edge_map.insert(e.id.as_str(), e);
                }
            }
        }
    }

    BridgeClosure {
        bridge_nodes: bridge_node_map.values().map(|n| (*n).clone()).collect(),
        bridge_edges: bridge_edge_map.values().map(|e| (*e).clone()).collect(),
    }
}

/// A node outside the projection, kept as a one-line title stub.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StubNode {
    pub id: String,
    pub title: String,
    pub kind: MemoryNodeKind,
}

/// Result of [`project_subtopic_nodes`].
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Projection {
    pub full_nodes: Vec<MemoryNode>,
    pub stub_nodes: Vec<StubNode>,
    pub projected_token_count: i64,
}

/// Port of `projectSubtopicNodes`: personalised subgraph projection inside one sub-topic.
pub fn project_subtopic_nodes(
    subtopic_nodes: &[MemoryNode],
    all_edges: &[MemoryEdge],
    query_text: &str,
    max_full_nodes: usize,
) -> Projection {
    if subtopic_nodes.len() <= max_full_nodes {
        return Projection {
            full_nodes: subtopic_nodes.to_vec(),
            stub_nodes: vec![],
            projected_token_count: subtopic_nodes.len() as i64 * 25,
        };
    }

    let sub_node_ids: IndexSet<&str> = subtopic_nodes.iter().map(|n| n.id.as_str()).collect();
    let query_tokens: Vec<String> = split_on_non(&js_lower(query_text), |c| {
        c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'
    })
    .into_iter()
    .filter(|t| js_len(t) >= 3)
    .map(|t| t.to_string())
    .collect();

    let mut query_scores: IndexMap<&str, f64> = IndexMap::new();
    let mut boundary_scores: IndexMap<&str, f64> = IndexMap::new();
    let mut adjacency: IndexMap<&str, IndexSet<&str>> = IndexMap::new();

    for n in subtopic_nodes {
        adjacency.insert(n.id.as_str(), IndexSet::new());
        let text = js_lower(&format!("{} {}", n.title, n.content));
        let mut q_score = 0.0_f64;
        for tok in &query_tokens {
            if text.contains(tok.as_str()) {
                q_score += if tok.contains('-') || tok.contains('_') { 6.0 } else { 1.5 };
            }
        }
        query_scores.insert(n.id.as_str(), q_score);
        boundary_scores.insert(n.id.as_str(), 0.0);
    }

    for e in all_edges {
        let src_in = sub_node_ids.contains(e.source_id.as_str());
        let tgt_in = sub_node_ids.contains(e.target_id.as_str());
        if src_in && tgt_in {
            // hub edges are ignored so local causal chains are followed
            if !is_hub_node_id(&e.source_id) && !is_hub_node_id(&e.target_id) {
                if let Some(s) = adjacency.get_mut(e.source_id.as_str()) {
                    s.insert(e.target_id.as_str());
                }
                if let Some(t) = adjacency.get_mut(e.target_id.as_str()) {
                    t.insert(e.source_id.as_str());
                }
            }
        } else if src_in && !tgt_in && !is_hub_node_id(&e.source_id) {
            *boundary_scores.get_mut(e.source_id.as_str()).expect("present") += 2.0;
        } else if !src_in && tgt_in && !is_hub_node_id(&e.target_id) {
            *boundary_scores.get_mut(e.target_id.as_str()).expect("present") += 2.0;
        }
    }

    let q = |id: &str| query_scores.get(id).copied().unwrap_or(0.0);
    let b = |id: &str| boundary_scores.get(id).copied().unwrap_or(0.0);

    let mut selected: IndexSet<&str> = IndexSet::new();

    // Step 1: the top query-matching seeds inside this sub-topic.
    let mut seeds_by_query: Vec<&MemoryNode> =
        subtopic_nodes.iter().filter(|n| q(&n.id) > 0.0).collect();
    seeds_by_query.sort_by(|a, b2| q(&b2.id).partial_cmp(&q(&a.id)).expect("finite scores"));
    for seed in seeds_by_query.iter().take(3) {
        selected.insert(seed.id.as_str());
    }

    // Step 2: 1-hop and 2-hop local causal neighbours of the seeds.
    let mut hop1_frontier: IndexSet<&str> = IndexSet::new();
    let snapshot: Vec<&str> = selected.iter().copied().collect();
    for s_id in snapshot {
        for nbr in adjacency.get(s_id).into_iter().flat_map(|s| s.iter().copied()) {
            if selected.len() < max_full_nodes {
                selected.insert(nbr);
                hop1_frontier.insert(nbr);
            }
        }
    }
    for h1 in hop1_frontier.iter().copied().collect::<Vec<_>>() {
        for nbr2 in adjacency.get(h1).into_iter().flat_map(|s| s.iter().copied()) {
            if selected.len() < max_full_nodes {
                selected.insert(nbr2);
            }
        }
    }

    // Step 3: fill the remaining slots with the highest query + boundary scores.
    let mut remaining_ranked: Vec<&MemoryNode> = subtopic_nodes.iter().collect();
    remaining_ranked.sort_by(|a, b2| {
        (q(&b2.id) + b(&b2.id))
            .partial_cmp(&(q(&a.id) + b(&a.id)))
            .expect("finite scores")
    });
    for n in remaining_ranked {
        if selected.len() >= max_full_nodes {
            break;
        }
        selected.insert(n.id.as_str());
    }

    let full_nodes: Vec<MemoryNode> = subtopic_nodes
        .iter()
        .filter(|n| selected.contains(n.id.as_str()))
        .cloned()
        .collect();
    let stub_nodes: Vec<StubNode> = subtopic_nodes
        .iter()
        .filter(|n| !selected.contains(n.id.as_str()))
        .map(|n| StubNode { id: n.id.clone(), title: n.title.clone(), kind: n.kind })
        .collect();
    let projected_token_count = full_nodes.len() as i64 * 25 + stub_nodes.len() as i64 * 6;
    Projection { full_nodes, stub_nodes, projected_token_count }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_split_only_after_terminal_punctuation() {
        assert_eq!(split_sentences("A. B c d"), vec!["A.", "B c d"]);
        assert_eq!(split_sentences("A,  B"), vec!["A,  B"]);
    }

    #[test]
    fn compose_keeps_text_and_trims_oldest() {
        assert_eq!(
            compose_summary("First sentence. Second sentence.", "Third sentence.", 1000),
            "First sentence. Second sentence. Third sentence."
        );
        let long = compose_summary(&format!("{}. {}.", "A".repeat(300), "B".repeat(300)), "Latest note.", 420);
        assert!(long.ends_with("Latest note."));
        assert!(js_len(&long) <= 420);
    }

    #[test]
    fn hub_ids() {
        assert!(is_hub_node_id("sub_arch_0"));
        assert!(!is_hub_node_id("node_arch_1"));
    }
}
