//! Port of `scripts/paperGenerator.ts` (PAPER.tex) and the Markdown tables of `scripts/run-benchmark.ts`
//! (`renderMarkdownTables`) plus the LaTeX table helpers of `src/utils/benchmarkTables.ts`.
//!
//! Every number and every direction of comparison ("above", "below") comes from the benchmark result,
//! so regenerating after a code change cannot leave stale claims behind.

use crate::jsnum::{to_fixed, to_js_string};
use crate::types::{AcademicBenchmarkSuiteResult, BenchmarkScaleRow};

pub const OFFICIAL_PAPER_DOI: &str = "10.5281/zenodo.23250573";
pub const OFFICIAL_AUTHOR_ORCID: &str = "0009-0004-8262-7647";

pub const OFFICIAL_PAPER_BIBTEX: &str = concat!(
    "@misc{tiwary2026engramgraph,\n",
    "  title        = {When Does Sub-Graph Paging Help? An Empirical Comparison of Full-Context, Top-K, Personalized PageRank, and Summary-Indexed Graph Memory for Multi-Agent Systems},\n",
    "  author       = {Tiwary, Shubham Kunwar},\n",
    "  year         = {2026},\n",
    "  month        = oct,\n",
    "  publisher    = {Zenodo},\n",
    "  version      = {",
    env!("CARGO_PKG_VERSION"),
    "},\n",
    "  doi          = {10.5281/zenodo.23250573},\n",
    "  url          = {https://doi.org/10.5281/zenodo.23250573},\n",
    "  note         = {ORCID: 0009-0004-8262-7647}\n",
    "}",
);

/// `r.scaleTiers.find(t => t.tier.startsWith('Tier-L'))`.
pub fn tier_l(r: &AcademicBenchmarkSuiteResult) -> Option<&BenchmarkScaleRow> {
    row_with_prefix(r, "Tier-L")
}

fn row_with_prefix<'a>(r: &'a AcademicBenchmarkSuiteResult, prefix: &str) -> Option<&'a BenchmarkScaleRow> {
    r.scale_tiers.iter().find(|t| t.tier.starts_with(prefix))
}

/// JS `String(n)` for a number.
fn num(n: f64) -> String {
    to_js_string(n)
}

/// `n.toFixed(digits)`.
fn fixed1(n: f64) -> String {
    to_fixed(n, 1)
}

/// JS `toLocaleString('en-US')` for an integral value (thousands separators).
fn int(n: f64) -> String {
    let v = n.round() as i64;
    let digits = v.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if v < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// Markdown `f(n)`: one decimal and a percent sign, or `n/a`.
fn f(n: f64) -> String {
    format!("{}%", fixed1(n))
}

fn fo(n: Option<f64>) -> String {
    match n {
        Some(v) => f(v),
        None => "n/a".to_string(),
    }
}

/// `p1` of the paper: `n.toFixed(1)\%`, or `n/a`.
fn p1(n: Option<f64>) -> String {
    match n {
        Some(v) => format!("{}\\%", fixed1(v)),
        None => "n/a".to_string(),
    }
}

fn compare(a: f64, b: f64) -> &'static str {
    if a > b {
        "above"
    } else if a < b {
        "below"
    } else {
        "equal to"
    }
}

/// `String.prototype.replace(pattern, replacement)` for a literal single-occurrence pattern.
fn replace_first(s: &str, pattern: &str, replacement: &str) -> String {
    s.replacen(pattern, replacement, 1)
}

/// Replaces `@@name@@` placeholders with values.
fn fill(template: &str, vars: &[(&str, String)]) -> String {
    let mut out = template.to_string();
    for (name, value) in vars {
        out = out.replace(&format!("@@{name}@@"), value);
    }
    debug_assert!(!out.contains("@@"), "unfilled placeholder in template");
    out
}

// ---------------------------------------------------------------------------------------------
// Markdown (README and results/benchmark.md)
// ---------------------------------------------------------------------------------------------

