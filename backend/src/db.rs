//! Database-neutral persistence for the graph memory, and the three portable exports.
//!
//! # Exports
//!
//! * `GET /api/graph/export-cypher` returns `{ "cypher": "..." }`: a Cypher script for graph
//!   databases that speak Cypher (openCypher-compatible servers).
//! * `GET /api/graph/export-sql` returns `{ "sql": "..." }`: standard SQL that creates
//!   `engram_nodes` and `engram_edges`, clears them, and inserts the full graph. It runs on
//!   PostgreSQL, MySQL/MariaDB and SQLite. MySQL and MariaDB need `NO_BACKSLASH_ESCAPES` in
//!   `sql_mode` before running it, because the JSON `props` text can contain backslashes and
//!   the script uses ANSI string literals (only `'` is doubled).
//! * `GET /api/graph/export-json` returns the full engine state as JSON.
//!
//! # Live mirror
//!
//! After every mutation the engine builds a list of [`MirrorOp`]s that describe the same
//! changes the TypeScript Cypher statements made, and hands them to a [`GraphSink`]. The sink
//! is chosen by [`connect`] from the URL scheme (see [`SUPPORTED_SCHEMES`]):
//!
//! * SQL (`postgres://`, `mysql://`/`mariadb://`, `sqlite://`): the tables below.
//! * MongoDB (`mongodb://`, `mongodb+srv://`): see [`mongo`].
//! * Neo4j (`neo4j://`, `neo4j+s://`, `bolt://`, `bolt+s://`): see [`neo4j`].
//! * Redis (`redis://`, `rediss://`): see [`redis_kv`].
//!
//! The mirror sends only the document, row, node and relationship writes described by the ops.
//! It never sends engine-authored query text, and every value travels as a bound parameter.
//!
//! SQL ops are applied as a whole, in one transaction. Redis ops are applied as one
//! `MULTI`/`EXEC` transaction. MongoDB and Neo4j ops are applied in one batch as well (see those
//! modules for the exact guarantees). Upserts replace the complete `props` object of the row, so
//! the engine always sends a full snapshot of the entity it changed.
//!
//! Edge deletions use `MirrorOp::Delete` with `id` = `"<from>\u{1f}<to>"` (see
//! [`MirrorOp::delete_edge`]).
//!
//! # Schema
//!
//! ```text
//! engram_nodes(kind, id, props, PRIMARY KEY(kind, id))        -- props: JSON text
//! engram_edges(kind, src, dst, props, PRIMARY KEY(kind, src, dst))
//! ```
//!
//! `kind`, `id`, `src` and `dst` are `TEXT` on SQLite and PostgreSQL and `VARCHAR(255)` on
//! MySQL/MariaDB, which cannot index `TEXT` without a key length.
//!
//! The adapter has one code path. Only the placeholder style and the upsert clause differ by
//! dialect (`ON CONFLICT` for PostgreSQL and SQLite, `ON DUPLICATE KEY UPDATE` for MySQL).

use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread;
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

pub mod mongo;
pub mod neo4j;
pub mod redis_kv;

/// Every URL scheme [`connect`] accepts, for error messages and documentation.
pub const SUPPORTED_SCHEMES: &str = "postgres://, postgresql://, mysql://, mariadb://, sqlite://, \
mongodb://, mongodb+srv://, neo4j://, neo4j+s://, bolt://, bolt+s://, redis://, rediss://";

/// Separator used inside the `id` of an edge `Delete`.
pub const EDGE_KEY_SEPARATOR: char = '\u{1f}';

/// How long a caller waits for the database before it gives up on one batch.
const APPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// How long an async driver may take to connect and answer its first ping.
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// One change to the mirror.
#[derive(Debug, Clone, PartialEq)]
pub enum MirrorOp {
    /// Insert or replace the node `(kind, id)` with the full `props` snapshot.
    Upsert { kind: String, id: String, props: Map<String, Value> },
    /// Insert or replace the edge `(kind, from, to)` with the full `props` snapshot.
    Relate { kind: String, from: String, to: String, props: Map<String, Value> },
    /// Delete a node `(kind, id)`, or an edge when `id` is `"<from>\u{1f}<to>"`.
    Delete { kind: String, id: String },
}

impl MirrorOp {
    /// Deletes the edge `(kind, from, to)`.
    pub fn delete_edge(kind: &str, from: &str, to: &str) -> Self {
        MirrorOp::Delete {
            kind: kind.to_string(),
            id: format!("{}{}{}", from, EDGE_KEY_SEPARATOR, to),
        }
    }
}

