//! SQLite mirror: connect to a temporary file, apply MirrorOp upserts, relates and deletes, then read the
//! rows back with sqlx directly (the sink has no read API).

use std::path::{Path, PathBuf};

use engramgraph::db::{self, GraphSink, MirrorOp};
use neo4rs::BoltType;
use serde_json::{json, Map, Value};
use sqlx::{Connection, Row, SqliteConnection};

/// A database file in a fresh temporary directory, removed on drop.
struct TempDb {
    dir: PathBuf,
}

impl TempDb {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("engram-db-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        TempDb { dir }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("engram.db")
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn props(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("object props")
}

fn sqlite_url(path: &Path) -> String {
    format!("sqlite://{}", path.display())
}

/// Reads every node row as `(kind, id, props)` and every edge row as `(kind, src, dst, props)`.
fn read_back(path: &Path) -> (Vec<(String, String, Value)>, Vec<(String, String, String, Value)>) {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    runtime.block_on(async {
        let mut conn = SqliteConnection::connect(&sqlite_url(path)).await.expect("open sqlite");
        let nodes = sqlx::query("SELECT kind, id, props FROM engram_nodes ORDER BY kind, id")
            .fetch_all(&mut conn)
            .await
            .expect("select nodes")
            .into_iter()
            .map(|row| {
                let props: String = row.get("props");
                (row.get("kind"), row.get("id"), serde_json::from_str(&props).expect("props JSON"))
            })
            .collect();
        let edges = sqlx::query("SELECT kind, src, dst, props FROM engram_edges ORDER BY kind, src, dst")
            .fetch_all(&mut conn)
            .await
            .expect("select edges")
            .into_iter()
            .map(|row| {
                let props: String = row.get("props");
                (
                    row.get("kind"),
                    row.get("src"),
                    row.get("dst"),
                    serde_json::from_str(&props).expect("props JSON"),
                )
            })
            .collect();
        (nodes, edges)
    })
}

#[test]
fn sqlite_mirror_upserts_relates_deletes_and_reads_back() {
    let tmp = TempDb::new("roundtrip");
    let mut sink = db::connect(&sqlite_url(&tmp.file())).expect("connect to a temporary SQLite file");
    assert_eq!(sink.kind(), "sqlite");

    sink.apply(&[
        MirrorOp::Upsert {
            kind: "Fact".into(),
            id: "n1".into(),
            props: props(json!({ "title": "Alpha", "content": "first" })),
        },
        MirrorOp::Upsert {
            kind: "Fact".into(),
            id: "n2".into(),
            props: props(json!({ "title": "Beta", "content": "second" })),
        },
    ])
    .expect("upserts");

    sink.apply(&[MirrorOp::Relate {
        kind: "DEPENDS_ON".into(),
        from: "n1".into(),
        to: "n2".into(),
        props: props(json!({ "rationale": "needs the first fact" })),
    }])
    .expect("relate");

    // An upsert replaces the whole props object, so `content` is gone afterwards.
    sink.apply(&[MirrorOp::Upsert {
        kind: "Fact".into(),
        id: "n1".into(),
        props: props(json!({ "title": "Alpha v2" })),
    }])
    .expect("second upsert");

    let (nodes, edges) = read_back(&tmp.file());
    assert_eq!(
        nodes,
        vec![
            ("Fact".to_string(), "n1".to_string(), json!({ "title": "Alpha v2" })),
            ("Fact".to_string(), "n2".to_string(), json!({ "title": "Beta", "content": "second" })),
        ]
    );
    assert_eq!(
        edges,
        vec![(
            "DEPENDS_ON".to_string(),
            "n1".to_string(),
            "n2".to_string(),
            json!({ "rationale": "needs the first fact" })
        )]
    );

    // Deleting the edge by its key removes only that row.
    sink.apply(&[MirrorOp::delete_edge("DEPENDS_ON", "n1", "n2")]).expect("delete edge");
    let (nodes, edges) = read_back(&tmp.file());
    assert_eq!(nodes.len(), 2);
    assert!(edges.is_empty());

    // A reset clears every mirrored row.
    sink.reset().expect("reset");
    let (nodes, edges) = read_back(&tmp.file());
    assert!(nodes.is_empty() && edges.is_empty());
}

#[test]
fn sqlite_mirror_deletes_nodes_and_reports_its_kind() {
    let tmp = TempDb::new("delete-node");
    let mut sink = db::connect(&sqlite_url(&tmp.file())).expect("connect");
    assert_eq!(sink.kind(), "sqlite");
    sink.apply(&fixture()).expect("fixture");

    sink.apply(&[MirrorOp::Delete { kind: "Fact".into(), id: "n2".into() }]).expect("delete node");
    let (nodes, edges) = read_back(&tmp.file());
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].1, "n1");
    // The SQL mirror does not cascade: the engine sends its own edge deletes.
    assert_eq!(edges.len(), 1);
}