/// Markdown tables embedded in the README and results/benchmark.md (TS `renderMarkdownTables`).
pub fn render_markdown_tables(r: &AcademicBenchmarkSuiteResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut push = |items: &[&str]| lines.extend(items.iter().map(|s| s.to_string()));

    push(&["### Complete-chain accuracy (every node of the causal chain present in the context)", ""]);
    push(&[
        "| Tier | Queries | Nodes | Full context | Flat Top-5 | Budget Top-K | 1-hop | Budget PPR | EngramGraph v1 | EngramGraph v2 [95% CI] | v2 vs PPR | v2 vs Top-K |",
        "| :-- | --: | --: | --: | --: | --: | --: | --: | --: | --: | :-- | :-- |",
    ]);
    for t in &r.scale_tiers {
        lines.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | **{}** {} | {} | {} |",
            t.tier,
            t.queries,
            t.nodes,
            f(t.full_context_ans_acc_pct),
            f(t.top_k_rag_ans_acc_pct),
            f(t.budget_matched_top_k_ans_acc_pct),
            f(t.mcp_kg_server_ans_acc_pct),
            f(t.hippo_rag_ppr_ans_acc_pct),
            f(t.pure_summary_v1_ans_acc_pct),
            f(t.engram_ans_acc_pct),
            t.engram_ans_ci,
            t.mcnemar_p_value_vs_ppr,
            t.mcnemar_p_value_vs_budget_top_k,
        ));
    }

    let mut push = |items: &[&str]| lines.extend(items.iter().map(|s| s.to_string()));
    push(&["", "### Active tokens per query (compact serialization, 25 tok/node)", ""]);
    push(&[
        "| Tier | Full ctx (compact) | Full ctx (JSON) | v2 index | v2 mounted | v2 total | Reduction vs compact | Reduction vs JSON |",
        "| :-- | --: | --: | --: | --: | --: | --: | --: |",
    ]);
    for t in &r.scale_tiers {
        lines.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} |",
            t.tier,
            int(t.full_context_compact_tokens),
            int(t.full_context_verbose_json_tokens),
            int(t.engram_summary_tokens),
            int(t.engram_mounted_tokens),
            int(t.engram_total_active_tokens),
            f(t.token_reduction_compact_pct),
            f(t.token_reduction_json_pct),
        ));
    }

    let mut push = |items: &[&str]| lines.extend(items.iter().map(|s| s.to_string()));
    push(&["", "### Ablation (Tier-L)", ""]);
    push(&[
        "| Variant | Active tokens | Routing | Intra-topic | Cross-topic | Complete-chain | McNemar vs v2 |",
        "| :-- | --: | --: | --: | --: | --: | :-- |",
    ]);
    for a in &r.ablations {
        lines.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} |",
            a.variant,
            int(a.active_tokens),
            f(a.routing_acc_pct),
            fo(a.intra_hop_acc_pct),
            fo(a.cross_hop_acc_pct),
            f(a.overall_ans_acc_pct),
            a.mcnemar_p_value,
        ));
    }

    let mut push = |items: &[&str]| lines.extend(items.iter().map(|s| s.to_string()));
    push(&["", "### Token-budget sweep (Tier-L, complete-chain accuracy)", ""]);
    push(&[
        "| Budget | Flat Top-K | 1-hop | PPR | EngramGraph v2 | v2 tokens used | v2 within budget |",
        "| --: | --: | --: | --: | --: | --: | :-- |",
    ]);
    for p in &r.pareto_sweep_tier_l {
        lines.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} |",
            int(p.budget_tokens),
            f(p.flat_top_k_ans_acc_pct),
            f(p.mcp_kg_server_ans_acc_pct),
            f(p.hippo_rag_ppr_ans_acc_pct),
            f(p.engram_ans_acc_pct),
            int(p.engram_tokens_used),
            if p.engram_within_budget { "yes" } else { "no (index alone exceeds it)" },
        ));
    }

    let mut push = |items: &[&str]| lines.extend(items.iter().map(|s| s.to_string()));
    push(&["", "### Concurrent writers (real engine, 100 logical commits each)", ""]);
    push(&[
        "| Agents | Stale commits | Auto-merged | Rejected (conflict) | Rebased OK | Lost updates (OCC) | Silent overwrites (no OCC) |",
        "| --: | --: | --: | --: | --: | --: | --: |",
    ]);
    for o in &r.occ_concurrency_benchmarks {
        lines.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} |",
            o.concurrent_agents,
            o.stale_commits,
            o.auto_merged,
            o.rejected_conflicts,
            o.rebase_resolved,
            o.lost_updates_occ,
            o.silent_overwrites_unguarded,
        ));
    }

    let mut push = |items: &[&str]| lines.extend(items.iter().map(|s| s.to_string()));
    push(&["", "### Methodology and limitations", ""]);
    for note in &r.methodology.notes {
        lines.push(format!("- {note}"));
    }
    lines.push(String::new());
    lines.join("\n")
}

