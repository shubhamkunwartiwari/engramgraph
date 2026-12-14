//! Port of `server/agentOrchestrator.ts`: the multi-agent paging loop, the workflow runner and the
//! AI document partitioner. Gemini is called over REST (the same endpoint and request shape the
//! `@google/genai` SDK uses). Without `GEMINI_API_KEY` every run is deterministic and marked
//! `simulated`, exactly as in the TS.
//!
//! The engine lives behind [`EngineHandle`]. Each engine call takes the lock briefly, so the LLM
//! calls never hold it. Runs are synchronous and are executed on a blocking thread by the API.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use indexmap::IndexSet;
use serde_json::{json, Map, Value};

use crate::graph_store::{
    iso_now, now_millis, CheckoutResult, CreateSubtopicParams, EngineError, EngineResult, GraphMemoryEngine,
    IngestParams, IngestResult, IngestSubtopic, MutateParams, NewNodeSpec, NodeSeed, UpdatedNodeSpec,
};
use crate::graph_algo::compose_summary;
use crate::jsonfmt::to_js_pretty;
use crate::types::*;

const DEFAULT_GEMINI_MODEL: &str = "gemini-3.1-flash-lite";
const GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
const MAX_TOOL_TURNS: usize = 5;

/// Shared, lockable engine. Every access goes through [`EngineHandle::with`].
#[derive(Clone)]
pub struct EngineHandle(Arc<Mutex<GraphMemoryEngine>>);

impl EngineHandle {
    pub fn new(engine: GraphMemoryEngine) -> Self {
        Self(Arc::new(Mutex::new(engine)))
    }

    /// Runs `f` with exclusive access to the engine. A poisoned lock is recovered, because every
    /// engine mutation completes before it can panic on the lock holder's side.
    pub fn with<R>(&self, f: impl FnOnce(&mut GraphMemoryEngine) -> R) -> R {
        let mut guard = self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&mut guard)
    }
}

/// Input of [`run_agent_memory_task`] (`runAgentMemoryTask` options).
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub task_prompt: String,
    pub agent_ids: Vec<String>,
    pub auto_evict_on_finish: bool,
    /// Target model id of `simulateMidRunModelSwitch.targetModelId`.
    pub simulate_mid_run_model_switch: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// JavaScript value semantics for the request bodies the TS reads loosely
// ---------------------------------------------------------------------------------------------

/// Helpers that mirror how JavaScript coerces the loosely typed request fields.
pub mod jsv {
    use serde_json::Value;

    use crate::jsnum::to_js_string;

    /// JS truthiness.
    pub fn truthy(v: Option<&Value>) -> bool {
        match v {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_f64().map(|x| x != 0.0 && !x.is_nan()).unwrap_or(false),
            Some(Value::String(s)) => !s.is_empty(),
            Some(_) => true,
        }
    }

    /// `String(v)` for a value that may be missing (`undefined` renders as "undefined").
    pub fn to_string(v: Option<&Value>) -> String {
        match v {
            None => "undefined".to_string(),
            Some(Value::Null) => "null".to_string(),
            Some(Value::Bool(b)) => b.to_string(),
            Some(Value::Number(n)) => to_js_string(n.as_f64().unwrap_or(f64::NAN)),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| match item {
                    Value::Null => String::new(),
                    other => to_string(Some(other)),
                })
                .collect::<Vec<_>>()
                .join(","),
            Some(Value::Object(_)) => "[object Object]".to_string(),
        }
    }

    /// `String(v || fallback)`.
    pub fn str_or(v: Option<&Value>, fallback: &str) -> String {
        if truthy(v) {
            to_string(v)
        } else {
            fallback.to_string()
        }
    }

    /// `Number(v)` (NaN for anything that is not numeric).
    pub fn to_number(v: Option<&Value>) -> f64 {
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
            Some(Value::String(s)) => {
                let t = s.trim();
                if t.is_empty() {
                    0.0
                } else {
                    t.parse::<f64>().unwrap_or(f64::NAN)
                }
            }
            Some(_) => f64::NAN,
        }
    }

    /// The string elements of an array field, or `None` when the field is not an array.
    pub fn array(v: Option<&Value>) -> Option<&Vec<Value>> {
        match v {
            Some(Value::Array(items)) => Some(items),
            _ => None,
        }
    }
}

fn js_error_msg(err: &EngineError) -> String {
    err.to_string()
}

/// Truncates to `max` UTF-16 units, approximated by characters (identical for BMP text).
fn take_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// JS `String.prototype.slice(0, max)` for the UTF-16 lengths the TS measured.
fn slice_units(text: &str, max: usize) -> String {
    take_chars(text, max)
}

// ---------------------------------------------------------------------------------------------
// Gemini REST client
// ---------------------------------------------------------------------------------------------

fn gemini_model() -> String {
    match std::env::var("GEMINI_MODEL") {
        Ok(v) if !v.is_empty() => v,
        _ => DEFAULT_GEMINI_MODEL.to_string(),
    }
}

/// The API key, or the TS error text when it is missing or still the placeholder.
fn configured_api_key() -> Option<String> {
    match std::env::var("GEMINI_API_KEY") {
        Ok(k) if !k.is_empty() && k != "MY_GEMINI_API_KEY" => Some(k),
        _ => None,
    }
}

fn http_client() -> &'static reqwest::blocking::Client {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .expect("HTTP client")
    })
}

/// `models.generateContent` over REST. Returns the parsed response body.
fn generate_content(body: &Value) -> Result<Value, String> {
    let key = configured_api_key().ok_or_else(|| "GEMINI_API_KEY is not configured".to_string())?;
    let url = format!("{}/models/{}:generateContent", GEMINI_BASE_URL, gemini_model());
    let response = http_client()
        .post(url)
        .header("x-goog-api-key", key)
        .json(body)
        .send()
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let text = response.text().map_err(|e| e.to_string())?;
    if !status.is_success() {
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["error"]["message"].as_str().map(|s| s.to_string()))
            .unwrap_or(text);
        return Err(format!("got status: {}. {}", status.as_u16(), message));
    }
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// `response.text`: the concatenated text parts of the first candidate (`None` when there are none).
fn response_text(response: &Value) -> Option<String> {
    let parts = response["candidates"][0]["content"]["parts"].as_array()?;
    let mut text = String::new();
    let mut any = false;
    for part in parts {
        if let Some(t) = part["text"].as_str() {
            if part.get("thought").and_then(|v| v.as_bool()) != Some(true) {
                text.push_str(t);
                any = true;
            }
        }
    }
    if any {
        Some(text)
    } else {
        None
    }
}