/// A database that receives the mirror. The engine owns one optional sink.
pub trait GraphSink: Send {
    /// `"sqlite"`, `"postgres"`, `"mysql"`, `"mongodb"`, `"neo4j"` or `"redis"`.
    fn kind(&self) -> &str;
    /// The connection URL with any password masked.
    fn endpoint(&self) -> &str;
    /// Applies the ops atomically.
    fn apply(&mut self, ops: &[MirrorOp]) -> Result<(), String>;
    /// Removes every mirrored row (used before a full sync).
    fn reset(&mut self) -> Result<(), String>;
}

// ---------------------------------------------------------------------------------------------
// Connection
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialect {
    Sqlite,
    Postgres,
    MySql,
}

impl Dialect {
    fn name(self) -> &'static str {
        match self {
            Dialect::Sqlite => "sqlite",
            Dialect::Postgres => "postgres",
            Dialect::MySql => "mysql",
        }
    }

    /// Placeholder for the `n`th bind parameter (1-based).
    fn ph(self, n: usize) -> String {
        match self {
            Dialect::Postgres => format!("${}", n),
            _ => "?".to_string(),
        }
    }

    fn key_type(self) -> &'static str {
        match self {
            Dialect::MySql => "VARCHAR(255)",
            _ => "TEXT",
        }
    }

    fn create_statements(self) -> Vec<String> {
        let k = self.key_type();
        vec![
            format!(
                "CREATE TABLE IF NOT EXISTS engram_nodes (kind {k} NOT NULL, id {k} NOT NULL, props TEXT NOT NULL, PRIMARY KEY (kind, id))"
            ),
            format!(
                "CREATE TABLE IF NOT EXISTS engram_edges (kind {k} NOT NULL, src {k} NOT NULL, dst {k} NOT NULL, props TEXT NOT NULL, PRIMARY KEY (kind, src, dst))"
            ),
        ]
    }

    fn upsert_node_sql(self) -> String {
        let (a, b, c) = (self.ph(1), self.ph(2), self.ph(3));
        match self {
            Dialect::MySql => format!(
                "INSERT INTO engram_nodes (kind, id, props) VALUES ({a}, {b}, {c}) ON DUPLICATE KEY UPDATE props = VALUES(props)"
            ),
            _ => format!(
                "INSERT INTO engram_nodes (kind, id, props) VALUES ({a}, {b}, {c}) ON CONFLICT (kind, id) DO UPDATE SET props = excluded.props"
            ),
        }
    }

    fn upsert_edge_sql(self) -> String {
        let (a, b, c, d) = (self.ph(1), self.ph(2), self.ph(3), self.ph(4));
        match self {
            Dialect::MySql => format!(
                "INSERT INTO engram_edges (kind, src, dst, props) VALUES ({a}, {b}, {c}, {d}) ON DUPLICATE KEY UPDATE props = VALUES(props)"
            ),
            _ => format!(
                "INSERT INTO engram_edges (kind, src, dst, props) VALUES ({a}, {b}, {c}, {d}) ON CONFLICT (kind, src, dst) DO UPDATE SET props = excluded.props"
            ),
        }
    }

    fn delete_node_sql(self) -> String {
        format!("DELETE FROM engram_nodes WHERE kind = {} AND id = {}", self.ph(1), self.ph(2))
    }

    fn delete_edge_sql(self) -> String {
        format!(
            "DELETE FROM engram_edges WHERE kind = {} AND src = {} AND dst = {}",
            self.ph(1),
            self.ph(2),
            self.ph(3)
        )
    }
}

/// The database family a URL selects. Only the scheme decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Sql(Dialect),
    Mongo,
    Neo4j,
    Redis,
}

fn family_for(url: &str) -> Result<Family, String> {
    let Some((scheme, _)) = url.split_once("://") else {
        return Err(format!("Database URL must look like one of: {}", SUPPORTED_SCHEMES));
    };
    match scheme.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => Ok(Family::Sql(Dialect::Postgres)),
        "mysql" | "mariadb" => Ok(Family::Sql(Dialect::MySql)),
        "sqlite" => Ok(Family::Sql(Dialect::Sqlite)),
        "mongodb" | "mongodb+srv" => Ok(Family::Mongo),
        "neo4j" | "neo4j+s" | "bolt" | "bolt+s" => Ok(Family::Neo4j),
        "redis" | "rediss" => Ok(Family::Redis),
        other => Err(format!(
            "Unsupported database URL scheme \"{}\". Supported schemes: {}.",
            other, SUPPORTED_SCHEMES
        )),
    }
}

