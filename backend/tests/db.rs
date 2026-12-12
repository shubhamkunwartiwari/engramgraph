//! SQLite mirror: connect to a temporary file, apply MirrorOp upserts, relates and deletes, then read the
//! rows back with sqlx directly (the sink has no read API).

use std::path::{Path, PathBuf};

use engramgraph::db::{self, MirrorOp};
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
fn unsupported_or_missing_scheme_is_rejected() {
    assert!(db::connect("redis://localhost:6379").is_err());
    assert!(db::connect("no-scheme-here").is_err());
}
