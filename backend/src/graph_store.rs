//! Port of `server/graphStore.ts`: the `GraphMemoryEngine` (in-memory state, optimistic concurrency,
//! atomic JSON persistence and workspaces). Optional database mirroring goes through the
//! [`GraphSink`] trait (see `crate::db`). After each mutation the engine sends the [`MirrorOp`]s that
//! describe the change. The Cypher text in trace steps is display data only and is never sent anywhere.
//!
//! Async methods in the TS are synchronous here; the only awaited work was the optional database
//! client, which sits behind the sink trait.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use indexmap::IndexSet;
use serde::Serialize;
use serde_json::{json, Map, Value};
use thiserror::Error;

use crate::db::{GraphSink, MirrorOp};
use crate::graph_algo::{extract_entity_anchors, find_bridge_nodes_between_subtopics, project_subtopic_nodes};
use crate::jsnum::to_js_string;
use crate::jsonfmt::to_js_pretty;
use crate::jsstr::{js_len, js_lower, js_trim, json_string, replace_non_id_chars, to_base36};
use crate::seed::{create_blank_workspace_state, default_workflows, estimate_tokens, initial_graph_state};
use crate::types::*;

pub use crate::graph_algo::{compose_summary, is_hub_node_id, SUMMARY_KEY};

const STATE_FILE_NAME: &str = "graph_memory.json";
const WORKSPACES_DIR_NAME: &str = "workspaces";
const MAIN_WORKSPACE_ID: &str = "engram_main_context";
/// Endpoint reported while no database is connected (state lives only in the JSON store).
pub const EMBEDDED_ENDPOINT: &str = "embedded://engram-json-store";
/// `dbKind` reported while no database is connected.
pub const EMBEDDED_KIND: &str = "embedded";

// ---------------------------------------------------------------------------------------------
// Time, randomness and ids
// ---------------------------------------------------------------------------------------------

/// `Date.now()`.
pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `new Date().toISOString()` (always millisecond precision, trailing `Z`).
pub fn iso_now() -> String {
    iso_from_millis(now_millis())
}

/// `new Date(ms).toISOString()`.
pub fn iso_from_millis(ms: i64) -> String {
    let dt: DateTime<Utc> = DateTime::from_timestamp_millis(ms).unwrap_or_default();
    dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// `Math.random().toString(36).slice(2, 2 + n)`: n base-36 digits of pseudo-randomness.
fn rand_base36(n: usize) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::with_capacity(n);
    let mut bits = RandomState::new().build_hasher();
    bits.write_u64(now_millis() as u64);
    let mut x = bits.finish();
    for _ in 0..n {
        out.push(char::from_digit((x % 36) as u32, 36).expect("base36 digit"));
        x /= 36;
        if x == 0 {
            x = RandomState::new().build_hasher().finish();
        }
    }
    out
}

/// `Date.now().toString(36).slice(-n)`.
fn millis_base36_tail(n: usize) -> String {
    let s = to_base36(now_millis() as u64);
    if s.len() > n {
        s[s.len() - n..].to_string()
    } else {
        s
    }
}

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Port of `uniqueSuffix()`: time + monotonic counter (mod 1679616) + randomness.
fn unique_suffix() -> String {
    let prev = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let counter = (prev + 1) % 1_679_616;
    let counter36 = format!("{:0>2}", to_base36(counter));
    format!("{}{}{}", millis_base36_tail(4), counter36, rand_base36(2))
}

/// `trace_<ms>_<rand4>` as built by the TS.
fn trace_id() -> String {
    format!("trace_{}_{}", now_millis(), rand_base36(4))
}

/// Port of `cypherString`: single-quoted Cypher literal with backslash, quote and control escapes.
pub fn cypher_string(value: &str) -> String {
    let raw = value
        .replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("'{}'", raw)
}

/// `.toLowerCase().replace(/[^a-z0-9]+/g, '_').replace(/^_|_$/g, '').slice(0, max)`.
fn slugify(name: &str, max: usize) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for c in js_lower(name).chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('_');
            in_run = true;
        }
    }
    let trimmed = out.trim_matches('_');
    trimmed.chars().take(max).collect()
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// Raised when a commit carries a stale `baseVersion` and touches something another agent changed
/// since that version (optimistic concurrency control). Serializes exactly like the TS error object
/// (`subtopicId, baseVersion, currentVersion, conflictingKeys, code, name`), so the HTTP layer can
/// return it as the 409 body.
#[derive(Debug, Clone, PartialEq)]
pub struct OccConflictError {
    pub subtopic_id: String,
    pub base_version: f64,
    pub current_version: i64,
    pub conflicting_keys: Vec<String>,
}

impl OccConflictError {
    pub const CODE: &'static str = "OCC_CONFLICT";

    pub fn new(subtopic_id: &str, base_version: f64, current_version: i64, conflicting_keys: Vec<String>) -> Self {
        Self {
            subtopic_id: subtopic_id.to_string(),
            base_version,
            current_version,
            conflicting_keys,
        }
    }

    /// The error message (same text as the TS `Error#message`).
    pub fn message(&self) -> String {
        format!(
            "OCC conflict on {}: base v{} is stale (current v{}); overlapping changes: {}. Re-read the sub-topic and rebase.",
            self.subtopic_id,
            to_js_string(self.base_version),
            self.current_version,
            self.conflicting_keys.join(", ")
        )
    }

    /// The JSON body a 409 response should carry (matches `JSON.stringify(err)` in the TS).
    pub fn to_json_body(&self) -> Value {
        serde_json::to_value(self).expect("serializable")
    }
}

impl std::fmt::Display for OccConflictError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for OccConflictError {}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OccConflictBody<'a> {
    subtopic_id: &'a str,
    base_version: f64,
    current_version: i64,
    conflicting_keys: &'a [String],
    code: &'static str,
    name: &'static str,
}

impl Serialize for OccConflictError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        OccConflictBody {
            subtopic_id: &self.subtopic_id,
            base_version: self.base_version,
            current_version: self.current_version,
            conflicting_keys: &self.conflicting_keys,
            code: Self::CODE,
            name: "OccConflictError",
        }
        .serialize(serializer)
    }
}

/// Every error the engine returns. `Occ` maps to HTTP 409; `Message` carries the TS `Error` text.
#[derive(Debug, Error)]
pub enum EngineError {
    #[error(transparent)]
    Occ(#[from] OccConflictError),
    #[error("{0}")]
    Message(String),
}

impl EngineError {
    fn msg(text: impl Into<String>) -> Self {
        EngineError::Message(text.into())
    }
}

pub type EngineResult<T> = Result<T, EngineError>;

// ---------------------------------------------------------------------------------------------
// Public option, result and parameter types
// ---------------------------------------------------------------------------------------------

/// Persistence and initial-state options (`new GraphMemoryEngine({ persist, initialState })`).
#[derive(Debug, Clone, Default)]
pub struct EngineOptions {
    /// `false` keeps everything in memory and never touches disk. Default `true`.
    pub persist: Option<bool>,
    /// State to start from instead of the on-disk / seed state.
    pub initial_state: Option<GraphMemoryState>,
    /// Override of `ENGRAM_DATA_DIR`. `None` resolves it from the environment like the TS does.
    pub data_dir: Option<PathBuf>,
}

impl EngineOptions {
    /// Purely in-memory engine (tests, benchmarks).
    pub fn in_memory() -> Self {
        Self { persist: Some(false), initial_state: None, data_dir: None }
    }

    /// In-memory engine seeded with `state` (benchmarks).
    pub fn in_memory_with(state: GraphMemoryState) -> Self {
        Self { persist: Some(false), initial_state: Some(state), data_dir: None }
    }
}

/// `DATA_DIR`: `ENGRAM_DATA_DIR` (resolved), else `/tmp/engram_data` on Vercel, else `./data`.
pub fn default_data_dir() -> PathBuf {
    match std::env::var("ENGRAM_DATA_DIR") {
        Ok(d) if !d.is_empty() => absolute(Path::new(&d)),
        _ => {
            if std::env::var("VERCEL").map(|v| !v.is_empty()).unwrap_or(false) {
                PathBuf::from("/tmp/engram_data")
            } else {
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join("data")
            }
        }
    }
}

fn absolute(p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(p)
    }
}

/// Workspace template for [`CreateWorkspaceParams`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceTemplate {
    Blank,
    EnterpriseSample,
}

#[derive(Debug, Clone)]
pub struct CreateWorkspaceParams {
    pub name: String,
    pub description: String,
    pub template: Option<WorkspaceTemplate>,
}

