//! Vercel function for `/api/*` (see vercel.json). Serves the same router as `engramgraph-server`.
//!
//! Vercel serves the SPA and `dist/` from its static output, so this function only handles API paths.
//! Persistence: `DATABASE_URL` is the only durable store. Without it, state lives in memory per function
//! instance; the disk snapshot goes to `/tmp/engram_data`, which Vercel does not share across instances.

use engramgraph::api::{self, AppConfig, AppState};
use engramgraph::db;
use engramgraph::graph_store::{EngineOptions, GraphMemoryEngine};
use tower::ServiceBuilder;
use vercel_runtime::axum::VercelLayer;
use vercel_runtime::Error;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut engine = GraphMemoryEngine::new(EngineOptions::default());
    if let Some(url) = std::env::var("DATABASE_URL").ok().filter(|u| !u.is_empty()) {
        if let Err(err) = engine.connect_database(&url, db::connect) {
            eprintln!("Optional database connection not reachable at startup, using the in-memory engine: {err}");
        }
    }
    let router = api::router(AppState::new(engine, AppConfig::from_env()));
    let app = ServiceBuilder::new().layer(VercelLayer::new()).service(router);
    vercel_runtime::run(app).await
}