/// `response.functionCalls`: (name, args, id) for each function-call part of the first candidate.
fn response_function_calls(response: &Value) -> Vec<(String, Map<String, Value>, Option<String>)> {
    let mut calls = Vec::new();
    if let Some(parts) = response["candidates"][0]["content"]["parts"].as_array() {
        for part in parts {
            let call = &part["functionCall"];
            if let Some(name) = call["name"].as_str() {
                let args = call["args"].as_object().cloned().unwrap_or_default();
                let id = call["id"].as_str().map(|s| s.to_string());
                calls.push((name.to_string(), args, id));
            }
        }
    }
    calls
}

// ---------------------------------------------------------------------------------------------
// Tool schemas (the same declarations as the TS, with Gemini's upper-case type names)
// ---------------------------------------------------------------------------------------------

fn string_prop(description: Option<&str>) -> Value {
    match description {
        Some(d) => json!({ "type": "STRING", "description": d }),
        None => json!({ "type": "STRING" }),
    }
}

fn function_declarations() -> Value {
    json!([
        {
            "name": "checkout_subtopic",
            "description": "Pages in (mounts) the full MemoryNodes and semantic edges inside a specific SubTopic from the main graph database into your active working context. Call this ONLY for sub-topics whose summary indicates relevance to your task.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "subtopicId": { "type": "STRING", "description": "The exact ID of the SubTopic to load (e.g., sub_arch, sub_sec, sub_storage, sub_sre, sub_product)." },
                    "reason": { "type": "STRING", "description": "Why you need to inspect the full nodes inside this sub-topic." }
                },
                "required": ["subtopicId", "reason"]
            }
        },
        {
            "name": "update_subtopic_graph",
            "description": "Commits new MemoryNodes, semantic edges, and an updated executive summary back into a checked-out SubTopic in the main graph database.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "subtopicId": { "type": "STRING", "description": "The ID of the SubTopic being updated." },
                    "newNodes": {
                        "type": "ARRAY",
                        "description": "New memory nodes (Facts, Decisions, Episodes, Procedures, Constraints) to persist inside this sub-topic.",
                        "items": {
                            "type": "OBJECT",
                            "properties": {
                                "title": { "type": "STRING", "description": "Concise title for the memory node." },
                                "content": { "type": "STRING", "description": "Detailed technical memory, decision, or finding." },
                                "kind": { "type": "STRING", "description": "One of: Fact, Decision, Episode, Procedure, Constraint" },
                                "connectToNodeId": { "type": "STRING", "description": "Optional existing MemoryNode ID (in this or another sub-topic) to link this node to." },
                                "relationType": { "type": "STRING", "description": "Optional relationship type: DEPENDS_ON, CAUSED_BY, SUPERSEDES, MITIGATES, GOVERNED_BY, RELATES_TO" },
                                "edgeRationale": { "type": "STRING", "description": "Why these two memory nodes are connected." }
                            },
                            "required": ["title", "content", "kind"]
                        }
                    },
                    "updatedSummary": { "type": "STRING", "description": "Updated 2-sentence executive summary of the SubTopic incorporating the newly added knowledge so future agents and models know what is inside without loading the full sub-topic." },
                    "commitMessage": { "type": "STRING", "description": "Short commit summary explaining what changed in the graph." }
                },
                "required": ["subtopicId", "newNodes", "updatedSummary", "commitMessage"]
            }
        },
        {
            "name": "create_subtopic",
            "description": "Creates a brand new distinct SubTopic branch on the Main Graph when the task introduces a new domain of context that does not fit existing sub-topics.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "name": string_prop(Some("Name of the new sub-topic cluster.")),
                    "domain": string_prop(Some("Domain category (e.g., FinOps & Billing, ML Evaluation, Edge Caching).")),
                    "summary": string_prop(Some("Concise 2-sentence executive summary of this new sub-topic.")),
                    "initialNodes": {
                        "type": "ARRAY",
                        "description": "Initial memory nodes to populate inside this new sub-topic.",
                        "items": {
                            "type": "OBJECT",
                            "properties": {
                                "title": string_prop(None),
                                "content": string_prop(None),
                                "kind": string_prop(None)
                            },
                            "required": ["title", "content", "kind"]
                        }
                    }
                },
                "required": ["name", "domain", "summary", "initialNodes"]
            }
        },
        {
            "name": "release_subtopic",
            "description": "Evicts (pages out) a currently mounted SubTopic from your active working context back into the graph database once you have finished reading and updating it.",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "subtopicId": { "type": "STRING", "description": "The ID of the SubTopic to send back into the graph." },
                    "releaseReason": { "type": "STRING", "description": "Brief note confirming why you no longer need this sub-topic loaded in working memory." }
                },
                "required": ["subtopicId", "releaseReason"]
            }
        }
    ])
}

// ---------------------------------------------------------------------------------------------
// The paging run
// ---------------------------------------------------------------------------------------------

/// Mutable bookkeeping for one `runAgentMemoryTask` call, shared by the LLM and fallback paths.
struct RunContext<'a> {
    handle: &'a EngineHandle,
    options: &'a RunOptions,
    steps: Vec<PagingTraceStep>,
    peak_active_tokens: i64,
    models_used: IndexSet<String>,
    did_mid_run_switch: bool,
    agent_index: usize,
}

