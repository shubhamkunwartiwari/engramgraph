//! Port of `server.ts`: every HTTP route, the middleware chain and static serving.
//!
//! Middleware order matches Express: JSON body parsing (10 MB limit, strict, `{}` when the body is
//! empty or not JSON), same-origin CORS (`ENGRAM_CORS_ORIGINS` allows more), bearer-token auth for
//! `/api` mutations (401 with a wrong token, 503 in production without a token), then the route.
//! `rateLimit(n)` is applied per route inside its handler, after auth, like the TS.
//!
//! Database routes: `POST /api/db/connect {url}` replaces the TypeScript graph-database connect route. The three
//! graph exports are `GET /api/graph/export-cypher` (`{cypher}`), `GET /api/graph/export-sql`
//! (`{sql}`, see `crate::db::export_sql`) and `GET /api/graph/export-json` (the full state).
//!
//! Benchmark routes: `GET /api/benchmark` is computed once and cached, `POST /api/benchmark/run` adds the live
//! state as an extra row and is rate limited, both through [`crate::benchmark`].

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, FromRequestParts, Path, Request, State};
use axum::http::header::{self, HeaderValue};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post};
use axum::Router;
use serde::Serialize;
use serde_json::{json, Map, Value};
use tower_http::services::{ServeDir, ServeFile};

use crate::agent::{self, jsv, EngineHandle, PartitionParams, RunOptions};
use crate::benchmark::{run_academic_benchmark_suite, suite_json, to_suite_result};
use crate::db;
use crate::graph_store::{
    snapshot_ops, CheckoutResult, CreateAgentParams, CreateSubtopicParams, CreateWorkspaceParams, EngineError,
    GraphMemoryEngine, MutateParams, NewNodeSpec, NodeSeed, OccConflictError, RegisterIdeParams,
    RegisterModelParams, SaveGraphPathParams, SaveWorkflowParams, UpdatedNodeSpec, WorkflowStageSpec,
    WorkspaceTemplate,
};
use crate::jsnum::to_js_string;
use crate::paper::{OFFICIAL_AUTHOR_ORCID, OFFICIAL_PAPER_DOI};
use crate::types::*;

const JSON_LIMIT_BYTES: usize = 10 * 1024 * 1024;
const RATE_WINDOW: Duration = Duration::from_secs(60);
const ALLOWED_HEADERS: &str = "Origin, X-Requested-With, Content-Type, Accept, X-Engram-Client, Authorization";
const ALLOWED_METHODS: &str = "GET, POST, PUT, DELETE, OPTIONS";
// ---------------------------------------------------------------------------------------------
// Configuration and shared state
// ---------------------------------------------------------------------------------------------

/// Settings read from the environment at startup (the TS reads them per request, same effect).
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// `ENGRAM_API_TOKEN`; empty when unset.
    pub api_token: String,
    /// `NODE_ENV === 'production'`.
    pub production: bool,
    /// `ENGRAM_ALLOW_UNAUTHENTICATED === 'true'`.
    pub allow_unauthenticated: bool,
    /// `ENGRAM_CORS_ORIGINS`, split on commas.
    pub allowed_origins: Vec<String>,
    /// Directory of the built UI (`<cwd>/dist`).
    pub dist_dir: PathBuf,
}

impl AppConfig {
    pub fn from_env() -> Self {
        let allowed_origins = std::env::var("ENGRAM_CORS_ORIGINS")
            .unwrap_or_default()
            .split(',')
            .map(|o| o.trim().to_string())
            .filter(|o| !o.is_empty())
            .collect();
        Self {
            api_token: std::env::var("ENGRAM_API_TOKEN").unwrap_or_default(),
            production: std::env::var("NODE_ENV").map(|v| v == "production").unwrap_or(false),
            allow_unauthenticated: std::env::var("ENGRAM_ALLOW_UNAUTHENTICATED").map(|v| v == "true").unwrap_or(false),
            allowed_origins,
            dist_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join("dist"),
        }
    }
}

/// An in-memory limiter, one per route, like each `rateLimit(n)` in the TS.
#[derive(Debug)]
pub struct RateLimiter {
    max_per_minute: usize,
    hits: Mutex<HashMap<String, Vec<Instant>>>,
}

impl RateLimiter {
    pub fn new(max_per_minute: usize) -> Self {
        Self { max_per_minute, hits: Mutex::new(HashMap::new()) }
    }

    /// Records a hit for `key`. Returns `false` when the key is over its budget (not recorded then).
    pub fn allow(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut hits = self.hits.lock().unwrap_or_else(|p| p.into_inner());
        let recent: Vec<Instant> = hits
            .get(key)
            .map(|v| v.iter().copied().filter(|t| now.duration_since(*t) < RATE_WINDOW).collect())
            .unwrap_or_default();
        if recent.len() >= self.max_per_minute {
            hits.insert(key.to_string(), recent);
            return false;
        }
        let mut recent = recent;
        recent.push(now);
        hits.insert(key.to_string(), recent);
        true
    }
}

#[derive(Debug)]
pub struct Limits {
    /// `POST /api/agent/run`, `POST /api/graph/ingest-document`, `POST /api/workflows/:id/run`.
    pub spend_llm: RateLimiter,
    pub ingest: RateLimiter,
    pub workflow_run: RateLimiter,
    /// `POST /api/benchmark/run`.
    pub benchmark_run: RateLimiter,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            spend_llm: RateLimiter::new(10),
            ingest: RateLimiter::new(10),
            workflow_run: RateLimiter::new(10),
            benchmark_run: RateLimiter::new(5),
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub engine: EngineHandle,
    pub config: Arc<AppConfig>,
    pub limits: Arc<Limits>,
    /// `cachedBenchmark` in server.ts: the `GET /api/benchmark` document, filled on first success.
    pub benchmark: Arc<tokio::sync::OnceCell<Value>>,
}

impl AppState {
    /// A state around a fresh engine (the TS `new GraphMemoryEngine()`).
    pub fn new(engine: GraphMemoryEngine, config: AppConfig) -> Self {
        Self {
            engine: EngineHandle::new(engine),
            config: Arc::new(config),
            limits: Arc::new(Limits::default()),
            benchmark: Arc::new(tokio::sync::OnceCell::new()),
        }
    }
}

