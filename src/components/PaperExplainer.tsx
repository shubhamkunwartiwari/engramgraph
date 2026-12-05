import { useMemo, useState } from 'react';
import results from '../../results/benchmark.json';
import type { AcademicBenchmarkSuiteResult, BenchmarkScaleRow } from '../types/benchmark.ts';
import { OFFICIAL_PAPER_DOI } from '../utils/paperMeta.ts';

const data = results as unknown as AcademicBenchmarkSuiteResult;
const REPO = 'https://github.com/shubhamkunwartiwari/engramgraph';

const METHODS = [
  { name: 'Full context', body: 'Send the entire graph to the agent. Simple and always complete, but the cost grows with the graph.' },
  { name: 'Top-5 retrieval', body: 'Fetch the five most similar nodes. Cheap, but it misses the links of a multi-step cause-and-effect chain.' },
  { name: 'Budget-matched Top-K', body: 'Same idea, but allowed exactly as many tokens as EngramGraph used for that question.' },
  { name: 'Personalized PageRank', body: 'Walk the graph outward from the question (HippoRAG-style), again with the same token budget.' },
  { name: 'EngramGraph v1', body: 'Give the agent a two-sentence summary of each sub-topic and let it open the ones it needs.' },
  { name: 'EngramGraph v2', body: 'Summaries plus an entity-anchor index, bridge nodes between topics and a trimmed view of the opened topics.' },
];

type Bar = { label: string; accuracy: number; tokens: number | null; highlight?: boolean };

/** v1's token cost is only measured in the ablation table, which covers the 384-node tier. */
function v1Tokens(t: BenchmarkScaleRow): number | null {
  const row = data.ablations.find((a) => a.variant.startsWith('EngramGraph v1'));
  return row && t.nodes === 384 ? row.activeTokens : null;
}

function barsFor(t: BenchmarkScaleRow): Bar[] {
  return [
    { label: 'Full context', accuracy: t.fullContextAnsAccPct, tokens: t.fullContextCompactTokens },
    { label: 'Top-5 retrieval', accuracy: t.topKRagAnsAccPct, tokens: t.topKRagTokens },
    { label: 'Budget-matched Top-K', accuracy: t.budgetMatchedTopKAnsAccPct, tokens: t.budgetMatchedTopKTokens },
    { label: 'Personalized PageRank', accuracy: t.hippoRagPprAnsAccPct, tokens: t.hippoRagPprTokens },
    { label: 'EngramGraph v1', accuracy: t.pureSummaryV1AnsAccPct, tokens: v1Tokens(t) },
    { label: 'EngramGraph v2', accuracy: t.engramAnsAccPct, tokens: t.engramTotalActiveTokens, highlight: true },
  ];
}

const pct = (n: number) => `${Number.isInteger(n) ? n : n.toFixed(1)}%`;
const tok = (n: number) => n.toLocaleString('en-US');

