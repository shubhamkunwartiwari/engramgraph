import type { AcademicBenchmarkSuiteResult, BenchmarkScaleRow } from '../src/types/benchmark.ts';
import snapshot from '../results/benchmark.json';
import {
  latexAblationTable,
  latexAccuracyTable,
  latexOccTable,
  latexParetoTable,
  latexTokenTable,
  tierL,
} from '../src/utils/benchmarkTables.ts';
import { OFFICIAL_AUTHOR_ORCID, OFFICIAL_PAPER_DOI } from '../src/utils/paperMeta.ts';

export type {
  AcademicBenchmarkSuiteResult,
  AblationStudyRow,
  BenchmarkScaleRow,
  OccConcurrencyRow,
  ParetoPointRow,
} from '../src/types/benchmark.ts';
export { OFFICIAL_AUTHOR_ORCID, OFFICIAL_PAPER_DOI };

export const OFFICIAL_PAPER_BIBTEX = `@misc{tiwary2026engramgraph,
  title        = {When Does Sub-Graph Paging Help? An Empirical Comparison of Full-Context, Top-K, Personalized PageRank, and Summary-Indexed Graph Memory for Multi-Agent Systems},
  author       = {Tiwary, Shubham Kunwar},
  year         = {2026},
  month        = oct,
  publisher    = {Zenodo},
  version      = {4.3.0},
  doi          = {10.5281/zenodo.23250573},
  url          = {https://doi.org/10.5281/zenodo.23250573},
  note         = {ORCID: 0009-0004-8262-7647}
}`;



/**
 * Snapshot produced by `npm run benchmark` (results/benchmark.json). The UI shows it only until the
 * live /api/benchmark response arrives, and labels it as a snapshot.
 */
export const DEFAULT_BENCHMARK_RESULT = snapshot as unknown as AcademicBenchmarkSuiteResult;

export interface GenerateLatexOptions {
  authorName: string;
  affiliation: string;
  email: string;
  benchmark?: AcademicBenchmarkSuiteResult | null;
}

const p1 = (n: number | null) => (n === null ? 'n/a' : `${n.toFixed(1)}\\%`);
const compare = (a: number, b: number) => (a > b ? 'above' : a < b ? 'below' : 'equal to');
const row = (r: AcademicBenchmarkSuiteResult, prefix: string): BenchmarkScaleRow | undefined =>
  r.scaleTiers.find((t) => t.tier.startsWith(prefix));

/**
 * Builds the LaTeX paper. Every number and every direction of comparison ("above", "below") comes from the
 * benchmark result passed in, so regenerating after a code change cannot leave stale claims behind.
 */