#[test]
fn unsupported_or_missing_scheme_is_rejected() {
    let err = db::connect("ftp://localhost/engram").err().expect("ftp is not supported");
    assert!(err.contains("ftp") && err.contains("mongodb+srv://"), "{err}");
    assert!(db::connect("no-scheme-here").is_err());
}

// ---------------------------------------------------------------------------------------------
// Shared scenario for the live servers
// ---------------------------------------------------------------------------------------------

/// Two nodes and one edge, with props that the later steps replace.
fn fixture() -> Vec<MirrorOp> {
    vec![
        MirrorOp::Upsert {
            kind: "Fact".into(),
            id: "n1".into(),
            props: props(json!({ "title": "Alpha", "content": "first" })),
        },
        MirrorOp::Upsert {
            kind: "Fact".into(),
            id: "n2".into(),
            props: props(json!({ "title": "Beta", "content": "second" })),
        },
        MirrorOp::Relate {
            kind: "DEPENDS_ON".into(),
            from: "n1".into(),
            to: "n2".into(),
            props: props(json!({ "rationale": "needs the first fact" })),
        },
    ]
}

/// How a live test reads its server back. The scenario itself never reads through the sink.
trait Probe {
    /// The props of node `(kind, id)` without engine-internal keys, or `None` when absent.
    fn node(&self, kind: &str, id: &str) -> Option<Value>;
    /// The props of edge `(kind, from, to)`, or `None` when absent.
    fn edge(&self, kind: &str, from: &str, to: &str) -> Option<Value>;
    fn node_count(&self) -> i64;
    fn edge_count(&self) -> i64;
}

/// Runs the same write sequence on any sink and checks the server state through the probe.
fn run_scenario(sink: &mut dyn GraphSink, probe: &dyn Probe) {
    sink.reset().expect("reset before the scenario");
    assert_eq!((probe.node_count(), probe.edge_count()), (0, 0), "reset left rows behind");

    sink.apply(&fixture()).expect("fixture");
    assert_eq!(probe.node("Fact", "n1"), Some(json!({ "title": "Alpha", "content": "first" })));
    assert_eq!(probe.node("Fact", "n2"), Some(json!({ "title": "Beta", "content": "second" })));
    assert_eq!(probe.edge("DEPENDS_ON", "n1", "n2"), Some(json!({ "rationale": "needs the first fact" })));
    assert_eq!((probe.node_count(), probe.edge_count()), (2, 1));

    // An upsert replaces the whole props object, so `content` is gone afterwards.
    sink.apply(&[MirrorOp::Upsert {
        kind: "Fact".into(),
        id: "n1".into(),
        props: props(json!({ "title": "Alpha v2" })),
    }])
    .expect("second upsert");
    assert_eq!(probe.node("Fact", "n1"), Some(json!({ "title": "Alpha v2" })));
    assert_eq!(probe.node_count(), 2, "an upsert must not create a second node");

    // Upserting the same edge twice keeps one row.
    sink.apply(&[MirrorOp::Relate {
        kind: "DEPENDS_ON".into(),
        from: "n1".into(),
        to: "n2".into(),
        props: props(json!({ "rationale": "updated" })),
    }])
    .expect("second relate");
    assert_eq!(probe.edge("DEPENDS_ON", "n1", "n2"), Some(json!({ "rationale": "updated" })));
    assert_eq!(probe.edge_count(), 1);

    sink.apply(&[MirrorOp::delete_edge("DEPENDS_ON", "n1", "n2")]).expect("delete edge");
    assert_eq!(probe.edge("DEPENDS_ON", "n1", "n2"), None);
    assert!(probe.node("Fact", "n2").is_some(), "deleting an edge must keep its endpoints");

    sink.apply(&[MirrorOp::Delete { kind: "Fact".into(), id: "n2".into() }]).expect("delete node");
    assert_eq!(probe.node("Fact", "n2"), None);

    sink.reset().expect("reset after the scenario");
    assert_eq!((probe.node_count(), probe.edge_count()), (0, 0));
}

/// Prints a SKIP line and returns `None` when the live server's URL variable is not set. The test
/// then passes without touching a server, so the line in the output is the only evidence it did
/// not run. Run with `-- --nocapture` to see it.
fn live_url(var: &str, family: &str) -> Option<String> {
    match std::env::var(var) {
        Ok(url) if !url.trim().is_empty() => Some(url.trim().to_string()),
        _ => {
            eprintln!("SKIP {family} live mirror test: {var} is not set, so no {family} server was used");
            None
        }
    }
}