/// Per-request data the edge middleware attaches: the parsed JSON body and `req.ip`.
#[derive(Clone)]
struct Parsed {
    body: Value,
    ip: String,
}

impl Parsed {
    fn ip(&self) -> &str {
        &self.ip
    }
}

/// Extractor for the parsed body and client address.
struct Req(Parsed);

impl<S: Send + Sync> FromRequestParts<S> for Req {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Req(parts.extensions.get::<Parsed>().cloned().unwrap_or(Parsed {
            body: Value::Object(Map::new()),
            ip: "unknown".to_string(),
        })))
    }
}


// ---------------------------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------------------------

/// `JSON.stringify(value)`: compact, insertion-ordered, JS number formatting.
pub fn to_js_compact(value: &Value) -> String {
    let mut out = String::new();
    write_compact(value, &mut out);
    out
}

fn write_compact(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            let x = n.as_f64().unwrap_or(f64::NAN);
            if x.is_finite() {
                out.push_str(&to_js_string(x));
            } else {
                out.push_str("null");
            }
        }
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_compact(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (key, item)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_else(|_| "\"\"".into()));
                out.push(':');
                write_compact(item, out);
            }
            out.push('}');
        }
    }
}

fn json_status(status: StatusCode, body: &Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"))],
        to_js_compact(body),
    )
        .into_response()
}

fn ok(body: Value) -> Response {
    json_status(StatusCode::OK, &body)
}

fn error_body(message: &str) -> Value {
    json!({ "error": message })
}

fn html_error(status: StatusCode, message: &str) -> Response {
    let escaped = message.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let body = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>Error</title>\n</head>\n<body>\n<pre>{}</pre>\n</body>\n</html>\n",
        escaped
    );
    (
        status,
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"))],
        body,
    )
        .into_response()
}

/// An engine failure as the handlers see it.
#[derive(Debug)]
enum ApiError {
    Occ(OccConflictError),
    Msg(String),
}

impl From<EngineError> for ApiError {
    fn from(err: EngineError) -> Self {
        match err {
            EngineError::Occ(occ) => ApiError::Occ(occ),
            EngineError::Message(msg) => ApiError::Msg(msg),
        }
    }
}

impl From<String> for ApiError {
    fn from(msg: String) -> Self {
        ApiError::Msg(msg)
    }
}

/// Port of `sendError`: OCC conflicts are 409 with their fields; server errors hide the message.
fn send_error(err: ApiError, status: u16, fallback: &str) -> Response {
    match err {
        ApiError::Occ(occ) => json_status(
            StatusCode::CONFLICT,
            &json!({
                "error": occ.message(),
                "code": OccConflictError::CODE,
                "subtopicId": occ.subtopic_id,
                "baseVersion": occ.base_version,
                "currentVersion": occ.current_version,
                "conflictingKeys": occ.conflicting_keys,
            }),
        ),
        ApiError::Msg(msg) => {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            if status >= 500 {
                eprintln!("{}: {}", fallback, msg);
                json_status(code, &error_body(fallback))
            } else if msg.is_empty() {
                json_status(code, &error_body(fallback))
            } else {
                json_status(code, &error_body(&msg))
            }
        }
    }
}

fn bad_request(message: &str) -> Response {
    json_status(StatusCode::BAD_REQUEST, &error_body(message))
}

/// Serializes a value into JSON, or an empty object if it cannot be represented.
fn to_value<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

/// `{ ...result, state }`: the result's keys in order, then `state`.
fn with_state(result: Value, state: Value) -> Value {
    let mut map = match result {
        Value::Object(map) => map,
        other => {
            let mut m = Map::new();
            m.insert("value".into(), other);
            m
        }
    };
    map.insert("state".into(), state);
    Value::Object(map)
}

fn state_value(engine: &mut GraphMemoryEngine) -> Value {
    engine.get_state().to_json_value()
}

/// Runs engine work on a blocking thread (the mirror may wait on the database).
async fn blocking<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    tokio::task::spawn_blocking(f).await.expect("engine task panicked")
}

// ---------------------------------------------------------------------------------------------
// JS-style field access on request bodies
// ---------------------------------------------------------------------------------------------

fn field<'a>(body: &'a Value, key: &str) -> Option<&'a Value> {
    body.as_object().and_then(|m| m.get(key))
}

fn truthy_field(body: &Value, key: &str) -> bool {
    jsv::truthy(field(body, key))
}

fn string_field(body: &Value, key: &str, fallback: &str) -> String {
    jsv::str_or(field(body, key), fallback)
}

/// `String(x)` of a field that may be missing.
fn str_of(body: &Value, key: &str) -> String {
    jsv::to_string(field(body, key))
}

/// `x ? String(x) : undefined`.
fn opt_str(body: &Value, key: &str) -> Option<String> {
    if truthy_field(body, key) {
        Some(str_of(body, key))
    } else {
        None
    }
}

/// `Array.isArray(x) ? x : []` as a list of values.
fn array_of(body: &Value, key: &str) -> Vec<Value> {
    jsv::array(field(body, key)).cloned().unwrap_or_default()
}

/// `Number.isFinite(Number(x))`.
fn finite_number(v: Option<&Value>) -> Option<f64> {
    let n = jsv::to_number(v);
    if n.is_finite() {
        Some(n)
    } else {
        None
    }
}

fn type_error_null(prop: &str) -> String {
    format!("Cannot read properties of null (reading '{}')", prop)
}

fn type_error_undefined(prop: &str) -> String {
    format!("Cannot read properties of undefined (reading '{}')", prop)
}

/// `value.trim()` for a field that must be a string. Mirrors the TypeError messages.
fn trimmed_string(item: &Value, key: &str) -> Result<String, String> {
    match item.get(key) {
        None => Err(type_error_undefined("trim")),
        Some(Value::Null) => Err(type_error_null("trim")),
        Some(Value::String(s)) => Ok(s.trim().to_string()),
        Some(_) => Err(format!("s.{}.trim is not a function", key)),
    }
}

// ---------------------------------------------------------------------------------------------
// Edge middleware: JSON parsing, CORS and auth
// ---------------------------------------------------------------------------------------------

fn is_json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json"))
        .unwrap_or(false)
}

