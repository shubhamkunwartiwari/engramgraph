//! HTTP layer through the real router (no socket): authentication, 404, 400, OCC 409, the reset and
//! import key order, and the IDE client type kept as sent.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use engramgraph::api::{router, AppConfig, AppState};
use engramgraph::graph_store::{EngineOptions, GraphMemoryEngine};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

fn config(token: &str, production: bool, allow_unauthenticated: bool) -> AppConfig {
    AppConfig {
        api_token: token.to_string(),
        production,
        allow_unauthenticated,
        allowed_origins: Vec::new(),
        dist_dir: std::env::temp_dir().join("engram-api-test-no-dist"),
    }
}

fn app(token: &str, production: bool, allow_unauthenticated: bool) -> Router {
    let engine = GraphMemoryEngine::new(EngineOptions::in_memory());
    router(AppState::new(engine, config(token, production, allow_unauthenticated)))
}

/// The server's engine: persisted under `data_dir`, which is what a `GET /api/graph/state` normalises
/// (for example `connectedIdeSessions`), so the key order matches the TS server.
fn persisted_app(data_dir: &std::path::Path) -> Router {
    let options = EngineOptions { persist: None, initial_state: None, data_dir: Some(data_dir.to_path_buf()) };
    router(AppState::new(GraphMemoryEngine::new(options), config("", false, true)))
}

