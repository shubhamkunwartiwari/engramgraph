//! Port of `scripts/run-benchmark.ts`. Regenerates results/benchmark.json, results/benchmark.md, PAPER.tex and
//! the README tables between `<!-- BENCHMARK:START -->` and `<!-- BENCHMARK:END -->`.
//!
//!   cargo run --release --bin benchmark

use std::fs;
use std::path::{Path, PathBuf};

use engramgraph::benchmark::{run_academic_benchmark_suite, suite_json, to_suite_result};
use engramgraph::paper::{generate_latex_paper, render_markdown_tables, OFFICIAL_AUTHOR_ORCID, OFFICIAL_PAPER_DOI};

const AUTHOR_NAME: &str = "Shubham Kunwar Tiwary";
const AFFILIATION: &str = "Department of Artificial Intelligence and Data Science";
const EMAIL: &str = "shubhamkunwartiwari@gmail.com";
const README_START: &str = "<!-- BENCHMARK:START -->";
const README_END: &str = "<!-- BENCHMARK:END -->";

fn main() {
    if let Err(err) = run() {
        eprintln!("benchmark failed: {err}");
        std::process::exit(1);
    }
}

/// The repository root: the directory of the root `Cargo.toml` (`CARGO_MANIFEST_DIR`).
fn repo_root() -> Result<PathBuf, String> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .map_err(|e| format!("repository root: {e}"))
}

fn write(path: &Path, contents: &str) -> Result<(), String> {
    fs::write(path, contents).map_err(|e| format!("writing {}: {e}", path.display()))
}

fn run() -> Result<(), String> {
    let root = repo_root()?;
    let out_dir = root.join("results");
    fs::create_dir_all(&out_dir).map_err(|e| format!("creating results/: {e}"))?;

    let core = run_academic_benchmark_suite(None)?;
    let total_queries = core.methodology.total_queries;
    let result = to_suite_result(core, OFFICIAL_PAPER_DOI, OFFICIAL_AUTHOR_ORCID);

    write(&out_dir.join("benchmark.json"), &(suite_json(&result) + "\n"))?;
    write(&out_dir.join("benchmark.md"), &render_markdown_tables(&result))?;

    // The paper and README tables are regenerated from the same result object.
    write(
        &root.join("PAPER.tex"),
        &generate_latex_paper(AUTHOR_NAME, AFFILIATION, EMAIL, &result),
    )?;

    let readme_path = root.join("README.md");
    let readme = fs::read_to_string(&readme_path).map_err(|e| format!("reading README.md: {e}"))?;
    if let (Some(start), Some(end)) = (readme.find(README_START), readme.find(README_END)) {
        let head = &readme[..start + README_START.len()];
        let tail = &readme[end..];
        let updated = format!("{head}\n\n{}\n{tail}", render_markdown_tables(&result));
        write(&readme_path, &updated)?;
    }

    println!("Wrote results/, PAPER.tex and README tables ({total_queries} queries).");
    Ok(())
}