/// Token accounting for one agent (`getAgentActiveTokens`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTokenStats {
    pub summary_index_tokens: i64,
    pub mounted_subtopic_tokens: i64,
    pub total_active_tokens: i64,
    pub unloaded_graph_tokens: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchModelResult {
    pub step: PagingTraceStep,
    pub previous_model: String,
    pub new_model: String,
    pub preserved_subtopics: Vec<String>,
    pub preserved_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossTopicHint {
    pub edge: MemoryEdge,
    pub external_node: MemoryNode,
    pub external_subtopic: SubTopic,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutResult {
    pub step: PagingTraceStep,
    pub subtopic: SubTopic,
    pub nodes: Vec<MemoryNode>,
    pub edges: Vec<MemoryEdge>,
    pub cross_topic_hints: Vec<CrossTopicHint>,
}

/// A new node in a commit (`mutateSubtopicGraph.newNodes[]`).
#[derive(Debug, Clone, PartialEq)]
pub struct NewNodeSpec {
    pub title: String,
    pub content: String,
    pub kind: MemoryNodeKind,
    pub confidence: Option<f64>,
    pub connect_to_node_id: Option<String>,
    pub relation_type: Option<EdgeRelationType>,
    pub edge_rationale: Option<String>,
}

impl NewNodeSpec {
    pub fn new(title: &str, content: &str, kind: MemoryNodeKind) -> Self {
        Self {
            title: title.to_string(),
            content: content.to_string(),
            kind,
            confidence: None,
            connect_to_node_id: None,
            relation_type: None,
            edge_rationale: None,
        }
    }
}

/// An update to an existing node in a commit (`mutateSubtopicGraph.updatedNodes[]`).
#[derive(Debug, Clone, PartialEq)]
pub struct UpdatedNodeSpec {
    pub node_id: String,
    pub title: Option<String>,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MutateParams {
    pub agent_id: String,
    pub subtopic_id: String,
    pub new_nodes: Vec<NewNodeSpec>,
    pub updated_nodes: Vec<UpdatedNodeSpec>,
    pub updated_summary: String,
    pub commit_message: String,
    /// Sub-topic version the agent last read. When present the commit is checked with optimistic
    /// concurrency control; when `None` it is applied unchecked (last write wins).
    pub base_version: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OccStatus {
    /// "unchecked" | "clean" | "auto_merged"
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_version: Option<f64>,
    pub current_version: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MutateResult {
    pub step: PagingTraceStep,
    pub subtopic: SubTopic,
    pub created_nodes: Vec<MemoryNode>,
    pub created_edges: Vec<MemoryEdge>,
    pub occ: OccStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseResult {
    pub step: PagingTraceStep,
    pub subtopic: SubTopic,
}

/// A seed node supplied when creating a sub-topic or ingesting documents.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeSeed {
    pub title: String,
    pub content: String,
    pub kind: MemoryNodeKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateSubtopicParams {
    pub name: String,
    pub domain: String,
    pub summary: String,
    pub color: Option<String>,
    pub created_by_agent_id: Option<String>,
    pub initial_nodes: Vec<NodeSeed>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSubtopicResult {
    pub subtopic: SubTopic,
    pub step: PagingTraceStep,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SaveGraphPathParams {
    pub title: String,
    pub description: String,
    pub node_ids: Vec<String>,
    pub agent_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegisterModelParams {
    pub id: String,
    pub label: String,
    pub provider: ModelProvider,
    pub endpoint_route: Option<String>,
    pub context_budget_tokens: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateAgentParams {
    pub name: String,
    pub role: String,
    pub specialty: String,
    pub model_id: String,
    pub accent_color: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowStageSpec {
    pub agent_id: String,
    pub model_override_id: Option<String>,
    pub instruction: String,
    pub auto_release_after_stage: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SaveWorkflowParams {
    pub id: Option<String>,
    pub name: String,
    pub description: String,
    pub stages: Vec<WorkflowStageSpec>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IngestSubtopic {
    pub name: String,
    pub domain: String,
    pub summary: String,
    pub nodes: Vec<NodeSeed>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IngestParams {
    pub agent_id: Option<String>,
    pub document_title: String,
    pub subtopics: Vec<IngestSubtopic>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IngestResult {
    pub created_subtopics: Vec<SubTopic>,
    pub created_nodes_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_path: Option<SavedGraphPath>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegisterIdeParams {
    pub client_type: IdeClientType,
    pub agent_id: Option<String>,
    pub repo_branch: Option<String>,
    pub tool_called: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectResult {
    pub connected: bool,
    /// The database family the URL selected: `sqlite`, `postgres`, `mysql`, `mongodb`, `neo4j` or `redis`.
    pub kind: String,
    pub endpoint: String,
    pub message: String,
}


// ---------------------------------------------------------------------------------------------
// The engine
// ---------------------------------------------------------------------------------------------

pub struct GraphMemoryEngine {
    state: GraphMemoryState,
    persist: bool,
    data_dir: PathBuf,
    sink: Option<Box<dyn GraphSink>>,
    sink_failures: u32,
}

impl std::fmt::Debug for GraphMemoryEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GraphMemoryEngine")
            .field("root_graph_id", &self.state.root_graph_id)
            .field("persist", &self.persist)
            .field("data_dir", &self.data_dir)
            .finish_non_exhaustive()
    }
}

fn js_str_truthy(s: &str) -> bool {
    !s.is_empty()
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|v| js_str_truthy(v))
}

fn agent_status_for(mounted: usize) -> AgentStatus {
    if mounted > 0 {
        AgentStatus::PagedInReasoning
    } else {
        AgentStatus::Idle
    }
}

impl GraphMemoryEngine {
    /// Port of `new GraphMemoryEngine(options)`. Unlike the TS constructor it does not auto-connect to
    /// database; call [`GraphMemoryEngine::connect_database`] explicitly.
    pub fn new(options: EngineOptions) -> Self {
        let persist = options.persist.unwrap_or(true);
        let data_dir = options.data_dir.clone().unwrap_or_else(default_data_dir);
        let mut engine = Self {
            state: initial_graph_state(),
            persist,
            data_dir,
            sink: None,
            sink_failures: 0,
        };
        engine.state = match options.initial_state {
            Some(s) => s,
            None => engine.load_from_disk(),
        };
        engine.recalculate_token_counts();
        engine
    }

    /// Read-only view of the current state (no recalculation; use [`Self::get_state`] for the TS
    /// `getState()` semantics).
    pub fn state(&self) -> &GraphMemoryState {
        &self.state
    }

    /// Whether this engine writes to disk.
    pub fn persists(&self) -> bool {
        self.persist
    }

    /// The directory holding `graph_memory.json` and `workspaces/`.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn state_file(&self) -> PathBuf {
        self.data_dir.join(STATE_FILE_NAME)
    }

    fn workspaces_dir(&self) -> PathBuf {
        self.data_dir.join(WORKSPACES_DIR_NAME)
    }

    fn workspace_file_path(&self, workspace_id: &str) -> PathBuf {
        self.workspaces_dir()
            .join(format!("{}.json", replace_non_id_chars(workspace_id)))
    }

    /// Port of `normalizeLoadedState`: fills fields that older state files lack.
    fn normalize_loaded_state(&self, mut parsed: GraphMemoryState, ide_after: bool) -> GraphMemoryState {
        let seed = initial_graph_state();
        if parsed.available_models.is_empty() {
            parsed.available_models = supported_agent_models();
        }
        if parsed.workflows.is_empty() && parsed.root_graph_id == MAIN_WORKSPACE_ID {
            parsed.workflows = default_workflows();
        }
        let needs_sessions = match &parsed.connected_ide_sessions {
            None => true,
            Some(v) => v.is_empty(),
        };
        if needs_sessions {
            let first = parsed.agents.first().cloned().unwrap_or_else(|| seed.agents[0].clone());
            let second = parsed.agents.get(1).cloned().unwrap_or_else(|| first.clone());
            let now = iso_now();
            parsed.connected_ide_sessions = Some(vec![
                IdeClientSession {
                    id: "ide_claude_code_1".into(),
                    client_type: IdeClientType::CLAUDE_CODE_CLI,
                    workspace_name: parsed.root_graph_name.clone(),
                    repo_branch: "main".into(),
                    bound_agent_id: first.id.clone(),
                    bound_agent_name: first.name.clone(),
                    active_model: "Gemini 4 Hydrogen".into(),
                    last_tool_called: "engram_get_index".into(),
                    status: IdeSessionStatus::Connected,
                    connected_at: "2026-10-08T08:10:00Z".into(),
                    last_heartbeat_at: now.clone(),
                    total_calls: 4,
                },
                IdeClientSession {
                    id: "ide_openai_codex_1".into(),
                    client_type: IdeClientType::OPENAI_CODEX_CLI,
                    workspace_name: parsed.root_graph_name.clone(),
                    repo_branch: "feat/graph-memory".into(),
                    bound_agent_id: second.id.clone(),
                    bound_agent_name: second.name.clone(),
                    active_model: "Gemini 3.1 Flash Lite".into(),
                    last_tool_called: "engram_checkout_subtopic".into(),
                    status: IdeSessionStatus::Connected,
                    connected_at: "2026-10-08T08:15:00Z".into(),
                    last_heartbeat_at: now,
                    total_calls: 3,
                },
            ]);
        }
        parsed.agents = parsed
            .agents
            .into_iter()
            .enumerate()
            .map(|(idx, mut ag)| {
                let fallback = seed.agents.get(idx).unwrap_or(&seed.agents[0]);
                if ag.active_model_id.is_empty() {
                    ag.active_model_id = fallback.active_model_id.clone();
                }
                if ag.active_model_label.is_empty() {
                    ag.active_model_label = fallback.active_model_label.clone();
                }
                ag
            })
            .collect();
        for t in parsed.trace_history.iter_mut() {
            if t.active_model.is_empty() {
                t.active_model = "Gemini 4 Hydrogen".into();
            }
        }
        parsed.ide_sessions_after_workspaces = ide_after;
        parsed
    }

    /// Port of `loadFromDisk`.
    fn load_from_disk(&mut self) -> GraphMemoryState {
        if !self.persist {
            return initial_graph_state();
        }
        let _ = fs::create_dir_all(self.workspaces_dir());
        let state_file = self.state_file();
        if state_file.exists() {
            match fs::read_to_string(&state_file) {
                Ok(raw) => match serde_json::from_str::<Value>(&raw) {
                    Ok(value) => {
                        let looks_valid = value
                            .get("rootGraphId")
                            .and_then(Value::as_str)
                            .is_some_and(js_str_truthy)
                            && value.get("subtopics").is_some_and(Value::is_array);
                        if looks_valid {
                            let after = sessions_after_workspaces_in(&value);
                            if let Ok(parsed) = serde_json::from_value::<GraphMemoryState>(value) {
                                return self.normalize_loaded_state(parsed, after);
                            }
                        }
                    }
                    Err(parse_err) => {
                        // Keep the unreadable file instead of silently overwriting it with the seed state.
                        let backup = PathBuf::from(format!("{}.corrupt-{}", state_file.display(), now_millis()));
                        match fs::copy(&state_file, &backup) {
                            Ok(_) => eprintln!(
                                "Graph state was unreadable; backed it up to {}: {}",
                                backup.display(),
                                parse_err
                            ),
                            Err(e) => eprintln!("Failed to load existing graph state, initializing fresh state: {}", e),
                        }
                    }
                },
                Err(e) => eprintln!("Failed to load existing graph state, initializing fresh state: {}", e),
            }
        }
        let initial = initial_graph_state();
        self.save_state(&initial);
        initial
    }

    /// Atomic write: `<file>.<pid>.tmp` then rename.
    fn write_file_atomic(file: &Path, contents: &str) -> std::io::Result<()> {
        let tmp = PathBuf::from(format!("{}.{}.tmp", file.display(), std::process::id()));
        fs::write(&tmp, contents)?;
        fs::rename(&tmp, file)
    }

    /// Port of `saveToDisk(stateToSave)`: writes the root file and the per-workspace file.
    fn save_state(&self, state: &GraphMemoryState) {
        if !self.persist {
            return;
        }
        let result = (|| -> std::io::Result<()> {
            fs::create_dir_all(self.workspaces_dir())?;
            let json = to_js_pretty(&state.to_json_value());
            Self::write_file_atomic(&self.state_file(), &json)?;
            Self::write_file_atomic(&self.workspace_file_path(&state.root_graph_id), &json)?;
            Ok(())
        })();
        if let Err(e) = result {
            eprintln!("Failed to persist graph state to disk: {}", e);
        }
    }

    fn save_to_disk(&self) {
        self.save_state(&self.state);
    }

    /// Port of `listWorkspaces`.
    pub fn list_workspaces(&self) -> Vec<WorkspaceMetadata> {
        if self.persist {
            let _ = fs::create_dir_all(self.workspaces_dir());
        }
        let mut list: Vec<WorkspaceMetadata> = Vec::new();
        if self.persist {
            if let Ok(entries) = fs::read_dir(self.workspaces_dir()) {
                let mut files: Vec<String> = entries
                    .filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|f| f.ends_with(".json"))
                    .collect();
                // readdir order is sorted by name (libuv scandir)
                files.sort();
                for file in files {
                    let path = self.workspaces_dir().join(&file);
                    let Ok(raw) = fs::read_to_string(&path) else { continue };
                    let Ok(ws) = serde_json::from_str::<Value>(&raw) else { continue };
                    let Some(id) = ws.get("rootGraphId").and_then(Value::as_str).filter(|s| js_str_truthy(s)) else {
                        continue;
                    };
                    let count = |key: &str| ws.get(key).and_then(Value::as_array).map(|a| a.len() as i64).unwrap_or(0);
                    let mtime = fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .map(|t| iso_from_millis(
                            t.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0),
                        ))
                        .unwrap_or_else(|_| iso_now());
                    list.push(WorkspaceMetadata {
                        id: id.to_string(),
                        name: ws.get("rootGraphName").and_then(Value::as_str).unwrap_or_default().to_string(),
                        description: ws
                            .get("rootGraphDescription")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        subtopic_count: count("subtopics"),
                        node_count: count("nodes"),
                        agent_count: count("agents"),
                        updated_at: mtime,
                    });
                }
            }
        }
        if !list.iter().any(|w| w.id == self.state.root_graph_id) {
            list.insert(
                0,
                WorkspaceMetadata {
                    id: self.state.root_graph_id.clone(),
                    name: self.state.root_graph_name.clone(),
                    description: self.state.root_graph_description.clone(),
                    subtopic_count: self.state.subtopics.len() as i64,
                    node_count: self.state.nodes.len() as i64,
                    agent_count: self.state.agents.len() as i64,
                    updated_at: iso_now(),
                },
            );
        }
        list
    }

    /// Port of `switchWorkspace`.
    pub fn switch_workspace(&mut self, workspace_id: &str) -> EngineResult<&GraphMemoryState> {
        let ws_path = self.workspace_file_path(workspace_id);
        if !ws_path.exists() {
            if workspace_id == MAIN_WORKSPACE_ID {
                self.state = initial_graph_state();
                self.save_to_disk();
                return Ok(self.get_state());
            }
            return Err(EngineError::msg(format!("Workspace \"{}\" not found.", workspace_id)));
        }
        let raw = fs::read_to_string(&ws_path).map_err(|e| EngineError::msg(e.to_string()))?;
        let value: Value = serde_json::from_str(&raw).map_err(|e| EngineError::msg(e.to_string()))?;
        let after = sessions_after_workspaces_in(&value);
        let parsed: GraphMemoryState =
            serde_json::from_value(value).map_err(|e| EngineError::msg(e.to_string()))?;
        self.state = self.normalize_loaded_state(parsed, after);
        self.recalculate_token_counts();
        self.save_to_disk();
        Ok(self.get_state())
    }

    /// Port of `createWorkspace`.
    pub fn create_workspace(&mut self, params: CreateWorkspaceParams) -> &GraphMemoryState {
        let slug: String = slugify(&params.name, 18);
        let slug = if slug.is_empty() { "project".to_string() } else { slug };
        let id = format!("ws_{}_{}", slug, millis_base36_tail(4));

        if params.template == Some(WorkspaceTemplate::EnterpriseSample) {
            let mut cloned = initial_graph_state();
            cloned.root_graph_id = id;
            cloned.root_graph_name = js_trim(&params.name).to_string();
            let desc = js_trim(&params.description);
            if !desc.is_empty() {
                cloned.root_graph_description = desc.to_string();
            }
            self.state = cloned;
        } else {
            self.state = create_blank_workspace_state(
                &id,
                js_trim(&params.name),
                js_trim(&params.description),
            );
        }
        self.recalculate_token_counts();
        self.save_to_disk();
        self.get_state()
    }

    /// Port of `importWorkspaceJson`. Validation messages match the TS.
    pub fn import_workspace_json(&mut self, raw: &Value) -> EngineResult<&GraphMemoryState> {
        const INVALID: &str = "Invalid workspace JSON: must include subtopics and nodes arrays.";
        let obj = raw.as_object().ok_or_else(|| EngineError::msg(INVALID))?;
        let subtopics = obj.get("subtopics").and_then(Value::as_array).ok_or_else(|| EngineError::msg(INVALID))?;
        let nodes = obj.get("nodes").and_then(Value::as_array).ok_or_else(|| EngineError::msg(INVALID))?;
        let is_str = |v: Option<&Value>| v.and_then(Value::as_str).is_some_and(|s| js_len(s) > 0 && js_len(s) <= 200);

        let mut sub_ids: IndexSet<String> = IndexSet::new();
        for sub in subtopics {
            let ok = sub.is_object()
                && is_str(sub.get("id"))
                && is_str(sub.get("name"))
                && sub.get("summary").is_some_and(Value::is_string);
            if !ok {
                return Err(EngineError::msg(
                    "Invalid workspace JSON: each subtopic needs string id, name and summary.",
                ));
            }
            sub_ids.insert(sub["id"].as_str().unwrap_or_default().to_string());
        }
        let node_error = "Invalid workspace JSON: each node needs string id, title, content and a subtopicId that exists.";
        let mut node_ids: IndexSet<String> = IndexSet::new();
        for node in nodes {
            let sub_ref = node.get("subtopicId").and_then(Value::as_str).unwrap_or_default();
            let ok = node.is_object()
                && is_str(node.get("id"))
                && is_str(node.get("subtopicId"))
                && sub_ids.contains(sub_ref)
                && node.get("title").is_some_and(Value::is_string)
                && node.get("content").is_some_and(Value::is_string);
            if !ok {
                return Err(EngineError::msg(node_error));
            }
            node_ids.insert(node["id"].as_str().unwrap_or_default().to_string());
        }
        if let Some(edges) = obj.get("edges") {
            let edges = edges
                .as_array()
                .ok_or_else(|| EngineError::msg("Invalid workspace JSON: edges must be an array."))?;
            for e in edges {
                let src = e.get("sourceId").and_then(Value::as_str).unwrap_or_default();
                let tgt = e.get("targetId").and_then(Value::as_str).unwrap_or_default();
                if !e.is_object() || !node_ids.contains(src) || !node_ids.contains(tgt) {
                    return Err(EngineError::msg(
                        "Invalid workspace JSON: every edge must reference existing node ids.",
                    ));
                }
            }
        }

        // {...INITIAL, ...rawState, rootGraphId: ..., rootGraphName: ...}
        let mut merged = serde_json::to_value(initial_graph_state()).expect("serializable");
        let merged_obj = merged.as_object_mut().expect("object");
        for (k, v) in obj {
            merged_obj.insert(k.clone(), v.clone());
        }
        let truthy_str = |key: &str| obj.get(key).and_then(Value::as_str).filter(|s| js_str_truthy(s)).map(str::to_string);
        merged_obj.insert(
            "rootGraphId".into(),
            Value::String(truthy_str("rootGraphId").unwrap_or_else(|| {
                format!("ws_imported_{}", millis_base36_tail(4))
            })),
        );
        merged_obj.insert(
            "rootGraphName".into(),
            Value::String(truthy_str("rootGraphName").unwrap_or_else(|| "Imported Corporate Graph".into())),
        );
        let after = sessions_after_workspaces_in(&merged);
        let parsed: GraphMemoryState = serde_json::from_value(merged)
            .map_err(|e| EngineError::msg(format!("Invalid workspace JSON: {}", e)))?;
        self.state = self.normalize_loaded_state(parsed, after);
        self.recalculate_token_counts();
        self.save_to_disk();
        Ok(self.get_state())
    }

    /// Port of `recalculateTokenCounts`.
    pub fn recalculate_token_counts(&mut self) {
        let state = &mut self.state;
        for sub in state.subtopics.iter_mut() {
            let anchors = extract_entity_anchors(&sub.id, &state.nodes);
            sub.summary_token_count = estimate_tokens(&format!(
                "{} ({}): {} [Anchors: {}]",
                sub.name,
                sub.domain,
                sub.summary,
                anchors.join(", ")
            ));
            let mut full = sub.summary_token_count;
            for node in state.nodes.iter_mut().filter(|n| n.subtopic_id == sub.id) {
                node.token_count = estimate_tokens(&format!("{} [{}]: {}", node.title, node.kind.as_str(), node.content));
                full += node.token_count;
            }
            sub.full_token_count = full;
        }
    }

    /// Port of `extractEntityAnchorsForSubtopic` (the nodes default to the engine's own nodes).
    pub fn extract_entity_anchors_for_subtopic(&self, subtopic_id: &str, nodes: Option<&[MemoryNode]>) -> Vec<String> {
        extract_entity_anchors(subtopic_id, nodes.unwrap_or(&self.state.nodes))
    }

    /// Port of `getState()`: recalculates token counts and attaches the workspace list.
    pub fn get_state(&mut self) -> &GraphMemoryState {
        self.recalculate_token_counts();
        let workspaces = self.list_workspaces();
        self.state.workspaces = Some(workspaces);
        &self.state
    }

    /// Port of `resetToDefault`.
    pub fn reset_to_default(&mut self) -> &GraphMemoryState {
        self.state = initial_graph_state();
        self.recalculate_token_counts();
        self.save_to_disk();
        &self.state
    }

    // -----------------------------------------------------------------------------------------
    // Database mirroring (the connection itself lives in crate::db)
    // -----------------------------------------------------------------------------------------

    /// Port of the TS `connectdatabase`. `connect` opens the mirror for `url` (see `crate::db::connect`),
    /// then the whole state is written to it.
    pub fn connect_database<F>(&mut self, url: &str, connect: F) -> EngineResult<ConnectResult>
    where
        F: FnOnce(&str) -> Result<Box<dyn GraphSink>, String>,
    {
        self.sink = None;
        match connect(url) {
            Ok(sink) => {
                let kind = sink.kind().to_string();
                let endpoint = sink.endpoint().to_string();
                self.sink = Some(sink);
                self.state.db_connected = true;
                self.state.db_kind = kind.clone();
                self.state.db_endpoint = endpoint.clone();
                match self.sync_all_to_database() {
                    Ok(()) => {
                        self.save_to_disk();
                        Ok(ConnectResult {
                            connected: true,
                            kind: kind.clone(),
                            endpoint: endpoint.clone(),
                            message: format!("Connected to {} database ({}) and synced the graph.", kind, endpoint),
                        })
                    }
                    Err(msg) => Err(self.connect_failed(&endpoint, &msg)),
                }
            }
            Err(msg) => Err(self.connect_failed(&crate::db::redact_url(url), &msg)),
        }
    }

    fn connect_failed(&mut self, endpoint: &str, msg: &str) -> EngineError {
        self.sink = None;
        self.sink_failures = 0;
        self.state.db_connected = false;
        self.state.db_kind = EMBEDDED_KIND.to_string();
        self.state.db_endpoint = EMBEDDED_ENDPOINT.to_string();
        self.save_to_disk();
        let reason = if msg.is_empty() { "Connection refused" } else { msg };
        EngineError::msg(format!("Could not connect to database at {}: {}", endpoint, reason))
    }

    /// Port of the TS run-on-database method: applies the ops to the mirror. Failures are logged; three in a
    /// row drop the connection so the state reports what is really happening.
    fn mirror(&mut self, ops: &[MirrorOp]) {
        if ops.is_empty() || self.sink.is_none() || !self.state.db_connected {
            return;
        }
        let result = match self.sink.as_mut() {
            Some(sink) => sink.apply(ops),
            None => return,
        };
        match result {
            Ok(()) => self.sink_failures = 0,
            Err(msg) => {
                eprintln!("Database live write warning: {}", msg);
                self.sink_failures += 1;
                if self.sink_failures >= 3 {
                    self.drop_sink();
                }
            }
        }
    }

    fn drop_sink(&mut self) {
        self.sink = None;
        self.sink_failures = 0;
        self.state.db_connected = false;
        self.state.db_kind = EMBEDDED_KIND.to_string();
        self.state.db_endpoint = EMBEDDED_ENDPOINT.to_string();
        self.save_to_disk();
    }

    /// Port of the TS `syncAllTodatabase`: clears the mirror and writes a full snapshot of the state.
    pub fn sync_all_to_database(&mut self) -> Result<(), String> {
        if self.sink.is_none() || !self.state.db_connected {
            return Ok(());
        }
        let ops = snapshot_ops(&self.state);
        let Some(sink) = self.sink.as_mut() else { return Ok(()) };
        sink.reset()?;
        sink.apply(&ops)
    }

    fn find_agent_index(&self, agent_id: &str) -> Option<usize> {
        self.state.agents.iter().position(|a| a.id == agent_id)
    }

    fn agent_or_error(&self, agent_id: &str) -> EngineResult<usize> {
        self.find_agent_index(agent_id)
            .ok_or_else(|| EngineError::msg(format!("Agent {} not found", agent_id)))
    }

    /// Port of `getAgentActiveTokens`.
    pub fn get_agent_active_tokens(&mut self, agent_id: &str) -> AgentTokenStats {
        self.recalculate_token_counts();
        let summary_index_tokens: i64 = self.state.subtopics.iter().map(|s| s.summary_token_count).sum();
        let total_full_graph_tokens: i64 = self.state.subtopics.iter().map(|s| s.full_token_count).sum();

        let Some(agent_idx) = self.find_agent_index(agent_id) else {
            return AgentTokenStats {
                summary_index_tokens,
                mounted_subtopic_tokens: 0,
                total_active_tokens: summary_index_tokens,
                unloaded_graph_tokens: total_full_graph_tokens - summary_index_tokens,
            };
        };

        let mut mounted_subtopic_tokens = 0;
        for sub_id in &self.state.agents[agent_idx].mounted_subtopic_ids {
            if let Some(sub) = self.state.subtopics.iter().find(|s| &s.id == sub_id) {
                mounted_subtopic_tokens += (sub.full_token_count - sub.summary_token_count).max(0);
            }
        }
        let total_active_tokens = summary_index_tokens + mounted_subtopic_tokens;
        let unloaded_graph_tokens = (total_full_graph_tokens - total_active_tokens).max(0);
        AgentTokenStats {
            summary_index_tokens,
            mounted_subtopic_tokens,
            total_active_tokens,
            unloaded_graph_tokens,
        }
    }

    /// Port of `switchAgentModel`: hot-swaps the model without erasing any context.
    pub fn switch_agent_model(&mut self, agent_id: &str, new_model_id: &str) -> EngineResult<SwitchModelResult> {
        let agent_idx = self.agent_or_error(agent_id)?;
        let descriptor = self
            .state
            .available_models
            .iter()
            .find(|m| m.id == new_model_id)
            .cloned()
            .or_else(|| supported_agent_models().into_iter().find(|m| m.id == new_model_id))
            .ok_or_else(|| {
                EngineError::msg(format!(
                    "Unknown model \"{}\". Register it via POST /api/models before switching to it.",
                    new_model_id
                ))
            })?;

        let previous_model = self.state.agents[agent_idx].active_model_label.clone();
        let now = iso_now();
        let token_stats = self.get_agent_active_tokens(agent_id);

        let agent_id_owned = {
            let agent = &mut self.state.agents[agent_idx];
            agent.active_model_id = descriptor.id.clone();
            agent.active_model_label = descriptor.label.clone();
            agent.active_provider = descriptor.provider;
            agent.model_switch_count += 1;
            agent.last_active_at = now.clone();
            agent.id.clone()
        };
        for sub in self.state.subtopics.iter_mut() {
            for lease in sub.active_leases.iter_mut() {
                if lease.agent_id == agent_id_owned {
                    lease.active_model = descriptor.label.clone();
                }
            }
        }

        let agent = self.state.agents[agent_idx].clone();
        let cypher = format!(
            "MATCH (a:Agent {{id: {}}})\nSET a.activeModelId = {},\n    a.activeModelLabel = {},\n    a.activeProvider = {},\n    a.modelSwitchCount = {}\nWITH a OPTIONAL MATCH (a)-[lease:HOLDING_CONTEXT]->(s:SubTopic)\nSET lease.activeModel = {}\nRETURN a.id, a.activeModelLabel, collect(s.id) AS preservedLeases, a.activePathIds AS preservedPaths",
            cypher_string(&agent.id),
            cypher_string(&descriptor.id),
            json_string(&descriptor.label),
            json_string(descriptor.provider.as_str()),
            agent.model_switch_count,
            json_string(&descriptor.label)
        );
        let mut ops = vec![upsert_agent_op(&agent)];
        for sub in &self.state.subtopics {
            for lease in sub.active_leases.iter().filter(|l| l.agent_id == agent.id) {
                ops.push(relate_lease_op(&agent.id, &sub.id, lease));
            }
        }
        self.mirror(&ops);

        let agent_name = agent.name.clone();
        let mounted = agent.mounted_subtopic_ids.clone();
        let mounted_text = if mounted.is_empty() { "none".to_string() } else { mounted.join(", ") };
        let step = PagingTraceStep {
            id: trace_id(),
            step_number: self.state.trace_history.len() as i64 + 1,
            timestamp: now.clone(),
            agent_id: agent_id_owned.clone(),
            agent_name: agent_name.clone(),
            active_model: descriptor.label.clone(),
            phase: PagingPhase::ModelHotSwap,
            subtopic_id: None,
            subtopic_name: None,
            summary: format!(
                "Hot-swapped {} model: {} \u{2192} {} (0 context erased).",
                agent_name, previous_model, descriptor.label
            ),
            detail: format!(
                "Preserved {} sub-topic summaries, {} mounted sub-topic lease(s) [{}], and {} shared traversal paths in the database.",
                self.state.subtopics.len(),
                mounted.len(),
                mounted_text,
                self.state.saved_paths.len()
            ),
            cypher_query: cypher,
            active_tokens_before: token_stats.total_active_tokens,
            active_tokens_after: token_stats.total_active_tokens,
        };
        self.state.trace_history.push(step.clone());
        self.save_to_disk();

        Ok(SwitchModelResult {
            step,
            previous_model,
            new_model: descriptor.label.clone(),
            preserved_subtopics: mounted,
            preserved_paths: self.state.saved_paths.iter().map(|p| p.id.clone()).collect(),
        })
    }

    /// `path_<ms>` ids can collide within one millisecond (the TS has the same latent duplicate). A colliding
    /// id gets a `_2`, `_3`, ... suffix; ids that are not colliding are unchanged.
    fn unique_path_id(&self, base: String) -> String {
        if !self.state.saved_paths.iter().any(|p| p.id == base) {
            return base;
        }
        (2..)
            .map(|i| format!("{}_{}", base, i))
            .find(|candidate| !self.state.saved_paths.iter().any(|p| &p.id == candidate))
            .expect("unbounded search")
    }

    /// Port of `saveGraphPath`: persists a multi-hop traversal path for every model to reuse.
    pub fn save_graph_path(&mut self, params: SaveGraphPathParams) -> EngineResult<SavedGraphPath> {
        let agent_idx = self
            .find_agent_index(&params.agent_id)
            .or(if self.state.agents.is_empty() { None } else { Some(0) })
            .ok_or_else(|| EngineError::msg("No agents in workspace"))?;
        let valid_nodes: Vec<MemoryNode> = params
            .node_ids
            .iter()
            .filter_map(|id| self.state.nodes.iter().find(|n| &n.id == id).cloned())
            .collect();
        if valid_nodes.len() < 2 {
            return Err(EngineError::msg(
                "A graph traversal path requires at least 2 connected or sequential MemoryNodes.",
            ));
        }
        let mut subtopic_ids: IndexSet<String> = IndexSet::new();
        for n in &valid_nodes {
            subtopic_ids.insert(n.subtopic_id.clone());
        }
        let node_id_set: IndexSet<&str> = valid_nodes.iter().map(|n| n.id.as_str()).collect();
        let edge_ids: Vec<String> = self
            .state
            .edges
            .iter()
            .filter(|e| node_id_set.contains(e.source_id.as_str()) && node_id_set.contains(e.target_id.as_str()))
            .map(|e| e.id.clone())
            .collect();

        let path_id = self.unique_path_id(format!("path_{}", to_base36(now_millis() as u64)));
        let agent = &mut self.state.agents[agent_idx];
        let new_path = SavedGraphPath {
            id: path_id,
            title: js_trim(&params.title).to_string(),
            description: js_trim(&params.description).to_string(),
            subtopic_ids: subtopic_ids.into_iter().collect(),
            node_ids: valid_nodes.iter().map(|n| n.id.clone()).collect(),
            edge_ids,
            created_by_agent_id: agent.id.clone(),
            authored_by_model: agent.active_model_label.clone(),
            created_at: iso_now(),
        };
        self.state.saved_paths.insert(0, new_path.clone());
        if !agent.active_path_ids.contains(&new_path.id) {
            agent.active_path_ids.push(new_path.id.clone());
        }
        self.save_to_disk();
        Ok(new_path)
    }

    /// Port of `getAgentScopedGraphView`: the portable context bundle for an external model.
    pub fn get_agent_scoped_graph_view(&mut self, agent_id: &str) -> EngineResult<Value> {
        self.recalculate_token_counts();
        let agent_idx = self.agent_or_error(agent_id)?;
        let token_stats = self.get_agent_active_tokens(agent_id);
        let agent = self.state.agents[agent_idx].clone();
        let state = &self.state;

        let subtopic_directory: Vec<Value> = state
            .subtopics
            .iter()
            .map(|s| {
                let is_mounted = agent.mounted_subtopic_ids.contains(&s.id);
                let node_count = state.nodes.iter().filter(|n| n.subtopic_id == s.id).count();
                let anchors = extract_entity_anchors(&s.id, &state.nodes);
                let mut entry = Map::new();
                entry.insert("id".into(), json!(s.id));
                entry.insert("name".into(), json!(s.name));
                entry.insert("domain".into(), json!(s.domain));
                entry.insert("summary".into(), json!(s.summary));
                entry.insert("entityAnchors".into(), json!(anchors));
                entry.insert("version".into(), json!(s.version));
                entry.insert("lastUpdatedBy".into(), json!(s.last_updated_by));
                if let Some(m) = &s.last_updated_by_model {
                    entry.insert("lastUpdatedByModel".into(), json!(m));
                }
                entry.insert("updatedAt".into(), json!(s.updated_at));
                entry.insert("nodeCount".into(), json!(node_count));
                entry.insert("summaryTokenCount".into(), json!(s.summary_token_count));
                entry.insert("fullTokenCount".into(), json!(s.full_token_count));
                entry.insert(
                    "statusInAgentMemory".into(),
                    json!(if is_mounted { "PAGED_IN_MOUNTED" } else { "PAGED_OUT_SUMMARY_ONLY" }),
                );
                Value::Object(entry)
            })
            .collect();

        let closure = find_bridge_nodes_between_subtopics(
            &agent.mounted_subtopic_ids,
            &state.nodes,
            &state.edges,
            Some(agent.current_task.as_deref().unwrap_or("")),
        );

        let task = agent.current_task.clone().unwrap_or_default();
        let mounted_details: Vec<Value> = state
            .subtopics
            .iter()
            .filter(|s| agent.mounted_subtopic_ids.contains(&s.id))
            .map(|s| {
                let raw_nodes: Vec<MemoryNode> = state.nodes.iter().filter(|n| n.subtopic_id == s.id).cloned().collect();
                let projected = project_subtopic_nodes(&raw_nodes, &state.edges, &task, 8);
                let node_ids: IndexSet<&str> = raw_nodes.iter().map(|n| n.id.as_str()).collect();
                let edges: Vec<&MemoryEdge> = state
                    .edges
                    .iter()
                    .filter(|e| node_ids.contains(e.source_id.as_str()) || node_ids.contains(e.target_id.as_str()))
                    .collect();
                json!({
                    "subtopicId": s.id,
                    "subtopicName": s.name,
                    "version": s.version,
                    "summary": s.summary,
                    "nodes": projected.full_nodes,
                    "stubNodes": projected.stub_nodes,
                    "edges": edges,
                })
            })
            .collect();

        Ok(json!({
            "agent": agent,
            "rootGraphId": state.root_graph_id,
            "tokenStats": token_stats,
            "subtopicDirectory": subtopic_directory,
            "mountedSubtopics": mounted_details,
            "autoMountedBridgeNodes": closure.bridge_nodes,
            "autoMountedBridgeEdges": closure.bridge_edges,
            "savedPaths": state.saved_paths,
            "universalToolSchemas": universal_tool_schemas(),
        }))
    }

    /// Port of `recordIndexScan`.
    pub fn record_index_scan(&mut self, agent_id: &str, reason: &str) -> EngineResult<PagingTraceStep> {
        let agent_idx = self.agent_or_error(agent_id)?;
        {
            let agent = &mut self.state.agents[agent_idx];
            agent.status = AgentStatus::InspectingIndex;
            agent.last_active_at = iso_now();
        }
        let total_active = self.get_agent_active_tokens(agent_id).total_active_tokens;
        let cypher = format!(
            "MATCH (g:RootGraph {{id: {}}})-[:HAS_SUBTOPIC]->(s:SubTopic)\nOPTIONAL MATCH (p:TraversalPath)\nRETURN s.id, s.name, s.domain, s.summary, s.version, collect(DISTINCT p.id) AS sharedPaths\nORDER BY s.id",
            cypher_string(&self.state.root_graph_id)
        );
        let agent = &self.state.agents[agent_idx];
        let step = PagingTraceStep {
            id: trace_id(),
            step_number: self.state.trace_history.len() as i64 + 1,
            timestamp: iso_now(),
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            active_model: agent.active_model_label.clone(),
            phase: PagingPhase::IndexScan,
            subtopic_id: None,
            subtopic_name: None,
            summary: format!(
                "{} ({}) scanned RootGraph Summary Index ({} sub-topics, {} shared paths).",
                agent.name,
                agent.active_model_label,
                self.state.subtopics.len(),
                self.state.saved_paths.len()
            ),
            detail: reason.to_string(),
            cypher_query: cypher,
            active_tokens_before: total_active,
            active_tokens_after: total_active,
        };
        self.state.trace_history.push(step.clone());
        self.save_to_disk();
        Ok(step)
    }

    /// Port of `checkoutSubtopic`: pages a sub-topic's full nodes and edges into the agent's memory.
    pub fn checkout_subtopic(&mut self, agent_id: &str, subtopic_id: &str, reason: &str) -> EngineResult<CheckoutResult> {
        let agent_idx = self.agent_or_error(agent_id)?;
        let sub_idx = self
            .state
            .subtopics
            .iter()
            .position(|s| s.id == subtopic_id)
            .ok_or_else(|| EngineError::msg(format!("Sub-Topic {} not found in RootGraph", subtopic_id)))?;

        let before = self.get_agent_active_tokens(agent_id);
        let now = iso_now();
        {
            let agent = &mut self.state.agents[agent_idx];
            if !agent.mounted_subtopic_ids.iter().any(|m| m == subtopic_id) {
                agent.mounted_subtopic_ids.push(subtopic_id.to_string());
            }
            agent.status = AgentStatus::PagedInReasoning;
            agent.last_active_at = now.clone();
        }
        let lease = {
            let agent = &self.state.agents[agent_idx];
            SubTopicLease {
                agent_id: agent.id.clone(),
                agent_name: agent.name.clone(),
                active_model: agent.active_model_label.clone(),
                checked_out_at: now.clone(),
                reason: reason.to_string(),
            }
        };
        {
            let sub = &mut self.state.subtopics[sub_idx];
            match sub.active_leases.iter().position(|l| l.agent_id == agent_id) {
                Some(i) => sub.active_leases[i] = lease,
                None => sub.active_leases.push(lease),
            }
        }
        let after = self.get_agent_active_tokens(agent_id);

        let subtopic = self.state.subtopics[sub_idx].clone();
        let sub_nodes: Vec<MemoryNode> = self
            .state
            .nodes
            .iter()
            .filter(|n| n.subtopic_id == subtopic.id)
            .cloned()
            .collect();
        let sub_node_ids: IndexSet<&str> = sub_nodes.iter().map(|n| n.id.as_str()).collect();
        let related_edges: Vec<MemoryEdge> = self
            .state
            .edges
            .iter()
            .filter(|e| sub_node_ids.contains(e.source_id.as_str()) || sub_node_ids.contains(e.target_id.as_str()))
            .cloned()
            .collect();

        let mut cross_topic_hints = Vec::new();
        for edge in &related_edges {
            let other_id = if sub_node_ids.contains(edge.source_id.as_str()) {
                edge.target_id.as_str()
            } else {
                edge.source_id.as_str()
            };
            if sub_node_ids.contains(other_id) {
                continue;
            }
            if let Some(external_node) = self.state.nodes.iter().find(|n| n.id == other_id) {
                if let Some(external_sub) = self.state.subtopics.iter().find(|s| s.id == external_node.subtopic_id) {
                    cross_topic_hints.push(CrossTopicHint {
                        edge: edge.clone(),
                        external_node: external_node.clone(),
                        external_subtopic: external_sub.clone(),
                    });
                }
            }
        }

        let agent = self.state.agents[agent_idx].clone();
        let cypher = format!(
            "MATCH (a:Agent {{id: {}}}), (s:SubTopic {{id: {}}})\nMERGE (a)-[:HOLDING_CONTEXT {{checkedOutAt: {}, activeModel: {}, reason: {}}}]->(s)\nWITH s MATCH (s)-[:CONTAINS_MEMORY]->(m:MemoryNode)\nOPTIONAL MATCH (m)-[r]->(target:MemoryNode)\nRETURN s, collect(DISTINCT m) AS nodes, collect(DISTINCT r) AS edges",
            cypher_string(&agent.id),
            cypher_string(&subtopic.id),
            cypher_string(&now),
            json_string(&agent.active_model_label),
            json_string(reason)
        );
        let lease = [("checkedOutAt", json!(now)), ("activeModel", json!(agent.active_model_label)), ("reason", json!(reason))];
        let ops = vec![MirrorOp::Relate {
            kind: "HOLDING_CONTEXT".to_string(),
            from: agent.id.clone(),
            to: subtopic.id.clone(),
            props: props_map(lease.to_vec()),
        }];
        self.mirror(&ops);

        let step = PagingTraceStep {
            id: trace_id(),
            step_number: self.state.trace_history.len() as i64 + 1,
            timestamp: now,
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            active_model: agent.active_model_label.clone(),
            phase: PagingPhase::PageInCheckout,
            subtopic_id: Some(subtopic.id.clone()),
            subtopic_name: Some(subtopic.name.clone()),
            summary: format!(
                "Paged IN [{}] for {} on {} (+{} tokens).",
                subtopic.name,
                agent.name,
                agent.active_model_label,
                after.total_active_tokens - before.total_active_tokens
            ),
            detail: format!(
                "Reason: {}. Loaded {} MemoryNodes and {} edges into working memory.",
                reason,
                sub_nodes.len(),
                related_edges.len()
            ),
            cypher_query: cypher,
            active_tokens_before: before.total_active_tokens,
            active_tokens_after: after.total_active_tokens,
        };
        self.state.trace_history.push(step.clone());
        self.save_to_disk();

        Ok(CheckoutResult {
            step,
            subtopic,
            nodes: sub_nodes,
            edges: related_edges,
            cross_topic_hints,
        })
    }

    /// Port of `mutateSubtopicGraph`, including the optimistic concurrency check. A rejected commit
    /// returns `Err` and leaves the state untouched.
    pub fn mutate_subtopic_graph(&mut self, params: MutateParams) -> EngineResult<MutateResult> {
        let agent_idx = self
            .find_agent_index(&params.agent_id)
            .ok_or_else(|| EngineError::msg(format!("Agent {} not found", params.agent_id)))?;
        let sub_idx = self
            .state
            .subtopics
            .iter()
            .position(|s| s.id == params.subtopic_id)
            .ok_or_else(|| EngineError::msg(format!("Sub-Topic {} not found", params.subtopic_id)))?;

        // Keys this commit would modify (new nodes can never collide, so only updates and the summary count).
        let wants_summary = !params.updated_summary.is_empty() && js_len(js_trim(&params.updated_summary)) > 10;
        let mut touched_keys: Vec<String> = params
            .updated_nodes
            .iter()
            .filter(|u| {
                self.state
                    .nodes
                    .iter()
                    .any(|n| n.id == u.node_id && n.subtopic_id == params.subtopic_id)
            })
            .map(|u| u.node_id.clone())
            .collect();
        if wants_summary {
            touched_keys.push(SUMMARY_KEY.to_string());
        }

        let mut occ_status: &'static str = "unchecked";
        if let Some(base) = params.base_version {
            occ_status = "clean";
            let (current_version, sub_id) = {
                let sub = &self.state.subtopics[sub_idx];
                (sub.version, sub.id.clone())
            };
            if base > current_version as f64 {
                return Err(EngineError::msg(format!(
                    "baseVersion {} is newer than {} v{}.",
                    to_js_string(base),
                    sub_id,
                    current_version
                )));
            }
            if base < current_version as f64 {
                let sub = &self.state.subtopics[sub_idx];
                let intervening: Vec<&SubTopicSummaryRevision> =
                    sub.revision_history.iter().filter(|r| (r.version as f64) > base).collect();
                // Revisions written before OCC existed have no touchedKeys: treat them as touching everything.
                let known_history = intervening.len() as f64 == current_version as f64 - base
                    && intervening.iter().all(|r| r.touched_keys.is_some());
                let changed: IndexSet<&str> = intervening
                    .iter()
                    .flat_map(|r| r.touched_keys.iter().flatten().map(|k| k.as_str()))
                    .collect();
                let overlap: Vec<String> = if known_history {
                    touched_keys.iter().filter(|k| changed.contains(k.as_str())).cloned().collect()
                } else {
                    touched_keys.clone()
                };
                if !overlap.is_empty() {
                    return Err(OccConflictError::new(&sub_id, base, current_version, overlap).into());
                }
                occ_status = "auto_merged";
            }
        }

        let before = self.get_agent_active_tokens(&params.agent_id);
        let now = iso_now();
        {
            let agent = &mut self.state.agents[agent_idx];
            agent.status = AgentStatus::CommittingGraph;
            agent.last_active_at = now.clone();
            agent.total_commits += 1;
        }
        let agent = self.state.agents[agent_idx].clone();
        let sub_id_text = params.subtopic_id.clone();
        let node_prefix = sub_id_text.replacen("sub_", "", 1);

        let mut created_nodes: Vec<MemoryNode> = Vec::new();
        let mut created_edges: Vec<MemoryEdge> = Vec::new();

        for item in &params.new_nodes {
            let node = MemoryNode {
                id: format!("node_{}_{}", node_prefix, unique_suffix()),
                subtopic_id: params.subtopic_id.clone(),
                title: item.title.clone(),
                content: item.content.clone(),
                kind: item.kind,
                confidence: item.confidence.unwrap_or(0.96),
                created_by_agent_id: agent.id.clone(),
                authored_by_model: Some(agent.active_model_label.clone()),
                updated_at: now.clone(),
                token_count: estimate_tokens(&format!("{} [{}]: {}", item.title, item.kind.as_str(), item.content)),
            };
            self.state.nodes.push(node.clone());
            created_nodes.push(node.clone());

            let connect = non_empty(item.connect_to_node_id.clone());
            if let Some(target_id) = connect {
                let target = self.state.nodes.iter().find(|n| n.id == target_id).cloned();
                if let Some(target) = target {
                    let edge = MemoryEdge {
                        id: format!("edge_{}", unique_suffix()),
                        source_id: node.id.clone(),
                        target_id: target_id.clone(),
                        relation: item.relation_type.unwrap_or(EdgeRelationType::RelatesTo),
                        rationale: non_empty(item.edge_rationale.clone()).unwrap_or_else(|| params.commit_message.clone()),
                        created_by_agent_id: agent.id.clone(),
                        authored_by_model: Some(agent.active_model_label.clone()),
                        created_at: now.clone(),
                    };
                    self.state.edges.push(edge.clone());
                    created_edges.push(edge.clone());

                    // A cross-sub-topic link also records a persistent path for every model.
                    if target.subtopic_id != params.subtopic_id {
                        let auto_path_id = self.unique_path_id(format!("path_{}", millis_base36_tail(5)));
                        let auto_path = SavedGraphPath {
                            id: auto_path_id,
                            title: format!("{} \u{2192} {}", node.title, target.title),
                            description: format!(
                                "Cross-subtopic path ({} \u{2192} {}) persisted by {} ({}). Accessible to all models.",
                                params.subtopic_id, target.subtopic_id, agent.name, agent.active_model_label
                            ),
                            subtopic_ids: vec![params.subtopic_id.clone(), target.subtopic_id.clone()],
                            node_ids: vec![node.id.clone(), target.id.clone()],
                            edge_ids: vec![edge.id.clone()],
                            created_by_agent_id: agent.id.clone(),
                            authored_by_model: agent.active_model_label.clone(),
                            created_at: now.clone(),
                        };
                        self.state.saved_paths.insert(0, auto_path.clone());
                        let agent_mut = &mut self.state.agents[agent_idx];
                        if !agent_mut.active_path_ids.contains(&auto_path.id) {
                            agent_mut.active_path_ids.push(auto_path.id.clone());
                        }
                    }
                }
            }
        }

        for upd in &params.updated_nodes {
            let found = self
                .state
                .nodes
                .iter_mut()
                .find(|n| n.id == upd.node_id && n.subtopic_id == params.subtopic_id);
            if let Some(existing) = found {
                if let Some(title) = non_empty(upd.title.clone()) {
                    existing.title = title;
                }
                existing.content = upd.content.clone();
                existing.updated_at = now.clone();
                existing.created_by_agent_id = agent.id.clone();
                existing.authored_by_model = Some(agent.active_model_label.clone());
            }
        }

        if wants_summary {
            self.state.subtopics[sub_idx].summary = js_trim(&params.updated_summary).to_string();
        }
        {
            let sub = &mut self.state.subtopics[sub_idx];
            sub.version += 1;
            sub.updated_at = now.clone();
            sub.last_updated_by = agent.id.clone();
            sub.last_updated_by_model = Some(agent.active_model_label.clone());
            sub.revision_history.push(SubTopicSummaryRevision {
                version: sub.version,
                summary: sub.summary.clone(),
                updated_by_agent_id: agent.id.clone(),
                authored_by_model: agent.active_model_label.clone(),
                updated_at: now.clone(),
                commit_note: params.commit_message.clone(),
                touched_keys: Some(touched_keys),
            });
        }
        self.recalculate_token_counts();
        let after = self.get_agent_active_tokens(&params.agent_id);

        let node_create_cypher: Vec<String> = created_nodes
            .iter()
            .map(|n| {
                format!(
                    "CREATE (s)-[:CONTAINS_MEMORY]->(:MemoryNode {{id: {}, kind: {}, authoredByModel: {}, title: {}, content: {}}})",
                    cypher_string(&n.id),
                    cypher_string(n.kind.as_str()),
                    json_string(&agent.active_model_label),
                    json_string(&n.title),
                    json_string(&n.content)
                )
            })
            .collect();
        let sub = self.state.subtopics[sub_idx].clone();
        let mut cypher = format!("MATCH (s:SubTopic {{id: {}}})\n", cypher_string(&sub.id));
        if !node_create_cypher.is_empty() {
            cypher.push_str(&node_create_cypher.join("\n"));
            cypher.push('\n');
        }
        cypher.push_str(&format!(
            "SET s.summary = {},\n    s.version = {},\n    s.lastUpdatedBy = {},\n    s.lastUpdatedByModel = {},\n    s.updatedAt = {}\nRETURN s.id, s.version, s.summary",
            json_string(&sub.summary),
            sub.version,
            cypher_string(&agent.id),
            json_string(&agent.active_model_label),
            cypher_string(&now)
        ));
        let mut ops: Vec<MirrorOp> = Vec::new();
        for n in &created_nodes {
            ops.push(upsert_node_op(n));
            ops.push(relate_op("CONTAINS_MEMORY", &sub.id, &n.id));
        }
        ops.push(upsert_subtopic_op(&sub));
        self.mirror(&ops);

        let step = PagingTraceStep {
            id: trace_id(),
            step_number: self.state.trace_history.len() as i64 + 1,
            timestamp: now,
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            active_model: agent.active_model_label.clone(),
            phase: PagingPhase::GraphCommit,
            subtopic_id: Some(sub.id.clone()),
            subtopic_name: Some(sub.name.clone()),
            summary: format!(
                "{} ({}) committed +{} nodes, +{} edges to [{}] (v{}).",
                agent.name,
                agent.active_model_label,
                created_nodes.len(),
                created_edges.len(),
                sub.name,
                sub.version
            ),
            detail: format!("{} \u{2014} New Sub-Topic Summary: \"{}\"", params.commit_message, sub.summary),
            cypher_query: cypher,
            active_tokens_before: before.total_active_tokens,
            active_tokens_after: after.total_active_tokens,
        };
        self.state.trace_history.push(step.clone());
        self.save_to_disk();

        Ok(MutateResult {
            step,
            subtopic: sub.clone(),
            created_nodes,
            created_edges,
            occ: OccStatus {
                status: occ_status,
                base_version: params.base_version,
                current_version: sub.version,
            },
        })
    }

    /// Port of `releaseSubtopic`.
    pub fn release_subtopic(&mut self, agent_id: &str, subtopic_id: &str, reason: &str) -> EngineResult<ReleaseResult> {
        let agent_idx = self.agent_or_error(agent_id)?;
        let sub_idx = self
            .state
            .subtopics
            .iter()
            .position(|s| s.id == subtopic_id)
            .ok_or_else(|| EngineError::msg(format!("Sub-Topic {} not found", subtopic_id)))?;

        let before = self.get_agent_active_tokens(agent_id);
        let now = iso_now();
        {
            let agent = &mut self.state.agents[agent_idx];
            agent.mounted_subtopic_ids.retain(|id| id != subtopic_id);
            agent.status = agent_status_for(agent.mounted_subtopic_ids.len());
            agent.last_active_at = now.clone();
        }
        self.state.subtopics[sub_idx].active_leases.retain(|l| l.agent_id != agent_id);
        let after = self.get_agent_active_tokens(agent_id);
        let freed = (before.total_active_tokens - after.total_active_tokens).max(0);

        let agent = self.state.agents[agent_idx].clone();
        let sub = self.state.subtopics[sub_idx].clone();
        let cypher = format!(
            "MATCH (a:Agent {{id: {}}})-[lease:HOLDING_CONTEXT]->(s:SubTopic {{id: {}}})\nDELETE lease\nRETURN a.id AS agentId, s.id AS releasedSubtopic, s.version AS persistedVersion",
            cypher_string(&agent.id),
            cypher_string(&sub.id)
        );
        let ops = vec![MirrorOp::delete_edge("HOLDING_CONTEXT", &agent.id, &sub.id)];
        self.mirror(&ops);

        let step = PagingTraceStep {
            id: trace_id(),
            step_number: self.state.trace_history.len() as i64 + 1,
            timestamp: now,
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            active_model: agent.active_model_label.clone(),
            phase: PagingPhase::PageOutRelease,
            subtopic_id: Some(sub.id.clone()),
            subtopic_name: Some(sub.name.clone()),
            summary: format!("Sent [{}] back into the database (-{} tokens freed from working memory).", sub.name, freed),
            detail: format!(
                "{}. Context remains persisted in the database for any model (Claude, ChatGPT, Gemini) to check out next.",
                reason
            ),
            cypher_query: cypher,
            active_tokens_before: before.total_active_tokens,
            active_tokens_after: after.total_active_tokens,
        };
        self.state.trace_history.push(step.clone());
        self.save_to_disk();
        Ok(ReleaseResult { step, subtopic: sub })
    }

    /// Port of `createSubtopic`.
    pub fn create_subtopic(&mut self, params: CreateSubtopicParams) -> EngineResult<CreateSubtopicResult> {
        let now = iso_now();
        let agent_id = params.created_by_agent_id.clone().unwrap_or_else(|| "agent_atlas".to_string());
        let agent = self
            .state
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .or(self.state.agents.first())
            .cloned()
            .ok_or_else(|| EngineError::msg("No agents in workspace"))?;

        let slug = slugify(&params.name, 14);
        let subtopic_id = format!("sub_{}_{}", slug, millis_base36_tail(3));

        const PALETTE: &[&str] = &["#10B981", "#F59E0B", "#38BDF8", "#F43F5E", "#A855F7", "#14B8A6", "#6366F1"];
        let color = non_empty(params.color.clone())
            .unwrap_or_else(|| PALETTE[self.state.subtopics.len() % PALETTE.len()].to_string());
        let domain = {
            let d = js_trim(&params.domain);
            if d.is_empty() { "Specialized Context".to_string() } else { d.to_string() }
        };
        let summary = js_trim(&params.summary).to_string();

        let new_sub = SubTopic {
            id: subtopic_id.clone(),
            name: js_trim(&params.name).to_string(),
            domain,
            color,
            summary: summary.clone(),
            version: 1,
            updated_at: now.clone(),
            last_updated_by: agent.id.clone(),
            last_updated_by_model: Some(agent.active_model_label.clone()),
            summary_token_count: 0,
            full_token_count: 0,
            active_leases: vec![],
            revision_history: vec![SubTopicSummaryRevision {
                version: 1,
                summary: summary.clone(),
                updated_by_agent_id: agent.id.clone(),
                authored_by_model: agent.active_model_label.clone(),
                updated_at: now.clone(),
                commit_note: format!("Created new sub-topic partition in RootGraph via {}", agent.active_model_label),
                touched_keys: None,
            }],
        };
        self.state.subtopics.push(new_sub.clone());

        for n in &params.initial_nodes {
            if n.title.is_empty() || n.content.is_empty() {
                continue;
            }
            let title = js_trim(&n.title).to_string();
            let content = js_trim(&n.content).to_string();
            self.state.nodes.push(MemoryNode {
                id: format!("node_{}_{}", slug, rand_base36(4)),
                subtopic_id: new_sub.id.clone(),
                title,
                content,
                kind: n.kind,
                confidence: 0.97,
                created_by_agent_id: agent.id.clone(),
                authored_by_model: Some(agent.active_model_label.clone()),
                updated_at: now.clone(),
                token_count: estimate_tokens(&format!("{}: {}", n.title, n.content)),
            });
        }

        self.recalculate_token_counts();
        let total_active = self.get_agent_active_tokens(&agent.id).total_active_tokens;
        let created = self
            .state
            .subtopics
            .iter()
            .find(|s| s.id == subtopic_id)
            .cloned()
            .unwrap_or(new_sub);

        let cypher = format!(
            "MATCH (g:RootGraph {{id: {}}})\nCREATE (g)-[:HAS_SUBTOPIC]->(s:SubTopic {{\n  id: {},\n  name: {},\n  domain: {},\n  summary: {},\n  version: 1,\n  lastUpdatedByModel: {}\n}})\nRETURN s",
            cypher_string(&self.state.root_graph_id),
            cypher_string(&created.id),
            json_string(&created.name),
            json_string(&created.domain),
            json_string(&created.summary),
            json_string(&agent.active_model_label)
        );
        let root_id = self.state.root_graph_id.clone();
        let ops = vec![upsert_subtopic_op(&created), relate_op("HAS_SUBTOPIC", &root_id, &created.id)];
        self.mirror(&ops);

        let step = PagingTraceStep {
            id: trace_id(),
            step_number: self.state.trace_history.len() as i64 + 1,
            timestamp: now,
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            active_model: agent.active_model_label.clone(),
            phase: PagingPhase::SubtopicSplit,
            subtopic_id: Some(created.id.clone()),
            subtopic_name: Some(created.name.clone()),
            summary: format!("Created new Sub-Topic partition [{}] attached to RootGraph.", created.name),
            detail: format!(
                "Domain: {} · Authored by {} ({}) · Initial Summary: \"{}\"",
                created.domain, agent.name, agent.active_model_label, created.summary
            ),
            cypher_query: cypher,
            active_tokens_before: total_active,
            active_tokens_after: total_active,
        };
        self.state.trace_history.push(step.clone());
        self.save_to_disk();
        Ok(CreateSubtopicResult { subtopic: created, step })
    }

    /// Port of `recordRunResult`: keeps the 25 most recent runs.
    pub fn record_run_result(&mut self, run: AgentRunResult) {
        for agent_id in &run.involved_agent_ids {
            if let Some(ag) = self.state.agents.iter_mut().find(|a| &a.id == agent_id) {
                ag.status = agent_status_for(ag.mounted_subtopic_ids.len());
                ag.total_tasks_completed += 1;
                ag.current_task = None;
            }
        }
        self.state.run_history.insert(0, run);
        self.state.run_history.truncate(25);
        self.save_to_disk();
    }

    /// Port of `releaseAllLeases`: evicts every mounted sub-topic of every agent.
    pub fn release_all_leases(&mut self) -> Vec<PagingTraceStep> {
        let mut steps = Vec::new();
        for agent_idx in 0..self.state.agents.len() {
            let agent_id = self.state.agents[agent_idx].id.clone();
            let mounted = self.state.agents[agent_idx].mounted_subtopic_ids.clone();
            for sub_id in mounted {
                let Some(sub_idx) = self.state.subtopics.iter().position(|s| s.id == sub_id) else { continue };
                let before = self.get_agent_active_tokens(&agent_id).total_active_tokens;
                {
                    let agent = &mut self.state.agents[agent_idx];
                    agent.mounted_subtopic_ids.retain(|id| id != &sub_id);
                    agent.status = AgentStatus::Idle;
                }
                self.state.subtopics[sub_idx].active_leases.retain(|l| l.agent_id != agent_id);
                let after = self.get_agent_active_tokens(&agent_id).total_active_tokens;
                let agent = &self.state.agents[agent_idx];
                let sub = &self.state.subtopics[sub_idx];
                let step = PagingTraceStep {
                    id: trace_id(),
                    step_number: self.state.trace_history.len() as i64 + 1,
                    timestamp: iso_now(),
                    agent_id: agent.id.clone(),
                    agent_name: agent.name.clone(),
                    active_model: agent.active_model_label.clone(),
                    phase: PagingPhase::PageOutRelease,
                    subtopic_id: Some(sub.id.clone()),
                    subtopic_name: Some(sub.name.clone()),
                    summary: format!(
                        "Evicted [{}] from {} ({}) back to the database.",
                        sub.name, agent.name, agent.active_model_label
                    ),
                    detail: "Triggered context garbage collection sweep \u{2014} agent now holds only the Sub-Topic Summary Index."
                        .into(),
                    cypher_query: format!(
                        "MATCH (a:Agent {{id: {}}})-[lease:HOLDING_CONTEXT]->(s:SubTopic {{id: {}}}) DELETE lease",
                        cypher_string(&agent.id),
                        cypher_string(&sub.id)
                    ),
                    active_tokens_before: before,
                    active_tokens_after: after,
                };
                self.state.trace_history.push(step.clone());
                steps.push(step);
            }
        }
        self.save_to_disk();
        steps
    }

    /// Port of `generateExportCypherScript`.
    pub fn generate_export_cypher_script(&self) -> String {
        let s = &self.state;
        let root_id = json_string(&s.root_graph_id);
        let mut lines: Vec<String> = vec![
            "// EngramGraph \u{2014} Cypher export: Model-Agnostic Multi-Agent Memory Schema & Seed".to_string(),
            format!("// Generated at {}", iso_now()),
            "MATCH (n) DETACH DELETE n;".to_string(),
            String::new(),
            format!(
                "CREATE (root:RootGraph {{id: {}, name: {}}});",
                root_id,
                json_string(&s.root_graph_name)
            ),
            String::new(),
        ];
        for sub in &s.subtopics {
            let model = sub
                .last_updated_by_model
                .clone()
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "Claude 3.7 Sonnet".to_string());
            lines.push(format!("MATCH (root:RootGraph {{id: {}}})", root_id));
            lines.push(format!(
                "CREATE (root)-[:HAS_SUBTOPIC]->(:SubTopic {{id: {}, name: {}, domain: {}, summary: {}, version: {}, lastUpdatedByModel: {}, summaryTokenCount: {}, fullTokenCount: {}}});",
                json_string(&sub.id),
                json_string(&sub.name),
                json_string(&sub.domain),
                json_string(&sub.summary),
                sub.version,
                json_string(&model),
                sub.summary_token_count,
                sub.full_token_count
            ));
        }
        lines.push(String::new());
        for node in &s.nodes {
            let model = node
                .authored_by_model
                .clone()
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "Claude 3.7 Sonnet".to_string());
            lines.push(format!("MATCH (s:SubTopic {{id: {}}})", json_string(&node.subtopic_id)));
            lines.push(format!(
                "CREATE (s)-[:CONTAINS_MEMORY]->(:MemoryNode {{id: {}, title: {}, kind: {}, content: {}, authoredByModel: {}, confidence: {}, tokenCount: {}}});",
                json_string(&node.id),
                json_string(&node.title),
                json_string(node.kind.as_str()),
                json_string(&node.content),
                json_string(&model),
                to_js_string(node.confidence),
                node.token_count
            ));
        }
        lines.push(String::new());
        for edge in &s.edges {
            let model = edge
                .authored_by_model
                .clone()
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "Claude 3.7 Sonnet".to_string());
            lines.push(format!(
                "MATCH (a:MemoryNode {{id: {}}}), (b:MemoryNode {{id: {}}})",
                json_string(&edge.source_id),
                json_string(&edge.target_id)
            ));
            lines.push(format!(
                "CREATE (a)-[:{} {{rationale: {}, createdBy: {}, authoredByModel: {}}}]->(b);",
                edge.relation.as_str(),
                json_string(&edge.rationale),
                json_string(&edge.created_by_agent_id),
                json_string(&model)
            ));
        }
        lines.push(String::new());
        for p in &s.saved_paths {
            lines.push(format!(
                "CREATE (:TraversalPath {{id: {}, title: {}, subtopicIds: {}, nodeIds: {}, authoredByModel: {}}});",
                json_string(&p.id),
                json_string(&p.title),
                json_string(&p.subtopic_ids.join(",")),
                json_string(&p.node_ids.join(" -> ")),
                json_string(&p.authored_by_model)
            ));
        }
        lines.join("\n")
    }

    /// Port of `registerCustomModel`.
    pub fn register_custom_model(&mut self, params: RegisterModelParams) -> EngineResult<ModelDescriptor> {
        // .trim().toLowerCase().replace(/[^a-z0-9._:-]+/g, '-')
        let mut clean_id = String::new();
        let mut in_run = false;
        for c in js_lower(js_trim(&params.id)).chars() {
            if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | ':' | '-') {
                clean_id.push(c);
                in_run = false;
            } else if !in_run {
                clean_id.push('-');
                in_run = true;
            }
        }
        if clean_id.is_empty() {
            return Err(EngineError::msg("Model ID is required"));
        }
        let label = {
            let l = js_trim(&params.label);
            if l.is_empty() { clean_id.clone() } else { l.to_string() }
        };
        let endpoint_route = params
            .endpoint_route
            .as_deref()
            .map(js_trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("custom://{}", clean_id));
        let budget = match params.context_budget_tokens {
            Some(v) if !v.is_nan() && v != 0.0 => v,
            _ => 8192.0,
        };
        let model = ModelDescriptor {
            id: clean_id.clone(),
            label,
            provider: params.provider,
            endpoint_route: Some(endpoint_route),
            context_budget_tokens: Some(budget),
            is_custom: Some(true),
        };
        match self.state.available_models.iter().position(|m| m.id == clean_id) {
            Some(i) => self.state.available_models[i] = model.clone(),
            None => self.state.available_models.push(model.clone()),
        }
        self.save_to_disk();
        Ok(model)
    }

    /// Port of `createCustomAgent`.
    pub fn create_custom_agent(&mut self, params: CreateAgentParams) -> AgentProfile {
        let slug = slugify(&params.name, 14);
        let id = format!("agent_{}_{}", slug, millis_base36_tail(3));
        let model = self
            .state
            .available_models
            .iter()
            .find(|m| m.id == params.model_id)
            .or(self.state.available_models.first())
            .cloned()
            .unwrap_or_else(|| supported_agent_models().remove(0));

        const PALETTE: &[&str] = &["#10B981", "#38BDF8", "#F59E0B", "#A855F7", "#F43F5E", "#14B8A6"];
        let role = {
            let r = js_trim(&params.role);
            if r.is_empty() { "Domain Specialist".to_string() } else { r.to_string() }
        };
        let specialty = {
            let s = js_trim(&params.specialty);
            if s.is_empty() {
                "Reads sub-topic summaries, checks out relevant partitions, and commits structured updates.".to_string()
            } else {
                s.to_string()
            }
        };
        let agent = AgentProfile {
            id,
            name: js_trim(&params.name).to_string(),
            role,
            specialty,
            accent_color: non_empty(params.accent_color.clone())
                .unwrap_or_else(|| PALETTE[self.state.agents.len() % PALETTE.len()].to_string()),
            active_model_id: model.id.clone(),
            active_model_label: model.label.clone(),
            active_provider: model.provider,
            model_switch_count: 0,
            status: AgentStatus::Idle,
            current_task: None,
            mounted_subtopic_ids: vec![],
            active_path_ids: vec![],
            total_tasks_completed: 0,
            total_commits: 0,
            last_active_at: iso_now(),
            is_custom: Some(true),
        };
        self.state.agents.push(agent.clone());
        self.save_to_disk();
        agent
    }

    /// Port of `deleteAgent`.
    pub fn delete_agent(&mut self, agent_id: &str) -> EngineResult<()> {
        if self.state.agents.len() <= 1 {
            return Err(EngineError::msg("Workspace must retain at least 1 active agent."));
        }
        self.state.agents.retain(|a| a.id != agent_id);
        for sub in self.state.subtopics.iter_mut() {
            sub.active_leases.retain(|l| l.agent_id != agent_id);
        }
        self.save_to_disk();
        Ok(())
    }

    /// Port of `saveWorkflow` (create or replace).
    pub fn save_workflow(&mut self, params: SaveWorkflowParams) -> EngineResult<CustomWorkflow> {
        if js_trim(&params.name).is_empty() || params.stages.is_empty() {
            return Err(EngineError::msg("Workflow requires a name and at least 1 stage."));
        }
        let wf_id = non_empty(params.id.clone()).unwrap_or_else(|| format!("wf_{}", to_base36(now_millis() as u64)));
        let description = {
            let d = js_trim(&params.description);
            if d.is_empty() { "Multi-step agent graph pipeline".to_string() } else { d.to_string() }
        };
        let stage_suffix = millis_base36_tail(2);
        let wf = CustomWorkflow {
            id: wf_id.clone(),
            name: js_trim(&params.name).to_string(),
            description,
            created_at: iso_now(),
            stages: params
                .stages
                .iter()
                .enumerate()
                .map(|(idx, s)| WorkflowStage {
                    id: format!("stage_{}_{}", idx + 1, stage_suffix),
                    agent_id: s.agent_id.clone(),
                    model_override_id: non_empty(s.model_override_id.clone()),
                    instruction: js_trim(&s.instruction).to_string(),
                    auto_release_after_stage: s.auto_release_after_stage.unwrap_or(true),
                })
                .collect(),
            last_run_at: None,
        };
        match self.state.workflows.iter().position(|w| w.id == wf_id) {
            Some(i) => self.state.workflows[i] = wf.clone(),
            None => self.state.workflows.insert(0, wf.clone()),
        }
        self.save_to_disk();
        Ok(wf)
    }

    /// Port of `deleteWorkflow`.
    /// Sets the agent's `currentTask` (TS: `agent.currentTask = task`). Not persisted by itself.
    pub fn set_agent_current_task(&mut self, agent_id: &str, task: &str) {
        if let Some(agent) = self.state.agents.iter_mut().find(|a| a.id == agent_id) {
            agent.current_task = Some(task.to_string());
        }
    }

    /// Sets `lastRunAt` on a workflow after it ran (TS: `wf.lastRunAt = ...`).
    pub fn mark_workflow_run(&mut self, workflow_id: &str) {
        let now = iso_now();
        if let Some(wf) = self.state.workflows.iter_mut().find(|w| w.id == workflow_id) {
            wf.last_run_at = Some(now);
        }
    }

    pub fn delete_workflow(&mut self, workflow_id: &str) {
        self.state.workflows.retain(|w| w.id != workflow_id);
        self.save_to_disk();
    }

    /// Port of `ingestPartitionedKnowledge`.
    pub fn ingest_partitioned_knowledge(&mut self, params: IngestParams) -> EngineResult<IngestResult> {
        let agent = match params.agent_id.as_ref().and_then(|id| self.state.agents.iter().find(|a| &a.id == id)) {
            Some(a) => a.clone(),
            None => self
                .state
                .agents
                .first()
                .cloned()
                .ok_or_else(|| EngineError::msg("No agents in workspace"))?,
        };
        let mut created_subtopics: Vec<SubTopic> = Vec::new();
        let mut created_node_ids: Vec<String> = Vec::new();
        let mut created_nodes_count: i64 = 0;

        for st in &params.subtopics {
            let res = self.create_subtopic(CreateSubtopicParams {
                name: st.name.clone(),
                domain: st.domain.clone(),
                summary: st.summary.clone(),
                color: None,
                created_by_agent_id: Some(agent.id.clone()),
                initial_nodes: st.nodes.clone(),
            })?;
            let sub_id = res.subtopic.id.clone();
            created_subtopics.push(res.subtopic);
            let sub_nodes: Vec<&MemoryNode> = self.state.nodes.iter().filter(|n| n.subtopic_id == sub_id).collect();
            created_nodes_count += sub_nodes.len() as i64;
            if let Some(first) = sub_nodes.first() {
                created_node_ids.push(first.id.clone());
            }
        }

        // Link sequential ingested sub-topics with cross-topic RELATES_TO edges.
        for i in 0..created_node_ids.len().saturating_sub(1) {
            self.state.edges.push(MemoryEdge {
                id: format!("edge_ingest_{}_{}", now_millis(), i),
                source_id: created_node_ids[i].clone(),
                target_id: created_node_ids[i + 1].clone(),
                relation: EdgeRelationType::RelatesTo,
                rationale: format!("Cross-domain link extracted from \"{}\"", params.document_title),
                created_by_agent_id: agent.id.clone(),
                authored_by_model: Some(agent.active_model_label.clone()),
                created_at: iso_now(),
            });
        }

        let mut created_path = None;
        if created_node_ids.len() >= 2 {
            created_path = Some(self.save_graph_path(SaveGraphPathParams {
                title: format!("{} Knowledge Chain", params.document_title),
                description: format!(
                    "Auto-extracted cross-topic path across {} sub-topics from \"{}\".",
                    created_subtopics.len(),
                    params.document_title
                ),
                node_ids: created_node_ids.clone(),
                agent_id: agent.id.clone(),
            })?);
        }

        self.recalculate_token_counts();
        self.save_to_disk();
        Ok(IngestResult { created_subtopics, created_nodes_count, created_path })
    }

    /// Port of `registerOrTouchIdeSession`.
    pub fn register_or_touch_ide_session(&mut self, params: RegisterIdeParams) -> EngineResult<IdeClientSession> {
        let agent = match params.agent_id.as_ref().and_then(|id| self.state.agents.iter().find(|a| &a.id == id)) {
            Some(a) => a.clone(),
            None => self
                .state
                .agents
                .first()
                .cloned()
                .ok_or_else(|| EngineError::msg("No agents in workspace"))?,
        };
        let now = iso_now();
        if self.state.connected_ide_sessions.is_none() {
            self.state.ide_sessions_after_workspaces = self.state.workspaces.is_some();
        }
        let sessions = self.state.connected_ide_sessions.get_or_insert_with(Vec::new);
        let existing = sessions
            .iter()
            .position(|s| s.client_type == params.client_type && s.bound_agent_id == agent.id);
        let session = match existing {
            None => {
                let session = IdeClientSession {
                    id: format!("ide_{}", to_base36(now_millis() as u64)),
                    client_type: params.client_type,
                    workspace_name: self.state.root_graph_name.clone(),
                    repo_branch: non_empty(params.repo_branch.clone()).unwrap_or_else(|| "main".into()),
                    bound_agent_id: agent.id.clone(),
                    bound_agent_name: agent.name.clone(),
                    active_model: agent.active_model_label.clone(),
                    last_tool_called: non_empty(params.tool_called.clone()).unwrap_or_else(|| "engram_get_index".into()),
                    status: if agent.mounted_subtopic_ids.is_empty() {
                        IdeSessionStatus::Connected
                    } else {
                        IdeSessionStatus::ActivePaging
                    },
                    connected_at: now.clone(),
                    last_heartbeat_at: now,
                    total_calls: 1,
                };
                sessions.insert(0, session.clone());
                session
            }
            Some(i) => {
                let s = &mut sessions[i];
                s.workspace_name = self.state.root_graph_name.clone();
                s.bound_agent_name = agent.name.clone();
                s.active_model = agent.active_model_label.clone();
                if let Some(branch) = non_empty(params.repo_branch.clone()) {
                    s.repo_branch = branch;
                }
                if let Some(tool) = non_empty(params.tool_called.clone()) {
                    s.last_tool_called = tool;
                }
                s.status = if agent.mounted_subtopic_ids.is_empty() {
                    IdeSessionStatus::Connected
                } else {
                    IdeSessionStatus::ActivePaging
                };
                s.last_heartbeat_at = now;
                s.total_calls += 1;
                s.clone()
            }
        };
        self.save_to_disk();
        Ok(session)
    }

    /// Port of `handleMcpJsonRpc`: Model Context Protocol (JSON-RPC 2.0) requests from IDE clients.
    pub fn handle_mcp_json_rpc(&mut self, rpc: &Value, client_type: IdeClientType) -> EngineResult<Value> {
        let rpc_id = match rpc.get("id") {
            None | Some(Value::Null) => json!(1),
            Some(v) => v.clone(),
        };
        let method = {
            js_str_or(rpc.get("method"), "tools/list")
        };
        let params: Value = match rpc.get("params") {
            Some(p) if p.is_object() => p.clone(),
            _ => json!({}),
        };
        let default_agent_id = self.state.agents.first().map(|a| a.id.clone());

        if method == "initialize" {
            self.register_or_touch_ide_session(RegisterIdeParams {
                client_type,
                agent_id: default_agent_id.clone(),
                repo_branch: None,
                tool_called: Some("mcp.initialize".into()),
            })?;
            return Ok(json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "serverInfo": { "name": "engramgraph-mcp", "version": "2.4.0" },
                    "capabilities": {
                        "tools": { "listChanged": true },
                        "resources": { "listChanged": true }
                    }
                }
            }));
        }

        if method == "tools/list" {
            self.register_or_touch_ide_session(RegisterIdeParams {
                client_type,
                agent_id: default_agent_id.clone(),
                repo_branch: None,
                tool_called: Some("tools/list".into()),
            })?;
            let agent_ids: Vec<&str> = self.state.agents.iter().map(|a| a.id.as_str()).collect();
            let sub_ids: Vec<&str> = self.state.subtopics.iter().map(|s| s.id.as_str()).collect();
            return Ok(json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": { "tools": mcp_tool_list(&agent_ids.join(", "), &sub_ids.join(", ")) }
            }));
        }

        if method == "tools/call" {
            let tool_name = js_str_or(params.get("name"), "");
            let args: Value = match params.get("arguments") {
                Some(a) if js_truthy(Some(a)) && a.is_object() => a.clone(),
                _ => json!({}),
            };
            let agent_id = js_str_or(args.get("agentId"), default_agent_id.as_deref().unwrap_or("agent_atlas"));
            let client_label = client_type.as_str().to_string();

            self.register_or_touch_ide_session(RegisterIdeParams {
                client_type,
                agent_id: Some(agent_id.clone()),
                repo_branch: None,
                tool_called: Some(tool_name.clone()),
            })?;

            let text_result = |text: String| -> Value {
                json!({
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "result": { "content": [ { "type": "text", "text": text } ] }
                })
            };

            match tool_name.as_str() {
                "engram_get_index" => {
                    self.record_index_scan(
                        &agent_id,
                        &format!("[{}] Queried Sub-Topic Summary Directory & Shared Paths via MCP", client_label),
                    )?;
                    let view = self.get_agent_scoped_graph_view(&agent_id)?;
                    let active_tokens = view["tokenStats"]["totalActiveTokens"].clone();
                    let text = to_js_pretty(&json!({
                        "workspace": self.state.root_graph_name,
                        "activeTokens": active_tokens,
                        "subtopicSummaries": view["subtopicDirectory"],
                        "sharedPaths": view["savedPaths"],
                    }));
                    Ok(text_result(text))
                }
                "engram_checkout_subtopic" => {
                    let sub_id = js_str_or_undefined(args.get("subtopicId"), self.state.subtopics.first().map(|s| s.id.clone()));
                    let reason = js_str_or(args.get("reason"), &format!("Checked out from {} via MCP", client_label));
                    let res = self.checkout_subtopic(&agent_id, &sub_id, &reason)?;
                    let hints: Vec<Value> = res
                        .cross_topic_hints
                        .iter()
                        .map(|h| {
                            json!({
                                "relation": h.edge.relation,
                                "targetSubtopic": h.external_subtopic.name,
                                "targetNode": h.external_node.title,
                            })
                        })
                        .collect();
                    let text = to_js_pretty(&json!({
                        "status": "PAGED_IN_MOUNTED",
                        "subtopic": res.subtopic.name,
                        "version": res.subtopic.version,
                        "nodes": res.nodes,
                        "edges": res.edges,
                        "crossTopicHints": hints,
                    }));
                    Ok(text_result(text))
                }
                "engram_commit_memory" => {
                    let sub_id = js_str_or_undefined(args.get("subtopicId"), self.state.subtopics.first().map(|s| s.id.clone()));
                    let sub = self
                        .state
                        .subtopics
                        .iter()
                        .find(|s| s.id == sub_id)
                        .or(self.state.subtopics.first())
                        .cloned()
                        .ok_or_else(|| EngineError::msg("No sub-topics in workspace"))?;
                    let title = js_str_or(args.get("title"), &format!("{} Codebase Update", client_label));
                    let content = js_str_or(args.get("content"), "Updated architectural constraint from IDE session.");
                    let kind = match args.get("kind") {
                        Some(k) if js_truthy(Some(k)) => {
                            let raw = js_string(k);
                            MemoryNodeKind::parse(&raw)
                                .ok_or_else(|| EngineError::msg(format!("Unknown memory node kind \"{}\".", raw)))?
                        }
                        _ => MemoryNodeKind::Decision,
                    };
                    let updated_summary = js_str_or(
                        args.get("updatedSummary"),
                        &compose_summary(&sub.summary, &format!("Updated via {}: \"{}\".", client_label, title), 420),
                    );
                    let commit_message = js_str_or(args.get("commitMessage"), &format!("[{}] Committed \"{}\"", client_label, title));
                    let connect_to = if js_truthy(args.get("connectToNodeId")) {
                        Some(js_string(&args["connectToNodeId"]))
                    } else {
                        self.state.nodes.iter().find(|n| n.subtopic_id == sub.id).map(|n| n.id.clone())
                    };
                    let base_version = match args.get("baseVersion") {
                        None => None,
                        Some(v) => {
                            let n = js_to_number(Some(v));
                            if n.is_finite() { Some(n) } else { None }
                        }
                    };
                    let res = self.mutate_subtopic_graph(MutateParams {
                        agent_id: agent_id.clone(),
                        subtopic_id: sub.id.clone(),
                        new_nodes: vec![NewNodeSpec {
                            title: title.clone(),
                            content: content.clone(),
                            kind,
                            confidence: None,
                            connect_to_node_id: connect_to,
                            relation_type: Some(EdgeRelationType::DependsOn),
                            edge_rationale: Some(format!("Committed from {} IDE workspace", client_label)),
                        }],
                        updated_nodes: vec![],
                        updated_summary,
                        commit_message,
                        base_version,
                    })?;
                    let text = to_js_pretty(&json!({
                        "status": "GRAPH_COMMITTED",
                        "subtopic": res.subtopic.name,
                        "newVersion": res.subtopic.version,
                        "createdNodes": res.created_nodes,
                        "updatedSummary": res.subtopic.summary,
                    }));
                    Ok(text_result(text))
                }
                "engram_release_subtopic" => {
                    let sub_id = js_str_or_undefined(args.get("subtopicId"), self.state.subtopics.first().map(|s| s.id.clone()));
                    let reason = js_str_or(args.get("reason"), &format!("Released from {} back to the database", client_label));
                    let res = self.release_subtopic(&agent_id, &sub_id, &reason)?;
                    let text = to_js_pretty(&json!({
                        "status": "RELEASED_TO_DATABASE",
                        "subtopicId": res.subtopic.id,
                        "activeTokensAfter": res.step.active_tokens_after,
                    }));
                    Ok(text_result(text))
                }
                "engram_switch_model" => {
                    let model_id = js_str_or(args.get("modelId"), "gemini-3.1-flash-lite");
                    let res = self.switch_agent_model(&agent_id, &model_id)?;
                    Ok(text_result(to_js_pretty(&res)))
                }
                other => Err(EngineError::msg(format!("Unknown MCP tool: {}", other))),
            }
        } else {
            Ok(json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": { "status": "ok", "workspace": self.state.root_graph_id }
            }))
        }
    }

    /// Port of `generateStandaloneMcpBridgeScript`: a zero-dependency Node.js stdio bridge.
    pub fn generate_standalone_mcp_bridge_script(&self, origin_url: &str, default_agent_id: Option<&str>) -> String {
        let agent_id = default_agent_id
            .map(str::to_string)
            .or_else(|| self.state.agents.first().map(|a| a.id.clone()))
            .unwrap_or_else(|| "agent_atlas".to_string());
        BRIDGE_TEMPLATE
            .replace("@@WORKSPACE@@", &replace_non_id_chars(&self.state.root_graph_id))
            .replace("@@AGENT@@", &replace_non_id_chars(&agent_id))
            .replace("@@ORIGIN@@", &json_string(origin_url))
    }
}

