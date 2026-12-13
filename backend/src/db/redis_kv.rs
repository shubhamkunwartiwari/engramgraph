//! Redis mirror (`redis://`, `rediss://`), a key-value layout.
//!
//! * `engram:node:<kind>:<id>` is a hash with one field, `props`, holding the JSON text. Every
//!   node key is also a member of the set `engram:nodes`.
//! * `engram:edge:<kind>:<src>:<dst>` has the same shape and is a member of `engram:edges`.
//!
//! An upsert is `HSET` plus `SADD`, and a delete is `DEL` plus `SREM`. A batch is sent as one
//! `MULTI`/`EXEC` transaction, so it applies whole or not at all. A reset walks the `engram:`
//! prefix with `SCAN` (never `KEYS`) and deletes what it finds.
//!
//! Deleting a node does not remove its edges. The engine sends the edge deletes itself, as it
//! does for SQL.

use redis::aio::MultiplexedConnection;
use redis::{cmd, pipe};

use super::{props_text, AsyncBackend, MirrorOp, EDGE_KEY_SEPARATOR};

const NODE_PREFIX: &str = "engram:node:";
const EDGE_PREFIX: &str = "engram:edge:";
const NODE_SET: &str = "engram:nodes";
const EDGE_SET: &str = "engram:edges";
const NAMESPACE_PATTERN: &str = "engram:*";
const SCAN_COUNT: usize = 500;

/// The key of the node `(kind, id)`.
pub(crate) fn node_key(kind: &str, id: &str) -> String {
    format!("{}{}:{}", NODE_PREFIX, kind, id)
}

/// The key of the edge `(kind, from, to)`.
pub(crate) fn edge_key(kind: &str, from: &str, to: &str) -> String {
    format!("{}{}:{}:{}", EDGE_PREFIX, kind, from, to)
}

pub(crate) struct RedisMirror {
    conn: MultiplexedConnection,
}

impl AsyncBackend for RedisMirror {
    const KIND: &'static str = "redis";

    async fn open(url: &str) -> Result<Self, String> {
        let client = redis::Client::open(url).map_err(|e| e.to_string())?;
        let mut conn = client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| e.to_string())?;
        let _: String = cmd("PING").query_async(&mut conn).await.map_err(|e| e.to_string())?;
        Ok(RedisMirror { conn })
    }

    async fn apply(&mut self, ops: &[MirrorOp]) -> Result<(), String> {
        if ops.is_empty() {
            return Ok(());
        }
        let mut pipeline = pipe();
        pipeline.atomic();
        for op in ops {
            match op {
                MirrorOp::Upsert { kind, id, props } => {
                    let key = node_key(kind, id);
                    pipeline
                        .cmd("HSET")
                        .arg(key.as_str())
                        .arg("props")
                        .arg(props_text(props))
                        .ignore()
                        .cmd("SADD")
                        .arg(NODE_SET)
                        .arg(key.as_str())
                        .ignore();
                }
                MirrorOp::Relate { kind, from, to, props } => {
                    let key = edge_key(kind, from, to);
                    pipeline
                        .cmd("HSET")
                        .arg(key.as_str())
                        .arg("props")
                        .arg(props_text(props))
                        .ignore()
                        .cmd("SADD")
                        .arg(EDGE_SET)
                        .arg(key.as_str())
                        .ignore();
                }
                MirrorOp::Delete { kind, id } => {
                    let (key, set) = match id.split_once(EDGE_KEY_SEPARATOR) {
                        Some((from, to)) => (edge_key(kind, from, to), EDGE_SET),
                        None => (node_key(kind, id), NODE_SET),
                    };
                    pipeline
                        .cmd("DEL")
                        .arg(key.as_str())
                        .ignore()
                        .cmd("SREM")
                        .arg(set)
                        .arg(key.as_str())
                        .ignore();
                }
            }
        }
        pipeline
            .query_async::<()>(&mut self.conn)
            .await
            .map_err(|e| e.to_string())
    }

    async fn reset(&mut self) -> Result<(), String> {
        let mut cursor = "0".to_string();
        loop {
            let (next, keys): (String, Vec<String>) = cmd("SCAN")
                .arg(cursor.as_str())
                .arg("MATCH")
                .arg(NAMESPACE_PATTERN)
                .arg("COUNT")
                .arg(SCAN_COUNT)
                .query_async(&mut self.conn)
                .await
                .map_err(|e| e.to_string())?;
            if !keys.is_empty() {
                cmd("DEL")
                    .arg(keys)
                    .query_async::<()>(&mut self.conn)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            if next == "0" {
                return Ok(());
            }
            cursor = next;
        }
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn keys_follow_the_documented_layout() {
        assert_eq!(node_key("MemoryNode", "n1"), "engram:node:MemoryNode:n1");
        assert_eq!(edge_key("DEPENDS_ON", "n1", "n2"), "engram:edge:DEPENDS_ON:n1:n2");
        assert!(node_key("A", "b").starts_with("engram:"));
        assert!(edge_key("A", "b", "c").starts_with("engram:"));
    }
}