/// The Express `req.ip` with `trust proxy = 1`: the rightmost `X-Forwarded-For` entry, else the peer.
fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(last) = xff.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).last() {
            return last.to_string();
        }
    }
    peer.map(|p| p.ip().to_string()).unwrap_or_else(|| "unknown".to_string())
}

fn parse_json_body(bytes: &[u8]) -> Result<Value, String> {
    if bytes.is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let trimmed = text.trim_start();
    match trimmed.chars().next() {
        Some('{') | Some('[') => serde_json::from_str(text).map_err(|e| format!("SyntaxError: {}", e)),
        _ => Err("SyntaxError: Unexpected token in JSON at position 0".to_string()),
    }
}

fn token_matches(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn apply_cors(headers: &mut HeaderMap, request_origin: Option<&str>, allowed: &[String]) {
    if let Some(origin) = request_origin {
        if allowed.iter().any(|a| a == origin) {
            if let Ok(value) = HeaderValue::from_str(origin) {
                headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
            }
            headers.append(header::VARY, HeaderValue::from_static("Origin"));
        }
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(ALLOWED_HEADERS),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(ALLOWED_METHODS),
    );
}

async fn edge(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let ip = client_ip(req.headers(), peer);

    // 1. express.json({ limit: '10mb' }) runs first for every request.
    let body = if is_json_content_type(req.headers()) {
        let (parts, body) = req.into_parts();
        let bytes = match to_bytes(body, JSON_LIMIT_BYTES).await {
            Ok(bytes) => bytes,
            Err(_) => {
                // Express's default error page: the status text in production, the error in development.
                let message = if state.config.production {
                    "Payload Too Large"
                } else {
                    "PayloadTooLargeError: request entity too large"
                };
                return html_error(StatusCode::PAYLOAD_TOO_LARGE, message);
            }
        };
        let parsed = match parse_json_body(&bytes) {
            Ok(v) => v,
            Err(msg) => {
                let message = if state.config.production { "Bad Request".to_string() } else { msg };
                return html_error(StatusCode::BAD_REQUEST, &message);
            }
        };
        req = Request::from_parts(parts, Body::from(bytes));
        parsed
    } else {
        Value::Object(Map::new())
    };
    req.extensions_mut().insert(Parsed { body, ip });

    // 2. CORS: same-origin unless the origin is listed in ENGRAM_CORS_ORIGINS.
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let allowed = state.config.allowed_origins.clone();
    if req.method() == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        apply_cors(response.headers_mut(), origin.as_deref(), &allowed);
        return response;
    }

    // 3. Authentication for state-changing /api requests.
    let path = req.uri().path().to_string();
    let is_api = path == "/api" || path.starts_with("/api/");
    let is_read = matches!(req.method(), &Method::GET | &Method::HEAD);
    if is_api && !is_read {
        let config = &state.config;
        if !config.api_token.is_empty() {
            let header_value = req
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let bearer = header_value.strip_prefix("Bearer ").unwrap_or("");
            if !bearer.is_empty() && token_matches(bearer, &config.api_token) {
                // authorised
            } else {
                let mut response = json_status(
                    StatusCode::UNAUTHORIZED,
                    &error_body("Missing or invalid API token."),
                );
                apply_cors(response.headers_mut(), origin.as_deref(), &allowed);
                return response;
            }
        } else if config.production && !config.allow_unauthenticated {
            let mut response = json_status(
                StatusCode::SERVICE_UNAVAILABLE,
                &error_body(
                    "Mutations are disabled: set ENGRAM_API_TOKEN (or ENGRAM_ALLOW_UNAUTHENTICATED=true to opt out).",
                ),
            );
            apply_cors(response.headers_mut(), origin.as_deref(), &allowed);
            return response;
        }
    }

    let mut response = next.run(req).await;
    apply_cors(response.headers_mut(), origin.as_deref(), &allowed);
    response
}

// ---------------------------------------------------------------------------------------------
// Routes: graph state and paging
// ---------------------------------------------------------------------------------------------

async fn get_state(State(st): State<AppState>) -> Response {
    let engine = st.engine.clone();
    ok(blocking(move || engine.with(state_value)).await)
}

async fn agent_view(State(st): State<AppState>, Path(agent_id): Path<String>) -> Response {
    let engine = st.engine.clone();
    let result = blocking(move || engine.with(|e| e.get_agent_scoped_graph_view(&agent_id))).await;
    match result {
        Ok(view) => ok(view),
        Err(err) => send_error(err.into(), 404, "Agent not found"),
    }
}

async fn checkout(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "agentId") || !truthy_field(&body, "subtopicId") {
        return bad_request("agentId and subtopicId are required");
    }
    let agent_id = str_of(&body, "agentId");
    let subtopic_id = str_of(&body, "subtopicId");
    let reason = string_field(&body, "reason", "Manual context page-in request");
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let result = e.checkout_subtopic(&agent_id, &subtopic_id, &reason)?;
            Ok::<_, EngineError>(with_state(to_value(&result), state_value(e)))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to checkout sub-topic"),
    }
}

async fn release(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "agentId") || !truthy_field(&body, "subtopicId") {
        return bad_request("agentId and subtopicId are required");
    }
    let agent_id = str_of(&body, "agentId");
    let subtopic_id = str_of(&body, "subtopicId");
    let reason = string_field(&body, "reason", "Agent finished reasoning; context sent back into the database");
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let result = e.release_subtopic(&agent_id, &subtopic_id, &reason)?;
            Ok::<_, EngineError>(with_state(to_value(&result), state_value(e)))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to release sub-topic"),
    }
}

async fn release_all(State(st): State<AppState>) -> Response {
    let engine = st.engine.clone();
    let result: Vec<PagingTraceStep> = blocking(move || engine.with(|e| e.release_all_leases())).await;
    let state = st.engine.clone();
    let state_json = blocking(move || state.with(state_value)).await;
    ok(json!({ "steps": to_value(&result), "state": state_json }))
}