/// Template for the stdio bridge (`@@…@@` placeholders are filled by the generator).
const BRIDGE_TEMPLATE: &str = r#"#!/usr/bin/env node
/**
 * EngramGraph — Zero-Dependency MCP Stdio Bridge for Claude Code, OpenAI Codex CLI, Cursor & VS Code
 * Workspace id: @@WORKSPACE@@
 * Default Bound Agent: @@AGENT@@
 *
 * Usage with Claude Code:
 *   claude mcp add engram-memory -- node ./engram-mcp-bridge.mjs
 *
 * Usage with OpenAI Codex CLI / Cursor / VS Code:
 *   Add to .cursor/mcp.json or ~/.codex/config.json
 */

import readline from 'readline';

const ENGRAM_ENDPOINT = process.env.ENGRAM_URL || @@ORIGIN@@;
const CLIENT_NAME = process.env.ENGRAM_CLIENT || "Claude Code CLI";
const API_TOKEN = process.env.ENGRAM_API_TOKEN || "";

const rl = readline.createInterface({
  input: process.stdin,
  output: process.stdout,
  terminal: false,
});

rl.on('line', async (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  try {
    const request = JSON.parse(trimmed);
    const res = await fetch(`${ENGRAM_ENDPOINT}/api/mcp`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        'X-Engram-Client': CLIENT_NAME,
        ...(API_TOKEN ? { Authorization: `Bearer ${API_TOKEN}` } : {}),
      },
      body: JSON.stringify(request),
    });
    const data = await res.json();
    process.stdout.write(JSON.stringify(data) + '\n');
  } catch (err) {
    process.stdout.write(
      JSON.stringify({
        jsonrpc: '2.0',
        id: null,
        error: { code: -32603, message: err.message || 'MCP Bridge error' },
      }) + '\n'
    );
  }
});
"#;