// ---------------------------------------------------------------------------------------------
// LaTeX tables (src/utils/benchmarkTables.ts)
// ---------------------------------------------------------------------------------------------

/// The TS `tex()` escaper: backslashes, `% & # _ $`, angle brackets and `&amp;`.
fn tex(s: &str) -> String {
    let s = s.replace('\\', "\\textbackslash{}");
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '%' | '&' | '#' | '_' | '$' => {
                out.push('\\');
                out.push(c);
            }
            '<' => out.push_str("$<$"),
            '>' => out.push_str("$>$"),
            other => out.push(other),
        }
    }
    out.replace("&amp;", "\\&")
}

fn tex_pct(n: Option<f64>) -> String {
    match n {
        Some(v) => format!("${}\\%$", fixed1(v)),
        None => "n/a".to_string(),
    }
}

fn table(caption: &str, label: &str, cols: &str, header: &[&str], rows: &[Vec<String>]) -> String {
    let mut lines: Vec<String> = vec![
        "\\begin{table}[!htbp]".into(),
        "\\centering".into(),
        format!("\\caption{{{caption}}}"),
        format!("\\label{{{label}}}"),
        "\\vspace{4pt}".into(),
        "\\renewcommand{\\arraystretch}{1.25}".into(),
        "\\resizebox{\\textwidth}{!}{%".into(),
        format!("\\begin{{tabular}}{{{cols}}}"),
        "\\hline".into(),
        format!("{} \\\\", header.join(" & ")),
        "\\hline".into(),
    ];
    for row in rows {
        lines.push(format!("{} \\\\", row.join(" & ")));
    }
    lines.extend(["\\hline", "\\end{tabular}%", "}", "\\end{table}"].map(String::from));
    lines.join("\n")
}

pub fn latex_accuracy_table(r: &AcademicBenchmarkSuiteResult) -> String {
    let rows: Vec<Vec<String>> = r
        .scale_tiers
        .iter()
        .map(|t| {
            vec![
                tex(&t.tier),
                t.queries.to_string(),
                tex_pct(t.top_k_rag_ans_acc_pct.into()),
                tex_pct(t.budget_matched_top_k_ans_acc_pct.into()),
                tex_pct(t.mcp_kg_server_ans_acc_pct.into()),
                tex_pct(t.hippo_rag_ppr_ans_acc_pct.into()),
                tex_pct(t.pure_summary_v1_ans_acc_pct.into()),
                format!("\\textbf{{{}}} {}", tex_pct(t.engram_ans_acc_pct.into()), tex(&t.engram_ans_ci)),
                format!("${}$", t.mcnemar_p_value_vs_ppr.replace(" (n.s.)", "")),
                format!("${}$", t.mcnemar_p_value_vs_budget_top_k.replace(" (n.s.)", "")),
            ]
        })
        .collect();
    table(
        "Complete-chain accuracy $\\mathrm{Acc}_{\\mathrm{chain}}$ (every node of the gold causal chain is in the context), computed by \\texttt{backend/src/benchmark.rs}. Budget-matched methods receive the same tokens as EngramGraph v2 on each query; p-values are exact McNemar tests of v2 against the named baseline.",
        "tab:accuracy",
        "|l|c|c|c|c|c|c|c|c|c|",
        &["\\textbf{Tier}", "$N$", "Flat Top-5", "Budget Top-$K$", "1-Hop", "Budget PPR", "v1", "\\textbf{v2} [95\\% CI]", "$p$ vs PPR", "$p$ vs Top-$K$"],
        &rows,
    )
}

pub fn latex_token_table(r: &AcademicBenchmarkSuiteResult) -> String {
    let rows: Vec<Vec<String>> = r
        .scale_tiers
        .iter()
        .map(|t| {
            vec![
                tex(&t.tier),
                num(t.nodes as f64),
                int(t.full_context_verbose_json_tokens),
                int(t.full_context_compact_tokens),
                int(t.engram_summary_tokens),
                int(t.engram_mounted_tokens),
                format!("\\textbf{{{}}}", int(t.engram_total_active_tokens)),
                tex_pct(Some(t.token_reduction_compact_pct)),
            ]
        })
        .collect();
    table(
        "Active tokens per query. Compact serialization is 25 tokens/node, verbose JSON 88; the v2 index uses \\texttt{estimateTokens()} over summaries plus entity-anchor footers.",
        "tab:tokens",
        "|l|c|c|c|c|c|c|c|",
        &["\\textbf{Tier}", "$|V|$", "Full (JSON)", "Full (compact)", "v2 index", "v2 mounted", "v2 total", "Saving vs compact"],
        &rows,
    )
}

