//! Standalone server: the Rust equivalent of `bootStandaloneServer()` in `server.ts`.
//!
//! * `PORT` (default 3000, like `Number(process.env.PORT) || 3000`), bound on `0.0.0.0`.
//! * `DATABASE_URL` (optional): mirrors the graph into that database at startup, the same way the
//!   TypeScript engine reads its graph-database URL. A failure only logs a warning and the server runs
//!   on the disk state, as in the TS.
//! * Everything else (`ENGRAM_API_TOKEN`, `ENGRAM_CORS_ORIGINS`, `ENGRAM_ALLOW_UNAUTHENTICATED`,
//!   `ENGRAM_DATA_DIR`, `NODE_ENV`) is read by the library, see `engramgraph::api::AppConfig`
//!   and `engramgraph::graph_store::default_data_dir`.
//! * The built UI is served from `<cwd>/dist` with the SPA fallback, see `api::router`.
//!
//! A `.env` file in the working directory is loaded without overriding variables that are already
//! set, like `import 'dotenv/config'`.

use std::net::SocketAddr;
use std::process::ExitCode;

use engramgraph::api::{self, AppConfig, AppState};
use engramgraph::db;
use engramgraph::graph_store::{EngineOptions, GraphMemoryEngine};

/// `Number(process.env.PORT) || 3000`: an unset, empty, zero or non-numeric value gives 3000.
fn port_from_env(value: Option<String>) -> u16 {
    value
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|port| *port != 0)
        .unwrap_or(3000)
}

#[tokio::main]
async fn main() -> ExitCode {
    let _ = dotenvy::dotenv();

    let port = port_from_env(std::env::var("PORT").ok());
    let config = AppConfig::from_env();

    let mut engine = GraphMemoryEngine::new(EngineOptions::default());
    if let Some(url) = std::env::var("DATABASE_URL").ok().filter(|u| !u.is_empty()) {
        if let Err(err) = engine.connect_database(&url, db::connect) {
            eprintln!(
                "Optional database connection not reachable at startup, using the persistent disk engine: {}",
                err
            );
        }
    }

    let app = api::router(AppState::new(engine, config)).into_make_service_with_connect_info::<SocketAddr>();

    let listener = match tokio::net::TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port))).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("Failed to listen on port {}: {}", port, err);
            return ExitCode::FAILURE;
        }
    };
    println!("EngramGraph Server listening on http://0.0.0.0:{}", port);

    if let Err(err) = axum::serve(listener, app).await {
        eprintln!("Server error: {}", err);
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::port_from_env;

    #[test]
    fn port_defaults_like_the_ts_server() {
        assert_eq!(port_from_env(None), 3000);
        assert_eq!(port_from_env(Some(String::new())), 3000);
        assert_eq!(port_from_env(Some("0".into())), 3000);
        assert_eq!(port_from_env(Some("abc".into())), 3000);
        assert_eq!(port_from_env(Some(" 7002 ".into())), 7002);
    }
}