/// `openaiChatGptTools` and `anthropicClaudeTools` of `getAgentScopedGraphView`.
fn universal_tool_schemas() -> Value {
    json!({
        "openaiChatGptTools": [
            {
                "type": "function",
                "function": {
                    "name": "checkout_subtopic",
                    "description": "Page in full MemoryNodes and edges inside a database SubTopic.",
                    "parameters": {
                        "type": "object",
                        "properties": { "subtopicId": { "type": "string" }, "reason": { "type": "string" } },
                        "required": ["subtopicId", "reason"]
                    }
                }
            },
            {
                "type": "function",
                "function": {
                    "name": "update_subtopic_graph",
                    "description": "Commit new MemoryNodes, edges, and an updated summary back into the database SubTopic.",
                    "parameters": {
                        "type": "object",
                        "properties": {
                            "subtopicId": { "type": "string" },
                            "newNodes": { "type": "array" },
                            "updatedSummary": { "type": "string" },
                            "commitMessage": { "type": "string" }
                        },
                        "required": ["subtopicId", "newNodes", "updatedSummary", "commitMessage"]
                    }
                }
            },
            {
                "type": "function",
                "function": {
                    "name": "release_subtopic",
                    "description": "Evict a checked-out SubTopic from working memory back into the database graph.",
                    "parameters": {
                        "type": "object",
                        "properties": { "subtopicId": { "type": "string" }, "releaseReason": { "type": "string" } },
                        "required": ["subtopicId", "releaseReason"]
                    }
                }
            }
        ],
        "anthropicClaudeTools": [
            {
                "name": "checkout_subtopic",
                "description": "Page in full MemoryNodes and edges inside a database SubTopic.",
                "input_schema": {
                    "type": "object",
                    "properties": { "subtopicId": { "type": "string" }, "reason": { "type": "string" } },
                    "required": ["subtopicId", "reason"]
                }
            },
            {
                "name": "update_subtopic_graph",
                "description": "Commit new MemoryNodes, edges, and an updated summary back into the database SubTopic.",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "subtopicId": { "type": "string" },
                        "newNodes": { "type": "array" },
                        "updatedSummary": { "type": "string" },
                        "commitMessage": { "type": "string" }
                    },
                    "required": ["subtopicId", "newNodes", "updatedSummary", "commitMessage"]
                }
            },
            {
                "name": "release_subtopic",
                "description": "Evict a checked-out SubTopic from working memory back into the database graph.",
                "input_schema": {
                    "type": "object",
                    "properties": { "subtopicId": { "type": "string" }, "releaseReason": { "type": "string" } },
                    "required": ["subtopicId", "releaseReason"]
                }
            }
        ]
    })
}