/// Rewrites the scheme aliases sqlx does not know and makes SQLite create its file on demand.
fn normalise_url(url: &str, dialect: Dialect) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "postgresql" => "postgres".to_string(),
        "mariadb" => "mysql".to_string(),
        other => other.to_string(),
    };
    let mut out = format!("{}://{}", scheme, rest);
    if dialect == Dialect::Sqlite && !rest.contains('?') && !rest.starts_with(":memory:") {
        out.push_str("?mode=rwc");
    }
    out
}

/// Masks the password in a connection URL so the endpoint can be shown and persisted safely.
pub fn redact_url(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else { return url.to_string() };
    if url[..scheme_end].eq_ignore_ascii_case("sqlite") {
        return url.to_string();
    }
    let rest = &url[scheme_end + 3..];
    let Some(at) = rest.rfind('@') else { return url.to_string() };
    let auth = &rest[..at];
    match auth.find(':') {
        Some(colon) => format!("{}://{}:***{}", &url[..scheme_end], &auth[..colon], &rest[at..]),
        None => url.to_string(),
    }
}

enum Command {
    Apply(Vec<MirrorOp>, Sender<Result<(), String>>),
    Reset(Sender<Result<(), String>>),
}

/// A SQL mirror. sqlx runs on a dedicated thread with its own runtime, so the synchronous
/// engine can call it from any thread, including async handlers via `spawn_blocking`.
pub struct SqlSink {
    dialect: Dialect,
    endpoint: String,
    commands: Option<Sender<Command>>,
}

/// Opens a mirror for `url`, creates whatever schema it needs, and returns it. The scheme picks
/// the family; an unknown scheme is an error that lists [`SUPPORTED_SCHEMES`].
pub fn connect(url: &str) -> Result<Box<dyn GraphSink>, String> {
    match family_for(url)? {
        Family::Sql(dialect) => connect_sql(url, dialect),
        Family::Mongo => connect_async::<mongo::MongoMirror>(url),
        Family::Neo4j => connect_async::<neo4j::Neo4jMirror>(url),
        Family::Redis => connect_async::<redis_kv::RedisMirror>(url),
    }
}

fn connect_sql(url: &str, dialect: Dialect) -> Result<Box<dyn GraphSink>, String> {
    let target = normalise_url(url, dialect);
    let (cmd_tx, cmd_rx) = channel::<Command>();
    let (ready_tx, ready_rx) = channel::<Result<(), String>>();

    thread::Builder::new()
        .name("engram-db".to_string())
        .spawn(move || run_worker(dialect, target, cmd_rx, ready_tx))
        .map_err(|e| format!("could not start the database worker: {}", e))?;

    match ready_rx.recv_timeout(APPLY_TIMEOUT) {
        Ok(Ok(())) => Ok(Box::new(SqlSink {
            dialect,
            endpoint: redact_url(url),
            commands: Some(cmd_tx),
        })),
        Ok(Err(msg)) => Err(msg),
        Err(_) => Err("timed out while connecting to the database".to_string()),
    }
}

fn run_worker(dialect: Dialect, target: String, commands: Receiver<Command>, ready: Sender<Result<(), String>>) {
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            let _ = ready.send(Err(format!("could not start the database runtime: {}", e)));
            return;
        }
    };
    runtime.block_on(async move {
        sqlx::any::install_default_drivers();
        let pool = match sqlx::any::AnyPoolOptions::new().max_connections(1).connect(&target).await {
            Ok(pool) => pool,
            Err(e) => {
                let _ = ready.send(Err(e.to_string()));
                return;
            }
        };
        if let Err(msg) = create_schema(&pool, dialect).await {
            let _ = ready.send(Err(msg));
            pool.close().await;
            return;
        }
        let _ = ready.send(Ok(()));
        while let Ok(command) = commands.recv() {
            match command {
                Command::Apply(ops, reply) => {
                    let _ = reply.send(apply_ops(&pool, dialect, &ops).await);
                }
                Command::Reset(reply) => {
                    let _ = reply.send(reset_tables(&pool, dialect).await);
                }
            }
        }
        pool.close().await;
    });
}

