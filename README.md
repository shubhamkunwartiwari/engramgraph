# EngramGraph: Comparative Evaluation of Full-Context, Top-K, Personalized PageRank, and Summary-Indexed Sub-Graph Paging

[![DOI](https://zenodo.org/badge/DOI/10.5281/zenodo.23250573.svg)](https://doi.org/10.5281/zenodo.23250573)
[![License: MIT](https://img.shields.io/badge/License-MIT-emerald.svg)](https://opensource.org/licenses/MIT)
[![Version](https://img.shields.io/badge/version-4.2.0-indigo.svg)](./CHANGELOG.md)

**Paper Title:** *When Does Sub-Graph Paging Help? An Empirical Comparison of Full-Context, Top-K, Personalized PageRank, and Summary-Indexed Graph Memory for Multi-Agent Systems*

**Author:** Shubham Kunwar Tiwary (Department of Artificial Intelligence and Data Science) · ORCID: [`0009-0004-8262-7647`](https://orcid.org/0009-0004-8262-7647)

---

## Overview

This repository contains the reference implementation of EngramGraph (a sub-topic-partitioned graph memory with write leases and optimistic concurrency control), a deterministic benchmark suite (`backend/src/benchmark.rs`), and an interactive workspace. The benchmark compares six ways of assembling context for multi-hop causal questions over a software-engineering memory graph, under one token model (25 tokens per node in compact serialization):

Full context, flat Top-5, budget-matched Top-K, budget-matched 1-hop expansion, budget-matched Personalized PageRank (HippoRAG-style), and EngramGraph v1/v2 (summary-indexed sub-graph paging).

Every number below is produced by running the code (`npm run benchmark`) and is stored in [`results/benchmark.json`](./results/benchmark.json). Nothing in the tables is typed by hand.

### What the results show

1. **Small graphs: send everything.** Up to 144 nodes the whole graph costs 500 to 3,600 compact tokens, full context is always 100% accurate, and paging saves little (0% at 20 nodes, 21.8% at 48 nodes) or costs accuracy.
2. **Summary-only routing (v1) degrades with scale.** Complete-chain accuracy falls from 70.0% (48 nodes) to 33.3% (800 nodes), because 2-sentence summaries drop leaf entities and cross-topic bridge nodes.
3. **Anchors + bridge closure + projection (v2) recover most of it** (86.7% at 800 nodes, 90.0% at 384) while cutting active tokens by 69.9% (384 nodes) to 76.0% (800 nodes) versus compact full context, and by about 91% to 93% versus verbose JSON.
4. **v2 is not better than simple equal-budget baselines at read-only retrieval.** At the same token budget, Personalized PageRank reaches 98.3% to 100% and 1-hop expansion 78.3% to 100%. v2 beats budget-matched Top-K significantly only at 48 nodes (p=0.0156); at 144, 384 and 800 nodes the difference is not significant. v2's index alone (2,145 tokens at 384 nodes) also exceeds small token budgets, where it loses badly.
5. **The reason to choose v2 is write safety, not read accuracy.** Partitioned sub-topics support leases and optimistic concurrency control. In the concurrency experiment (real engine, 100 logical commits per configuration) OCC lost 0 updates with 2 to 16 concurrent writers, whereas the same schedule without a version check would silently overwrite 5 (2 agents) to 97 (16 agents) other agents' changes.

### Limitations (please read before citing)

- Graphs are **synthetic**, produced by the generator in `backend/src/benchmark.rs`. Results characterise the methods on this generator, not real codebases.
- The prose summary of each sub-topic is built to name only its first three modules, and entity anchors are built to cover every node. v1's failure and v2's recovery are therefore partly a property of that design.
- Retrieval scoring is lexical; no LLM is called. Accuracy means every node of the gold causal chain is present in the assembled context, not that a model answered correctly.
- Retrieval code skips hub nodes by an id convention (`*_0`) that matches the synthetic generator.
- Tokens are modelled (25 per compact node, 88 for verbose JSON); index tokens use the engine's `estimateTokens()`.
- Small tiers have few queries (the 20-node workspace has only 6 distinct paths), so their confidence intervals are wide.

---

## Benchmark results (generated)

<!-- BENCHMARK:START -->

### Complete-chain accuracy (every node of the causal chain present in the context)

| Tier | Queries | Nodes | Full context | Flat Top-5 | Budget Top-K | 1-hop | Budget PPR | EngramGraph v1 | EngramGraph v2 [95% CI] | v2 vs PPR | v2 vs Top-K |
| :-- | --: | --: | --: | --: | --: | --: | --: | --: | --: | :-- | :-- |
| Seed Workspace | 6 | 20 | 100.0% | 16.7% | 100.0% | 100.0% | 100.0% | 16.7% | **100.0%** [61.0, 100.0] | p=1.00 (n.s.) | p=1.00 (n.s.) |
| Tier-S (48 Nodes) | 60 | 48 | 100.0% | 15.0% | 88.3% | 100.0% | 100.0% | 70.0% | **100.0%** [94.0, 100.0] | p=1.00 (n.s.) | p=0.0156 |
| Tier-M (144 Nodes) | 60 | 144 | 100.0% | 3.3% | 88.3% | 93.3% | 100.0% | 66.7% | **91.7%** [81.9, 96.4] | p=0.06 (n.s.) | p=0.77 (n.s.) |
| Tier-L (384 Nodes) | 60 | 384 | 100.0% | 0.0% | 93.3% | 91.7% | 100.0% | 53.3% | **90.0%** [79.9, 95.3] | p=0.0313 | p=0.75 (n.s.) |
| Tier-XL (800 Nodes) | 60 | 800 | 100.0% | 0.0% | 88.3% | 78.3% | 98.3% | 33.3% | **86.7%** [75.8, 93.1] | p=0.0156 | p=1.00 (n.s.) |

### Active tokens per query (compact serialization, 25 tok/node)

| Tier | Full ctx (compact) | Full ctx (JSON) | v2 index | v2 mounted | v2 total | Reduction vs compact | Reduction vs JSON |
| :-- | --: | --: | --: | --: | --: | --: | --: |
| Seed Workspace | 500 | 1,760 | 501 | 246 | 747 | 0.0% | 57.6% |
| Tier-S (48 Nodes) | 1,200 | 4,224 | 411 | 527 | 938 | 21.8% | 77.8% |
| Tier-M (144 Nodes) | 3,600 | 12,672 | 940 | 662 | 1,602 | 55.5% | 87.4% |
| Tier-L (384 Nodes) | 9,600 | 33,792 | 2,145 | 740 | 2,885 | 69.9% | 91.5% |
| Tier-XL (800 Nodes) | 20,000 | 70,400 | 4,001 | 791 | 4,792 | 76.0% | 93.2% |

### Ablation (Tier-L)

| Variant | Active tokens | Routing | Intra-topic | Cross-topic | Complete-chain | McNemar vs v2 |
| :-- | --: | --: | --: | --: | --: | :-- |
| EngramGraph v2 (Entity Anchors + 2-Hop Bridge Closure + Projection) | 2,885 | 86.7% | 100.0% | 80.6% | 90.0% | ref. |
| w/o Subgraph Projection (mount every node of each mounted sub-topic) | 3,113 | 86.7% | 100.0% | 80.6% | 90.0% | p=1.00 (n.s.) |
| w/o 2-Hop Bridge-Node Closure (anchors ON, bridge search OFF) | 2,717 | 86.7% | 96.6% | 58.1% | 76.7% | p=0.0078 |
| EngramGraph v1 (prose summary only: no anchors, no bridge closure, no projection) | 1,777 | 56.7% | 79.3% | 29.0% | 53.3% | p<0.0001 |
| Summary index only (nothing mounted) | 2,145 | 86.7% | 0.0% | 0.0% | 0.0% | p<0.0001 |

### Token-budget sweep (Tier-L, complete-chain accuracy)

| Budget | Flat Top-K | 1-hop | PPR | EngramGraph v2 | v2 tokens used | v2 within budget |
| --: | --: | --: | --: | --: | --: | :-- |
| 500 | 23.3% | 91.7% | 93.3% | 10.0% | 2,619 | no (index alone exceeds it) |
| 1,500 | 73.3% | 91.7% | 100.0% | 10.0% | 2,619 | no (index alone exceeds it) |
| 2,886 | 93.3% | 91.7% | 100.0% | 90.0% | 2,885 | yes |
| 4,000 | 93.3% | 91.7% | 100.0% | 90.0% | 3,113 | yes |

### Concurrent writers (real engine, 100 logical commits each)

| Agents | Stale commits | Auto-merged | Rejected (conflict) | Rebased OK | Lost updates (OCC) | Silent overwrites (no OCC) |
| --: | --: | --: | --: | --: | --: | --: |
| 2 | 50 | 45 | 5 | 5 | 0 | 5 |
| 4 | 75 | 61 | 14 | 14 | 0 | 16 |
| 8 | 87 | 64 | 23 | 23 | 0 | 37 |
| 16 | 93 | 51 | 42 | 42 | 0 | 97 |

### Methodology and limitations

- Graphs are synthetic and generated by this module; results characterise the methods on this generator, not on real codebases.
- The prose summary of each sub-topic names only its first three modules (modelled summary compression loss); entity anchors cover every node.
- Tokens are modelled at 25 per full node (88 for verbose JSON); index tokens use the engine's estimateTokens().
- All budget-matched baselines get exactly the tokens EngramGraph v2 used on the same query (index + mounted nodes).
- Queries are sampled without replacement from all deduplicated non-hub 2-hop and 3-hop paths (at most 60 per tier).
- McNemar p-values are exact two-sided binomial tests on discordant query pairs.
- The concurrency experiment drives the real GraphMemoryEngine.mutateSubtopicGraph with baseVersion; silent overwrites are what the same schedule would clobber without the version check.
- No LLM is called; accuracy means every node of the gold causal chain is present in the assembled context.

<!-- BENCHMARK:END -->

---

## Reproducing the benchmarks

```bash
npm ci                 # exact dependency versions from package-lock.json
npm run benchmark      # re-runs everything, rewrites results/, PAPER.tex and the tables above
npm test               # Rust tests (cargo test) and the skeleton test
npm run lint           # TypeScript check (frontend) and cargo check
npm run build          # production frontend build
```

The benchmark is seeded and has no I/O or network access, so repeated runs are byte-identical. `GET /api/benchmark` serves the same result from the running server, and `POST /api/benchmark/run` recomputes it and appends a non-reproducible row for the current live workspace.

## Running the app

```bash
cp .env.example .env     # set GEMINI_API_KEY to enable the real LLM agents
cargo run --bin engramgraph-server   # Rust API on http://localhost:3000
npm run dev              # UI on http://localhost:5173, proxies /api to :3000

npm run build && npm start   # production: one process serves the built UI and the API on $PORT
```

| Variable | Purpose |
| :-- | :-- |
| `GEMINI_API_KEY` | Enables LLM-backed agents. Without it runs are marked `simulated`. |
| `GEMINI_MODEL` | Model id for agents (default set in `backend/src/agent.rs`). |
| `ENGRAM_API_TOKEN` | Bearer token required for every state-changing `/api` request. **Required in production**; without it (and without `ENGRAM_ALLOW_UNAUTHENTICATED=true`) mutations return 503. |
| `ENGRAM_CORS_ORIGINS` | Comma-separated origins allowed cross-origin. Same-origin only by default. |
| `ENGRAM_DATA_DIR` | Where workspace state is persisted (default `./data`, git-ignored; `/tmp` on Vercel, which is **not durable**). |
| `DATABASE_URL` | Optional database that mirrors the graph. The scheme picks the database: SQL (`postgres://`, `mysql://`, `mariadb://`, `sqlite://`), document (`mongodb://`, `mongodb+srv://`), graph (`neo4j://`, `neo4j+s://`, `bolt://`, `bolt+s://`) or key-value (`redis://`, `rediss://`). It is the only durable store on serverless hosts such as Vercel. |

### Concurrency control

`POST /api/graph/mutate` (and the MCP `engram_commit_memory` tool) accept `baseVersion`, the sub-topic version the agent read. If newer versions exist and changed the same nodes or the summary, the server answers `409` with `conflictingKeys` and writes nothing, so the agent can re-read and rebase. Disjoint changes are auto-merged. Without `baseVersion` the commit is applied unchecked (last write wins). Leases are advisory.

## Citation

See [`CITATION.cff`](./CITATION.cff) or cite directly:

```bibtex
@article{tiwary2026engramgraph,
  title   = {When Does Sub-Graph Paging Help? An Empirical Comparison of Full-Context, Top-K, Personalized PageRank, and Summary-Indexed Graph Memory for Multi-Agent Systems},
  author  = {Tiwary, Shubham Kunwar},
  year    = {2026},
  version = {4.2.0},
  doi     = {10.5281/zenodo.23250573},
  url     = {https://doi.org/10.5281/zenodo.23250573}
}
```
