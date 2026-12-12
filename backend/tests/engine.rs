//! Engine-level checks: Cypher literal escaping, summary composition, the seeded RNG, and
//! the on-disk state file (atomic save and corrupt-file backup).

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use engramgraph::graph_algo::compose_summary;
use engramgraph::graph_store::{cypher_string, EngineOptions, GraphMemoryEngine};
use engramgraph::rng::create_rng;
use engramgraph::seed::initial_graph_state;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("engram_test_{}_{}_{}", tag, std::process::id(), nanos));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn cypher_string_escapes_quotes_backslashes_and_control_characters() {
    assert_eq!(cypher_string("plain"), "'plain'");
    assert_eq!(cypher_string("it's"), "'it\\'s'");
    assert_eq!(cypher_string("a\\b"), "'a\\\\b'");
    assert_eq!(cypher_string("l1\nl2\r\tx"), "'l1\\nl2\\r\\tx'");
    // A payload that tries to close the literal stays inside it.
    let injected = cypher_string("x'}) DETACH DELETE n //");
    assert_eq!(injected, "'x\\'}) DETACH DELETE n //'");
    // Same cases as tests/stats.test.ts (cypherString).
    assert_eq!(cypher_string("x' DETACH DELETE n //"), "'x\\' DETACH DELETE n //'");
}

#[test]
fn compose_summary_keeps_existing_text_and_trims_oldest_sentences() {
    // Ported from tests/stats.test.ts (composeSummary).
    let out = compose_summary("First sentence. Second sentence.", "Third sentence.", 1000);
    assert_eq!(out, "First sentence. Second sentence. Third sentence.");
    let long = compose_summary(&format!("{}. {}.", "A".repeat(300), "B".repeat(300)), "Latest note.", 420);
    assert!(long.ends_with("Latest note."), "got {long:?}");
    assert!(long.encode_utf16().count() <= 420, "length {}", long.len());
}

#[test]
fn rng_is_deterministic_for_a_seed() {
    let mut a = create_rng(42);
    let mut b = create_rng(42);
    let first: Vec<f64> = (0..3).map(|_| a()).collect();
    let second: Vec<f64> = (0..3).map(|_| b()).collect();
    assert_eq!(first, second);
}

#[test]
fn rng_matches_reference_sequence_from_ts_create_rng() {
    // Values produced by server/realBenchmarkRunner.ts createRng(42) under node.
    let expected = [0.6011037519201636_f64, 0.44829055899754167, 0.8524657934904099];
    let mut rng = create_rng(42);
    for want in expected {
        assert_eq!(rng(), want);
    }
}

#[test]
fn persisted_state_is_written_and_reloaded() {
    let dir = temp_dir("persist");
    {
        let engine = GraphMemoryEngine::new(EngineOptions {
            persist: Some(true),
            initial_state: None,
            data_dir: Some(dir.clone()),
        });
        assert!(engine.persists());
    }
    let state_file = dir.join("graph_memory.json");
    let text = fs::read_to_string(&state_file).expect("state file written on first load");
    let value: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    assert_eq!(value["rootGraphId"], serde_json::json!(initial_graph_state().root_graph_id));
    assert!(!dir.join("graph_memory.json.0.tmp").exists());
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn corrupt_state_file_is_backed_up_before_reinitialising() {
    let dir = temp_dir("corrupt");
    fs::write(dir.join("graph_memory.json"), "{ not json").unwrap();
    let _engine = GraphMemoryEngine::new(EngineOptions {
        persist: Some(true),
        initial_state: None,
        data_dir: Some(dir.clone()),
    });
    let backups: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("graph_memory.json.corrupt-"))
        .collect();
    assert_eq!(backups.len(), 1, "expected one corrupt backup, found {backups:?}");
    assert_eq!(fs::read_to_string(dir.join(&backups[0])).unwrap(), "{ not json");
    fs::remove_dir_all(&dir).ok();
}
