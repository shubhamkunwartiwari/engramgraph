//! Neo4j mirror (`neo4j://`, `neo4j+s://`, `bolt://`, `bolt+s://`).
//!
//! * A node kind is a label and an edge kind is a relationship type. Cypher cannot bind a label or
//!   a type as a parameter, so the kind is checked against `^[A-Za-z_][A-Za-z0-9_]{0,63}$` before
//!   any query is built. Anything else is rejected with an error, and nothing is sent.
//! * Every value is a parameter (`$id`, `$from`, `$to`, `$props`). No value is written into the
//!   query text.
//! * Upsert: `MERGE (n:Label {id: $id}) SET n = $props SET n.id = $id`. Assigning the map replaces
//!   the whole property set, so a property the engine no longer sends is removed, as it is in SQL.
//! * Relate: `MATCH (a {id: $from}), (b {id: $to}) MERGE (a)-[r:TYPE]->(b) SET r = $props`. Node
//!   ids are unique across the engine, so the endpoints are matched by id alone. When an endpoint
//!   does not exist, no relationship is created.
//! * Delete node: `MATCH (n:Label {id: $id}) DETACH DELETE n`. Delete edge: `DELETE r` on the
//!   matching relationship. Reset: `MATCH (n) DETACH DELETE n`.
//!
//! A batch runs in one Neo4j transaction, so it commits or rolls back as a whole.

use std::collections::HashMap;

use neo4rs::{query, BoltBoolean, BoltFloat, BoltInteger, BoltList, BoltMap, BoltNull, BoltString, BoltType, Graph, Query};
use serde_json::{Map, Value};

use super::{percent_decode, AsyncBackend, MirrorOp, EDGE_KEY_SEPARATOR};

/// The longest kind that can be used as a label or relationship type.
const MAX_IDENTIFIER_LEN: usize = 64;

pub(crate) struct Neo4jMirror {
    graph: Graph,
}

/// Returns `kind` if it is a safe Cypher identifier, else an error that sends no query.
pub(crate) fn checked_identifier(kind: &str) -> Result<&str, String> {
    let mut chars = kind.chars();
    let starts_well = matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_');
    let valid = starts_well
        && kind.len() <= MAX_IDENTIFIER_LEN
        && kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid {
        Ok(kind)
    } else {
        Err(format!(
            "kind \"{}\" cannot be used as a Neo4j label or relationship type. Use letters, digits and underscores, starting with a letter or underscore, up to {} characters.",
            kind, MAX_IDENTIFIER_LEN
        ))
    }
}

/// Upsert of a node with the given (already checked) label.
pub(crate) fn upsert_node_cypher(label: &str) -> String {
    format!("MERGE (n:{label} {{id: $id}}) SET n = $props SET n.id = $id")
}

/// Upsert of a relationship with the given (already checked) type.
pub(crate) fn upsert_edge_cypher(rel: &str) -> String {
    format!("MATCH (a {{id: $from}}), (b {{id: $to}}) MERGE (a)-[r:{rel}]->(b) SET r = $props")
}

pub(crate) fn delete_node_cypher(label: &str) -> String {
    format!("MATCH (n:{label} {{id: $id}}) DETACH DELETE n")
}

pub(crate) fn delete_edge_cypher(rel: &str) -> String {
    format!("MATCH (a {{id: $from}})-[r:{rel}]->(b {{id: $to}}) DELETE r")
}

/// Removes every node and relationship. It has no values, so nothing is bound.
pub(crate) const RESET_CYPHER: &str = "MATCH (n) DETACH DELETE n";

fn bolt_value(value: &Value) -> BoltType {
    match value {
        Value::Null => BoltType::Null(BoltNull),
        Value::Bool(b) => BoltType::Boolean(BoltBoolean::new(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(i) => BoltType::Integer(BoltInteger::from(i)),
            None => BoltType::Float(BoltFloat::new(n.as_f64().unwrap_or(f64::NAN))),
        },
        Value::String(s) => BoltType::String(BoltString::from(s.as_str())),
        Value::Array(items) => BoltType::List(BoltList::from(items.iter().map(bolt_value).collect::<Vec<_>>())),
        Value::Object(map) => BoltType::Map(bolt_map(map)),
    }
}

fn bolt_map(map: &Map<String, Value>) -> BoltMap {
    BoltMap {
        value: map
            .iter()
            .map(|(key, value)| (BoltString::from(key.as_str()), bolt_value(value)))
            .collect::<HashMap<_, _>>(),
    }
}

/// The statement for one op. Every kind is checked first, so a bad kind fails before any write.
pub(crate) fn statement_for(op: &MirrorOp) -> Result<Query, String> {
    Ok(match op {
        MirrorOp::Upsert { kind, id, props } => query(&upsert_node_cypher(checked_identifier(kind)?))
            .param("id", id.as_str())
            .param("props", BoltType::Map(bolt_map(props))),
        MirrorOp::Relate { kind, from, to, props } => query(&upsert_edge_cypher(checked_identifier(kind)?))
            .param("from", from.as_str())
            .param("to", to.as_str())
            .param("props", BoltType::Map(bolt_map(props))),
        MirrorOp::Delete { kind, id } => match id.split_once(EDGE_KEY_SEPARATOR) {
            Some((from, to)) => query(&delete_edge_cypher(checked_identifier(kind)?))
                .param("from", from)
                .param("to", to),
            None => query(&delete_node_cypher(checked_identifier(kind)?)).param("id", id.as_str()),
        },
    })
}

/// Splits `scheme://[user[:password]@]host` into the URI without credentials and the decoded
/// user and password. Neo4j takes credentials as separate arguments.
fn split_credentials(url: &str) -> Result<(String, String, String), String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| "Neo4j URL must look like neo4j://host:7687".to_string())?;
    let (credentials, host) = rest.rsplit_once('@').unwrap_or(("", rest));
    let (user, password) = credentials.split_once(':').unwrap_or((credentials, ""));
    Ok((
        format!("{}://{}", scheme, host),
        percent_decode(user)?,
        percent_decode(password)?,
    ))
}