/// `newNodes` of `/api/graph/mutate`. A `null` entry throws in the TS, which the route reports as 400.
fn map_mutate_nodes(raw: &[Value]) -> Result<Vec<NewNodeSpec>, String> {
    raw.iter()
        .map(|n| {
            if n.is_null() {
                return Err(type_error_null("title"));
            }
            let confidence = {
                let raw_conf = field(n, "confidence");
                let base = if matches!(raw_conf, None | Some(Value::Null)) {
                    0.96
                } else {
                    let v = jsv::to_number(raw_conf);
                    if v == 0.0 || v.is_nan() {
                        0.96
                    } else {
                        v
                    }
                };
                base.max(0.0).min(1.0)
            };
            let kind = field(n, "kind")
                .and_then(|k| k.as_str())
                .and_then(MemoryNodeKind::parse)
                .unwrap_or(MemoryNodeKind::Fact);
            let relation = field(n, "relationType")
                .and_then(|r| r.as_str())
                .and_then(parse_relation_name)
                .unwrap_or(EdgeRelationType::RelatesTo);
            Ok(NewNodeSpec {
                title: string_field(n, "title", "Untitled Memory"),
                content: if truthy_field(n, "content") { str_of(n, "content") } else { String::new() },
                kind,
                confidence: Some(confidence),
                connect_to_node_id: opt_str(n, "connectToNodeId"),
                relation_type: Some(relation),
                edge_rationale: opt_str(n, "edgeRationale"),
            })
        })
        .collect()
}

fn parse_relation_name(raw: &str) -> Option<EdgeRelationType> {
    serde_json::from_value(Value::String(raw.to_string())).ok()
}

async fn mutate(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "agentId") || !truthy_field(&body, "subtopicId") {
        return bad_request("agentId and subtopicId are required");
    }
    let new_nodes = match map_mutate_nodes(&array_of(&body, "newNodes")) {
        Ok(nodes) => nodes,
        Err(msg) => return bad_request(&msg),
    };
    let updated_nodes: Vec<UpdatedNodeSpec> = array_of(&body, "updatedNodes")
        .iter()
        .filter(|u| jsv::truthy(u.get("nodeId")))
        .map(|u| UpdatedNodeSpec {
            node_id: str_of(u, "nodeId"),
            title: if truthy_field(u, "title") { Some(str_of(u, "title")) } else { None },
            content: match field(u, "content") {
                None | Some(Value::Null) => String::new(),
                Some(_) => str_of(u, "content"),
            },
        })
        .collect();
    let base_version = match field(&body, "baseVersion") {
        None | Some(Value::Null) => None,
        Some(v) => finite_number(Some(v)),
    };
    let params = MutateParams {
        agent_id: str_of(&body, "agentId"),
        subtopic_id: str_of(&body, "subtopicId"),
        new_nodes,
        updated_nodes,
        updated_summary: string_field(&body, "updatedSummary", ""),
        commit_message: string_field(&body, "commitMessage", "Manual graph memory commit"),
        base_version,
    };
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let result = e.mutate_subtopic_graph(params)?;
            Ok::<_, EngineError>(with_state(to_value(&result), state_value(e)))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to mutate sub-topic graph"),
    }
}

async fn create_subtopic_route(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "name") || !truthy_field(&body, "summary") {
        return bad_request("Sub-topic name and summary are required");
    }
    let mut initial_nodes: Vec<NodeSeed> = Vec::new();
    for n in array_of(&body, "initialNodes") {
        if n.is_null() {
            return bad_request(&type_error_null("title"));
        }
        if !truthy_field(&n, "title") || !truthy_field(&n, "content") {
            continue;
        }
        let title = match field(&n, "title") {
            Some(Value::String(s)) => s.trim().to_string(),
            _ => return bad_request("n.title.trim is not a function"),
        };
        let content = match field(&n, "content") {
            Some(Value::String(s)) => s.trim().to_string(),
            _ => return bad_request("n.content.trim is not a function"),
        };
        let kind = field(&n, "kind")
            .and_then(|k| k.as_str())
            .and_then(MemoryNodeKind::parse)
            .unwrap_or(MemoryNodeKind::Fact);
        initial_nodes.push(NodeSeed { title, content, kind });
    }
    let params = CreateSubtopicParams {
        name: str_of(&body, "name"),
        domain: string_field(&body, "domain", "Specialized Context"),
        summary: str_of(&body, "summary"),
        color: opt_str(&body, "color"),
        created_by_agent_id: opt_str(&body, "createdByAgentId"),
        initial_nodes,
    };
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let result = e.create_subtopic(params)?;
            Ok::<_, EngineError>(with_state(to_value(&result), state_value(e)))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to create sub-topic"),
    }
}

async fn agent_run(State(st): State<AppState>, Req(req): Req) -> Response {
    if !st.limits.spend_llm.allow(req.ip()) {
        return json_status(StatusCode::TOO_MANY_REQUESTS, &error_body("Too many requests; slow down."));
    }
    let body = req.body;
    let agent_ids_raw = match field(&body, "agentIds") {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    if !truthy_field(&body, "taskPrompt") || agent_ids_raw.is_empty() {
        return bad_request("taskPrompt and at least one agentId are required");
    }
    let simulate = field(&body, "simulateMidRunModelSwitch")
        .filter(|s| jsv::truthy(s.get("targetModelId")))
        .map(|s| str_of(s, "targetModelId"));
    let options = RunOptions {
        task_prompt: str_of(&body, "taskPrompt"),
        agent_ids: agent_ids_raw.iter().map(|v| jsv::to_string(Some(v))).collect(),
        auto_evict_on_finish: !matches!(field(&body, "autoEvictOnFinish"), Some(Value::Bool(false))),
        simulate_mid_run_model_switch: simulate,
    };
    let engine = st.engine.clone();
    let result = blocking(move || agent::run_agent_memory_task(&engine, &options)).await;
    match result {
        Ok(run) => {
            let state = st.engine.clone();
            let state_json = blocking(move || state.with(state_value)).await;
            ok(json!({ "run": to_value(&run), "state": state_json }))
        }
        Err(msg) => send_error(ApiError::Msg(msg), 500, "Agent memory execution failed"),
    }
}

async fn switch_model(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "agentId") || !truthy_field(&body, "modelId") {
        return bad_request("agentId and modelId are required");
    }
    let agent_id = str_of(&body, "agentId");
    let model_id = str_of(&body, "modelId");
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let result = e.switch_agent_model(&agent_id, &model_id)?;
            Ok::<_, EngineError>(with_state(to_value(&result), state_value(e)))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to switch agent model"),
    }
}