/// The `tools/list` result body. `agents` and `subtopics` are the comma-joined ids shown in the schema text.
fn mcp_tool_list(agents: &str, subtopics: &str) -> Value {
    json!([
        {
            "name": "engram_get_index",
            "description": "Returns the RootGraph Sub-Topic Summary Directory and Shared Multi-Hop Graph Paths without bloating the IDE context window.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agentId": { "type": "string", "description": format!("Agent ID (e.g. {})", agents) }
                }
            }
        },
        {
            "name": "engram_checkout_subtopic",
            "description": "Pages in (mounts) the full MemoryNodes and semantic edges inside a specific Sub-Topic when your IDE task requires detailed context.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agentId": { "type": "string" },
                    "subtopicId": { "type": "string", "description": format!("Sub-Topic ID (e.g. {})", subtopics) },
                    "reason": { "type": "string" }
                },
                "required": ["subtopicId"]
            }
        },
        {
            "name": "engram_commit_memory",
            "description": "Commits new MemoryNodes (Fact, Decision, Procedure, Constraint), semantic edges, and an updated executive summary back into a Sub-Topic.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agentId": { "type": "string" },
                    "subtopicId": { "type": "string" },
                    "title": { "type": "string" },
                    "content": { "type": "string" },
                    "kind": { "type": "string", "enum": ["Fact", "Decision", "Episode", "Procedure", "Constraint"] },
                    "connectToNodeId": { "type": "string" },
                    "updatedSummary": { "type": "string" },
                    "commitMessage": { "type": "string" },
                    "baseVersion": {
                        "type": "number",
                        "description": "Sub-topic version you read (from engram_checkout_subtopic). Enables optimistic concurrency control: a stale commit that overlaps newer changes is rejected so you can rebase."
                    }
                },
                "required": ["subtopicId", "title", "content"]
            }
        },
        {
            "name": "engram_release_subtopic",
            "description": "Evicts (sends back) a mounted Sub-Topic from active IDE working memory back into the database once finished.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agentId": { "type": "string" },
                    "subtopicId": { "type": "string" },
                    "reason": { "type": "string" }
                },
                "required": ["subtopicId"]
            }
        },
        {
            "name": "engram_switch_model",
            "description": "Hot-swaps the active model assigned to an agent (e.g. Claude Code <-> OpenAI Codex <-> Gemini) while preserving all graph leases and paths.",
            "inputSchema": {
                "type": "object",
                "properties": { "agentId": { "type": "string" }, "modelId": { "type": "string" } },
                "required": ["modelId"]
            }
        }
    ])
}

