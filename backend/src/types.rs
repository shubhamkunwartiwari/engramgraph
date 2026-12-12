//! Rust mirror of `src/types/memory.ts` and `src/types/benchmark.ts`.
//!
//! Field declaration order matches the TS interface order, which is the order `JSON.stringify`
//! emits. Optional TS fields are `Option<T>` and are omitted when `None`, like `undefined`.
//! Integer-valued TS numbers use `i64`; fractional ones use `f64`.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------------------------
// memory.ts
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MemoryNodeKind {
    #[serde(rename = "Fact")]
    Fact,
    #[serde(rename = "Decision")]
    Decision,
    #[serde(rename = "Episode")]
    Episode,
    #[serde(rename = "Procedure")]
    Procedure,
    #[serde(rename = "Constraint")]
    Constraint,
}

impl MemoryNodeKind {
    /// The TS string value (also used inside Cypher strings and summaries).
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryNodeKind::Fact => "Fact",
            MemoryNodeKind::Decision => "Decision",
            MemoryNodeKind::Episode => "Episode",
            MemoryNodeKind::Procedure => "Procedure",
            MemoryNodeKind::Constraint => "Constraint",
        }
    }

    /// Parses a TS string value; `None` for anything else.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "Fact" => MemoryNodeKind::Fact,
            "Decision" => MemoryNodeKind::Decision,
            "Episode" => MemoryNodeKind::Episode,
            "Procedure" => MemoryNodeKind::Procedure,
            "Constraint" => MemoryNodeKind::Constraint,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeRelationType {
    #[serde(rename = "DEPENDS_ON")]
    DependsOn,
    #[serde(rename = "CAUSED_BY")]
    CausedBy,
    #[serde(rename = "SUPERSEDES")]
    Supersedes,
    #[serde(rename = "MITIGATES")]
    Mitigates,
    #[serde(rename = "GOVERNED_BY")]
    GovernedBy,
    #[serde(rename = "RELATES_TO")]
    RelatesTo,
}