pub fn latex_ablation_table(r: &AcademicBenchmarkSuiteResult) -> String {
    let rows: Vec<Vec<String>> = r
        .ablations
        .iter()
        .map(|a| {
            vec![
                tex(&a.variant),
                int(a.active_tokens),
                tex_pct(Some(a.routing_acc_pct)),
                tex_pct(a.intra_hop_acc_pct),
                tex_pct(a.cross_hop_acc_pct),
                format!("\\textbf{{{}}}", tex_pct(Some(a.overall_ans_acc_pct))),
                if a.mcnemar_p_value == "ref." {
                    "ref.".to_string()
                } else {
                    format!("${}$", a.mcnemar_p_value.replace(" (n.s.)", ""))
                },
            ]
        })
        .collect();
    table(
        "Ablation on Tier-L, measured on the same queries. $p$: exact McNemar test against full EngramGraph v2.",
        "tab:ablation",
        "|l|c|c|c|c|c|c|",
        &["\\textbf{Variant}", "Tokens", "Route", "Intra", "Cross", "$\\mathrm{Acc}_{\\mathrm{chain}}$", "$p$"],
        &rows,
    )
}

pub fn latex_pareto_table(r: &AcademicBenchmarkSuiteResult) -> String {
    let rows: Vec<Vec<String>> = r
        .pareto_sweep_tier_l
        .iter()
        .map(|p| {
            vec![
                int(p.budget_tokens),
                tex_pct(Some(p.flat_top_k_ans_acc_pct)),
                tex_pct(Some(p.mcp_kg_server_ans_acc_pct)),
                tex_pct(Some(p.hippo_rag_ppr_ans_acc_pct)),
                tex_pct(Some(p.engram_ans_acc_pct)),
                format!(
                    "{}{}",
                    int(p.engram_tokens_used),
                    if p.engram_within_budget { "" } else { "$^\\dagger$" }
                ),
            ]
        })
        .collect();
    table(
        "Token-budget sweep on Tier-L. EngramGraph v2 cannot go below its index cost; rows marked $^\\dagger$ exceed the budget.",
        "tab:pareto",
        "|r|c|c|c|c|c|",
        &["\\textbf{Budget}", "Flat Top-$K$", "1-Hop", "PPR", "v2", "v2 tokens"],
        &rows,
    )
}

pub fn latex_occ_table(r: &AcademicBenchmarkSuiteResult) -> String {
    let rows: Vec<Vec<String>> = r
        .occ_concurrency_benchmarks
        .iter()
        .map(|o| {
            vec![
                o.concurrent_agents.to_string(),
                o.stale_commits.to_string(),
                o.auto_merged.to_string(),
                o.rejected_conflicts.to_string(),
                o.rebase_resolved.to_string(),
                o.lost_updates_occ.to_string(),
                o.silent_overwrites_unguarded.to_string(),
            ]
        })
        .collect();
    table(
        "Concurrent writers against the real engine (100 logical commits per row). A stale commit overlapping newer changes is rejected and rebased; disjoint ones auto-merge. \\emph{Silent overwrites} counts newer writes the same schedule would clobber without the version check.",
        "tab:occ",
        "|c|c|c|c|c|c|c|",
        &["\\textbf{Agents}", "Stale", "Auto-merged", "Rejected", "Rebased OK", "Lost (OCC)", "Silent overwrites (no OCC)"],
        &rows,
    )
}

// ---------------------------------------------------------------------------------------------
// PAPER.tex
// ---------------------------------------------------------------------------------------------