// ---------------------------------------------------------------------------------------------
// JS value semantics for untyped request arguments (`x || y`, `String(x)`, `Number(x)`)
// ---------------------------------------------------------------------------------------------

/// JS truthiness of an optional JSON value.
fn js_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(true),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// JS `String(value)` for a JSON value.
fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) => to_js_string(f),
            None => n.to_string(),
        },
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|x| if x.is_null() { String::new() } else { js_string(x) })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

/// `String(v || fallback)`.
fn js_str_or(v: Option<&Value>, fallback: &str) -> String {
    match v {
        Some(x) if js_truthy(Some(x)) => js_string(x),
        _ => fallback.to_string(),
    }
}

/// `String(v || fallback)` where the fallback may be `undefined` (rendered as "undefined").
fn js_str_or_undefined(v: Option<&Value>, fallback: Option<String>) -> String {
    match v {
        Some(x) if js_truthy(Some(x)) => js_string(x),
        _ => fallback.unwrap_or_else(|| "undefined".to_string()),
    }
}

/// JS `Number(value)`.
fn js_to_number(v: Option<&Value>) -> f64 {
    match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => js_str_to_number(s),
        Some(Value::Array(items)) => match items.len() {
            0 => 0.0,
            1 => js_to_number(Some(&items[0])),
            _ => f64::NAN,
        },
        Some(Value::Object(_)) => f64::NAN,
    }
}