// ---------------------------------------------------------------------------------------------
// MongoDB (ENGRAM_TEST_MONGODB_URL): use a disposable database, the scenario deletes its documents
// ---------------------------------------------------------------------------------------------

struct MongoProbe {
    runtime: tokio::runtime::Runtime,
    nodes: mongodb::Collection<mongodb::bson::Document>,
    edges: mongodb::Collection<mongodb::bson::Document>,
}

impl MongoProbe {
    fn connect(url: &str) -> Self {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let (nodes, edges) = runtime.block_on(async {
            let client = mongodb::Client::with_uri_str(url).await.expect("mongo client");
            let db = client.default_database().unwrap_or_else(|| client.database("engramgraph"));
            (db.collection("engram_nodes"), db.collection("engram_edges"))
        });
        MongoProbe { runtime, nodes, edges }
    }
}

impl Probe for MongoProbe {
    fn node(&self, kind: &str, id: &str) -> Option<Value> {
        let key = format!("{kind}:{id}");
        self.runtime.block_on(async {
            let doc = self.nodes.find_one(mongodb::bson::doc! { "_id": key }).await.expect("find node")?;
            Some(serde_json::to_value(doc.get_document("props").expect("props")).expect("json"))
        })
    }

    fn edge(&self, kind: &str, from: &str, to: &str) -> Option<Value> {
        let key = format!("{kind}:{from}:{to}");
        self.runtime.block_on(async {
            let doc = self.edges.find_one(mongodb::bson::doc! { "_id": key }).await.expect("find edge")?;
            Some(serde_json::to_value(doc.get_document("props").expect("props")).expect("json"))
        })
    }

    fn node_count(&self) -> i64 {
        self.runtime.block_on(async { self.nodes.count_documents(mongodb::bson::doc! {}).await.expect("count") as i64 })
    }

    fn edge_count(&self) -> i64 {
        self.runtime.block_on(async { self.edges.count_documents(mongodb::bson::doc! {}).await.expect("count") as i64 })
    }
}

#[test]
fn mongodb_mirror_live_scenario() {
    let Some(url) = live_url("ENGRAM_TEST_MONGODB_URL", "MongoDB") else { return };
    let mut sink = db::connect(&url).expect("connect to MongoDB");
    assert_eq!(sink.kind(), "mongodb");
    let probe = MongoProbe::connect(&url);
    run_scenario(sink.as_mut(), &probe);
}

// ---------------------------------------------------------------------------------------------
// Neo4j (ENGRAM_TEST_NEO4J_URL): use a disposable database, the scenario deletes everything in it
// ---------------------------------------------------------------------------------------------

/// Converts a Bolt value read back from Neo4j into JSON for comparison.
fn bolt_to_json(value: BoltType) -> Value {
    match value {
        BoltType::String(s) => Value::String(s.value),
        BoltType::Integer(i) => Value::from(i.value),
        BoltType::Float(f) => Value::from(f.value),
        BoltType::Boolean(b) => Value::Bool(b.value),
        BoltType::Null(_) => Value::Null,
        BoltType::List(list) => Value::Array(list.value.into_iter().map(bolt_to_json).collect()),
        BoltType::Map(map) => Value::Object(
            map.value.into_iter().map(|(k, v)| (k.value, bolt_to_json(v))).collect(),
        ),
        other => panic!("unexpected Bolt type in the test read-back: {other:?}"),
    }
}

struct Neo4jProbe {
    runtime: tokio::runtime::Runtime,
    graph: neo4rs::Graph,
}

impl Neo4jProbe {
    fn connect(url: &str) -> Self {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let (uri, rest) = url.split_once("://").expect("scheme");
        let (creds, host) = rest.rsplit_once('@').unwrap_or(("", rest));
        let (user, password) = creds.split_once(':').unwrap_or((creds, ""));
        let graph = runtime
            .block_on(neo4rs::Graph::new(format!("{uri}://{host}"), user, password))
            .expect("neo4j probe connection");
        Neo4jProbe { runtime, graph }
    }

    /// The first `props` value of a query that returns one row with a `props` column.
    fn props_of(&self, cypher: &str, params: Vec<(&str, String)>) -> Option<Value> {
        self.runtime.block_on(async {
            let mut q = neo4rs::query(cypher);
            for (key, value) in params {
                q = q.param(key, value);
            }
            let mut rows = self.graph.execute(q).await.expect("probe query");
            let row = rows.next().await.expect("probe row")?;
            let props = row.get::<BoltType>("props").expect("props column");
            let mut value = bolt_to_json(props);
            // The adapter stores the node's id as a property. The test compares only the props.
            if let Value::Object(map) = &mut value {
                map.remove("id");
            }
            Some(value)
        })
    }