impl EdgeRelationType {
    pub fn as_str(self) -> &'static str {
        match self {
            EdgeRelationType::DependsOn => "DEPENDS_ON",
            EdgeRelationType::CausedBy => "CAUSED_BY",
            EdgeRelationType::Supersedes => "SUPERSEDES",
            EdgeRelationType::Mitigates => "MITIGATES",
            EdgeRelationType::GovernedBy => "GOVERNED_BY",
            EdgeRelationType::RelatesTo => "RELATES_TO",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelProvider {
    #[serde(rename = "Anthropic Claude")]
    AnthropicClaude,
    #[serde(rename = "OpenAI ChatGPT")]
    OpenAiChatGpt,
    #[serde(rename = "Google Gemini")]
    GoogleGemini,
    #[serde(rename = "Meta Llama")]
    MetaLlama,
    #[serde(rename = "DeepSeek / OpenWeights")]
    DeepSeekOpenWeights,
    #[serde(rename = "Self-Hosted vLLM / Ollama")]
    SelfHostedVllmOllama,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDescriptor {
    pub id: String,
    pub label: String,
    pub provider: ModelProvider,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint_route: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_budget_tokens: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_custom: Option<bool>,
}

/// Port of `SUPPORTED_AGENT_MODELS`.
pub fn supported_agent_models() -> Vec<ModelDescriptor> {
    fn m(id: &str, label: &str, provider: ModelProvider, route: &str, budget: f64) -> ModelDescriptor {
        ModelDescriptor {
            id: id.to_string(),
            label: label.to_string(),
            provider,
            endpoint_route: Some(route.to_string()),
            context_budget_tokens: Some(budget),
            is_custom: None,
        }
    }
    vec![
        m("claude-3-7-sonnet", "Claude 3.7 Sonnet", ModelProvider::AnthropicClaude, "anthropic://claude-3-7-sonnet", 8192.0),
        m("claude-3-5-haiku", "Claude 3.5 Haiku", ModelProvider::AnthropicClaude, "anthropic://claude-3-5-haiku", 4096.0),
        m("gpt-4o", "ChatGPT (GPT-4o)", ModelProvider::OpenAiChatGpt, "openai://gpt-4o", 8192.0),
        m("o3-mini", "ChatGPT (o3-mini)", ModelProvider::OpenAiChatGpt, "openai://o3-mini", 8192.0),
        m("gemini-3.8-flash", "Gemini 3.8 Flash", ModelProvider::GoogleGemini, "gemini://gemini-3.8-flash", 16384.0),
        m("gemini-3.1-flash-lite", "Gemini 3.1 Flash Lite", ModelProvider::GoogleGemini, "gemini://gemini-3.1-flash-lite", 8192.0),
        m("llama-3.3-70b", "Llama 3.3 70B Instruct", ModelProvider::MetaLlama, "vllm://llama-3.3-70b-instruct", 8192.0),
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryNode {
    pub id: String,
    pub subtopic_id: String,
    pub title: String,
    pub content: String,
    pub kind: MemoryNodeKind,
    pub confidence: f64,
    pub created_by_agent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authored_by_model: Option<String>,
    pub updated_at: String,
    pub token_count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEdge {
    pub id: String,
    pub source_id: String,
    pub target_id: String,
    pub relation: EdgeRelationType,
    pub rationale: String,
    pub created_by_agent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authored_by_model: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedGraphPath {
    pub id: String,
    pub title: String,
    pub description: String,
    pub subtopic_ids: Vec<String>,
    pub node_ids: Vec<String>,
    pub edge_ids: Vec<String>,
    pub created_by_agent_id: String,
    pub authored_by_model: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubTopicLease {
    pub agent_id: String,
    pub agent_name: String,
    pub active_model: String,
    pub checked_out_at: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubTopicSummaryRevision {
    pub version: i64,
    pub summary: String,
    pub updated_by_agent_id: String,
    pub authored_by_model: String,
    pub updated_at: String,
    pub commit_note: String,
    /// Node ids (and '__summary__') this revision modified; used for optimistic concurrency control.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub touched_keys: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubTopic {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub color: String,
    pub summary: String,
    pub version: i64,
    pub updated_at: String,
    pub last_updated_by: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_updated_by_model: Option<String>,
    pub summary_token_count: i64,
    pub full_token_count: i64,
    pub active_leases: Vec<SubTopicLease>,
    pub revision_history: Vec<SubTopicSummaryRevision>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Idle,
    InspectingIndex,
    PagedInReasoning,
    CommittingGraph,
    ReleasingContext,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub role: String,
    pub specialty: String,
    pub accent_color: String,
    pub active_model_id: String,
    pub active_model_label: String,
    pub active_provider: ModelProvider,
    pub model_switch_count: i64,
    pub status: AgentStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_task: Option<String>,
    pub mounted_subtopic_ids: Vec<String>,
    pub active_path_ids: Vec<String>,
    pub total_tasks_completed: i64,
    pub total_commits: i64,
    pub last_active_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_custom: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStage {
    pub id: String,
    pub agent_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_override_id: Option<String>,
    pub instruction: String,
    pub auto_release_after_stage: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomWorkflow {
    pub id: String,
    pub name: String,
    pub description: String,
    // Field order follows the TS object literals (createdAt before stages), not the interface.
    pub created_at: String,
    pub stages: Vec<WorkflowStage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceMetadata {
    pub id: String,
    pub name: String,
    pub description: String,
    pub subtopic_count: i64,
    pub node_count: i64,
    pub agent_count: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PagingPhase {
    IndexScan,
    PageInCheckout,
    CrossTopicTraverse,
    GraphCommit,
    PageOutRelease,
    SubtopicSplit,
    ModelHotSwap,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PagingTraceStep {
    pub id: String,
    pub step_number: i64,
    pub timestamp: String,
    pub agent_id: String,
    pub agent_name: String,
    pub active_model: String,
    pub phase: PagingPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtopic_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtopic_name: Option<String>,
    pub summary: String,
    pub detail: String,
    pub cypher_query: String,
    pub active_tokens_before: i64,
    pub active_tokens_after: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    SingleAgent,
    MultiAgentHandoff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutedBy {
    Llm,
    Simulated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunResult {
    pub run_id: String,
    pub task_prompt: String,
    pub mode: RunMode,
    pub involved_agent_ids: Vec<String>,
    pub models_used: Vec<String>,
    pub final_synthesis: String,
    pub steps: Vec<PagingTraceStep>,
    pub started_at: String,
    pub completed_at: String,
    pub peak_active_tokens: i64,
    pub full_graph_tokens_avoided: i64,
    /// 'simulated' means the LLM was unavailable and the deterministic fallback paged memory instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executed_by: Option<ExecutedBy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

/// The `clientType` of an IDE session. The TS server stores whatever string the client sends
/// (`clientType || 'Claude Code CLI'`), so this is not a closed set: the six known names are
/// associated constants and any other string is kept as it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IdeClientType(std::borrow::Cow<'static, str>);

impl IdeClientType {
    pub const CLAUDE_CODE_CLI: IdeClientType = IdeClientType(std::borrow::Cow::Borrowed("Claude Code CLI"));
    pub const OPENAI_CODEX_CLI: IdeClientType = IdeClientType(std::borrow::Cow::Borrowed("OpenAI Codex CLI"));
    pub const CURSOR_IDE: IdeClientType = IdeClientType(std::borrow::Cow::Borrowed("Cursor IDE"));
    pub const VS_CODE_COPILOT: IdeClientType = IdeClientType(std::borrow::Cow::Borrowed("VS Code Copilot"));
    pub const WINDSURF_IDE: IdeClientType = IdeClientType(std::borrow::Cow::Borrowed("Windsurf IDE"));
    pub const CUSTOM_MCP_CLIENT: IdeClientType = IdeClientType(std::borrow::Cow::Borrowed("Custom MCP Client"));

    /// Any client name, kept verbatim.
    pub fn new(name: impl Into<String>) -> Self {
        IdeClientType(std::borrow::Cow::Owned(name.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl GraphMemoryState {
    /// The state as JSON with the key order of the TS object (see `ide_sessions_after_workspaces`).
    pub fn to_json_value(&self) -> serde_json::Value {
        let value = serde_json::to_value(self).unwrap_or(serde_json::Value::Null);
        if !self.ide_sessions_after_workspaces {
            return value;
        }
        let serde_json::Value::Object(map) = value else {
            return value;
        };
        let mut out = serde_json::Map::new();
        let mut sessions = None;
        for (key, val) in map {
            if key == "connectedIdeSessions" {
                sessions = Some(val);
                continue;
            }
            let is_workspaces = key == "workspaces";
            out.insert(key, val);
            if is_workspaces {
                if let Some(v) = sessions.take() {
                    out.insert("connectedIdeSessions".to_string(), v);
                }
            }
        }
        if let Some(v) = sessions {
            out.insert("connectedIdeSessions".to_string(), v);
        }
        serde_json::Value::Object(out)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdeSessionStatus {
    Connected,
    ActivePaging,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeClientSession {
    pub id: String,
    pub client_type: IdeClientType,
    pub workspace_name: String,
    pub repo_branch: String,
    pub bound_agent_id: String,
    pub bound_agent_name: String,
    pub active_model: String,
    pub last_tool_called: String,
    pub status: IdeSessionStatus,
    pub connected_at: String,
    pub last_heartbeat_at: String,
    pub total_calls: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphMemoryState {
    pub root_graph_id: String,
    pub root_graph_name: String,
    pub root_graph_description: String,
    #[serde(default)]
    pub db_connected: bool,
    #[serde(default)]
    pub db_endpoint: String,
    /// "embedded" while disconnected, else the database kind: "sqlite" | "postgres" | "mysql".
    #[serde(default)]
    pub db_kind: String,
    #[serde(default)]
    pub available_models: Vec<ModelDescriptor>,
    #[serde(default)]
    pub workflows: Vec<CustomWorkflow>,
    pub subtopics: Vec<SubTopic>,
    pub nodes: Vec<MemoryNode>,
    pub edges: Vec<MemoryEdge>,
    #[serde(default)]
    pub saved_paths: Vec<SavedGraphPath>,
    pub agents: Vec<AgentProfile>,
    pub trace_history: Vec<PagingTraceStep>,
    #[serde(default)]
    pub run_history: Vec<AgentRunResult>,
    // Added at runtime by the TS. The usual order is connectedIdeSessions, then workspaces (the seed and
    // a loaded file have both); `ide_sessions_after_workspaces` covers the other order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connected_ide_sessions: Option<Vec<IdeClientSession>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspaces: Option<Vec<WorkspaceMetadata>>,
    /// `true` when the TS object got `connectedIdeSessions` after `workspaces` existed (for example a reset,
    /// a getState, then the first IDE connection), so the key goes after `workspaces` in the JSON.
    #[serde(skip)]
    pub ide_sessions_after_workspaces: bool,
}

// ---------------------------------------------------------------------------------------------
// benchmark.ts
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchmarkScaleRow {
    pub tier: String,
    /// Number of multi-hop queries actually evaluated on this tier.
    pub queries: i64,
    pub subtopics: i64,
    pub nodes: i64,
    pub edges: i64,
    pub avg_mounted_topics: f64,
    pub full_context_compact_tokens: f64,
    pub full_context_verbose_json_tokens: f64,
    pub full_context_path_cov_pct: f64,
    pub full_context_ans_acc_pct: f64,
    pub full_context_ans_ci: String,
    pub top_k_rag_tokens: f64,
    pub top_k_rag_path_cov_pct: f64,
    pub top_k_rag_ans_acc_pct: f64,
    pub budget_matched_top_k_tokens: f64,
    pub budget_matched_top_k_nodes: f64,
    pub budget_matched_top_k_path_cov_pct: f64,
    pub budget_matched_top_k_ans_acc_pct: f64,
    pub mcp_kg_server_tokens: f64,
    pub mcp_kg_server_ans_acc_pct: f64,
    pub hippo_rag_ppr_tokens: f64,
    pub hippo_rag_ppr_path_cov_pct: f64,
    pub hippo_rag_ppr_ans_acc_pct: f64,
    pub hippo_rag_ppr_ans_ci: String,
    pub engram_summary_tokens: f64,
    pub engram_mounted_tokens: f64,
    pub engram_total_active_tokens: f64,
    pub engram_two_call_total_tokens: f64,
    pub token_reduction_compact_pct: f64,
    pub token_reduction_two_call_pct: f64,
    pub token_reduction_json_pct: f64,
    pub routing_accuracy_pct: f64,
    pub pure_summary_v1_routing_pct: f64,
    pub pure_summary_v1_ans_acc_pct: f64,
    pub no_bridge_ans_acc_pct: f64,
    pub unprojected_ans_acc_pct: f64,
    pub engram_path_cov_pct: f64,
    pub engram_ans_acc_pct: f64,
    pub engram_ans_ci: String,
    pub ans_gain_vs_ppr_pp: f64,
    pub ans_gain_vs_budget_top_k_pp: f64,
    pub ans_gain_vs_compact_full_pp: f64,
    /// Exact two-sided McNemar (binomial) p-value, EngramGraph v2 vs. budget-matched PPR.
    pub mcnemar_p_value_vs_ppr: String,
    /// Exact two-sided McNemar (binomial) p-value, EngramGraph v2 vs. budget-matched flat Top-K.
    pub mcnemar_p_value_vs_budget_top_k: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AblationStudyRow {
    pub variant: String,
    pub active_tokens: f64,
    pub routing_acc_pct: f64,
    /// Accuracy on queries whose endpoints share a sub-topic (null when the tier has none).
    pub intra_hop_acc_pct: Option<f64>,
    /// Accuracy on queries spanning sub-topics (null when the tier has none).
    pub cross_hop_acc_pct: Option<f64>,
    pub overall_ans_acc_pct: f64,
    /// Exact McNemar p-value of this variant vs. full EngramGraph v2 on the same queries.
    pub mcnemar_p_value: String,
}

/// One row of the concurrency experiment, driven through the real GraphMemoryEngine.mutateSubtopicGraph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OccConcurrencyRow {
    pub concurrent_agents: i64,
    /// Logical commits (each is retried after a rebase until it lands).
    pub total_commits: i64,
    /// Commits whose baseVersion was stale when they reached the engine.
    pub stale_commits: i64,
    /// Stale commits touching disjoint nodes that the engine merged automatically.
    pub auto_merged: i64,
    /// Stale commits overlapping newer changes; rejected with OccConflictError.
    pub rejected_conflicts: i64,
    /// Rejected commits that landed after re-reading the sub-topic (rebase).
    pub rebase_resolved: i64,
    /// Committed writes missing from the final graph state under OCC (should be 0).
    pub lost_updates_occ: i64,
    /// Writes that would be silently overwritten by the same schedule applied without OCC.
    pub silent_overwrites_unguarded: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParetoPointRow {
    pub budget_tokens: f64,
    pub flat_top_k_ans_acc_pct: f64,
    pub hippo_rag_ppr_ans_acc_pct: f64,
    pub mcp_kg_server_ans_acc_pct: f64,
    pub engram_ans_acc_pct: f64,
    /// Average active tokens EngramGraph v2 actually used at this budget (<= budgetTokens when feasible).
    pub engram_tokens_used: f64,
    /// Projection cap (max full nodes per mounted sub-topic) selected for this budget.
    pub engram_projection_cap: i64,
    /// False when even the smallest projection exceeds the budget (the sub-topic index alone is too large).
    pub engram_within_budget: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchmarkMethodology {
    pub tokens_per_node: f64,
    /// Insertion-ordered like the TS object literal.
    pub query_seeds: IndexMap<String, f64>,
    pub max_queries_per_tier: i64,
    pub total_queries: i64,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcademicBenchmarkSuiteResult {
    pub timestamp: String,
    pub doi: String,
    pub orcid: String,
    pub methodology: BenchmarkMethodology,
    pub scale_tiers: Vec<BenchmarkScaleRow>,
    pub ablations: Vec<AblationStudyRow>,
    pub occ_concurrency_benchmarks: Vec<OccConcurrencyRow>,
    pub pareto_sweep_tier_l: Vec<ParetoPointRow>,
}

impl ModelProvider {
    /// The TS string value.
    pub fn as_str(self) -> &'static str {
        match self {
            ModelProvider::AnthropicClaude => "Anthropic Claude",
            ModelProvider::OpenAiChatGpt => "OpenAI ChatGPT",
            ModelProvider::GoogleGemini => "Google Gemini",
            ModelProvider::MetaLlama => "Meta Llama",
            ModelProvider::DeepSeekOpenWeights => "DeepSeek / OpenWeights",
            ModelProvider::SelfHostedVllmOllama => "Self-Hosted vLLM / Ollama",
        }
    }
}