/// JS `Number(string)`: whitespace-trimmed decimal, hex/octal/binary, or the Infinity literals.
fn js_str_to_number(s: &str) -> f64 {
    static DECIMAL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let t = js_trim(s);
    if t.is_empty() {
        return 0.0;
    }
    match t {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(digits) = t.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).map(|v| v as f64).unwrap_or(f64::NAN);
        }
    }
    let re = DECIMAL.get_or_init(|| {
        regex::Regex::new(r"^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?$").expect("valid regex")
    });
    if re.is_match(t) {
        t.parse::<f64>().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}


// ---------------------------------------------------------------------------------------------
// Mirror ops. One function per entity builds its full props, so the full sync and every live
// write produce identical rows.
// ---------------------------------------------------------------------------------------------

fn props_map(pairs: Vec<(&str, Value)>) -> Map<String, Value> {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    map
}

fn enum_json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn upsert_subtopic_op(sub: &SubTopic) -> MirrorOp {
    MirrorOp::Upsert {
        kind: "SubTopic".to_string(),
        id: sub.id.clone(),
        props: props_map(vec![
            ("id", json!(sub.id)),
            ("name", json!(sub.name)),
            ("domain", json!(sub.domain)),
            ("summary", json!(sub.summary)),
            ("version", json!(sub.version)),
            ("updatedAt", json!(sub.updated_at)),
            ("lastUpdatedBy", json!(sub.last_updated_by)),
            ("lastUpdatedByModel", json!(sub.last_updated_by_model)),
        ]),
    }
}

