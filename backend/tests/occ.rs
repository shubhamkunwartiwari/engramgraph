//! Port of tests/occ.test.ts: optimistic concurrency control on sub-topic commits.

use engramgraph::graph_store::{EngineError, EngineOptions, GraphMemoryEngine, MutateParams, MutateResult};
use engramgraph::seed::initial_graph_state;

fn setup() -> GraphMemoryEngine {
    GraphMemoryEngine::new(EngineOptions::in_memory_with(initial_graph_state()))
}

fn commit(
    engine: &mut GraphMemoryEngine,
    agent_id: &str,
    subtopic_id: &str,
    updated: Vec<(&str, &str)>,
    base_version: Option<f64>,
    summary: &str,
) -> Result<MutateResult, EngineError> {
    engine.mutate_subtopic_graph(MutateParams {
        agent_id: agent_id.to_string(),
        subtopic_id: subtopic_id.to_string(),
        new_nodes: vec![],
        updated_nodes: updated
            .into_iter()
            .map(|(id, content)| engramgraph::graph_store::UpdatedNodeSpec {
                node_id: id.to_string(),
                title: None,
                content: content.to_string(),
            })
            .collect(),
        updated_summary: summary.to_string(),
        commit_message: "test".to_string(),
        base_version,
    })
}

fn node_content(engine: &mut GraphMemoryEngine, node_id: &str) -> String {
    engine
        .get_state()
        .nodes
        .iter()
        .find(|n| n.id == node_id)
        .expect("node exists")
        .content
        .clone()
}

#[test]
fn stale_commit_touching_same_node_is_rejected_and_writes_nothing() {
    let mut engine = setup();
    let (agent_id, sub_id, sub_version, node_ids) = {
        let st = engine.get_state();
        let sub = st.subtopics[0].clone();
        let nodes: Vec<String> = st.nodes.iter().filter(|n| n.subtopic_id == sub.id).map(|n| n.id.clone()).collect();
        (st.agents[0].id.clone(), sub.id.clone(), sub.version, nodes)
    };
    let node = node_ids[0].clone();
    let base = sub_version as f64;

    commit(&mut engine, &agent_id, &sub_id, vec![(&node, "first")], Some(base), "").expect("first commit");
    let before = node_content(&mut engine, &node);

    let err = commit(&mut engine, &agent_id, &sub_id, vec![(&node, "second")], Some(base), "")
        .expect_err("stale commit must be rejected");
    match err {
        EngineError::Occ(e) => assert!(e.conflicting_keys.contains(&node), "conflict must name the node"),
        other => panic!("expected OCC conflict, got {other}"),
    }
    assert_eq!(node_content(&mut engine, &node), before);
}

#[test]
fn stale_commit_touching_different_nodes_is_auto_merged() {
    let mut engine = setup();
    let (agent_id, sub_id, sub_version, node_ids) = {
        let st = engine.get_state();
        let sub = st.subtopics[0].clone();
        let nodes: Vec<String> = st.nodes.iter().filter(|n| n.subtopic_id == sub.id).map(|n| n.id.clone()).collect();
        (st.agents[0].id.clone(), sub.id.clone(), sub.version, nodes)
    };
    assert!(node_ids.len() >= 2);
    let base = sub_version as f64;

    commit(&mut engine, &agent_id, &sub_id, vec![(&node_ids[0], "a")], Some(base), "").expect("first commit");
    let res = commit(&mut engine, &agent_id, &sub_id, vec![(&node_ids[1], "b")], Some(base), "")
        .expect("disjoint stale commit must merge");
    assert_eq!(res.occ.status, "auto_merged");
}

#[test]
fn commits_without_base_version_are_unchecked_and_future_base_version_is_invalid() {
    let mut engine = setup();
    let (agent_id, sub_id) = {
        let st = engine.get_state();
        (st.agents[0].id.clone(), st.subtopics[0].id.clone())
    };
    let res = commit(&mut engine, &agent_id, &sub_id, vec![], None, "A fresh summary sentence.").expect("unchecked commit");
    assert_eq!(res.occ.status, "unchecked");

    let err = commit(&mut engine, &agent_id, &sub_id, vec![], Some(9999.0), "").expect_err("future baseVersion");
    assert!(err.to_string().contains("newer than"), "message was: {err}");
}

#[test]
fn unknown_model_ids_are_rejected() {
    let mut engine = setup();
    let agent_id = engine.get_state().agents[0].id.clone();
    let err = engine
        .switch_agent_model(&agent_id, "x'}) DETACH DELETE n //")
        .expect_err("unknown model must be rejected");
    assert!(err.to_string().contains("Unknown model"), "message was: {err}");
}