async fn save_path(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    let node_ids = array_of(&body, "nodeIds");
    if !truthy_field(&body, "title") || node_ids.len() < 2 {
        return bad_request("Path title and at least 2 nodeIds are required");
    }
    let params = SaveGraphPathParams {
        title: str_of(&body, "title"),
        description: string_field(&body, "description", ""),
        node_ids: node_ids.iter().map(|v| jsv::to_string(Some(v))).collect(),
        agent_id: string_field(&body, "agentId", "agent_atlas"),
    };
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let saved = e.save_graph_path(params)?;
            Ok::<_, EngineError>(json!({ "savedPath": to_value(&saved), "state": state_value(e) }))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to save graph path"),
    }
}

/// `POST /api/db/connect {url}`: opens the mirror and writes the whole graph into it.
async fn db_connect(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "url") {
        return bad_request(
            "Database connection URL is required (e.g. postgres://user:pass@localhost:5432/engram, mysql://user:pass@localhost:3306/engram, sqlite:///path/to/engram.db, mongodb://user:pass@localhost:27017/engram, neo4j://user:pass@localhost:7687, redis://localhost:6379/0)",
        );
    }
    let url = str_of(&body, "url");
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let status = e.connect_database(&url, db::connect)?;
            let state = e.get_state();
            let db_kind = state.db_kind.clone();
            let db_endpoint = state.db_endpoint.clone();
            let state_json = state.to_json_value();
            Ok::<_, EngineError>(json!({
                "connected": status.connected,
                "kind": status.kind,
                "endpoint": status.endpoint,
                "message": status.message,
                "dbKind": db_kind,
                "dbEndpoint": db_endpoint,
                "state": state_json,
            }))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to connect to database"),
    }
}

async fn export_cypher(State(st): State<AppState>) -> Response {
    let engine = st.engine.clone();
    let cypher = blocking(move || engine.with(|e| e.generate_export_cypher_script())).await;
    ok(json!({ "cypher": cypher }))
}

/// `GET /api/graph/export-sql`: standard SQL (`engram_nodes` / `engram_edges` inserts).
async fn export_sql(State(st): State<AppState>) -> Response {
    let engine = st.engine.clone();
    let sql = blocking(move || {
        engine.with(|e| {
            let state = e.get_state();
            db::export_sql(&snapshot_ops(state))
        })
    })
    .await;
    ok(json!({ "sql": sql }))
}

/// `GET /api/graph/export-json`: the full state, the same document as `/api/graph/state`.
async fn export_json(State(st): State<AppState>) -> Response {
    get_state(State(st)).await
}

async fn reset(State(st): State<AppState>) -> Response {
    let engine = st.engine.clone();
    let state = blocking(move || {
        engine.with(|e| {
            // resetToDefault does not call getState: no `workspaces` key in the response.
            e.reset_to_default();
            e.state().to_json_value()
        })
    })
    .await;
    ok(json!({ "state": state }))
}

// ---------------------------------------------------------------------------------------------
// Workspaces
// ---------------------------------------------------------------------------------------------

async fn workspace_create(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "name") {
        return bad_request("Workspace name is required");
    }
    let params = CreateWorkspaceParams {
        name: str_of(&body, "name"),
        description: string_field(&body, "description", ""),
        template: Some(if field(&body, "template").and_then(|t| t.as_str()) == Some("enterprise_sample") {
            WorkspaceTemplate::EnterpriseSample
        } else {
            WorkspaceTemplate::Blank
        }),
    };
    let engine = st.engine.clone();
    let state = blocking(move || {
        engine.with(|e| {
            e.create_workspace(params);
            state_value(e)
        })
    })
    .await;
    ok(json!({ "state": state }))
}

async fn workspace_switch(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "workspaceId") {
        return bad_request("workspaceId is required");
    }
    let id = str_of(&body, "workspaceId");
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            e.switch_workspace(&id)?;
            Ok::<_, EngineError>(state_value(e))
        })
    })
    .await;
    match result {
        Ok(state) => ok(json!({ "state": state })),
        Err(err) => send_error(err.into(), 404, "Workspace not found"),
    }
}

async fn workspace_import(State(st): State<AppState>, Req(req): Req) -> Response {
    let raw = req.body;
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            e.import_workspace_json(&raw)?;
            Ok::<_, EngineError>(state_value(e))
        })
    })
    .await;
    match result {
        Ok(state) => ok(json!({ "state": state })),
        Err(err) => send_error(err.into(), 400, "Failed to import workspace JSON"),
    }
}

// ---------------------------------------------------------------------------------------------
// Ingestion, models, agents, workflows
// ---------------------------------------------------------------------------------------------

async fn ingest_document(State(st): State<AppState>, Req(req): Req) -> Response {
    if !st.limits.ingest.allow(req.ip()) {
        return json_status(StatusCode::TOO_MANY_REQUESTS, &error_body("Too many requests; slow down."));
    }
    let body = req.body;
    if !truthy_field(&body, "rawText") || str_of(&body, "rawText").trim().is_empty() {
        return bad_request("Document text is required");
    }
    let params = PartitionParams {
        document_title: string_field(&body, "documentTitle", "Corporate Document"),
        raw_text: str_of(&body, "rawText"),
        agent_id: opt_str(&body, "agentId"),
    };
    let engine = st.engine.clone();
    let result = blocking(move || {
        agent::partition_document_into_graph(&engine, params).map(|res| (res, ()))
    })
    .await;
    match result {
        Ok((res, ())) => {
            let state = st.engine.clone();
            let state_json = blocking(move || state.with(state_value)).await;
            ok(with_state(to_value(&res), state_json))
        }
        Err(msg) => send_error(ApiError::Msg(msg), 400, "Failed to ingest document into graph"),
    }
}

async fn register_model(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "id") || !truthy_field(&body, "label") {
        return bad_request("Model ID and Label are required");
    }
    let provider = field(&body, "provider")
        .filter(|p| jsv::truthy(Some(p)))
        .and_then(|p| serde_json::from_value::<ModelProvider>(p.clone()).ok())
        .unwrap_or(ModelProvider::SelfHostedVllmOllama);
    let budget = {
        let n = jsv::to_number(field(&body, "contextBudgetTokens"));
        if n == 0.0 || n.is_nan() {
            8192.0
        } else {
            n
        }
    };
    let params = RegisterModelParams {
        id: str_of(&body, "id"),
        label: str_of(&body, "label"),
        provider,
        endpoint_route: opt_str(&body, "endpointRoute"),
        context_budget_tokens: Some(budget),
    };
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let model = e.register_custom_model(params)?;
            Ok::<_, EngineError>(with_state(json!({ "model": to_value(&model) }), state_value(e)))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to register custom model"),
    }
}