async fn create_schema(pool: &sqlx::Pool<sqlx::Any>, dialect: Dialect) -> Result<(), String> {
    for statement in dialect.create_statements() {
        sqlx::query(&statement).execute(pool).await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

async fn reset_tables(pool: &sqlx::Pool<sqlx::Any>, dialect: Dialect) -> Result<(), String> {
    let _ = dialect;
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM engram_edges").execute(&mut *tx).await.map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM engram_nodes").execute(&mut *tx).await.map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())
}

async fn apply_ops(pool: &sqlx::Pool<sqlx::Any>, dialect: Dialect, ops: &[MirrorOp]) -> Result<(), String> {
    let mut tx = pool.begin().await.map_err(|e| e.to_string())?;
    for op in ops {
        match op {
            MirrorOp::Upsert { kind, id, props } => {
                sqlx::query(&dialect.upsert_node_sql())
                    .bind(kind.as_str())
                    .bind(id.as_str())
                    .bind(props_text(props))
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            MirrorOp::Relate { kind, from, to, props } => {
                sqlx::query(&dialect.upsert_edge_sql())
                    .bind(kind.as_str())
                    .bind(from.as_str())
                    .bind(to.as_str())
                    .bind(props_text(props))
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            MirrorOp::Delete { kind, id } => match id.split_once(EDGE_KEY_SEPARATOR) {
                Some((from, to)) => {
                    sqlx::query(&dialect.delete_edge_sql())
                        .bind(kind.as_str())
                        .bind(from)
                        .bind(to)
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                None => {
                    sqlx::query(&dialect.delete_node_sql())
                        .bind(kind.as_str())
                        .bind(id.as_str())
                        .execute(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;
                }
            },
        }
    }
    tx.commit().await.map_err(|e| e.to_string())
}

fn props_text(props: &Map<String, Value>) -> String {
    serde_json::to_string(props).unwrap_or_else(|_| "{}".to_string())
}

// ---------------------------------------------------------------------------------------------
// Async drivers (MongoDB, Neo4j, Redis)
// ---------------------------------------------------------------------------------------------

/// A driver with an async API. Its connection and every write run on one worker thread that owns
/// a current-thread runtime, so the synchronous engine can call it from any thread. Commands
/// arrive through a tokio channel, so the runtime keeps driving the driver's background tasks
/// (connection pools, heartbeats) while the worker is idle.
pub(crate) trait AsyncBackend: Sized + 'static {
    /// The `kind` reported by [`GraphSink::kind`].
    const KIND: &'static str;
    /// Connects to `url`, checks that the server answers, and creates any schema it needs.
    async fn open(url: &str) -> Result<Self, String>;
    /// Applies the ops as one batch (see each backend for its atomicity).
    async fn apply(&mut self, ops: &[MirrorOp]) -> Result<(), String>;
    /// Removes every mirrored entity.
    async fn reset(&mut self) -> Result<(), String>;
}

/// A mirror backed by an [`AsyncBackend`] running on its own worker thread.
struct WorkerSink {
    kind: &'static str,
    endpoint: String,
    commands: Option<UnboundedSender<Command>>,
}

/// rustls has two providers compiled in (`ring` for the MongoDB and Neo4j drivers, `aws-lc-rs`
/// for `reqwest`), so it cannot pick one by itself. Redis and Neo4j build their TLS config without
/// naming a provider and panic unless one is installed. This installs `aws-lc-rs`, which the
/// binary already links for `reqwest`, as the process default. It only affects those implicit
/// callers, which would panic without it. It runs once.
fn install_tls_provider() {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

fn connect_async<B: AsyncBackend>(url: &str) -> Result<Box<dyn GraphSink>, String> {
    install_tls_provider();
    let (cmd_tx, cmd_rx) = unbounded_channel::<Command>();
    let (ready_tx, ready_rx) = channel::<Result<(), String>>();
    let target = url.to_string();
    thread::Builder::new()
        .name(format!("engram-db-{}", B::KIND))
        .spawn(move || run_async_worker::<B>(target, cmd_rx, ready_tx))
        .map_err(|e| format!("could not start the database worker: {}", e))?;

    match ready_rx.recv_timeout(APPLY_TIMEOUT) {
        Ok(Ok(())) => Ok(Box::new(WorkerSink {
            kind: B::KIND,
            endpoint: redact_url(url),
            commands: Some(cmd_tx),
        })),
        Ok(Err(msg)) => Err(msg),
        Err(_) => Err("timed out while connecting to the database".to_string()),
    }
}

fn run_async_worker<B: AsyncBackend>(
    url: String,
    mut commands: UnboundedReceiver<Command>,
    ready: Sender<Result<(), String>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            let _ = ready.send(Err(format!("could not start the database runtime: {}", e)));
            return;
        }
    };
    runtime.block_on(async move {
        let opened = match tokio::time::timeout(OPEN_TIMEOUT, B::open(&url)).await {
            Ok(opened) => opened,
            Err(_) => Err(format!(
                "no answer from the {} server after {} seconds. Check the host, port and credentials.",
                B::KIND,
                OPEN_TIMEOUT.as_secs()
            )),
        };
        let mut backend = match opened {
            Ok(backend) => backend,
            Err(msg) => {
                let _ = ready.send(Err(msg));
                return;
            }
        };
        let _ = ready.send(Ok(()));
        while let Some(command) = commands.recv().await {
            match command {
                Command::Apply(ops, reply) => {
                    let _ = reply.send(backend.apply(&ops).await);
                }
                Command::Reset(reply) => {
                    let _ = reply.send(backend.reset().await);
                }
            }
        }
    });
}

impl GraphSink for WorkerSink {
    fn kind(&self) -> &str {
        self.kind
    }

    fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn apply(&mut self, ops: &[MirrorOp]) -> Result<(), String> {
        self.request(|reply| Command::Apply(ops.to_vec(), reply))
    }

    fn reset(&mut self) -> Result<(), String> {
        self.request(Command::Reset)
    }
}

impl WorkerSink {
    fn request(&mut self, make: impl FnOnce(Sender<Result<(), String>>) -> Command) -> Result<(), String> {
        let Some(commands) = self.commands.as_ref() else {
            return Err("database connection is closed".to_string());
        };
        let (reply_tx, reply_rx) = channel();
        if commands.send(make(reply_tx)).is_err() {
            self.commands = None;
            return Err("database worker stopped".to_string());
        }
        match reply_rx.recv_timeout(APPLY_TIMEOUT) {
            Ok(result) => result,
            Err(_) => Err("timed out waiting for the database".to_string()),
        }
    }
}

/// Decodes `%XX` escapes in a URL component such as a user name or password. The error never
/// echoes the input, because it may contain a secret.
pub(crate) fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let byte = bytes
                .get(i + 1..i + 3)
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok());
            match byte {
                Some(byte) => {
                    out.push(byte);
                    i += 3;
                }
                None => return Err("invalid percent-encoding in the database URL".to_string()),
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "database URL credentials are not valid UTF-8".to_string())
}