impl RunContext<'_> {
    fn push_step(&mut self, step: PagingTraceStep) {
        self.peak_active_tokens = self.peak_active_tokens.max(step.active_tokens_after);
        self.steps.push(step);
    }

    fn fresh_agent(&self, agent_id: &str) -> Option<AgentProfile> {
        self.handle.with(|e| e.get_state().agents.iter().find(|a| a.id == agent_id).cloned())
    }

    /// The mid-run hot swap requested by `simulateMidRunModelSwitch`, applied once, on the first agent.
    fn maybe_mid_run_switch(&mut self, agent_id: &str) -> Result<(), String> {
        let Some(target) = self.options.simulate_mid_run_model_switch.clone() else { return Ok(()) };
        if self.did_mid_run_switch || self.agent_index != 0 {
            return Ok(());
        }
        self.did_mid_run_switch = true;
        let swap = self
            .handle
            .with(|e| e.switch_agent_model(agent_id, &target))
            .map_err(|e| js_error_msg(&e))?;
        self.models_used.insert(swap.new_model.clone());
        self.push_step(swap.step);
        Ok(())
    }
}

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn checkout_response(ctx: &mut RunContext<'_>, agent_id: &str, args: &Map<String, Value>) -> Value {
    let args_value = Value::Object(args.clone());
    let target = {
        let given = jsv::str_or(args_value.get("subtopicId"), "");
        if given.is_empty() {
            ctx.handle.with(|e| e.get_state().subtopics.first().map(|s| s.id.clone())).unwrap_or_else(|| "undefined".into())
        } else {
            given
        }
    };
    let reason = jsv::str_or(
        args_value.get("reason"),
        &format!("Inspecting full context for {}", ctx.options.task_prompt),
    );

    let checkout: EngineResult<CheckoutResult> = ctx.handle.with(|e| e.checkout_subtopic(agent_id, &target, &reason));
    match checkout {
        Ok(res) => {
            ctx.push_step(res.step.clone());
            if let Err(msg) = ctx.maybe_mid_run_switch(agent_id) {
                return json!({ "error": msg });
            }
            let label = ctx.fresh_agent(agent_id).map(|a| a.active_model_label).unwrap_or_default();
            let cross_links: Vec<Value> = res
                .cross_topic_hints
                .iter()
                .map(|h| {
                    json!({
                        "relation": to_json(&h.edge.relation),
                        "rationale": h.edge.rationale,
                        "connectedNodeId": h.external_node.id,
                        "connectedNodeTitle": h.external_node.title,
                        "inSubtopicId": h.external_subtopic.id,
                        "inSubtopicName": h.external_subtopic.name,
                    })
                })
                .collect();
            json!({
                "status": "PAGED_IN_SUCCESS",
                "activeModelAfterCheckout": label,
                "subtopic": {
                    "id": res.subtopic.id,
                    "name": res.subtopic.name,
                    "summary": res.subtopic.summary,
                    "version": res.subtopic.version,
                },
                "memoryNodes": to_json(&res.nodes),
                "edges": to_json(&res.edges),
                "crossSubtopicLinks": cross_links,
            })
        }
        Err(e) => json!({ "error": js_error_msg(&e) }),
    }
}

/// `Object.values(EdgeRelationType).includes(v)`: the wire name of a relation, if it is one.
fn parse_relation(raw: &str) -> Option<EdgeRelationType> {
    [
        EdgeRelationType::DependsOn,
        EdgeRelationType::CausedBy,
        EdgeRelationType::Supersedes,
        EdgeRelationType::Mitigates,
        EdgeRelationType::GovernedBy,
        EdgeRelationType::RelatesTo,
    ]
    .into_iter()
    .find(|r| r.as_str() == raw)
}

/// `mappedNodes` of `update_subtopic_graph`. A `null` entry throws in the TS, which aborts the LLM path.
fn map_update_nodes(raw: &[Value]) -> Result<Vec<NewNodeSpec>, String> {
    raw.iter()
        .map(|n| {
            if n.is_null() {
                return Err("Cannot read properties of null (reading 'title')".to_string());
            }
            let kind = n
                .get("kind")
                .and_then(|k| k.as_str())
                .and_then(MemoryNodeKind::parse)
                .unwrap_or(MemoryNodeKind::Decision);
            let relation = n
                .get("relationType")
                .and_then(|r| r.as_str())
                .and_then(parse_relation)
                .unwrap_or(EdgeRelationType::RelatesTo);
            let connect = n.get("connectToNodeId");
            let rationale = n.get("edgeRationale");
            Ok(NewNodeSpec {
                title: jsv::str_or(n.get("title"), "Agent Memory Update"),
                content: if jsv::truthy(n.get("content")) { jsv::to_string(n.get("content")) } else { String::new() },
                kind,
                confidence: None,
                connect_to_node_id: if jsv::truthy(connect) { Some(jsv::to_string(connect)) } else { None },
                relation_type: Some(relation),
                edge_rationale: if jsv::truthy(rationale) { Some(jsv::to_string(rationale)) } else { None },
            })
        })
        .collect()
}

fn update_response(ctx: &mut RunContext<'_>, agent_id: &str, args: &Map<String, Value>) -> Result<Value, String> {
    let args_value = Value::Object(args.clone());
    let fallback_sub = {
        let mounted = ctx.fresh_agent(agent_id).and_then(|a| a.mounted_subtopic_ids.first().cloned());
        mounted.or_else(|| ctx.handle.with(|e| e.get_state().subtopics.first().map(|s| s.id.clone())))
    };
    let target = {
        let given = jsv::str_or(args_value.get("subtopicId"), "");
        if given.is_empty() {
            fallback_sub.unwrap_or_else(|| "undefined".into())
        } else {
            given
        }
    };
    let raw_nodes: Vec<Value> = jsv::array(args_value.get("newNodes")).cloned().unwrap_or_default();
    let mapped = map_update_nodes(&raw_nodes)?;

    let agent_name = ctx.fresh_agent(agent_id).map(|a| a.name).unwrap_or_default();
    let label = ctx.fresh_agent(agent_id).map(|a| a.active_model_label).unwrap_or_default();
    let params = MutateParams {
        agent_id: agent_id.to_string(),
        subtopic_id: target,
        new_nodes: mapped,
        updated_nodes: Vec::<UpdatedNodeSpec>::new(),
        updated_summary: jsv::str_or(args_value.get("updatedSummary"), ""),
        commit_message: jsv::str_or(args_value.get("commitMessage"), &format!("Updated by {} ({})", agent_name, label)),
        base_version: None,
    };
    let result = ctx.handle.with(|e| e.mutate_subtopic_graph(params));
    Ok(match result {
        Ok(res) => {
            ctx.push_step(res.step.clone());
            let author = ctx.fresh_agent(agent_id).map(|a| a.active_model_label).unwrap_or_default();
            json!({
                "status": "COMMITTED_TO_DATABASE",
                "subtopicId": res.subtopic.id,
                "newVersion": res.subtopic.version,
                "authoredByModel": author,
                "updatedSummary": res.subtopic.summary,
                "createdNodeIds": res.created_nodes.iter().map(|n| n.id.clone()).collect::<Vec<_>>(),
            })
        }
        Err(e) => json!({ "error": js_error_msg(&e) }),
    })
}