async fn create_agent(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    if !truthy_field(&body, "name") || !truthy_field(&body, "role") {
        return bad_request("Agent name and role are required");
    }
    let model_id = if truthy_field(&body, "modelId") {
        str_of(&body, "modelId")
    } else {
        "claude-3-7-sonnet".to_string()
    };
    let params = CreateAgentParams {
        name: str_of(&body, "name"),
        role: str_of(&body, "role"),
        specialty: string_field(&body, "specialty", ""),
        model_id,
        accent_color: opt_str(&body, "accentColor"),
    };
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let agent = e.create_custom_agent(params);
            with_state(json!({ "agent": to_value(&agent) }), state_value(e))
        })
    })
    .await;
    ok(result)
}

async fn delete_agent(State(st): State<AppState>, Path(agent_id): Path<String>) -> Response {
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            e.delete_agent(&agent_id)?;
            Ok::<_, EngineError>(state_value(e))
        })
    })
    .await;
    match result {
        Ok(state) => ok(json!({ "state": state })),
        Err(err) => send_error(err.into(), 400, "Failed to delete agent"),
    }
}

/// `stages` of `/api/workflows`. Mirrors the property reads the TS does on each raw stage.
fn map_stages(raw: &[Value]) -> Result<Vec<WorkflowStageSpec>, String> {
    raw.iter()
        .map(|s| {
            if s.is_null() {
                return Err(type_error_null("agentId"));
            }
            let instruction = trimmed_string(s, "instruction")?;
            Ok(WorkflowStageSpec {
                agent_id: str_of(s, "agentId"),
                model_override_id: opt_str(s, "modelOverrideId"),
                instruction,
                auto_release_after_stage: match field(s, "autoReleaseAfterStage") {
                    Some(Value::Bool(false)) => Some(false),
                    _ => None,
                },
            })
        })
        .collect()
}

async fn save_workflow(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    let name = str_of(&body, "name");
    let name = if truthy_field(&body, "name") { name } else { String::new() };
    let stages_raw = array_of(&body, "stages");
    if name.trim().is_empty() || stages_raw.is_empty() {
        return send_error(
            ApiError::Msg("Workflow requires a name and at least 1 stage.".into()),
            400,
            "Failed to save workflow",
        );
    }
    let stages = match map_stages(&stages_raw) {
        Ok(stages) => stages,
        Err(msg) => return send_error(ApiError::Msg(msg), 400, "Failed to save workflow"),
    };
    let params = SaveWorkflowParams {
        id: opt_str(&body, "id"),
        name,
        description: string_field(&body, "description", ""),
        stages,
    };
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let workflow = e.save_workflow(params)?;
            Ok::<_, EngineError>(with_state(json!({ "workflow": to_value(&workflow) }), state_value(e)))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to save workflow"),
    }
}

async fn delete_workflow(State(st): State<AppState>, Path(workflow_id): Path<String>) -> Response {
    let engine = st.engine.clone();
    let state = blocking(move || {
        engine.with(|e| {
            e.delete_workflow(&workflow_id);
            state_value(e)
        })
    })
    .await;
    ok(json!({ "state": state }))
}

async fn run_workflow(State(st): State<AppState>, Path(workflow_id): Path<String>, Req(req): Req) -> Response {
    if !st.limits.workflow_run.allow(req.ip()) {
        return json_status(StatusCode::TOO_MANY_REQUESTS, &error_body("Too many requests; slow down."));
    }
    let engine = st.engine.clone();
    let result = blocking(move || agent::run_custom_workflow(&engine, &workflow_id)).await;
    match result {
        Ok(run) => {
            let state = st.engine.clone();
            let state_json = blocking(move || state.with(state_value)).await;
            ok(json!({ "run": to_value(&run), "state": state_json }))
        }
        Err(msg) => send_error(ApiError::Msg(msg), 400, "Workflow execution failed"),
    }
}

// ---------------------------------------------------------------------------------------------
// Developer v1 SDK
// ---------------------------------------------------------------------------------------------

/// The first value of a query parameter, joined with commas when repeated (`String(array)`).
fn query_values(raw: Option<&str>, key: &str) -> Option<String> {
    let url = reqwest::Url::parse(&format!("http://local/?{}", raw.unwrap_or(""))).ok()?;
    let values: Vec<String> = url
        .query_pairs()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
        .collect();
    if values.is_empty() {
        None
    } else {
        Some(values.join(","))
    }
}

async fn v1_index(
    State(st): State<AppState>,
    axum::extract::RawQuery(raw_query): axum::extract::RawQuery,
) -> Response {
    let requested = query_values(raw_query.as_deref(), "agentId");
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let state_agent = e.get_state().agents.first().map(|a| a.id.clone());
            let agent_id = match requested.filter(|s| !s.is_empty()) {
                Some(id) => id,
                None => state_agent.unwrap_or_else(|| "agent_atlas".to_string()),
            };
            e.get_agent_scoped_graph_view(&agent_id)
        })
    })
    .await;
    match result {
        Ok(view) => ok(view),
        Err(err) => send_error(err.into(), 400, "Request failed"),
    }
}

/// `req.body.field || state.first.id`, for the v1 routes.
fn body_or_first(body: &Value, key: &str, first: Option<String>) -> Option<String> {
    if truthy_field(body, key) {
        Some(str_of(body, key))
    } else {
        first
    }
}

async fn v1_checkout(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    let engine = st.engine.clone();
    let body_for_engine = body.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let state = e.get_state();
            let first_agent = state.agents.first().map(|a| a.id.clone());
            let first_sub = state.subtopics.first().map(|s| s.id.clone());
            let agent_id = body_or_first(&body_for_engine, "agentId", first_agent);
            let subtopic_id = body_or_first(&body_for_engine, "subtopicId", first_sub);
            let (Some(agent_id), Some(subtopic_id)) = (agent_id, subtopic_id) else {
                return Ok(None);
            };
            let reason = string_field(&body_for_engine, "reason", "External SDK checkout");
            let result: CheckoutResult = e.checkout_subtopic(&agent_id, &subtopic_id, &reason)?;
            Ok::<_, EngineError>(Some(result))
        })
    })
    .await;
    match result {
        Ok(None) => bad_request("agentId and subtopicId are required"),
        Ok(Some(res)) => ok(json!({
            "status": "MOUNTED",
            "version": res.subtopic.version,
            "subtopic": to_value(&res.subtopic),
            "nodes": to_value(&res.nodes),
            "edges": to_value(&res.edges),
        })),
        Err(err) => send_error(err.into(), 400, "Request failed"),
    }
}

