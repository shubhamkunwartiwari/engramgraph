//! MongoDB mirror (`mongodb://`, `mongodb+srv://`).
//!
//! Two collections in the database named by the URL path (`engramgraph` when the URL has none):
//!
//! * `engram_nodes`: `{ _id: "<kind>:<id>", kind, id, props: { ... } }`
//! * `engram_edges`: `{ _id: "<kind>:<src>:<dst>", kind, src, dst, props: { ... } }`
//!
//! An upsert replaces the whole document with `replace_one(..).upsert(true)`, so `props` always
//! equals the snapshot the engine sent. A delete removes the document by `_id`. A reset deletes
//! every document in both collections.
//!
//! Atomicity: a batch is written one document at a time. MongoDB transactions need a replica set,
//! and a standalone server has none. A failure part way through leaves the earlier writes in
//! place, and the engine's next full sync rewrites them.

use mongodb::bson::{doc, to_document, Bson, Document};
use mongodb::{Client, Collection, Database};
use serde_json::{Map, Value};

use super::{AsyncBackend, MirrorOp, EDGE_KEY_SEPARATOR};

/// The database used when the URL names none.
const DEFAULT_DATABASE: &str = "engramgraph";
const NODES: &str = "engram_nodes";
const EDGES: &str = "engram_edges";

pub(crate) struct MongoMirror {
    nodes: Collection<Document>,
    edges: Collection<Document>,
}

/// The `_id` of the node document for `(kind, id)`.
pub(crate) fn node_id(kind: &str, id: &str) -> String {
    format!("{}:{}", kind, id)
}

/// The `_id` of the edge document for `(kind, from, to)`.
pub(crate) fn edge_id(kind: &str, from: &str, to: &str) -> String {
    format!("{}:{}:{}", kind, from, to)
}

fn props_document(props: &Map<String, Value>) -> Result<Document, String> {
    to_document(props).map_err(|e| format!("could not encode node properties: {}", e))
}

fn db_error(err: mongodb::error::Error) -> String {
    err.to_string()
}

/// The write one op needs, as `(collection, filter, replacement or None for a delete)`.
fn write_for(op: &MirrorOp) -> Result<Write, String> {
    Ok(match op {
        MirrorOp::Upsert { kind, id, props } => {
            let key = node_id(kind, id);
            let doc = doc! {
                "_id": key.as_str(),
                "kind": kind.as_str(),
                "id": id.as_str(),
                "props": Bson::Document(props_document(props)?),
            };
            Write::Replace { nodes: true, key, doc }
        }
        MirrorOp::Relate { kind, from, to, props } => {
            let key = edge_id(kind, from, to);
            let doc = doc! {
                "_id": key.as_str(),
                "kind": kind.as_str(),
                "src": from.as_str(),
                "dst": to.as_str(),
                "props": Bson::Document(props_document(props)?),
            };
            Write::Replace { nodes: false, key, doc }
        }
        MirrorOp::Delete { kind, id } => match id.split_once(EDGE_KEY_SEPARATOR) {
            Some((from, to)) => Write::Delete { nodes: false, key: edge_id(kind, from, to) },
            None => Write::Delete { nodes: true, key: node_id(kind, id) },
        },
    })
}

enum Write {
    Replace { nodes: bool, key: String, doc: Document },
    Delete { nodes: bool, key: String },
}

impl MongoMirror {
    fn collection(&self, nodes: bool) -> &Collection<Document> {
        if nodes {
            &self.nodes
        } else {
            &self.edges
        }
    }
}

impl AsyncBackend for MongoMirror {
    const KIND: &'static str = "mongodb";

    async fn open(url: &str) -> Result<Self, String> {
        let client = Client::with_uri_str(url).await.map_err(db_error)?;
        let database: Database = client
            .default_database()
            .unwrap_or_else(|| client.database(DEFAULT_DATABASE));
        database.run_command(doc! { "ping": 1 }).await.map_err(db_error)?;
        Ok(MongoMirror {
            nodes: database.collection::<Document>(NODES),
            edges: database.collection::<Document>(EDGES),
        })
    }

    async fn apply(&mut self, ops: &[MirrorOp]) -> Result<(), String> {
        let writes = ops.iter().map(write_for).collect::<Result<Vec<_>, _>>()?;
        for write in writes {
            match write {
                Write::Replace { nodes, key, doc } => {
                    self.collection(nodes)
                        .replace_one(doc! { "_id": key.as_str() }, doc)
                        .upsert(true)
                        .await
                        .map_err(db_error)?;
                }
                Write::Delete { nodes, key } => {
                    self.collection(nodes)
                        .delete_one(doc! { "_id": key.as_str() })
                        .await
                        .map_err(db_error)?;
                }
            }
        }
        Ok(())
    }

    async fn reset(&mut self) -> Result<(), String> {
        self.nodes.delete_many(doc! {}).await.map_err(db_error)?;
        self.edges.delete_many(doc! {}).await.map_err(db_error)?;
        Ok(())
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn ids_follow_the_documented_format() {
        assert_eq!(node_id("MemoryNode", "n1"), "MemoryNode:n1");
        assert_eq!(edge_id("HOLDING_CONTEXT", "a1", "s1"), "HOLDING_CONTEXT:a1:s1");
    }

    #[test]
    fn upsert_becomes_a_document_with_props_embedded() {
        let mut props = Map::new();
        props.insert("title".into(), Value::String("Alpha".into()));
        props.insert("count".into(), Value::from(3));
        let op = MirrorOp::Upsert { kind: "Fact".into(), id: "n1".into(), props };
        match write_for(&op).unwrap() {
            Write::Replace { nodes, key, doc } => {
                assert!(nodes);
                assert_eq!(key, "Fact:n1");
                assert_eq!(doc.get_str("_id").unwrap(), "Fact:n1");
                assert_eq!(doc.get_str("kind").unwrap(), "Fact");
                assert_eq!(doc.get_str("id").unwrap(), "n1");
                let stored = doc.get_document("props").unwrap();
                assert_eq!(stored.get_str("title").unwrap(), "Alpha");
                assert_eq!(stored.get_i64("count").unwrap(), 3);
            }
            Write::Delete { .. } => panic!("an upsert must replace"),
        }
    }

    #[test]
    fn edge_delete_uses_the_edge_collection_and_key() {
        let op = MirrorOp::delete_edge("DEPENDS_ON", "n1", "n2");
        match write_for(&op).unwrap() {
            Write::Delete { nodes, key } => {
                assert!(!nodes);
                assert_eq!(key, "DEPENDS_ON:n1:n2");
            }
            Write::Replace { .. } => panic!("a delete must not replace"),
        }
    }
}