fn create_response(ctx: &mut RunContext<'_>, agent_id: &str, args: &Map<String, Value>) -> Value {
    let args_value = Value::Object(args.clone());
    let raw_nodes: Vec<Value> = jsv::array(args_value.get("initialNodes")).cloned().unwrap_or_default();
    let initial: Result<Vec<NodeSeed>, String> = raw_nodes
        .iter()
        .map(|n| {
            if n.is_null() {
                return Err("Cannot read properties of null (reading 'title')".to_string());
            }
            let kind = n
                .get("kind")
                .and_then(|k| k.as_str())
                .and_then(MemoryNodeKind::parse)
                .unwrap_or(MemoryNodeKind::Fact);
            Ok(NodeSeed {
                title: jsv::str_or(n.get("title"), "Initial Node"),
                content: if jsv::truthy(n.get("content")) { jsv::to_string(n.get("content")) } else { String::new() },
                kind,
            })
        })
        .collect();
    let initial = match initial {
        Ok(nodes) => nodes,
        Err(msg) => return json!({ "error": msg }),
    };
    let params = CreateSubtopicParams {
        name: jsv::str_or(args_value.get("name"), "New Context Cluster"),
        domain: jsv::str_or(args_value.get("domain"), "Specialized Context"),
        summary: jsv::str_or(args_value.get("summary"), ""),
        color: None,
        created_by_agent_id: Some(agent_id.to_string()),
        initial_nodes: initial,
    };
    match ctx.handle.with(|e| e.create_subtopic(params)) {
        Ok(res) => {
            ctx.push_step(res.step.clone());
            json!({ "status": "SUBTOPIC_CREATED", "subtopicId": res.subtopic.id, "name": res.subtopic.name })
        }
        Err(e) => json!({ "error": js_error_msg(&e) }),
    }
}

fn release_response(ctx: &mut RunContext<'_>, agent_id: &str, args: &Map<String, Value>) -> Value {
    let args_value = Value::Object(args.clone());
    let target = jsv::str_or(args_value.get("subtopicId"), "");
    let reason = jsv::str_or(
        args_value.get("releaseReason"),
        "Completed reasoning; evicting context back to the database.",
    );
    match ctx.handle.with(|e| e.release_subtopic(agent_id, &target, &reason)) {
        Ok(res) => {
            ctx.push_step(res.step.clone());
            json!({
                "status": "RELEASED_TO_GRAPH",
                "subtopicId": res.subtopic.id,
                "activeTokensRemaining": res.step.active_tokens_after,
            })
        }
        Err(e) => json!({ "error": js_error_msg(&e) }),
    }
}

/// Runs the Gemini tool loop for one agent. Returns the agent's final text.
fn llm_paging_loop(ctx: &mut RunContext<'_>, agent_id: &str, system: &str, user_prompt: &str) -> Result<String, String> {
    if configured_api_key().is_none() {
        return Err("GEMINI_API_KEY_NOT_CONFIGURED".to_string());
    }
    let mut contents: Vec<Value> = vec![json!({ "role": "user", "parts": [{ "text": user_prompt }] })];
    let mut final_text = String::new();

    for _turn in 0..MAX_TOOL_TURNS {
        let body = json!({
            "contents": contents,
            "systemInstruction": { "parts": [{ "text": system }] },
            "tools": [{ "functionDeclarations": function_declarations() }],
        });
        let response = generate_content(&body)?;

        let candidate = response["candidates"][0]["content"].clone();
        if !candidate.is_null() {
            contents.push(candidate);
        }

        let calls = response_function_calls(&response);
        if calls.is_empty() {
            final_text = response_text(&response).unwrap_or_default();
            break;
        }

        let mut parts: Vec<Value> = Vec::new();
        for (name, args, id) in calls {
            let payload = match name.as_str() {
                "checkout_subtopic" => Some(checkout_response(ctx, agent_id, &args)),
                "update_subtopic_graph" => Some(update_response(ctx, agent_id, &args)?),
                "create_subtopic" => Some(create_response(ctx, agent_id, &args)),
                "release_subtopic" => Some(release_response(ctx, agent_id, &args)),
                _ => None,
            };
            if let Some(response_body) = payload {
                let mut function_response = Map::new();
                function_response.insert("name".into(), json!(name));
                if let Some(id) = id {
                    function_response.insert("id".into(), json!(id));
                }
                function_response.insert("response".into(), response_body);
                parts.push(json!({ "functionResponse": Value::Object(function_response) }));
            }
        }
        if !parts.is_empty() {
            contents.push(json!({ "role": "user", "parts": parts }));
        }
    }
    Ok(final_text)
}

fn system_instruction(agent: &AgentProfile) -> String {
    format!(
        r#"You are {name} ({role}), currently executing via model [{label}] on the EngramGraph Model-Agnostic Multi-Agent Memory Engine backed by the graph database.
Your specialty: {specialty}.

CRITICAL MODEL-AGNOSTIC MEMORY RULES:
1. Context and multi-hop paths live in the graph database, NOT inside any single LLM's thread memory. Even when models are switched between Claude, ChatGPT, and Gemini, you have complete access to the Sub-Topic Summary Index, any inherited mounted sub-topics, and all Saved Graph Paths.
2. You DO NOT hold all sub-topics in working memory at once. Based on the Sub-Topic summaries and Saved Paths below, call `checkout_subtopic` for the 1 or 2 most relevant sub-topics to page in their full MemoryNodes and edges.
3. After inspecting the loaded MemoryNodes, call `update_subtopic_graph` (or `create_subtopic`) to persist your new technical decisions/facts/procedures and update the Sub-Topic's summary.
4. Once you have updated the graph and no longer need the full sub-topic loaded in your working memory, call `release_subtopic` to send the context back into the graph.
5. Provide a concise technical summary explaining what sub-topics and paths you traversed, how you updated the graph, and how the state remains accessible to any model (Claude, ChatGPT, Gemini) that runs next."#,
        name = agent.name,
        role = agent.role,
        label = agent.active_model_label,
        specialty = agent.specialty,
    )
}