async fn v1_release(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    let engine = st.engine.clone();
    let body_for_engine = body.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let state = e.get_state();
            let first_agent = state.agents.first().map(|a| a.id.clone());
            let first_sub = state.subtopics.first().map(|s| s.id.clone());
            let agent_id = body_or_first(&body_for_engine, "agentId", first_agent);
            let subtopic_id = body_or_first(&body_for_engine, "subtopicId", first_sub);
            let (Some(agent_id), Some(subtopic_id)) = (agent_id, subtopic_id) else {
                return Ok(None);
            };
            let reason = string_field(&body_for_engine, "reason", "External SDK release");
            let result = e.release_subtopic(&agent_id, &subtopic_id, &reason)?;
            Ok::<_, EngineError>(Some(result))
        })
    })
    .await;
    match result {
        Ok(None) => bad_request("agentId and subtopicId are required"),
        Ok(Some(res)) => ok(json!({
            "status": "RELEASED",
            "subtopicId": res.subtopic.id,
            "activeTokensAfter": res.step.active_tokens_after,
        })),
        Err(err) => send_error(err.into(), 400, "Request failed"),
    }
}

// ---------------------------------------------------------------------------------------------
// MCP, IDE bridge and IDE sessions
// ---------------------------------------------------------------------------------------------

/// `clientType` is stored as sent (the TS does no validation), the default applies to a missing value.
fn parse_client_type(raw: &str) -> IdeClientType {
    IdeClientType::new(raw)
}

async fn mcp(State(st): State<AppState>, headers: HeaderMap, Req(req): Req) -> Response {
    let body = req.body.clone();
    let header_client = headers
        .get("x-engram-client")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.is_empty())
        .map(|v| v.to_string());
    let raw_client = header_client.unwrap_or_else(|| {
        if jsv::truthy(body.get("clientType")) {
            jsv::to_string(body.get("clientType"))
        } else {
            "Claude Code CLI".to_string()
        }
    });
    let client_type = parse_client_type(&raw_client);
    let rpc_body = if body.is_null() { json!({ "method": "tools/list" }) } else { body.clone() };
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let rpc = e.handle_mcp_json_rpc(&rpc_body, client_type)?;
            Ok::<_, EngineError>(rpc)
        })
    })
    .await;
    match result {
        Ok(rpc) => {
            let state = st.engine.clone();
            let snapshot = blocking(move || state.with(state_value)).await;
            let mut map = match rpc {
                Value::Object(m) => m,
                other => {
                    let mut m = Map::new();
                    m.insert("result".into(), other);
                    m
                }
            };
            map.insert("_stateSnapshot".into(), snapshot);
            ok(Value::Object(map))
        }
        Err(err) => {
            let id = match body.get("id") {
                None | Some(Value::Null) => Value::Null,
                Some(v) => v.clone(),
            };
            let message = {
                let m = err.to_string();
                if m.is_empty() {
                    "MCP execution error".to_string()
                } else {
                    m
                }
            };
            json_status(
                StatusCode::BAD_REQUEST,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32603, "message": message },
                }),
            )
        }
    }
}

/// The origin a bridge script should call: `APP_URL`, else the request's own origin, overridden by
/// a valid `?origin=` (http/https only).
fn bridge_origin(config: &AppConfig, headers: &HeaderMap, requested: Option<&str>) -> String {
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "http".to_string());
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_string())
        .unwrap_or_else(|| "undefined".to_string());
    let _ = config;
    let mut origin = std::env::var("APP_URL")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| format!("{}://{}", proto, host));
    if let Some(raw) = requested {
        if let Ok(url) = reqwest::Url::parse(raw) {
            if url.scheme() == "http" || url.scheme() == "https" {
                origin = url.origin().ascii_serialization();
            }
        }
    }
    origin
}

async fn mcp_bridge(
    State(st): State<AppState>,
    headers: HeaderMap,
    axum::extract::RawQuery(raw_query): axum::extract::RawQuery,
) -> Response {
    let origin = bridge_origin(&st.config, &headers, query_values(raw_query.as_deref(), "origin").as_deref());
    let agent_id = query_values(raw_query.as_deref(), "agentId").filter(|v| !v.is_empty());
    let engine = st.engine.clone();
    let script = blocking(move || engine.with(|e| e.generate_standalone_mcp_bridge_script(&origin, agent_id.as_deref()))).await;
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/javascript; charset=utf-8")),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static("attachment; filename=\"engram-mcp-bridge.mjs\""),
            ),
        ],
        script,
    )
        .into_response()
}

async fn ide_connect(State(st): State<AppState>, Req(req): Req) -> Response {
    let body = req.body;
    let client_type = if truthy_field(&body, "clientType") {
        parse_client_type(&str_of(&body, "clientType"))
    } else {
        IdeClientType::CLAUDE_CODE_CLI
    };
    let params = RegisterIdeParams {
        client_type,
        agent_id: opt_str(&body, "agentId"),
        repo_branch: Some(if truthy_field(&body, "repoBranch") {
            str_of(&body, "repoBranch")
        } else {
            "main".to_string()
        }),
        tool_called: Some(if truthy_field(&body, "toolCalled") {
            str_of(&body, "toolCalled")
        } else {
            "engram_get_index".to_string()
        }),
    };
    let engine = st.engine.clone();
    let result = blocking(move || {
        engine.with(|e| {
            let session = e.register_or_touch_ide_session(params)?;
            Ok::<_, EngineError>(with_state(json!({ "session": to_value(&session) }), state_value(e)))
        })
    })
    .await;
    match result {
        Ok(v) => ok(v),
        Err(err) => send_error(err.into(), 400, "Failed to register IDE session"),
    }
}

// ---------------------------------------------------------------------------------------------
// Benchmark (pending the benchmark port) and the API fallbacks
// ---------------------------------------------------------------------------------------------

