//! Port of the benchmark-specific assertions in tests/benchmark.test.ts and tests/stats.test.ts
//! (McNemar, Wilson interval, seeded RNG determinism, suite determinism and the OCC loss check).

use std::path::Path;

use engramgraph::benchmark::{
    create_rng, mcnemar_exact_p_value, run_academic_benchmark_suite, suite_json, to_suite_result, wilson_ci,
};
use engramgraph::paper::{OFFICIAL_AUTHOR_ORCID, OFFICIAL_PAPER_DOI};

#[test]
fn exact_mcnemar_matches_known_binomial_values() {
    assert_eq!(mcnemar_exact_p_value(0, 0), 1.0);
    assert_eq!(mcnemar_exact_p_value(5, 5), 1.0);
    // b=20, c=4: two-sided exact binomial on n=24 is ~0.0015
    let p = mcnemar_exact_p_value(20, 4);
    assert!(p > 0.001 && p < 0.003, "unexpected p={p}");
    // symmetric
    assert_eq!(mcnemar_exact_p_value(4, 20), p);
}

#[test]
fn wilson_interval_brackets_the_point_estimate() {
    let ci = wilson_ci(50, 50);
    // /^\[9\d\.\d, 100\.0\]$/
    assert!(ci.starts_with("[9"), "{ci}");
    assert!(ci.ends_with(", 100.0]"), "{ci}");
    let lo = &ci[1..ci.find(',').unwrap()];
    assert_eq!(lo.len(), 4, "{ci}");
    assert_eq!(wilson_ci(0, 0), "[0.0, 0.0]");
}

#[test]
fn seeded_rng_is_deterministic() {
    let mut a = create_rng(42);
    let mut b = create_rng(42);
    let first: Vec<f64> = (0..3).map(|_| a()).collect();
    let second: Vec<f64> = (0..3).map(|_| b()).collect();
    assert_eq!(first, second);
}

#[test]
fn benchmark_is_deterministic_and_matches_results_json() {
    let a = run_academic_benchmark_suite(None).expect("suite runs");
    let b = run_academic_benchmark_suite(None).expect("suite runs");
    assert_eq!(a, b);

    // results/benchmark.json minus the metadata fields the TS runner writes separately.
    let results = Path::new(env!("CARGO_MANIFEST_DIR")).join("results/benchmark.json");
    let text = std::fs::read_to_string(&results).expect("results/benchmark.json exists");
    let mut stored: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
    let full = to_suite_result(a.clone(), OFFICIAL_PAPER_DOI, OFFICIAL_AUTHOR_ORCID);
    let mut fresh: serde_json::Value = serde_json::from_str(&suite_json(&full)).expect("valid JSON");
    for value in [&mut stored, &mut fresh] {
        let obj = value.as_object_mut().expect("object");
        for key in ["timestamp", "doi", "orcid"] {
            obj.remove(key);
        }
    }
    assert_eq!(fresh, stored);

    // The full file the bin writes is byte-identical to the committed one.
    let rendered = format!("{}\n", suite_json(&full));
    assert_eq!(rendered, text);
}

#[test]
fn occ_loses_no_updates_in_the_concurrency_experiment() {
    let r = run_academic_benchmark_suite(None).expect("suite runs");
    assert!(!r.occ_concurrency_benchmarks.is_empty());
    for row in &r.occ_concurrency_benchmarks {
        assert_eq!(row.lost_updates_occ, 0, "agents={}", row.concurrent_agents);
    }
}