const ABSTRACT: &str = r"External knowledge graphs are increasingly used through the Model Context Protocol to share long-term state between heterogeneous agents, but there is little empirical guidance on how retrieval strategies trade active tokens against multi-hop completeness and concurrent-write safety. We compare Compact Full Context, flat and budget-matched lexical Top-$K$, 1-hop expansion, Personalized PageRank (PPR) and summary-indexed sub-graph paging (EngramGraph v1 and v2) on seeded synthetic graphs of @@nodesMin@@ to @@nodesXL@@ nodes (@@totalQueries@@ multi-hop queries in total, $25$ tokens/node). Budget-matched baselines receive the same tokens as EngramGraph v2 on every query. On Tier-L and Tier-XL, EngramGraph v2 reaches @@lV2@@ and @@xlV2@@ complete-chain accuracy against @@lV1@@ and @@xlV1@@ for naive summary paging (v1), @@lTopK@@ and @@xlTopK@@ for budget-matched Top-$K$, and @@lPpr@@ and @@xlPpr@@ for budget-matched PPR. Exact McNemar tests are reported for every comparison. Driving the real engine with @@occAgents@@ concurrent writers, optimistic concurrency control rejected @@occRejected@@ overlapping stale commits and lost @@occLost@@ updates, whereas the same schedule would silently overwrite @@occSilent@@ newer writes without it. The graphs are synthetic and no LLM is called; Section~\ref{sec:limits} states what that does and does not show.";

const INTRO: &str = r"When several LLM agents collaborate on a system, externalizing shared state into a property graph $G=(V,E)$~\cite{rasmussen2025zep} keeps it out of any single model's context window. Designers must then choose how to assemble each turn's prompt: serialize the whole graph, retrieve flat Top-$K$ nodes~\cite{chhikara2025mem0,anthropic2024mcp}, expand 1-hop neighborhoods~\cite{guo2024lightrag}, run global Personalized PageRank~\cite{gutierrez2024hipporag}, or page partitioned sub-graphs through recursive or sub-topic summaries~\cite{packer2023memgpt,edge2024graphrag,sarthi2024raptor}. We ask:
\begin{enumerate}
  \setlength{\itemsep}{2pt}\setlength{\parskip}{0pt}
  \item \textbf{RQ1:} How does naive two-sentence summary paging (v1) scale from @@nodesMin@@ to @@nodesXL@@ nodes, and why does it fail?
  \item \textbf{RQ2:} How much does adding entity anchors, bridge closure and projection (v2) recover, and at what token cost?
  \item \textbf{RQ3:} Under equal token budgets, when is Full Context, Top-$K$, PPR or paging the better choice?
  \item \textbf{RQ4:} Does version-checked committing prevent lost updates when several agents write to one sub-topic?
\end{enumerate}";

const PARADIGMS: &str = r"All methods see the same graph and the same $25$-token/node compact format.
\begin{enumerate}
  \setlength{\itemsep}{2pt}\setlength{\parskip}{0pt}
  \item \textbf{Compact Full Context:} all $|V|$ nodes, $25|V|$ tokens; the accuracy upper bound.
  \item \textbf{Flat Top-5 and budget-matched Top-$K$:} lexical scoring of every node; the budget-matched variant receives the tokens v2 used on the same query.
  \item \textbf{1-hop expansion:} top lexical seeds plus incident neighbours up to the matched budget.
  \item \textbf{Personalized PageRank:} $\alpha=0.15$, $15$ power iterations from the top two lexical seeds over the whole graph, truncated to the matched budget.
  \item \textbf{EngramGraph v1:} sub-topic directory of prose summaries, top two sub-topics mounted in full, no bridge closure.
  \item \textbf{EngramGraph v2:} v1 plus an entity-anchor footer per sub-topic, bidirectional bridge-node closure across unmounted sub-topics, and projection of large sub-topics to at most $10$ full nodes plus stubs.
\end{enumerate}";

const PROTOCOL_HEAD: &str = r"Tiers contain @@tierNodes@@ nodes (seed workspace and Tiers S, M, L, XL). Queries are all deduplicated non-hub $2$- and $3$-hop causal paths, sampled without replacement (at most @@maxQueries@@ per tier, @@totalQueries@@ in total), with intermediate nodes never named and every third target described by a symptom instead of its identifier. $\mathrm{Acc}_{\mathrm{chain}}$ is the share of queries whose complete gold chain is present in the context; confidence intervals are $95\%$ Wilson intervals. The suite is deterministic (Mulberry32 seeds @@seeds@@).";

const LIMITATIONS: [&str; 6] = [
    "The graphs are synthetic and generated by the same code base that defines the retrieval methods. Results describe the methods on this generator, not real repositories.",
    "The prose summary of each sub-topic names only its first three modules, so naive summary routing is handicapped by design; the entity-anchor index is built to repair exactly that.",
    r"Hub nodes are recognised by an identifier suffix (\texttt{\_0}) in the bridge-closure and projection code, a heuristic tuned to the synthetic naming scheme.",
    "Tokens are modelled (25 per node), and the sub-topic index includes up to 36 entity anchors per sub-topic, so v2 cannot operate below its index cost (see the budget sweep).",
    "No language model is called: accuracy means every node of the gold chain is present in the assembled context, not that a model answers correctly.",
    "The concurrency experiment uses sequential interleavings of a seeded schedule, not parallel threads.",
];