/// `buildBenchmark(liveState?)` in server.ts: `{ timestamp, doi, orcid, ...suite }`, as a JSON value with
/// the key order of the TS.
fn benchmark_document(live_state: Option<GraphMemoryState>) -> Result<Value, String> {
    let core = run_academic_benchmark_suite(live_state)?;
    let mut result = to_suite_result(core, OFFICIAL_PAPER_DOI, OFFICIAL_AUTHOR_ORCID);
    result.timestamp = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    serde_json::from_str(&suite_json(&result)).map_err(|e| e.to_string())
}

async fn compute_benchmark(live_state: Option<GraphMemoryState>) -> Result<Value, String> {
    tokio::task::spawn_blocking(move || benchmark_document(live_state))
        .await
        .map_err(|e| e.to_string())?
}

fn benchmark_failed(message: &str) -> Response {
    eprintln!("Benchmark failed: {message}");
    json_status(StatusCode::INTERNAL_SERVER_ERROR, &error_body("Benchmark failed"))
}

/// `GET /api/benchmark`: computed once; a failed run is not cached.
async fn benchmark_get(State(st): State<AppState>) -> Response {
    match st.benchmark.get_or_try_init(|| compute_benchmark(None)).await {
        Ok(doc) => ok(doc.clone()),
        Err(message) => benchmark_failed(&message),
    }
}

/// `POST /api/benchmark/run`: runs the suite with the live workspace and returns `{ results, state }`.
async fn benchmark_run(State(st): State<AppState>, Req(req): Req) -> Response {
    if !st.limits.benchmark_run.allow(req.ip()) {
        return json_status(StatusCode::TOO_MANY_REQUESTS, &error_body("Too many requests; slow down."));
    }
    let engine = st.engine.clone();
    let (live, state) = blocking(move || engine.with(|e| (e.get_state().clone(), state_value(e)))).await;
    match compute_benchmark(Some(live)).await {
        Ok(results) => ok(json!({ "results": results, "state": state })),
        Err(message) => benchmark_failed(&message),
    }
}

/// `app.use('/api', 404)`: unknown API routes must not fall through to the SPA.
async fn api_not_found() -> Response {
    json_status(StatusCode::NOT_FOUND, &error_body("Not found"))
}

/// Anything that is not a route: JSON 404 under `/api`, Express-style text elsewhere.
async fn fallback_not_found(req: Request) -> Response {
    let path = req.uri().path().to_string();
    if path == "/api" || path.starts_with("/api/") {
        return api_not_found().await;
    }
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"))],
        format!("Cannot {} {}", req.method(), path),
    )
        .into_response()
}

// ---------------------------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------------------------

/// The complete application: every API route, the middleware and the built UI.
pub fn router(state: AppState) -> Router {
    let dist = state.config.dist_dir.clone();
    let index = dist.join("index.html");
    let static_ui = ServeDir::new(&dist).fallback(ServeFile::new(index));

    Router::new()
        .route("/api/graph/state", get(get_state))
        .route("/api/graph/agent-view/{agent_id}", get(agent_view))
        .route("/api/graph/checkout", post(checkout))
        .route("/api/graph/release", post(release))
        .route("/api/graph/release-all", post(release_all))
        .route("/api/graph/mutate", post(mutate))
        .route("/api/graph/subtopic", post(create_subtopic_route))
        .route("/api/agent/run", post(agent_run))
        .route("/api/agent/switch-model", post(switch_model))
        .route("/api/graph/path", post(save_path))
        .route("/api/db/connect", post(db_connect))
        .route("/api/graph/export-cypher", get(export_cypher))
        .route("/api/graph/export-sql", get(export_sql))
        .route("/api/graph/export-json", get(export_json))
        .route("/api/graph/reset", post(reset))
        .route("/api/workspaces/create", post(workspace_create))
        .route("/api/workspaces/switch", post(workspace_switch))
        .route("/api/workspaces/import", post(workspace_import))
        .route("/api/graph/ingest-document", post(ingest_document))
        .route("/api/models", post(register_model))
        .route("/api/agents", post(create_agent))
        .route("/api/agents/{agent_id}", delete(delete_agent))
        .route("/api/workflows", post(save_workflow))
        .route("/api/workflows/{workflow_id}", delete(delete_workflow))
        .route("/api/workflows/{workflow_id}/run", post(run_workflow))
        .route("/api/v1/index", get(v1_index))
        .route("/api/v1/checkout", post(v1_checkout))
        .route("/api/v1/release", post(v1_release))
        .route("/api/mcp", post(mcp))
        .route("/api/ide/engram-mcp-bridge.mjs", get(mcp_bridge))
        .route("/api/ide/connect", post(ide_connect))
        .route("/api/benchmark", get(benchmark_get))
        .route("/api/benchmark/run", post(benchmark_run))
        .route("/api", any(api_not_found))
        .route("/api/{*rest}", any(api_not_found))
        .route_service("/", static_ui.clone())
        .route_service("/{*path}", static_ui)
        .method_not_allowed_fallback(fallback_not_found)
        .layer(middleware::from_fn_with_state(state.clone(), edge))
        .with_state(state)
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn compact_json_matches_js_numbers_and_order() {
        let v = json!({ "b": 2.0, "a": [1, 0.5, null, "x\"y"], "c": 1e21, "d": true });
        assert_eq!(to_js_compact(&v), r#"{"b":2,"a":[1,0.5,null,"x\"y"],"c":1e+21,"d":true}"#);
    }

    #[test]
    fn rate_limiter_caps_per_key() {
        let rl = RateLimiter::new(2);
        assert!(rl.allow("k"));
        assert!(rl.allow("k"));
        assert!(!rl.allow("k"));
        assert!(rl.allow("other"));
    }

    #[test]
    fn json_body_rules() {
        assert_eq!(parse_json_body(b"").unwrap(), json!({}));
        assert!(parse_json_body(b"\"str\"").is_err());
        assert_eq!(parse_json_body(b"[1]").unwrap(), json!([1]));
    }

    #[test]
    fn query_values_joins_repeats() {
        assert_eq!(query_values(Some("agentId=a&agentId=b"), "agentId"), Some("a,b".to_string()));
        assert_eq!(query_values(None, "agentId"), None);
    }
}
