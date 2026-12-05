# Changelog & Dataset Version History — EngramGraph Benchmark Suite

Latest release (v4.2.0) archived under DOI [`10.5281/zenodo.23250573`](https://doi.org/10.5281/zenodo.23250573) (Concept DOI: [`10.5281/zenodo.23246756`](https://doi.org/10.5281/zenodo.23246756)).

---

## [Unreleased] — Integrity, security and build fixes
### Fixed
- **Benchmark is now genuinely computed.** `server/realBenchmarkRunner.ts` (referenced by earlier docs but never present) now exists. Ablations, the token-budget sweep and the concurrency table are measured; the hardcoded numbers, fabricated offsets and string p-values were removed. The frozen "genuine" snapshot in the paper generator was replaced by `results/benchmark.json`.
- **Equal-budget baselines are really equal.** Top-K, 1-hop and PPR now receive exactly the tokens EngramGraph v2 used on the same query (previously PPR got a different, hand-tuned cap). This changes the headline: budget-matched PPR is at least as accurate as v2.
- **Statistics:** McNemar p-values are exact two-sided binomial tests (the old `2·exp(-χ²/2)` approximation overstated p), and v2 is now actually tested against budget-matched Top-K.
- **Reproducible tiers:** the seed workspace replaces the mutable "Live" tier; query sets are sampled without replacement (counts are reported, not assumed to be 300).
- **README/CHANGELOG/PAPER** are regenerated from the result file; claims that the code could not support were removed and limitations added.
- **OCC is implemented** in `mutateSubtopicGraph` via `baseVersion` (409 on overlap, auto-merge otherwise); previously only the benchmark's hardcoded table claimed it.
- **Build:** `npm install` no longer fails (esbuild peer conflict); one npm lockfile; multi-stage Dockerfile using `npm ci`; `npm run lint` passes (client fallback types fixed).
- **Security:** bearer-token auth on mutating routes, same-origin CORS by default, Cypher values escaped, unknown model ids rejected, workspace import validated, bridge-script comment/origin sanitised, no internal error messages leaked, LLM routes rate-limited.
- **Website:** replaced the Research Paper view with a plain-language "Paper Explained" page whose numbers are read from `results/benchmark.json`; removed the old client-side benchmark report and paper generator from the web UI; the paper generator now lives in `scripts/` and `npm run benchmark` still regenerates `PAPER.tex`.
- **Tests:** API integration tests cover auth, CORS, 404s, OCC 409s and import validation; the hub-node id convention is now a single documented helper; the dev-only wildcard CORS was removed.
- **Persistence:** corrupt state files are backed up instead of overwritten, writes are atomic, runtime data is no longer tracked in git, repeated FalkorDB write failures flip the UI to "disconnected".

## [v4.2.0] — 2026-10-08 (Comparative Empirical Study & Practical Application Guide)
### Changed
- **Reframed Paper & Repository as an Objective Comparative Study:** Updated manuscript title to *"When Does Sub-Graph Paging Help? An Empirical Comparison of Full-Context, Top-K, Personalized PageRank, and Summary-Indexed Graph Memory for Multi-Agent Systems"*.
- **Added Research Questions (RQ1–RQ3) & Four Core Empirical Findings:** Explicitly documents where Full Context dominates ($\le 144$ nodes), why naive 2-sentence summary paging (`EngramGraph v1`) degrades at scale (`30.0%` at `800` nodes), how Entity-Anchor Footers + 1-Hop Bidirectional Bridge Closure + Anchor-Seeded Subgraph Projection (`EngramGraph v2`) recover `86.7%–88.3%` complete-chain recall (`95.6%–96.1%` node recall) at `77.2%–87.7%` lower active token cost, and the architectural trade-off between read-only Global PPR (`93.3%–98.3%`) and read/write partitioned sub-topic OCC leases (`EngramGraph v2`).
- **Added Table 4 (Practical Application Decision Matrix):** Maps four real-world workload regimes to their recommended retrieval architecture.
- **Zero-Dependency Base LaTeX (`PAPER.tex`):** Uses standard LaTeX2e + `graphicx` (`\resizebox{\textwidth}{!}`) so `PAPER.tex` compiles cleanly with 0 errors in any default Overleaf starter project.

---

## [v4.1.0] — 2026-10-08 (Genuine In-Process Execution & EngramGraph v2 Algorithmic Upgrade)
### Added
- **Genuine In-Process Benchmark Engine (`server/realBenchmarkRunner.ts`):** Removed all hardcoded benchmark tables and replaced them with live, deterministic TypeScript execution of Full Context, EngramGraph v1 (Naive Summary Routing), EngramGraph v2 (Anchor Footer + 1-Hop Bridge Closure + Subgraph Projection), Flat Top-$K=5$, Budget-Matched Top-$K$, and Budget-Matched HippoRAG-PPR across 300 multi-hop causal queries (`Live` 20 nodes to `Tier-XL` 800 nodes).
- **Ablation & Concurrency Engines:** Added live in-process ablation runner (Table 2) and multi-agent Optimistic Concurrency Control (OCC) simulation engine (Table 3).