fn upsert_node_op(node: &MemoryNode) -> MirrorOp {
    MirrorOp::Upsert {
        kind: "MemoryNode".to_string(),
        id: node.id.clone(),
        props: props_map(vec![
            ("id", json!(node.id)),
            ("subtopicId", json!(node.subtopic_id)),
            ("title", json!(node.title)),
            ("content", json!(node.content)),
            ("kind", json!(node.kind.as_str())),
            ("confidence", json!(node.confidence)),
            ("authoredByModel", json!(node.authored_by_model)),
        ]),
    }
}

fn upsert_agent_op(agent: &AgentProfile) -> MirrorOp {
    MirrorOp::Upsert {
        kind: "Agent".to_string(),
        id: agent.id.clone(),
        props: props_map(vec![
            ("id", json!(agent.id)),
            ("name", json!(agent.name)),
            ("role", json!(agent.role)),
            ("activeModelId", json!(agent.active_model_id)),
            ("activeModelLabel", json!(agent.active_model_label)),
            ("activeProvider", enum_json(&agent.active_provider)),
            ("modelSwitchCount", json!(agent.model_switch_count)),
            ("status", enum_json(&agent.status)),
        ]),
    }
}

fn relate_op(kind: &str, from: &str, to: &str) -> MirrorOp {
    MirrorOp::Relate {
        kind: kind.to_string(),
        from: from.to_string(),
        to: to.to_string(),
        props: Map::new(),
    }
}

fn relate_lease_op(agent_id: &str, subtopic_id: &str, lease: &SubTopicLease) -> MirrorOp {
    MirrorOp::Relate {
        kind: "HOLDING_CONTEXT".to_string(),
        from: agent_id.to_string(),
        to: subtopic_id.to_string(),
        props: props_map(vec![
            ("checkedOutAt", json!(lease.checked_out_at)),
            ("activeModel", json!(lease.active_model)),
            ("reason", json!(lease.reason)),
        ]),
    }
}

/// The full mirror of `state`: the root graph, every sub-topic (with its `HAS_SUBTOPIC` edge),
/// every memory node (with its `CONTAINS_MEMORY` edge), every agent and every lease
/// (`HOLDING_CONTEXT`). The TS full sync wrote only the root, sub-topics and nodes; agents and
/// leases are included here so the mirror can be rebuilt from scratch.
pub fn snapshot_ops(state: &GraphMemoryState) -> Vec<MirrorOp> {
    let mut ops = vec![MirrorOp::Upsert {
        kind: "RootGraph".to_string(),
        id: state.root_graph_id.clone(),
        props: props_map(vec![
            ("id", json!(state.root_graph_id)),
            ("name", json!(state.root_graph_name)),
            ("description", json!(state.root_graph_description)),
        ]),
    }];
    for sub in &state.subtopics {
        ops.push(upsert_subtopic_op(sub));
        ops.push(relate_op("HAS_SUBTOPIC", &state.root_graph_id, &sub.id));
        for lease in &sub.active_leases {
            ops.push(relate_lease_op(&lease.agent_id, &sub.id, lease));
        }
    }
    for node in &state.nodes {
        ops.push(upsert_node_op(node));
        ops.push(relate_op("CONTAINS_MEMORY", &node.subtopic_id, &node.id));
    }
    for agent in &state.agents {
        ops.push(upsert_agent_op(agent));
    }
    ops
}

/// Whether the raw state object has `connectedIdeSessions` after `workspaces` (or lacks it while `workspaces`
/// is present, when normalising adds it at the end, as the TS does).
fn sessions_after_workspaces_in(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    let w = obj.keys().position(|k| k == "workspaces");
    let c = obj.keys().position(|k| k == "connectedIdeSessions");
    match (w, c) {
        (Some(w), Some(c)) => w < c,
        (Some(_), None) => true,
        _ => false,
    }
}