impl GraphSink for SqlSink {
    fn kind(&self) -> &str {
        self.dialect.name()
    }

    fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn apply(&mut self, ops: &[MirrorOp]) -> Result<(), String> {
        self.request(|reply| Command::Apply(ops.to_vec(), reply))
    }

    fn reset(&mut self) -> Result<(), String> {
        self.request(Command::Reset)
    }
}

impl SqlSink {
    fn request(&mut self, make: impl FnOnce(Sender<Result<(), String>>) -> Command) -> Result<(), String> {
        let Some(commands) = self.commands.as_ref() else {
            return Err("database connection is closed".to_string());
        };
        let (reply_tx, reply_rx) = channel();
        if commands.send(make(reply_tx)).is_err() {
            self.commands = None;
            return Err("database worker stopped".to_string());
        }
        match reply_rx.recv_timeout(APPLY_TIMEOUT) {
            Ok(result) => result,
            Err(_) => Err("timed out waiting for the database".to_string()),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Portable SQL export
// ---------------------------------------------------------------------------------------------

/// Quotes a value as a standard SQL string literal. NUL is not allowed in SQL text, so it is
/// replaced with U+FFFD.
fn sql_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''").replace('\0', "\u{FFFD}"))
}

/// Renders a snapshot (Upserts become `engram_nodes` rows, Relates become `engram_edges` rows)
/// as a standard SQL script. Other op kinds are ignored.
pub fn export_sql(ops: &[MirrorOp]) -> String {
    let mut out = String::new();
    out.push_str("-- EngramGraph portable SQL export (PostgreSQL, MySQL/MariaDB, SQLite).\n");
    out.push_str("-- Props are JSON text. MySQL/MariaDB: run this with NO_BACKSLASH_ESCAPES set in sql_mode,\n");
    out.push_str("-- because the literals below treat backslashes as plain characters (ANSI).\n");
    out.push_str("CREATE TABLE IF NOT EXISTS engram_nodes (kind VARCHAR(255) NOT NULL, id VARCHAR(255) NOT NULL, props TEXT NOT NULL, PRIMARY KEY (kind, id));\n");
    out.push_str("CREATE TABLE IF NOT EXISTS engram_edges (kind VARCHAR(255) NOT NULL, src VARCHAR(255) NOT NULL, dst VARCHAR(255) NOT NULL, props TEXT NOT NULL, PRIMARY KEY (kind, src, dst));\n");
    out.push_str("DELETE FROM engram_edges;\n");
    out.push_str("DELETE FROM engram_nodes;\n");
    for op in ops {
        match op {
            MirrorOp::Upsert { kind, id, props } => {
                out.push_str(&format!(
                    "INSERT INTO engram_nodes (kind, id, props) VALUES ({}, {}, {});\n",
                    sql_literal(kind),
                    sql_literal(id),
                    sql_literal(&props_text(props))
                ));
            }
            MirrorOp::Relate { kind, from, to, props } => {
                out.push_str(&format!(
                    "INSERT INTO engram_edges (kind, src, dst, props) VALUES ({}, {}, {}, {});\n",
                    sql_literal(kind),
                    sql_literal(from),
                    sql_literal(to),
                    sql_literal(&props_text(props))
                ));
            }
            MirrorOp::Delete { .. } => {}
        }
    }
    out
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn redacts_password_only() {
        assert_eq!(redact_url("postgres://u:secret@db:5432/x"), "postgres://u:***@db:5432/x");
        assert_eq!(redact_url("mysql://u@db/x"), "mysql://u@db/x");
        assert_eq!(redact_url("sqlite:///tmp/a.db"), "sqlite:///tmp/a.db");
    }

    #[test]
    fn dispatches_every_supported_scheme() {
        let cases = [
            ("postgres://h/db", Family::Sql(Dialect::Postgres)),
            ("PostgreSQL://h/db", Family::Sql(Dialect::Postgres)),
            ("mysql://h/db", Family::Sql(Dialect::MySql)),
            ("mariadb://h/db", Family::Sql(Dialect::MySql)),
            ("sqlite:///tmp/a.db", Family::Sql(Dialect::Sqlite)),
            ("mongodb://h/db", Family::Mongo),
            ("mongodb+srv://h/db", Family::Mongo),
            ("neo4j://h:7687", Family::Neo4j),
            ("neo4j+s://h:7687", Family::Neo4j),
            ("bolt://h:7687", Family::Neo4j),
            ("bolt+s://h:7687", Family::Neo4j),
            ("redis://h:6379", Family::Redis),
            ("rediss://h:6379", Family::Redis),
        ];
        for (url, family) in cases {
            assert_eq!(family_for(url).unwrap(), family, "{url}");
        }
    }

    #[test]
    fn unknown_scheme_error_lists_supported_schemes() {
        let err = family_for("ftp://h/db").unwrap_err();
        assert!(err.contains("\"ftp\""), "{err}");
        for scheme in ["postgres://", "mongodb+srv://", "neo4j+s://", "rediss://"] {
            assert!(err.contains(scheme), "{err}");
        }
        let err = family_for("no-scheme-here").unwrap_err();
        assert!(err.contains("rediss://"), "{err}");
    }

    #[test]
    fn percent_decodes_credentials() {
        assert_eq!(percent_decode("p%40ss%3Aword").unwrap(), "p@ss:word");
        assert_eq!(percent_decode("plain").unwrap(), "plain");
        assert!(percent_decode("bad%zz").is_err());
        assert!(percent_decode("cut%4").is_err());
        // The error must not echo the credential it could not decode.
        assert!(!percent_decode("secret%zz").unwrap_err().contains("secret"));
    }

    #[test]
    fn redacts_password_for_async_families() {
        assert_eq!(redact_url("mongodb+srv://u:pw@cluster.example/db"), "mongodb+srv://u:***@cluster.example/db");
        assert_eq!(redact_url("neo4j+s://u:pw@h:7687"), "neo4j+s://u:***@h:7687");
        assert_eq!(redact_url("rediss://:pw@h:6380/0"), "rediss://:***@h:6380/0");
    }

    #[test]
    fn escapes_quotes_in_literals() {
        assert_eq!(sql_literal("it's"), "'it''s'");
    }
}
