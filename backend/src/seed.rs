//! Port of `server/initialGraphData.ts`.
//!
//! `INITIAL_GRAPH_STATE` is loaded from `shared/seed-graph.json`, which is dumped from the TS file
//! (single source of truth; the frontend should import the same JSON). `DEFAULT_WORKFLOWS` is the
//! `workflows` field of that state, which is exactly how the TS file builds it.

use std::sync::OnceLock;

use crate::jsstr::js_len;
use crate::types::{
    supported_agent_models, AgentProfile, AgentRunResult, AgentStatus, CustomWorkflow, GraphMemoryState,
    MemoryNode, MemoryNodeKind, ModelProvider, PagingPhase, PagingTraceStep, SubTopic, SubTopicSummaryRevision,
};

/// The seed graph, dumped from `server/initialGraphData.ts` (database fields set to the embedded defaults).
const SEED_GRAPH_JSON: &str = include_str!("../../shared/seed-graph.json");

fn seed_cache() -> &'static GraphMemoryState {
    static SEED: OnceLock<GraphMemoryState> = OnceLock::new();
    SEED.get_or_init(|| {
        serde_json::from_str(SEED_GRAPH_JSON).expect("shared/seed-graph.json matches GraphMemoryState")
    })
}

/// Endpoint reported while no database is connected.
pub fn db_endpoint_default() -> String {
    crate::graph_store::EMBEDDED_ENDPOINT.to_string()
}

/// Port of `INITIAL_GRAPH_STATE` (a fresh deep copy on every call).
pub fn initial_graph_state() -> GraphMemoryState {
    let mut state = seed_cache().clone();
    state.db_connected = false;
    state.db_endpoint = db_endpoint_default();
    state.db_kind = crate::graph_store::EMBEDDED_KIND.to_string();
    state
}

/// Port of `DEFAULT_WORKFLOWS`.
pub fn default_workflows() -> Vec<CustomWorkflow> {
    seed_cache().workflows.clone()
}

/// Port of `estimateTokens`: `Math.max(8, Math.ceil(text.trim().length / 3.8))`, where `length`
/// counts UTF-16 code units.
pub fn estimate_tokens(text: &str) -> i64 {
    let len = js_len(crate::jsstr::js_trim(text)) as f64;
    8.max((len / 3.8).ceil() as i64)
}