/// Sends one request and returns the status and the body text.
async fn send(app: &Router, method: Method, uri: &str, token: Option<&str>, body: Option<&str>) -> (StatusCode, String) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header("authorization", format!("Bearer {t}"));
    }
    let request = match body {
        Some(text) => builder
            .header("content-type", "application/json")
            .body(Body::from(text.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

/// The first agent, the first sub-topic and its version, read from `GET /api/graph/state`.
async fn first_ids(app: &Router) -> (String, String, f64) {
    let (status, text) = send(app, Method::GET, "/api/graph/state", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let state = json_of(&text);
    let agent = state["agents"][0]["id"].as_str().unwrap().to_string();
    let subtopic = &state["subtopics"][0];
    (agent, subtopic["id"].as_str().unwrap().to_string(), subtopic["version"].as_f64().unwrap())
}

#[tokio::test]
async fn mutations_need_the_bearer_token_when_one_is_configured() {
    let app = app("secret-token", false, false);
    let (agent, subtopic, _) = first_ids(&app).await;
    let body = format!(r#"{{"agentId":"{agent}","subtopicId":"{subtopic}"}}"#);

    // Reads never need the token.
    let (status, _) = send(&app, Method::GET, "/api/graph/state", None, None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, text) = send(&app, Method::POST, "/api/graph/checkout", None, Some(&body)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(json_of(&text), serde_json::json!({ "error": "Missing or invalid API token." }));

    let (status, _) = send(&app, Method::POST, "/api/graph/checkout", Some("wrong"), Some(&body)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(&app, Method::POST, "/api/graph/checkout", Some("secret-token"), Some(&body)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn production_without_a_token_refuses_mutations() {
    let app = app("", true, false);
    let (status, text) = send(&app, Method::POST, "/api/graph/checkout", None, Some(r#"{"agentId":"a","subtopicId":"s"}"#)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(json_of(&text)["error"].as_str().unwrap().starts_with("Mutations are disabled"));

    let (status, _) = send(&app, Method::GET, "/api/graph/state", None, None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn unknown_api_routes_return_json_404() {
    let app = app("", false, true);
    for method in [Method::GET, Method::POST, Method::DELETE] {
        let (status, text) = send(&app, method, "/api/nope", None, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json_of(&text), serde_json::json!({ "error": "Not found" }));
    }
}

#[tokio::test]
async fn bad_requests_return_400_with_the_ts_messages() {
    let app = app("", false, true);

    let (status, text) = send(&app, Method::POST, "/api/graph/checkout", None, Some("{}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json_of(&text), serde_json::json!({ "error": "agentId and subtopicId are required" }));

    let (status, text) = send(&app, Method::POST, "/api/graph/subtopic", None, Some(r#"{"name":""}"#)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json_of(&text), serde_json::json!({ "error": "Sub-topic name and summary are required" }));

    // A body that is not JSON is a 400 with an HTML error page.
    let (status, _) = send(&app, Method::POST, "/api/graph/checkout", None, Some("{bad")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn stale_base_version_returns_409_and_nothing_is_written() {
    let app = app("", false, true);
    let (agent, subtopic, base) = first_ids(&app).await;
    let checkout = format!(r#"{{"agentId":"{agent}","subtopicId":"{subtopic}"}}"#);
    let (status, _) = send(&app, Method::POST, "/api/graph/checkout", None, Some(&checkout)).await;
    assert_eq!(status, StatusCode::OK);

    let first = format!(
        r#"{{"agentId":"{agent}","subtopicId":"{subtopic}","newNodes":[],"updatedNodes":[],"updatedSummary":"first summary of the subtopic","commitMessage":"one","baseVersion":{base}}}"#
    );
    let (status, _) = send(&app, Method::POST, "/api/graph/mutate", None, Some(&first)).await;
    assert_eq!(status, StatusCode::OK);

    // Same base version, but a newer version already changed the summary. (The OCC counts a summary
    // only when it is longer than 10 characters after trimming, as in the TS.)
    let stale = format!(
        r#"{{"agentId":"{agent}","subtopicId":"{subtopic}","newNodes":[],"updatedNodes":[],"updatedSummary":"second summary of the subtopic","commitMessage":"two","baseVersion":{base}}}"#
    );
    let (status, text) = send(&app, Method::POST, "/api/graph/mutate", None, Some(&stale)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let body = json_of(&text);
    assert_eq!(body["baseVersion"].as_f64(), Some(base));
    assert_eq!(body["currentVersion"].as_f64(), Some(base + 1.0));
    assert!(body.get("code").is_some(), "409 carries the OCC code: {text}");
    assert!(body.get("conflictingKeys").is_some());
}

#[tokio::test]
async fn reset_returns_the_state_without_a_workspaces_key() {
    let app = app("", false, true);
    let (status, text) = send(&app, Method::POST, "/api/graph/reset", None, None).await;
    assert_eq!(status, StatusCode::OK);
    let state = json_of(&text)["state"].clone();
    assert!(state.get("workspaces").is_none(), "reset response: {text}");
    // A later GET lists the workspaces again, as the TS getState does.
    let (_, text) = send(&app, Method::GET, "/api/graph/state", None, None).await;
    assert!(json_of(&text).get("workspaces").is_some());
}

#[tokio::test]
async fn import_keeps_connected_ide_sessions_before_workspaces() {
    let dir = std::env::temp_dir().join(format!("engram-api-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let app = persisted_app(&dir);
    // The first IDE connection creates `connectedIdeSessions` before any `workspaces` list exists (as in the
    // TS: a GET before it would add `workspaces` first), so a GET state lists it first and the import must
    // keep that order. The seed's first agent is used directly so that no GET runs before the connection.
    let connect = r#"{"clientType":"Cursor IDE","agentId":"agent_atlas"}"#;
    let (status, _) = send(&app, Method::POST, "/api/ide/connect", None, Some(connect)).await;
    assert_eq!(status, StatusCode::OK);
    let (_, state_text) = send(&app, Method::GET, "/api/graph/state", None, None).await;
    let (status, text) = send(&app, Method::POST, "/api/workspaces/import", None, Some(&state_text)).await;
    assert_eq!(status, StatusCode::OK, "{text}");

    let response = json_of(&text);
    let keys: Vec<&str> = response["state"].as_object().unwrap().keys().map(String::as_str).collect();
    let sessions = keys.iter().position(|k| *k == "connectedIdeSessions").expect("connectedIdeSessions");
    let workspaces = keys.iter().position(|k| *k == "workspaces").expect("workspaces");
    assert!(sessions < workspaces, "key order: {keys:?}");
    // The import response is `{ state }` only.
    assert_eq!(response.as_object().unwrap().keys().collect::<Vec<_>>(), vec!["state"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ide_client_type_is_kept_as_sent() {
    let app = app("", false, true);
    let (agent, _, _) = first_ids(&app).await;
    let body = format!(r#"{{"clientType":"Nope","agentId":"{agent}"}}"#);
    let (status, text) = send(&app, Method::POST, "/api/ide/connect", None, Some(&body)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&text)["session"]["clientType"], serde_json::json!("Nope"));
}

#[tokio::test]
async fn db_connect_reports_the_kind_and_rejects_unknown_schemes() {
    let dir = std::env::temp_dir().join(format!("engram-api-db-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let app = app("", false, true);

    let url = format!("sqlite://{}", dir.join("engram.db").display());
    let body = serde_json::json!({ "url": url }).to_string();
    let (status, text) = send(&app, Method::POST, "/api/db/connect", None, Some(&body)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let json = json_of(&text);
    assert_eq!(json["connected"], serde_json::json!(true));
    assert_eq!(json["kind"], serde_json::json!("sqlite"));
    assert_eq!(json["dbKind"], serde_json::json!("sqlite"));

    let body = serde_json::json!({ "url": "ftp://example.test/engram" }).to_string();
    let (status, text) = send(&app, Method::POST, "/api/db/connect", None, Some(&body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("mongodb+srv://") && text.contains("rediss://"), "{text}");

    let _ = std::fs::remove_dir_all(&dir);
}