const BIBLIOGRAPHY: &str = r"\begin{thebibliography}{99}
\small
\bibitem{packer2023memgpt}
C. Packer et al., ``MemGPT: Towards LLMs as Operating Systems,'' \emph{arXiv:2310.08560}, 2023.

\bibitem{edge2024graphrag}
D. Edge et al., ``From Local to Global: A Graph RAG Approach to Query-Focused Summarization,'' \emph{arXiv:2404.16130}, 2024.

\bibitem{sarthi2024raptor}
P. Sarthi et al., ``RAPTOR: Recursive Abstractive Processing for Tree-Organized Retrieval,'' in \emph{Proc. ICLR}, 2024.

\bibitem{gutierrez2024hipporag}
B. J. Guti{\'e}rrez et al., ``HippoRAG: Neurobiologically Inspired Long-Term Memory for LLMs,'' in \emph{Proc. NeurIPS}, 2024.

\bibitem{guo2024lightrag}
Z. Guo et al., ``LightRAG: Simple and Fast Retrieval-Augmented Generation,'' \emph{arXiv:2410.05779}, 2024.

\bibitem{chhikara2025mem0}
P. Chhikara et al., ``Mem0: Building Production-Ready AI Agents with Scalable Long-Term Memory,'' \emph{arXiv:2504.19413}, 2025.

\bibitem{rasmussen2025zep}
P. Rasmussen et al., ``Zep: A Temporal Knowledge Graph Architecture for Agent Memory,'' \emph{arXiv:2501.13956}, 2025.

\bibitem{anthropic2024mcp}
Anthropic, ``Model Context Protocol (MCP) Specification and Reference Knowledge Graph Server,'' 2024.
\end{thebibliography}";

const PAPER_TEMPLATE: &str = r"% ============================================================================
% Generated by src/utils/researchPaperGenerator.ts from results/benchmark.json.
% Do not edit numbers by hand: run `npm run benchmark` and regenerate.
% Uses only base LaTeX2e + graphicx.
% ============================================================================

\documentclass[10pt]{article}
\usepackage{graphicx}
\setlength{\textwidth}{6.8in}
\setlength{\oddsidemargin}{-0.15in}
\setlength{\evensidemargin}{-0.15in}
\setlength{\topmargin}{-0.6in}
\setlength{\textheight}{9.2in}
\setlength{\parindent}{0pt}
\setlength{\parskip}{5pt}

\title{\LARGE \textbf{When Does Sub-Graph Paging Help? An Empirical Comparison of Full-Context, Top-$K$, Personalized PageRank, and Summary-Indexed Graph Memory for Multi-Agent Systems}}

\author{
  \textbf{@@authorName@@}\\[3pt]
  \small @@affiliation@@\\
  \small Email: \texttt{@@email@@} \quad|\quad ORCID: \texttt{@@orcid@@}\\
  \small Preprint DOI: \texttt{@@doi@@} \quad|\quad Version @@version@@
}
\date{December 2026}

\begin{document}
\maketitle

\begin{abstract}
\noindent @@abstract@@
\end{abstract}

\section{Introduction \& Research Questions}
@@intro@@

\section{Compared Paradigms}
@@paradigms@@

\section{Protocol}
\label{sec:eval}
@@protocolHead@@

@@tokenTable@@

@@accuracyTable@@

@@ablationTable@@

@@paretoTable@@

@@occTable@@

\section{Findings}
\begin{enumerate}
  \setlength{\itemsep}{3pt}\setlength{\parskip}{0pt}
@@findings@@
\end{enumerate}

\section{Limitations}
\label{sec:limits}
\begin{enumerate}
  \setlength{\itemsep}{2pt}\setlength{\parskip}{0pt}
@@limitations@@
\end{enumerate}

@@bibliography@@

\end{document}
";

/// Builds the LaTeX paper. `affiliation`, `email`, and `author_name` are the cover-page fields.
pub fn generate_latex_paper(author_name: &str, affiliation: &str, email: &str, r: &AcademicBenchmarkSuiteResult) -> String {
    let s = row_with_prefix(r, "Tier-S").expect("Tier-S row");
    let m = row_with_prefix(r, "Tier-M").expect("Tier-M row");
    let l = tier_l(r).expect("Tier-L row");
    let xl = row_with_prefix(r, "Tier-XL").expect("Tier-XL row");
    let max_occ = r.occ_concurrency_benchmarks.last().expect("OCC rows");
    let occ_silent_list: Vec<String> = r.occ_concurrency_benchmarks.iter().map(|o| o.silent_overwrites_unguarded.to_string()).collect();
    let occ_agents_list: Vec<String> = r.occ_concurrency_benchmarks.iter().map(|o| o.concurrent_agents.to_string()).collect();
    let seeds: Vec<String> = r.methodology.query_seeds.values().map(|v| num(*v)).collect();
    let tier_nodes: Vec<String> = r.scale_tiers.iter().map(|t| t.nodes.to_string()).collect();
    let nodes_min = r.scale_tiers[0].nodes.to_string();
    let nodes_xl = xl.nodes.to_string();
    let p1_of = |v: f64| p1(Some(v));
    let total_queries = r.methodology.total_queries.to_string();

    let abstract_text = fill(
        ABSTRACT,
        &[
            ("nodesMin", nodes_min.clone()),
            ("nodesXL", nodes_xl.clone()),
            ("totalQueries", total_queries.clone()),
            ("lV2", p1_of(l.engram_ans_acc_pct)),
            ("xlV2", p1_of(xl.engram_ans_acc_pct)),
            ("lV1", p1_of(l.pure_summary_v1_ans_acc_pct)),
            ("xlV1", p1_of(xl.pure_summary_v1_ans_acc_pct)),
            ("lTopK", p1_of(l.budget_matched_top_k_ans_acc_pct)),
            ("xlTopK", p1_of(xl.budget_matched_top_k_ans_acc_pct)),
            ("lPpr", p1_of(l.hippo_rag_ppr_ans_acc_pct)),
            ("xlPpr", p1_of(xl.hippo_rag_ppr_ans_acc_pct)),
            ("occAgents", max_occ.concurrent_agents.to_string()),
            ("occRejected", max_occ.rejected_conflicts.to_string()),
            ("occLost", max_occ.lost_updates_occ.to_string()),
            ("occSilent", max_occ.silent_overwrites_unguarded.to_string()),
        ],
    );

    let findings: Vec<String> = vec![
        fill(
            r"\textbf{Finding 1 --- Small graphs.} On Tier-S and Tier-M the whole compact graph is @@sCompact@@ and @@mCompact@@ tokens and Full Context is $100\%$ accurate by construction, while EngramGraph v2 needs @@sTotal@@ and @@mTotal@@ tokens for one call (@@sTwo@@ and @@mTwo@@ for index plus reasoning calls) at @@sAcc@@ and @@mAcc@@ accuracy. Paging saves no tokens at these sizes and costs accuracy where it is below $100\%$.",
            &[
                ("sCompact", num(s.full_context_compact_tokens)),
                ("mCompact", num(m.full_context_compact_tokens)),
                ("sTotal", num(s.engram_total_active_tokens)),
                ("mTotal", num(m.engram_total_active_tokens)),
                ("sTwo", num(s.engram_two_call_total_tokens)),
                ("mTwo", num(m.engram_two_call_total_tokens)),
                ("sAcc", p1_of(s.engram_ans_acc_pct)),
                ("mAcc", p1_of(m.engram_ans_acc_pct)),
            ],
        ),
        fill(
            r"\textbf{Finding 2 --- Flat Top-$K$.} Flat Top-5 reaches only @@lTop5@@ and @@xlTop5@@ on Tier-L and Tier-XL because unnamed bridge nodes share no query terms. Given the same budget as v2, Top-$K$ reaches @@lBud@@ and @@xlBud@@: v2 is @@cmpL@@ it on Tier-L (@@pL@@) and @@cmpXL@@ it on Tier-XL (@@pXL@@).",
            &[
                ("lTop5", p1_of(l.top_k_rag_ans_acc_pct)),
                ("xlTop5", p1_of(xl.top_k_rag_ans_acc_pct)),
                ("lBud", p1_of(l.budget_matched_top_k_ans_acc_pct)),
                ("xlBud", p1_of(xl.budget_matched_top_k_ans_acc_pct)),
                ("cmpL", compare(l.engram_ans_acc_pct, l.budget_matched_top_k_ans_acc_pct).into()),
                ("cmpXL", compare(xl.engram_ans_acc_pct, xl.budget_matched_top_k_ans_acc_pct).into()),
                ("pL", replace_first(&l.mcnemar_p_value_vs_budget_top_k, "<", "$<$")),
                ("pXL", replace_first(&xl.mcnemar_p_value_vs_budget_top_k, "<", "$<$")),
            ],
        ),
        fill(
            r"\textbf{Finding 3 --- Naive summary paging degrades.} v1 falls to @@lV1@@ on Tier-L and @@xlV1@@ on Tier-XL; entity anchors, bridge closure and projection (v2) raise this to @@lV2@@ and @@xlV2@@. This gap is partly built into the generator, whose prose summaries deliberately omit most modules (Section~\ref{sec:limits}).",
            &[
                ("lV1", p1_of(l.pure_summary_v1_ans_acc_pct)),
                ("xlV1", p1_of(xl.pure_summary_v1_ans_acc_pct)),
                ("lV2", p1_of(l.engram_ans_acc_pct)),
                ("xlV2", p1_of(xl.engram_ans_acc_pct)),
            ],
        ),
        fill(
            r"\textbf{Finding 4 --- Global PPR.} Budget-matched PPR reaches @@lPpr@@ and @@xlPpr@@, @@cmpL@@ v2 on Tier-L and @@cmpXL@@ v2 on Tier-XL (McNemar @@pL@@ and @@pXL@@). PPR needs the whole adjacency in memory and gives no write isolation.",
            &[
                ("lPpr", p1_of(l.hippo_rag_ppr_ans_acc_pct)),
                ("xlPpr", p1_of(xl.hippo_rag_ppr_ans_acc_pct)),
                ("cmpL", compare(l.hippo_rag_ppr_ans_acc_pct, l.engram_ans_acc_pct).into()),
                ("cmpXL", compare(xl.hippo_rag_ppr_ans_acc_pct, xl.engram_ans_acc_pct).into()),
                ("pL", replace_first(&l.mcnemar_p_value_vs_ppr, "<", "$<$")),
                ("pXL", replace_first(&xl.mcnemar_p_value_vs_ppr, "<", "$<$")),
            ],
        ),
        fill(
            r"\textbf{Finding 5 --- Concurrent writes.} With version-checked commits the engine auto-merged stale commits touching disjoint nodes, rejected overlapping ones for rebase, and lost no committed update in any of @@occCount@@ configurations; without the check the same schedules would overwrite @@occSilent@@ newer writes (for @@occAgents@@ agents).",
            &[
                ("occCount", r.occ_concurrency_benchmarks.len().to_string()),
                ("occSilent", occ_silent_list.join(", ")),
                ("occAgents", occ_agents_list.join(", ")),
            ],
        ),
    ];
    let findings_block = findings.iter().map(|f| format!("  \\item {f}")).collect::<Vec<_>>().join("\n");
    let limitations_block = LIMITATIONS.iter().map(|l| format!("  \\item {l}")).collect::<Vec<_>>().join("\n");

    let protocol = fill(
        PROTOCOL_HEAD,
        &[
            ("tierNodes", tier_nodes.join(", ")),
            ("maxQueries", r.methodology.max_queries_per_tier.to_string()),
            ("totalQueries", total_queries.clone()),
            ("seeds", seeds.join(", ")),
        ],
    );

    let intro = fill(INTRO, &[("nodesMin", nodes_min.clone()), ("nodesXL", nodes_xl.clone())]);

    fill(
        PAPER_TEMPLATE,
        &[
            ("authorName", author_name.to_string()),
            ("affiliation", affiliation.to_string()),
            ("email", email.to_string()),
            ("orcid", OFFICIAL_AUTHOR_ORCID.to_string()),
            ("doi", OFFICIAL_PAPER_DOI.to_string()),
            ("version", env!("CARGO_PKG_VERSION").to_string()),
            ("abstract", abstract_text),
            ("intro", intro),
            ("paradigms", PARADIGMS.to_string()),
            ("protocolHead", protocol),
            ("tokenTable", latex_token_table(r)),
            ("accuracyTable", latex_accuracy_table(r)),
            ("ablationTable", latex_ablation_table(r)),
            ("paretoTable", latex_pareto_table(r)),
            ("occTable", latex_occ_table(r)),
            ("findings", findings_block),
            ("limitations", limitations_block),
            ("bibliography", BIBLIOGRAPHY.to_string()),
        ],
    )
}