    fn count(&self, cypher: &str) -> i64 {
        self.runtime.block_on(async {
            let mut rows = self.graph.execute(neo4rs::query(cypher)).await.expect("count query");
            let row = rows.next().await.expect("count row").expect("one row");
            row.get::<i64>("c").expect("count column")
        })
    }
}

impl Probe for Neo4jProbe {
    fn node(&self, kind: &str, id: &str) -> Option<Value> {
        self.props_of(
            &format!("MATCH (n:{kind} {{id: $id}}) RETURN properties(n) AS props"),
            vec![("id", id.to_string())],
        )
    }

    fn edge(&self, kind: &str, from: &str, to: &str) -> Option<Value> {
        self.props_of(
            &format!("MATCH ({{id: $from}})-[r:{kind}]->({{id: $to}}) RETURN properties(r) AS props"),
            vec![("from", from.to_string()), ("to", to.to_string())],
        )
    }

    fn node_count(&self) -> i64 {
        self.count("MATCH (n) RETURN count(n) AS c")
    }

    fn edge_count(&self) -> i64 {
        self.count("MATCH ()-[r]->() RETURN count(r) AS c")
    }
}

#[test]
fn neo4j_mirror_live_scenario() {
    let Some(url) = live_url("ENGRAM_TEST_NEO4J_URL", "Neo4j") else { return };
    let mut sink = db::connect(&url).expect("connect to Neo4j");
    assert_eq!(sink.kind(), "neo4j");
    let probe = Neo4jProbe::connect(&url);
    run_scenario(sink.as_mut(), &probe);
}

// ---------------------------------------------------------------------------------------------
// Redis (ENGRAM_TEST_REDIS_URL): use a disposable instance, the scenario deletes every engram:* key
// ---------------------------------------------------------------------------------------------

struct RedisProbe {
    conn: std::cell::RefCell<redis::Connection>,
}

impl RedisProbe {
    fn connect(url: &str) -> Self {
        let client = redis::Client::open(url).expect("redis client");
        let conn = client.get_connection().expect("redis probe connection");
        RedisProbe { conn: std::cell::RefCell::new(conn) }
    }

    fn hash_props(&self, key: &str) -> Option<Value> {
        let text: Option<String> = redis::cmd("HGET")
            .arg(key)
            .arg("props")
            .query(&mut *self.conn.borrow_mut())
            .expect("HGET");
        text.map(|t| serde_json::from_str(&t).expect("props JSON"))
    }

    fn set_size(&self, set: &str) -> i64 {
        redis::cmd("SCARD").arg(set).query(&mut *self.conn.borrow_mut()).expect("SCARD")
    }
}

impl Probe for RedisProbe {
    fn node(&self, kind: &str, id: &str) -> Option<Value> {
        self.hash_props(&format!("engram:node:{kind}:{id}"))
    }

    fn edge(&self, kind: &str, from: &str, to: &str) -> Option<Value> {
        self.hash_props(&format!("engram:edge:{kind}:{from}:{to}"))
    }

    fn node_count(&self) -> i64 {
        self.set_size("engram:nodes")
    }

    fn edge_count(&self) -> i64 {
        self.set_size("engram:edges")
    }
}

#[test]
fn redis_mirror_live_scenario() {
    let Some(url) = live_url("ENGRAM_TEST_REDIS_URL", "Redis") else { return };
    let mut sink = db::connect(&url).expect("connect to Redis");
    assert_eq!(sink.kind(), "redis");
    let probe = RedisProbe::connect(&url);
    run_scenario(sink.as_mut(), &probe);
}

// ---------------------------------------------------------------------------------------------
// Always-on checks: an unreachable server is a clear error, not a panic or a hang
// ---------------------------------------------------------------------------------------------

#[test]
fn unreachable_redis_fails_to_connect() {
    let redis = db::connect("redis://127.0.0.1:1/0").err().expect("redis must fail");
    assert!(!redis.is_empty(), "empty error");
}

#[test]
fn unreachable_neo4j_fails_to_connect_without_echoing_the_password() {
    let neo4j = db::connect("neo4j://neo:secret@127.0.0.1:1").err().expect("neo4j must fail");
    assert!(!neo4j.contains("secret"), "the error must not echo the password: {neo4j}");
}