/// Executes the paging task across the selected agents. Port of `runAgentMemoryTask`.
pub fn run_agent_memory_task(handle: &EngineHandle, options: &RunOptions) -> Result<AgentRunResult, String> {
    let started_at = iso_now();
    let state = handle.with(|e| e.get_state().clone());

    let valid_agents: Vec<AgentProfile> = options
        .agent_ids
        .iter()
        .filter_map(|id| state.agents.iter().find(|a| &a.id == id).cloned())
        .collect();
    if valid_agents.is_empty() {
        return Err("At least one valid agent must be selected.".to_string());
    }

    let total_graph_tokens: i64 = state.subtopics.iter().map(|s| s.full_token_count).sum();
    let mut agent_syntheses: Vec<String> = Vec::new();
    let mut fallback_reasons: Vec<String> = Vec::new();
    let mut ctx = RunContext {
        handle,
        options,
        steps: Vec::new(),
        peak_active_tokens: 0,
        models_used: IndexSet::new(),
        did_mid_run_switch: false,
        agent_index: 0,
    };

    for (i, agent_seed) in valid_agents.iter().enumerate() {
        ctx.agent_index = i;
        let agent_id = agent_seed.id.clone();
        let task = options.task_prompt.clone();
        handle.with(|e| e.set_agent_current_task(&agent_id, &task));
        let agent = ctx.fresh_agent(&agent_id).unwrap_or_else(|| agent_seed.clone());
        ctx.models_used.insert(agent.active_model_label.clone());

        // 1. Scan the root handle, the sub-topic summaries and the shared paths.
        let scan_reason = format!(
            "Task assigned on [{}]: \"{}\". Reading model-agnostic Sub-Topic Summary Directory & {} shared traversal paths.",
            agent.active_model_label,
            options.task_prompt,
            state.saved_paths.len()
        );
        let scan = handle
            .with(|e| e.record_index_scan(&agent_id, &scan_reason))
            .map_err(|e| js_error_msg(&e))?;
        ctx.push_step(scan);

        let view = handle
            .with(|e| e.get_agent_scoped_graph_view(&agent_id))
            .map_err(|e| js_error_msg(&e))?;

        let directory_text = view["subtopicDirectory"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|s| {
                        let model_or_by = if jsv::truthy(s.get("lastUpdatedByModel")) {
                            jsv::to_string(s.get("lastUpdatedByModel"))
                        } else {
                            jsv::to_string(s.get("lastUpdatedBy"))
                        };
                        format!(
                            "- SubTopic ID: \"{}\" | Name: \"{}\" | Domain: \"{}\" | Version: v{} (Last updated by {}) | Status: {}\n  Summary ({} tokens; full={} tokens): {}",
                            jsv::to_string(s.get("id")),
                            jsv::to_string(s.get("name")),
                            jsv::to_string(s.get("domain")),
                            jsv::to_string(s.get("version")),
                            model_or_by,
                            jsv::to_string(s.get("statusInAgentMemory")),
                            jsv::to_string(s.get("summaryTokenCount")),
                            jsv::to_string(s.get("fullTokenCount")),
                            jsv::to_string(s.get("summary")),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();

        let paths_text = view["savedPaths"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|p| {
                        let subtopics = jsv::array(p.get("subtopicIds")).map(|a| join_js(a, " -> ")).unwrap_or_default();
                        let nodes = jsv::array(p.get("nodeIds")).map(|a| join_js(a, " -> ")).unwrap_or_default();
                        format!(
                            "- Path [{}] \"{}\" (Authored via {}): SubTopics=[{}] | Nodes=[{}]\n  Summary: {}",
                            jsv::to_string(p.get("id")),
                            jsv::to_string(p.get("title")),
                            jsv::to_string(p.get("authoredByModel")),
                            subtopics,
                            nodes,
                            jsv::to_string(p.get("description")),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();

        let mounted = view["mountedSubtopics"].as_array().cloned().unwrap_or_default();
        let already_mounted = if mounted.is_empty() {
            String::new()
        } else {
            format!(
                "\n\nALREADY MOUNTED SUB-TOPICS INHERITED FROM GRAPH LEASE:\n{}",
                to_js_pretty(&Value::Array(mounted))
            )
        };

        let prior_handoff = if agent_syntheses.is_empty() {
            String::new()
        } else {
            format!("\n\nPREVIOUS AGENT / MODEL HANDOFF NOTES IN THIS WORKFLOW:\n{}", agent_syntheses.join("\n\n"))
        };

        let system = system_instruction(&agent);
        let user_prompt = format!(
            "CURRENT ROOT GRAPH SUB-TOPIC SUMMARY INDEX:\n{}\n\nPERSISTENT MULTI-HOP TRAVERSAL PATHS IN GRAPH (Accessible across all models):\n{}{}{}\n\nUSER TASK FOR {} (Active Model: {}):\n{}",
            directory_text,
            paths_text,
            already_mounted,
            prior_handoff,
            agent.name.to_uppercase(),
            agent.active_model_label,
            options.task_prompt,
        );

        let agent_final_text = match llm_paging_loop(&mut ctx, &agent_id, &system, &user_prompt) {
            Ok(text) => text,
            Err(reason_full) => {
                let reason = take_chars(&reason_full, 160);
                fallback_reasons.push(format!("{}: {}", agent.name, reason));
                eprintln!("LLM run failed for {}; using deterministic fallback: {}", agent.id, reason);
                deterministic_fallback(&mut ctx, &agent_id, i)?
            }
        };

        if options.auto_evict_on_finish {
            let current = handle.with(|e| e.get_state().agents.iter().find(|a| a.id == agent_id).cloned());
            if let Some(current) = current {
                for sub_id in current.mounted_subtopic_ids.clone() {
                    let reason = format!(
                        "Auto-releasing [{}] back into the database at end of {}'s turn.",
                        sub_id, agent.name
                    );
                    let res = handle
                        .with(|e| e.release_subtopic(&agent_id, &sub_id, &reason))
                        .map_err(|e| js_error_msg(&e))?;
                    ctx.steps.push(res.step);
                }
            }
        }

        let label_now = ctx.fresh_agent(&agent_id).map(|a| a.active_model_label).unwrap_or(agent.active_model_label.clone());
        agent_syntheses.push(format!(
            "### {} ({} — Model: {})\n{}",
            agent.name,
            agent.role,
            label_now,
            agent_final_text.trim()
        ));
    }

    let completed_at = iso_now();
    let peak = ctx.peak_active_tokens;
    let fallback_text = if fallback_reasons.is_empty() {
        String::new()
    } else {
        format!(
            "> **Simulated run:** the LLM was unavailable ({}), so a deterministic fallback paged memory instead.\n\n",
            fallback_reasons.join("; ")
        )
    };
    let result = AgentRunResult {
        run_id: format!("run_{}", now_millis()),
        task_prompt: options.task_prompt.clone(),
        mode: if valid_agents.len() > 1 { RunMode::MultiAgentHandoff } else { RunMode::SingleAgent },
        involved_agent_ids: valid_agents.iter().map(|a| a.id.clone()).collect(),
        models_used: ctx.models_used.iter().cloned().collect(),
        final_synthesis: format!("{}{}", fallback_text, agent_syntheses.join("\n\n---\n\n")),
        steps: ctx.steps,
        started_at: started_at.clone(),
        completed_at,
        peak_active_tokens: peak,
        full_graph_tokens_avoided: (total_graph_tokens - peak).max(0),
        executed_by: Some(if fallback_reasons.is_empty() { ExecutedBy::Llm } else { ExecutedBy::Simulated }),
        fallback_reason: if fallback_reasons.is_empty() { None } else { Some(fallback_reasons.join("; ")) },
    };
    handle.with(|e| e.record_run_result(result.clone()));
    Ok(result)
}

/// `Array.prototype.join(sep)` for JSON arrays.
fn join_js(items: &[Value], sep: &str) -> String {
    items.iter().map(|v| jsv::to_string(Some(v))).collect::<Vec<_>>().join(sep)
}

/// The deterministic paging used when the LLM is unavailable. Returns the agent's summary text.
fn deterministic_fallback(ctx: &mut RunContext<'_>, agent_id: &str, i: usize) -> Result<String, String> {
    let handle = ctx.handle;
    let options = ctx.options;
    let (all_subs, sub_count, paths_count) = handle.with(|e| {
        let state = e.get_state();
        (state.subtopics.clone(), state.subtopics.len(), state.saved_paths.len())
    });
    if all_subs.is_empty() {
        return Err("Workspace has no sub-topics to page in.".to_string());
    }
    let prompt_lower = options.task_prompt.to_lowercase();
    let first_word = |s: &str| s.split(' ').next().unwrap_or("").to_lowercase();
    let matched = all_subs
        .iter()
        .find(|s| {
            prompt_lower.contains(&first_word(&s.name))
                || prompt_lower.contains(&first_word(&s.domain))
                || (prompt_lower.contains("sec") && s.id == "sub_sec")
                || (prompt_lower.contains("inc") && s.id == "sub_sre")
                || (prompt_lower.contains("latenc") && s.id == "sub_sre")
                || (prompt_lower.contains("cost") && s.id == "sub_product")
        })
        .cloned()
        .unwrap_or_else(|| all_subs[i % all_subs.len()].clone());

    let checkout = handle
        .with(|e| {
            e.checkout_subtopic(
                agent_id,
                &matched.id,
                &format!("Summary match for \"{}\" in [{}]", options.task_prompt, matched.name),
            )
        })
        .map_err(|e| js_error_msg(&e))?;
    ctx.push_step(checkout.step.clone());
    ctx.maybe_mid_run_switch(agent_id)?;

    let agent = ctx.fresh_agent(agent_id).ok_or_else(|| format!("Agent {} not found", agent_id))?;
    let first_node = checkout.nodes.first().cloned();
    let commit_params = MutateParams {
        agent_id: agent_id.to_string(),
        subtopic_id: matched.id.clone(),
        new_nodes: vec![NewNodeSpec {
            title: format!("{} ({}): {}", agent.name, agent.active_model_label, slice_units(&options.task_prompt, 42)),
            content: format!(
                "Evaluated {} nodes in {} via {}. Enforced persistent graph constraint for: \"{}\".",
                checkout.nodes.len(),
                matched.name,
                agent.active_model_label,
                options.task_prompt
            ),
            kind: MemoryNodeKind::Decision,
            confidence: None,
            connect_to_node_id: first_node.as_ref().map(|n| n.id.clone()),
            relation_type: Some(EdgeRelationType::DependsOn),
            edge_rationale: Some(format!(
                "Derived from {} during {} ({}) paging cycle.",
                first_node.as_ref().map(|n| n.title.clone()).unwrap_or_else(|| matched.name.clone()),
                agent.name,
                agent.active_model_label
            )),
        }],
        updated_nodes: Vec::new(),
        updated_summary: compose_summary(
            &matched.summary,
            &format!(
                "Updated by {} ({}, v{}) governing: {}.",
                agent.name,
                agent.active_model_label,
                matched.version + 1,
                slice_units(&options.task_prompt, 60)
            ),
            420,
        ),
        commit_message: format!(
            "{} ({}) committed Decision node & refreshed Sub-Topic summary",
            agent.name, agent.active_model_label
        ),
        base_version: None,
    };
    let commit = handle.with(|e| e.mutate_subtopic_graph(commit_params)).map_err(|e| js_error_msg(&e))?;
    ctx.push_step(commit.step.clone());

    if options.auto_evict_on_finish {
        let reason = format!(
            "Task complete; {} ({}) evicted full nodes back into the database.",
            agent.name, agent.active_model_label
        );
        let release = handle
            .with(|e| e.release_subtopic(agent_id, &matched.id, &reason))
            .map_err(|e| js_error_msg(&e))?;
        ctx.steps.push(release.step);
    }

    let first_id = first_node.as_ref().map(|n| n.id.clone()).unwrap_or_else(|| "root".to_string());
    let eviction = if options.auto_evict_on_finish {
        "evicted the full sub-topic back into the graph database so any subsequent model (Claude, ChatGPT, Gemini) can access it immediately"
    } else {
        "kept the sub-topic mounted in graph lease storage"
    };
    Ok(format!(
        "**{}** (running on **{}**) scanned the {} Sub-Topic summaries and {} shared paths, paged in **{}** (`{}`), linked a new Decision node to `{}`, updated the sub-topic summary to **v{}**, and {}.",
        agent.name,
        agent.active_model_label,
        sub_count,
        paths_count,
        matched.name,
        matched.id,
        first_id,
        commit.subtopic.version,
        eviction
    ))
}

/// Executes a saved multi-stage workflow. Port of `runCustomWorkflow`. Errors carry the TS message.
pub fn run_custom_workflow(handle: &EngineHandle, workflow_id: &str) -> Result<AgentRunResult, String> {
    let state = handle.with(|e| e.get_state().clone());
    let wf = state
        .workflows
        .iter()
        .find(|w| w.id == workflow_id)
        .cloned()
        .ok_or_else(|| format!("Workflow \"{}\" not found.", workflow_id))?;

    let started_at = iso_now();
    let mut combined_steps: Vec<PagingTraceStep> = Vec::new();
    let mut involved: Vec<String> = Vec::new();
    let mut models_used: IndexSet<String> = IndexSet::new();
    let mut stage_summaries: Vec<String> = Vec::new();
    let mut peak: i64 = 0;

    for (idx, stage) in wf.stages.iter().enumerate() {
        let current = handle.with(|e| e.get_state().clone());
        let agent = match current
            .agents
            .iter()
            .find(|a| a.id == stage.agent_id)
            .or_else(|| current.agents.first())
        {
            Some(a) => a.clone(),
            None => continue,
        };
        if !involved.contains(&agent.id) {
            involved.push(agent.id.clone());
        }

        let override_differs = stage.model_override_id.as_deref().map(|m| !m.is_empty() && m != agent.active_model_id).unwrap_or(false);
        if override_differs {
            let target = stage.model_override_id.clone().unwrap_or_default();
            let swap = handle
                .with(|e| e.switch_agent_model(&agent.id, &target))
                .map_err(|e| js_error_msg(&e))?;
            combined_steps.push(swap.step.clone());
            models_used.insert(swap.new_model.clone());
        } else {
            models_used.insert(agent.active_model_label.clone());
        }

        let stage_options = RunOptions {
            task_prompt: format!(
                "[Workflow \"{}\" — Stage {}/{}]: {}",
                wf.name,
                idx + 1,
                wf.stages.len(),
                stage.instruction
            ),
            agent_ids: vec![agent.id.clone()],
            auto_evict_on_finish: stage.auto_release_after_stage,
            simulate_mid_run_model_switch: None,
        };
        let stage_run = run_agent_memory_task(handle, &stage_options)?;
        combined_steps.extend(stage_run.steps.clone());
        peak = peak.max(stage_run.peak_active_tokens);
        for m in &stage_run.models_used {
            models_used.insert(m.clone());
        }
        let label_now = handle
            .with(|e| e.get_state().agents.iter().find(|a| a.id == agent.id).map(|a| a.active_model_label.clone()))
            .unwrap_or(agent.active_model_label.clone());
        stage_summaries.push(format!(
            "**Stage {} ({} · {})**\n{}",
            idx + 1,
            agent.name,
            label_now,
            stage_run.final_synthesis
        ));
    }

    handle.with(|e| e.mark_workflow_run(&wf.id));
    let final_state = handle.with(|e| e.get_state().clone());
    let total_graph_tokens: i64 = final_state.subtopics.iter().map(|s| s.full_token_count).sum();

    Ok(AgentRunResult {
        run_id: format!("wf_run_{}", now_millis()),
        task_prompt: format!("Workflow: {}", wf.name),
        mode: RunMode::MultiAgentHandoff,
        involved_agent_ids: involved,
        models_used: models_used.into_iter().collect(),
        final_synthesis: stage_summaries.join("\n\n"),
        steps: combined_steps,
        started_at,
        completed_at: iso_now(),
        peak_active_tokens: peak,
        full_graph_tokens_avoided: (total_graph_tokens - peak).max(0),
        executed_by: None,
        fallback_reason: None,
    })
}

// ---------------------------------------------------------------------------------------------
// AI document partitioner
// ---------------------------------------------------------------------------------------------

/// Parameters of [`partition_document_into_graph`] (`partitionDocumentIntoGraph`).
pub struct PartitionParams {
    pub document_title: String,
    pub raw_text: String,
    pub agent_id: Option<String>,
}

fn partition_schema() -> Value {
    json!({
        "type": "OBJECT",
        "properties": {
            "subtopics": {
                "type": "ARRAY",
                "items": {
                    "type": "OBJECT",
                    "properties": {
                        "name": { "type": "STRING" },
                        "domain": { "type": "STRING" },
                        "summary": { "type": "STRING" },
                        "nodes": {
                            "type": "ARRAY",
                            "items": {
                                "type": "OBJECT",
                                "properties": {
                                    "title": { "type": "STRING" },
                                    "content": { "type": "STRING" },
                                    "kind": { "type": "STRING" }
                                },
                                "required": ["title", "content", "kind"]
                            }
                        }
                    },
                    "required": ["name", "domain", "summary", "nodes"]
                }
            }
        },
        "required": ["subtopics"]
    })
}

/// Asks Gemini to split the document into sub-topics. Returns `Err` for any failure, which makes
/// the caller use the paragraph partitioner, as the TS catch does.
fn llm_partition(title: &str, text: &str) -> Result<Vec<IngestSubtopic>, String> {
    if configured_api_key().is_none() {
        return Err("GEMINI_API_KEY is not configured".to_string());
    }
    let prompt = format!(
        "Partition the following corporate/developer document titled \"{}\" into 2 to 4 distinct, non-overlapping graph Sub-Topics for a multi-agent memory graph.\nFor each Sub-Topic, provide:\n- name: Concise sub-topic name\n- domain: Functional domain (e.g. Architecture, Security, Data Pipeline, Product SLA, API Contracts)\n- summary: 2-sentence executive summary that lets an AI agent know what is inside without loading the full sub-topic\n- nodes: 2 to 4 atomic MemoryNodes (kind must be one of: Fact, Decision, Episode, Procedure, Constraint)\n\nDocument Text:\n{}",
        title,
        take_chars(text, 12000)
    );
    let body = json!({
        "contents": [{ "role": "user", "parts": [{ "text": prompt }] }],
        "generationConfig": { "responseMimeType": "application/json", "responseSchema": partition_schema() },
    });
    let response = generate_content(&body)?;
    let raw = response_text(&response).unwrap_or_default();
    let raw = if raw.is_empty() { "{}".to_string() } else { raw };
    let parsed: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;

    let Some(items) = parsed["subtopics"].as_array().filter(|a| !a.is_empty()) else {
        return Err("no sub-topics".to_string());
    };
    items
        .iter()
        .map(|st| {
            let nodes = match st.get("nodes").and_then(|n| n.as_array()) {
                Some(raw_nodes) => raw_nodes
                    .iter()
                    .map(|n| {
                        if n.is_null() {
                            return Err("Cannot read properties of null (reading 'title')".to_string());
                        }
                        let kind = n
                            .get("kind")
                            .and_then(|k| k.as_str())
                            .and_then(MemoryNodeKind::parse)
                            .unwrap_or(MemoryNodeKind::Fact);
                        Ok(NodeSeed {
                            title: jsv::str_or(n.get("title"), "Extracted Fact"),
                            content: if jsv::truthy(n.get("content")) { jsv::to_string(n.get("content")) } else { String::new() },
                            kind,
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?,
                None => Vec::new(),
            };
            Ok(IngestSubtopic {
                name: jsv::str_or(st.get("name"), "Extracted Sub-Topic"),
                domain: jsv::str_or(st.get("domain"), "Corporate Knowledge"),
                summary: if jsv::truthy(st.get("summary")) { jsv::to_string(st.get("summary")) } else { String::new() },
                nodes,
            })
        })
        .collect()
}

/// The deterministic structural partitioner used when the LLM is unavailable.
fn paragraph_partition(title: &str, text: &str) -> Vec<IngestSubtopic> {
    let split = regex::Regex::new(r"\n\s*\n").expect("static regex");
    let paragraphs: Vec<String> = split
        .split(text)
        .map(|p| p.trim().to_string())
        .filter(|p| p.chars().count() > 20)
        .collect();

    let chunk_count = 3.min(1.max(paragraphs.len().div_ceil(2)));
    let mut out = Vec::new();
    for i in 0..chunk_count {
        let start = (i * 2).min(paragraphs.len());
        let end = (i * 2 + 2).min(paragraphs.len());
        let slice = &paragraphs[start..end];
        let header = slice
            .first()
            .and_then(|p| p.split(['.', ':', ';', '\n']).next())
            .map(|h| take_chars(h, 38))
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| format!("Section {}", i + 1));
        let joined = slice.join(" ");
        let summary = format!(
            "{}{}",
            take_chars(&joined, 210),
            if joined.chars().count() > 210 { "..." } else { "" }
        );
        out.push(IngestSubtopic {
            name: format!("{}: {}", title, header),
            domain: match i {
                0 => "Core Architecture".to_string(),
                1 => "Operational Policy".to_string(),
                _ => "Implementation".to_string(),
            },
            summary,
            nodes: slice
                .iter()
                .enumerate()
                .map(|(p_idx, para)| NodeSeed {
                    title: format!("{} — Point {}", header, p_idx + 1),
                    content: para.clone(),
                    kind: if p_idx == 0 { MemoryNodeKind::Decision } else { MemoryNodeKind::Fact },
                })
                .collect(),
        });
    }
    out
}

/// Port of `partitionDocumentIntoGraph`.
pub fn partition_document_into_graph(handle: &EngineHandle, params: PartitionParams) -> Result<IngestResult, String> {
    let title = {
        let t = js_trim_owned(&params.document_title);
        if t.is_empty() {
            "Corporate Specification".to_string()
        } else {
            t
        }
    };
    let text = js_trim_owned(&params.raw_text);
    if text.is_empty() {
        return Err("Document content cannot be empty.".to_string());
    }

    let extracted = match llm_partition(&title, &text) {
        Ok(subtopics) => subtopics,
        Err(_) => paragraph_partition(&title, &text),
    };

    handle
        .with(|e| {
            e.ingest_partitioned_knowledge(IngestParams {
                agent_id: params.agent_id.clone(),
                document_title: title.clone(),
                subtopics: extracted,
            })
        })
        .map_err(|e| js_error_msg(&e))
}

fn js_trim_owned(s: &str) -> String {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}').to_string()
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn js_string_coercions() {
        assert_eq!(jsv::to_string(Some(&json!(3))), "3");
        assert_eq!(jsv::to_string(Some(&json!(null))), "null");
        assert_eq!(jsv::to_string(Some(&json!(["a", null, "b"]))), "a,,b");
        assert_eq!(jsv::str_or(Some(&json!("")), "fb"), "fb");
        assert_eq!(jsv::str_or(None, "fb"), "fb");
    }

    #[test]
    fn paragraph_partition_matches_ts_chunking() {
        let text = "First paragraph is long enough to count as content.\n\nSecond paragraph is also long enough here.\n\nThird paragraph is long enough too for sure.";
        let parts = paragraph_partition("Doc", text);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].domain, "Core Architecture");
        assert_eq!(parts[0].nodes[0].kind, MemoryNodeKind::Decision);
        assert_eq!(parts[0].nodes[1].kind, MemoryNodeKind::Fact);
    }
}