/// Port of `createBlankWorkspaceState`. `now` is the current ISO timestamp, `trace_init_<ms>` uses
/// the current epoch millis, as in the TS.
pub fn create_blank_workspace_state(id: &str, name: &str, description: &str) -> GraphMemoryState {
    let now = crate::graph_store::iso_now();
    let summary = "Initial root sub-topic partition for this workspace. Ingest documents, add custom sub-topics, or run agents to populate nodes.";
    let root_description = if description.is_empty() {
        "Custom corporate multi-agent graph workspace with hierarchical sub-topic paging.".to_string()
    } else {
        description.to_string()
    };
    let sub = SubTopic {
        id: "sub_core".into(),
        name: "Core Architecture & Context".into(),
        domain: "Primary Knowledge".into(),
        color: "#10B981".into(),
        summary: summary.into(),
        version: 1,
        updated_at: now.clone(),
        last_updated_by: "agent_lead".into(),
        last_updated_by_model: Some("Gemini 4 Hydrogen".into()),
        summary_token_count: 28,
        full_token_count: 64,
        active_leases: vec![],
        revision_history: vec![SubTopicSummaryRevision {
            version: 1,
            summary: summary.into(),
            updated_by_agent_id: "agent_lead".into(),
            authored_by_model: "Gemini 4 Hydrogen".into(),
            updated_at: now.clone(),
            commit_note: "Workspace initialized".into(),
            touched_keys: None,
        }],
    };
    let node = MemoryNode {
        id: "node_welcome_1".into(),
        subtopic_id: "sub_core".into(),
        title: "Workspace Root Anchor".into(),
        content: format!(
            "Workspace \"{}\" initialized. Use \"Ingest Docs\" to auto-partition company documentation into graph sub-topics or connect external agents via the REST / MCP API.",
            name
        ),
        kind: MemoryNodeKind::Fact,
        confidence: 1.0,
        created_by_agent_id: "agent_lead".into(),
        authored_by_model: Some("Gemini 4 Hydrogen".into()),
        updated_at: now.clone(),
        token_count: 36,
    };
    let agents = vec![
        AgentProfile {
            id: "agent_lead".into(),
            name: "Architect".into(),
            role: "Lead Systems Agent".into(),
            specialty: "Knowledge partitioning, graph updates, and cross-topic synthesis".into(),
            accent_color: "#10B981".into(),
            active_model_id: "gemini-4-hydrogen".into(),
            active_model_label: "Gemini 4 Hydrogen".into(),
            active_provider: ModelProvider::GoogleGemini,
            model_switch_count: 0,
            status: AgentStatus::Idle,
            current_task: None,
            mounted_subtopic_ids: vec![],
            active_path_ids: vec![],
            total_tasks_completed: 0,
            total_commits: 1,
            last_active_at: now.clone(),
            is_custom: None,
        },
        AgentProfile {
            id: "agent_reviewer".into(),
            name: "Verifier".into(),
            role: "Compliance & QA Agent".into(),
            specialty: "Constraint verification, edge validation, and summary auditing".into(),
            accent_color: "#38BDF8".into(),
            active_model_id: "gemini-3.1-flash-lite".into(),
            active_model_label: "Gemini 3.1 Flash Lite".into(),
            active_provider: ModelProvider::GoogleGemini,
            model_switch_count: 0,
            status: AgentStatus::Idle,
            current_task: None,
            mounted_subtopic_ids: vec![],
            active_path_ids: vec![],
            total_tasks_completed: 0,
            total_commits: 0,
            last_active_at: now.clone(),
            is_custom: None,
        },
    ];
    let trace = PagingTraceStep {
        id: format!("trace_init_{}", crate::graph_store::now_millis()),
        step_number: 1,
        timestamp: now.clone(),
        agent_id: "agent_lead".into(),
        agent_name: "Architect".into(),
        active_model: "Gemini 4 Hydrogen".into(),
        phase: PagingPhase::IndexScan,
        subtopic_id: None,
        subtopic_name: None,
        summary: format!("Initialized workspace [{}] with 1 root sub-topic.", name),
        detail: "Ready for document ingestion, custom agent workflows, and external SDK requests.".into(),
        cypher_query: format!(
            "CREATE (g:RootGraph {{id: '{}', name: {}}})-[:HAS_SUBTOPIC]->(:SubTopic {{id: 'sub_core', name: 'Core Architecture & Context', version: 1}})",
            id,
            crate::jsstr::json_string(name)
        ),
        active_tokens_before: 28,
        active_tokens_after: 28,
    };
    GraphMemoryState {
        ide_sessions_after_workspaces: false,
        root_graph_id: id.into(),
        root_graph_name: name.into(),
        root_graph_description: root_description,
        db_connected: false,
        db_endpoint: db_endpoint_default(),
        db_kind: crate::graph_store::EMBEDDED_KIND.to_string(),
        available_models: supported_agent_models(),
        workflows: vec![],
        workspaces: None,
        connected_ide_sessions: None,
        subtopics: vec![sub],
        nodes: vec![node],
        edges: vec![],
        saved_paths: vec![],
        agents,
        trace_history: vec![trace],
        run_history: Vec::<AgentRunResult>::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_loads_and_matches_js_token_estimate() {
        let s = initial_graph_state();
        assert_eq!(s.root_graph_id, "engram_main_context");
        assert!(!s.subtopics.is_empty());
        assert_eq!(estimate_tokens("abc"), 8);
        assert_eq!(estimate_tokens(&"x".repeat(38)), 10);
    }
}