impl AsyncBackend for Neo4jMirror {
    const KIND: &'static str = "neo4j";

    async fn open(url: &str) -> Result<Self, String> {
        let (uri, user, password) = split_credentials(url)?;
        let graph = Graph::new(uri, user, password).await.map_err(|e| e.to_string())?;
        graph.run(query("RETURN 1")).await.map_err(|e| e.to_string())?;
        Ok(Neo4jMirror { graph })
    }

    async fn apply(&mut self, ops: &[MirrorOp]) -> Result<(), String> {
        let statements = ops.iter().map(statement_for).collect::<Result<Vec<_>, _>>()?;
        let mut txn = self.graph.start_txn().await.map_err(|e| e.to_string())?;
        for statement in statements {
            txn.run(statement).await.map_err(|e| e.to_string())?;
        }
        txn.commit().await.map_err(|e| e.to_string())
    }

    async fn reset(&mut self) -> Result<(), String> {
        self.graph.run(query(RESET_CYPHER)).await.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn accepts_plain_identifiers() {
        let longest = "a".repeat(64);
        for kind in ["Agent", "HOLDING_CONTEXT", "_x", "a1", longest.as_str()] {
            assert_eq!(checked_identifier(kind).unwrap(), kind);
        }
    }

    #[test]
    fn rejects_injection_and_bad_identifiers() {
        let too_long = "a".repeat(65);
        let bad = [
            "Foo) DETACH DELETE n //",
            "Foo`",
            "1Foo",
            "",
            "has space",
            "dash-name",
            "Fact:Other",
            "naïve",
            too_long.as_str(),
        ];
        for kind in bad {
            assert!(checked_identifier(kind).is_err(), "{kind:?} must be rejected");
        }
    }

    #[test]
    fn cypher_text_contains_parameters_and_no_values() {
        let upsert = upsert_node_cypher("MemoryNode");
        assert!(upsert.contains("$id") && upsert.contains("$props"), "{upsert}");
        assert!(!upsert.contains("Alpha"));

        let relate = upsert_edge_cypher("DEPENDS_ON");
        assert!(relate.contains("$from") && relate.contains("$to") && relate.contains("$props"), "{relate}");
        assert!(relate.contains("[r:DEPENDS_ON]"), "{relate}");

        let delete = delete_node_cypher("Agent");
        assert!(delete.contains("$id") && delete.contains("DETACH DELETE n"), "{delete}");

        let delete_edge = delete_edge_cypher("HOLDING_CONTEXT");
        assert!(delete_edge.contains("$from") && delete_edge.contains("$to"), "{delete_edge}");
        assert!(!delete_edge.contains("DETACH"), "{delete_edge}");

        assert_eq!(RESET_CYPHER, "MATCH (n) DETACH DELETE n");
    }

    #[test]
    fn values_are_bound_not_interpolated() {
        let hostile = "x\"}) DETACH DELETE n //";
        let mut props = Map::new();
        props.insert("title".into(), Value::String(hostile.into()));
        let op = MirrorOp::Upsert { kind: "Fact".into(), id: hostile.into(), props };
        let statement = statement_for(&op).unwrap();
        // The value sits in the parameter map, so the query text stays fixed.
        assert!(statement.has_param_key("id"));
        assert!(statement.has_param_key("props"));
    }

    #[test]
    fn statement_for_rejects_a_bad_kind_before_building_a_query() {
        let op = MirrorOp::Upsert { kind: "Foo) DETACH DELETE n //".into(), id: "1".into(), props: Map::new() };
        assert!(statement_for(&op).is_err());
        let op = MirrorOp::Relate {
            kind: "bad kind".into(),
            from: "a".into(),
            to: "b".into(),
            props: Map::new(),
        };
        assert!(statement_for(&op).is_err());
    }

    #[test]
    fn splits_credentials_from_the_uri() {
        let (uri, user, password) = split_credentials("neo4j+s://neo:p%40ss@db.example:7687").unwrap();
        assert_eq!(uri, "neo4j+s://db.example:7687");
        assert_eq!(user, "neo");
        assert_eq!(password, "p@ss");

        let (uri, user, password) = split_credentials("bolt://localhost:7687").unwrap();
        assert_eq!((uri.as_str(), user.as_str(), password.as_str()), ("bolt://localhost:7687", "", ""));
    }
}