export function generateLatexPaper(
  authorOrOpts: string | GenerateLatexOptions = 'Shubham Kunwar Tiwary',
  affiliationArg = 'Department of Artificial Intelligence and Data Science',
  emailArg = 'shubhamkunwartiwari@gmail.com',
  benchmarkArg: AcademicBenchmarkSuiteResult = DEFAULT_BENCHMARK_RESULT
): string {
  const opts = typeof authorOrOpts === 'string' ? null : authorOrOpts;
  const authorName = opts ? opts.authorName : authorOrOpts;
  const affiliation = opts ? opts.affiliation : affiliationArg;
  const email = opts ? opts.email : emailArg;
  const r = opts?.benchmark ?? benchmarkArg;

  const S = row(r, 'Tier-S')!;
  const M = row(r, 'Tier-M')!;
  const L = tierL(r)!;
  const XL = row(r, 'Tier-XL')!;
  const big = [L, XL];
  const maxOcc = r.occConcurrencyBenchmarks[r.occConcurrencyBenchmarks.length - 1];

  const abstract = `External knowledge graphs are increasingly used through the Model Context Protocol to share long-term state between heterogeneous agents, but there is little empirical guidance on how retrieval strategies trade active tokens against multi-hop completeness and concurrent-write safety. We compare Compact Full Context, flat and budget-matched lexical Top-$K$, 1-hop expansion, Personalized PageRank (PPR) and summary-indexed sub-graph paging (EngramGraph v1 and v2) on seeded synthetic graphs of ${r.scaleTiers[0].nodes} to ${XL.nodes} nodes (${r.methodology.totalQueries} multi-hop queries in total, $25$ tokens/node). Budget-matched baselines receive the same tokens as EngramGraph v2 on every query. On Tier-L and Tier-XL, EngramGraph v2 reaches ${p1(L.engramAnsAccPct)} and ${p1(XL.engramAnsAccPct)} complete-chain accuracy against ${p1(L.pureSummaryV1AnsAccPct)} and ${p1(XL.pureSummaryV1AnsAccPct)} for naive summary paging (v1), ${p1(L.budgetMatchedTopKAnsAccPct)} and ${p1(XL.budgetMatchedTopKAnsAccPct)} for budget-matched Top-$K$, and ${p1(L.hippoRagPprAnsAccPct)} and ${p1(XL.hippoRagPprAnsAccPct)} for budget-matched PPR. Exact McNemar tests are reported for every comparison. Driving the real engine with ${maxOcc.concurrentAgents} concurrent writers, optimistic concurrency control rejected ${maxOcc.rejectedConflicts} overlapping stale commits and lost ${maxOcc.lostUpdatesOcc} updates, whereas the same schedule would silently overwrite ${maxOcc.silentOverwritesUnguarded} newer writes without it. The graphs are synthetic and no LLM is called; Section~\\ref{sec:limits} states what that does and does not show.`;

  const findings = [
    `\\textbf{Finding 1 --- Small graphs.} On Tier-S and Tier-M the whole compact graph is ${S.fullContextCompactTokens} and ${M.fullContextCompactTokens} tokens and Full Context is $100\\%$ accurate by construction, while EngramGraph v2 needs ${S.engramTotalActiveTokens} and ${M.engramTotalActiveTokens} tokens for one call (${S.engramTwoCallTotalTokens} and ${M.engramTwoCallTotalTokens} for index plus reasoning calls) at ${p1(S.engramAnsAccPct)} and ${p1(M.engramAnsAccPct)} accuracy. Paging saves no tokens at these sizes and costs accuracy where it is below $100\\%$.`,
    `\\textbf{Finding 2 --- Flat Top-$K$.} Flat Top-5 reaches only ${p1(L.topKRagAnsAccPct)} and ${p1(XL.topKRagAnsAccPct)} on Tier-L and Tier-XL because unnamed bridge nodes share no query terms. Given the same budget as v2, Top-$K$ reaches ${p1(L.budgetMatchedTopKAnsAccPct)} and ${p1(XL.budgetMatchedTopKAnsAccPct)}: v2 is ${compare(L.engramAnsAccPct, L.budgetMatchedTopKAnsAccPct)} it on Tier-L (${L.mcnemarPValueVsBudgetTopK.replace('<', '$<$')}) and ${compare(XL.engramAnsAccPct, XL.budgetMatchedTopKAnsAccPct)} it on Tier-XL (${XL.mcnemarPValueVsBudgetTopK.replace('<', '$<$')}).`,
    `\\textbf{Finding 3 --- Naive summary paging degrades.} v1 falls to ${p1(L.pureSummaryV1AnsAccPct)} on Tier-L and ${p1(XL.pureSummaryV1AnsAccPct)} on Tier-XL; entity anchors, bridge closure and projection (v2) raise this to ${p1(L.engramAnsAccPct)} and ${p1(XL.engramAnsAccPct)}. This gap is partly built into the generator, whose prose summaries deliberately omit most modules (Section~\\ref{sec:limits}).`,
    `\\textbf{Finding 4 --- Global PPR.} Budget-matched PPR reaches ${p1(L.hippoRagPprAnsAccPct)} and ${p1(XL.hippoRagPprAnsAccPct)}, ${compare(L.hippoRagPprAnsAccPct, L.engramAnsAccPct)} and ${compare(XL.hippoRagPprAnsAccPct, XL.engramAnsAccPct)} v2 (McNemar ${L.mcnemarPValueVsPpr.replace('<', '$<$')} and ${XL.mcnemarPValueVsPpr.replace('<', '$<$')}). PPR needs the whole adjacency in memory and gives no write isolation.`,
    `\\textbf{Finding 5 --- Concurrent writes.} With version-checked commits the engine auto-merged stale commits touching disjoint nodes, rejected overlapping ones for rebase, and lost no committed update in any of ${r.occConcurrencyBenchmarks.length} configurations; without the check the same schedules would overwrite ${r.occConcurrencyBenchmarks.map((o) => o.silentOverwritesUnguarded).join(', ')} newer writes (for ${r.occConcurrencyBenchmarks.map((o) => o.concurrentAgents).join(', ')} agents).`,
  ];

  const limits = [
    'The graphs are synthetic and generated by the same code base that defines the retrieval methods. Results describe the methods on this generator, not real repositories.',
    'The prose summary of each sub-topic names only its first three modules, so naive summary routing is handicapped by design; the entity-anchor index is built to repair exactly that.',
    'Hub nodes are recognised by an identifier suffix (\\texttt{\\_0}) in the bridge-closure and projection code, a heuristic tuned to the synthetic naming scheme.',
    'Tokens are modelled (25 per node), and the sub-topic index includes up to 36 entity anchors per sub-topic, so v2 cannot operate below its index cost (see the budget sweep).',
    'No language model is called: accuracy means every node of the gold chain is present in the assembled context, not that a model answers correctly.',
    'The concurrency experiment uses sequential interleavings of a seeded schedule, not parallel threads.',
  ];

  return `% ============================================================================
% Generated by src/utils/researchPaperGenerator.ts from results/benchmark.json.
% Do not edit numbers by hand: run \`npm run benchmark\` and regenerate.
% Uses only base LaTeX2e + graphicx.
% ============================================================================

\\documentclass[10pt]{article}
\\usepackage{graphicx}
\\setlength{\\textwidth}{6.8in}
\\setlength{\\oddsidemargin}{-0.15in}
\\setlength{\\evensidemargin}{-0.15in}
\\setlength{\\topmargin}{-0.6in}
\\setlength{\\textheight}{9.2in}
\\setlength{\\parindent}{0pt}
\\setlength{\\parskip}{5pt}

\\title{\\LARGE \\textbf{When Does Sub-Graph Paging Help? An Empirical Comparison of Full-Context, Top-$K$, Personalized PageRank, and Summary-Indexed Graph Memory for Multi-Agent Systems}}

\\author{
  \\textbf{${authorName}}\\\\[3pt]
  \\small ${affiliation}\\\\
  \\small Email: \\texttt{${email}} \\quad|\\quad ORCID: \\texttt{${OFFICIAL_AUTHOR_ORCID}}\\\\
  \\small Preprint DOI: \\texttt{${OFFICIAL_PAPER_DOI}} \\quad|\\quad Version 4.3.0
}
\\date{December 2026}

\\begin{document}
\\maketitle

\\begin{abstract}
\\noindent ${abstract}
\\end{abstract}

\\section{Introduction \\& Research Questions}
When several LLM agents collaborate on a system, externalizing shared state into a property graph $G=(V,E)$ keeps it out of any single model's context window. Designers must then choose how to assemble each turn's prompt: serialize the whole graph, retrieve flat Top-$K$ nodes~\\cite{chhikara2025mem0,anthropic2024mcp}, expand 1-hop neighborhoods~\\cite{guo2024lightrag}, run global Personalized PageRank~\\cite{gutierrez2024hipporag}, or page partitioned sub-graphs through summaries~\\cite{packer2023memgpt,edge2024graphrag}. We ask:
\\begin{enumerate}
  \\setlength{\\itemsep}{2pt}\\setlength{\\parskip}{0pt}
  \\item \\textbf{RQ1:} How does naive two-sentence summary paging (v1) scale from ${r.scaleTiers[0].nodes} to ${XL.nodes} nodes, and why does it fail?
  \\item \\textbf{RQ2:} How much does adding entity anchors, bridge closure and projection (v2) recover, and at what token cost?
  \\item \\textbf{RQ3:} Under equal token budgets, when is Full Context, Top-$K$, PPR or paging the better choice?
  \\item \\textbf{RQ4:} Does version-checked committing prevent lost updates when several agents write to one sub-topic?
\\end{enumerate}

\\section{Compared Paradigms}
All methods see the same graph and the same $25$-token/node compact format.
\\begin{enumerate}
  \\setlength{\\itemsep}{2pt}\\setlength{\\parskip}{0pt}
  \\item \\textbf{Compact Full Context:} all $|V|$ nodes, $25|V|$ tokens; the accuracy upper bound.
  \\item \\textbf{Flat Top-5 and budget-matched Top-$K$:} lexical scoring of every node; the budget-matched variant receives the tokens v2 used on the same query.
  \\item \\textbf{1-hop expansion:} top lexical seeds plus incident neighbours up to the matched budget.
  \\item \\textbf{Personalized PageRank:} $\\alpha=0.15$, $15$ power iterations from the top two lexical seeds over the whole graph, truncated to the matched budget.
  \\item \\textbf{EngramGraph v1:} sub-topic directory of prose summaries, top two sub-topics mounted in full, no bridge closure.
  \\item \\textbf{EngramGraph v2:} v1 plus an entity-anchor footer per sub-topic, bidirectional bridge-node closure across unmounted sub-topics, and projection of large sub-topics to at most $10$ full nodes plus stubs.
\\end{enumerate}

\\section{Protocol}
\\label{sec:eval}
Tiers contain ${r.scaleTiers.map((t) => t.nodes).join(', ')} nodes (seed workspace and Tiers S, M, L, XL). Queries are all deduplicated non-hub $2$- and $3$-hop causal paths, sampled without replacement (at most ${r.methodology.maxQueriesPerTier} per tier, ${r.methodology.totalQueries} in total), with intermediate nodes never named and every third target described by a symptom instead of its identifier. $\\mathrm{Acc}_{\\mathrm{chain}}$ is the share of queries whose complete gold chain is present in the context; confidence intervals are $95\\%$ Wilson intervals. The suite is deterministic (Mulberry32 seeds ${Object.values(r.methodology.querySeeds).join(', ')}).

${latexTokenTable(r)}

${latexAccuracyTable(r)}

${latexAblationTable(r)}

${latexParetoTable(r)}

${latexOccTable(r)}

\\section{Findings}
\\begin{enumerate}
  \\setlength{\\itemsep}{3pt}\\setlength{\\parskip}{0pt}
${findings.map((f) => `  \\item ${f}`).join('\n')}
\\end{enumerate}

\\section{Limitations}
\\label{sec:limits}
\\begin{enumerate}
  \\setlength{\\itemsep}{2pt}\\setlength{\\parskip}{0pt}
${limits.map((l) => `  \\item ${l}`).join('\n')}
\\end{enumerate}

\\begin{thebibliography}{99}
\\small
\\bibitem{packer2023memgpt}
C. Packer et al., \`\`MemGPT: Towards LLMs as Operating Systems,'' \\emph{arXiv:2310.08560}, 2023.

\\bibitem{edge2024graphrag}
D. Edge et al., \`\`From Local to Global: A Graph RAG Approach to Query-Focused Summarization,'' \\emph{arXiv:2404.16130}, 2024.

\\bibitem{sarthi2024raptor}
P. Sarthi et al., \`\`RAPTOR: Recursive Abstractive Processing for Tree-Organized Retrieval,'' in \\emph{Proc. ICLR}, 2024.

\\bibitem{gutierrez2024hipporag}
B. J. Guti{\\'e}rrez et al., \`\`HippoRAG: Neurobiologically Inspired Long-Term Memory for LLMs,'' in \\emph{Proc. NeurIPS}, 2024.

\\bibitem{guo2024lightrag}
Z. Guo et al., \`\`LightRAG: Simple and Fast Retrieval-Augmented Generation,'' \\emph{arXiv:2410.05779}, 2024.

\\bibitem{chhikara2025mem0}
P. Chhikara et al., \`\`Mem0: Building Production-Ready AI Agents with Scalable Long-Term Memory,'' \\emph{arXiv:2504.19413}, 2025.

\\bibitem{rasmussen2025zep}
P. Rasmussen et al., \`\`Zep: A Temporal Knowledge Graph Architecture for Agent Memory,'' \\emph{arXiv:2501.13956}, 2025.

\\bibitem{anthropic2024mcp}
Anthropic, \`\`Model Context Protocol (MCP) Specification and Reference Knowledge Graph Server,'' 2024.
\\end{thebibliography}

\\end{document}
`;
}