export default function PaperExplainer() {
  const tiers = data.scaleTiers;
  const [tierIdx, setTierIdx] = useState(Math.min(3, tiers.length - 1));
  const tier = tiers[tierIdx];
  const bars = useMemo(() => barsFor(tier), [tier]);
  const small = tiers.find((t) => t.nodes === 48) ?? tiers[1];
  const large = tiers[tiers.length - 1];
  const occ = data.occConcurrencyBenchmarks[data.occConcurrencyBenchmarks.length - 1];

  return (
    <article className="space-y-6 max-w-5xl mx-auto">
      <header className="rounded-3xl theme-surface p-7 sm:p-9 space-y-3">
        <div className="text-xs font-semibold text-emerald-500">The Paper, Explained</div>
        <h1 className="text-2xl sm:text-3xl font-bold">
          When does paging a graph memory actually help an AI agent?
        </h1>
        <p className="text-sm theme-text-secondary leading-relaxed max-w-3xl">
          This page explains, in plain language, the study behind EngramGraph:
          <em> “When Does Sub-Graph Paging Help? An Empirical Comparison of Full-Context, Top-K, Personalized PageRank, and Summary-Indexed Graph Memory for Multi-Agent Systems.”</em>{' '}
          Every number below is read from <code className="font-mono text-xs">results/benchmark.json</code>, which{' '}
          <code className="font-mono text-xs">npm run benchmark</code> regenerates, so this page cannot drift from the code.
        </p>
        <div className="flex flex-wrap gap-2 pt-1 text-xs font-semibold">
          <a className="rounded-2xl theme-elevated px-4 py-2 hover:border-emerald-500/60" href={`https://doi.org/${OFFICIAL_PAPER_DOI}`} target="_blank" rel="noreferrer">Read the preprint (DOI {OFFICIAL_PAPER_DOI}) ↗</a>
          <a className="rounded-2xl theme-elevated px-4 py-2 hover:border-emerald-500/60" href={`${REPO}/blob/main/PAPER.tex`} target="_blank" rel="noreferrer">LaTeX source ↗</a>
          <a className="rounded-2xl theme-elevated px-4 py-2 hover:border-emerald-500/60" href={REPO} target="_blank" rel="noreferrer">Code & benchmark ↗</a>
        </div>
      </header>

      <section className="rounded-3xl theme-surface p-6 sm:p-7 space-y-3">
        <h2 className="text-lg font-bold">The question</h2>
        <p className="text-sm theme-text-secondary leading-relaxed">
          Several AI agents share one memory graph of facts, decisions and incidents. When an agent has to answer a
          question that needs a whole chain of linked facts, there are two options: hand it the whole graph, or load only the
          part it needs. Loading less is cheaper, but it only works if the right pieces are loaded. The study measures, on graphs
          from {tiers[0].nodes} to {large.nodes} nodes, when each approach works.
        </p>
        <p className="text-xs theme-text-muted">
          “Accuracy” here means the assembled context contains every node of the correct cause-and-effect chain. No language model is run.
        </p>
      </section>

      <section className="rounded-3xl theme-surface p-6 sm:p-7 space-y-4">
        <h2 className="text-lg font-bold">Six ways to build the agent’s context</h2>
        <div className="grid sm:grid-cols-2 lg:grid-cols-3 gap-3">
          {METHODS.map((m) => (
            <div key={m.name} className={`rounded-2xl theme-elevated p-4 space-y-1 ${m.name === 'EngramGraph v2' ? 'ring-1 ring-emerald-500/50' : ''}`}>
              <div className="text-sm font-bold">{m.name}</div>
              <p className="text-xs theme-text-secondary leading-relaxed">{m.body}</p>
            </div>
          ))}
        </div>
      </section>

      <section className="rounded-3xl theme-surface p-6 sm:p-7 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h2 className="text-lg font-bold">See it by graph size</h2>
          <div role="tablist" aria-label="Graph size" className="flex flex-wrap gap-1.5">
            {tiers.map((t, i) => (
              <button
                key={t.tier}
                type="button"
                role="tab"
                aria-selected={i === tierIdx}
                onClick={() => setTierIdx(i)}
                className={`rounded-full px-3 py-1.5 text-xs font-semibold transition-colors ${
                  i === tierIdx ? 'bg-emerald-500 text-white' : 'theme-elevated hover:opacity-80'
                }`}
              >
                {t.nodes} nodes
              </button>
            ))}
          </div>
        </div>
        <p className="text-xs theme-text-muted">
          {tier.tier}: {tier.queries} questions, {tok(tier.fullContextCompactTokens)} tokens for the whole graph.
        </p>
        <ul className="space-y-2">
          {bars.map((b) => (
            <li key={b.label} className="grid grid-cols-12 items-center gap-2 text-xs">
              <span className={`col-span-12 sm:col-span-3 font-semibold ${b.highlight ? 'text-emerald-500' : ''}`}>{b.label}</span>
              <div className="col-span-9 sm:col-span-6 h-3 rounded-full theme-elevated overflow-hidden" aria-hidden="true">
                <div className={`h-full rounded-full ${b.highlight ? 'bg-emerald-500' : 'bg-slate-400/70'}`} style={{ width: `${Math.max(1, b.accuracy)}%` }} />
              </div>
              <span className="col-span-3 sm:col-span-3 font-mono text-right sm:text-left">
                {pct(b.accuracy)} <span className="theme-text-muted">· {b.tokens === null ? 'tokens n/a' : `${tok(b.tokens)} tok`}</span>
              </span>
            </li>
          ))}
        </ul>
        <p className="text-xs theme-text-muted">Bar length is accuracy (chain fully recovered). Token counts are what the agent has to read (v1’s are measured only for the 384-node graph).</p>
      </section>

      <section className="rounded-3xl theme-surface p-6 sm:p-7 space-y-3">
        <h2 className="text-lg font-bold">What the study found</h2>
        <ol className="list-decimal pl-5 space-y-2 text-sm theme-text-secondary leading-relaxed">
          <li><strong>Small graphs: just send everything.</strong> Full context is always 100% accurate, and at {small.nodes} nodes paging only saves {pct(small.tokenReductionCompactPct)} of the tokens.</li>
          <li><strong>Summaries alone break down as graphs grow.</strong> The simple summary approach (v1) falls from {pct(small.pureSummaryV1AnsAccPct)} at {small.nodes} nodes to {pct(large.pureSummaryV1AnsAccPct)} at {large.nodes}, because two-sentence summaries drop the details that link topics together.</li>
          <li><strong>The anchor index and bridge nodes win most of it back.</strong> v2 reaches {pct(large.engramAnsAccPct)} at {large.nodes} nodes while reading {pct(large.tokenReductionCompactPct)} fewer tokens than the whole graph.</li>
          <li><strong>It is not the most accurate reader.</strong> Given the same token budget, PageRank reaches {pct(large.hippoRagPprAnsAccPct)} at {large.nodes} nodes, and v2 beats budget-matched Top-K significantly only at {small.nodes} nodes ({small.mcnemarPValueVsBudgetTopK}). On read-only questions, v2 is not better than these simpler baselines.</li>
        </ol>
      </section>

      <section className="rounded-3xl theme-surface p-6 sm:p-7 space-y-3">
        <h2 className="text-lg font-bold">So why use it? Safe writes.</h2>
        <p className="text-sm theme-text-secondary leading-relaxed">
          Splitting memory into sub-topics lets many agents edit at once. In the concurrency test, {occ.concurrentAgents} agents made {occ.totalCommits} commits against the real engine.
          {' '}{occ.staleCommits} of them were based on an outdated version; the engine merged {occ.autoMerged} automatically and sent {occ.rejectedConflicts} back to be redone, so{' '}
          <strong>{occ.lostUpdatesOcc} updates were lost</strong>. Without the version check, the same schedule would have silently overwritten {occ.silentOverwritesUnguarded} other changes.
        </p>
      </section>

      <section className="rounded-3xl theme-surface p-6 sm:p-7 space-y-3">
        <h2 className="text-lg font-bold">Read it with care</h2>
        <ul className="list-disc pl-5 space-y-1.5 text-xs sm:text-sm theme-text-secondary leading-relaxed">
          {data.methodology.notes.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      </section>
    </article>
  );
}
