import type { AcademicBenchmarkSuiteResult } from '../types/benchmark.ts';

interface Props {
  data: AcademicBenchmarkSuiteResult;
  /** True while only the committed snapshot (results/benchmark.json) is shown. */
  isSnapshot: boolean;
}

const pct = (n: number | null) => (n === null ? 'n/a' : `${n}%`);

function Table({
  title,
  head,
  rows,
}: {
  title: string;
  head: string[];
  rows: Array<Array<string | number>>;
}) {
  return (
    <div className="space-y-2 pt-2">
      <div className="text-xs font-bold text-emerald-500">{title}</div>
      <div className="overflow-x-auto">
        <table className="w-full text-left border-collapse text-xs">
          <thead>
            <tr className="border-b border-slate-500/20 theme-text-muted">
              {head.map((h) => (
                <th key={h} className="py-2.5 px-2">
                  {h}
                </th>
              ))}
            </tr>
          </thead>
          <tbody className="divide-y divide-slate-500/10 font-mono">
            {rows.map((r, i) => (
              <tr key={i}>
                {r.map((c, j) => (
                  <td key={j} className={`py-2.5 px-2 ${j === 0 ? 'font-sans font-semibold' : 'theme-text-secondary'}`}>
                    {c}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}

/** Renders the benchmark tables straight from the result object; no number on this page is typed in by hand. */
export default function BenchmarkReport({ data, isSnapshot }: Props) {
  return (
    <div className="rounded-3xl theme-surface p-6 space-y-6">
      <div className="space-y-2">
        <h2 className="text-base font-bold">Empirical results</h2>
        <p className="text-xs sm:text-sm theme-text-secondary leading-relaxed">
          {data.methodology.totalQueries} multi-hop queries over seeded synthetic graphs, {data.methodology.tokensPerNode}{' '}
          tokens per node. Budget-matched baselines get the same tokens as EngramGraph v2 on each query; p-values are
          exact McNemar tests.
        </p>
        <p
          className={`text-xs font-semibold ${isSnapshot ? 'text-amber-500' : 'text-emerald-500'}`}
          role="status"
        >
          {isSnapshot
            ? 'Showing the committed snapshot (results/benchmark.json); waiting for the live benchmark…'
            : 'Computed live by the server just now.'}
        </p>
      </div>

      <Table
        title="Table 1 — Complete-chain accuracy"
        head={['Tier', 'N', 'Full ctx', 'Flat Top-5', 'Budget Top-K', '1-hop', 'Budget PPR', 'v1', 'v2 [95% CI]', 'p vs PPR', 'p vs Top-K']}
        rows={data.scaleTiers.map((t) => [
          t.tier,
          t.queries,
          pct(t.fullContextAnsAccPct),
          pct(t.topKRagAnsAccPct),
          pct(t.budgetMatchedTopKAnsAccPct),
          pct(t.mcpKgServerAnsAccPct),
          pct(t.hippoRagPprAnsAccPct),
          pct(t.pureSummaryV1AnsAccPct),
          `${t.engramAnsAccPct}% ${t.engramAnsCi}`,
          t.mcnemarPValueVsPpr,
          t.mcnemarPValueVsBudgetTopK,
        ])}
      />

      <Table
        title="Table 2 — Active tokens per query"
        head={['Tier', 'Nodes', 'Full (compact)', 'Full (JSON)', 'v2 index', 'v2 mounted', 'v2 total', 'Saving vs compact']}
        rows={data.scaleTiers.map((t) => [
          t.tier,
          t.nodes,
          t.fullContextCompactTokens.toLocaleString(),
          t.fullContextVerboseJsonTokens.toLocaleString(),
          t.engramSummaryTokens.toLocaleString(),
          t.engramMountedTokens.toLocaleString(),
          t.engramTotalActiveTokens.toLocaleString(),
          `${t.tokenReductionCompactPct}%`,
        ])}
      />

      <Table
        title="Table 3 — Ablation on Tier-L"
        head={['Variant', 'Tokens', 'Route', 'Intra', 'Cross', 'Acc_chain', 'p vs v2']}
        rows={data.ablations.map((a) => [
          a.variant,
          a.activeTokens.toLocaleString(),
          pct(a.routingAccPct),
          pct(a.intraHopAccPct),
          pct(a.crossHopAccPct),
          pct(a.overallAnsAccPct),
          a.mcnemarPValue,
        ])}
      />

      <Table
        title="Table 4 — Token-budget sweep on Tier-L"
        head={['Budget', 'Flat Top-K', '1-hop', 'PPR', 'v2', 'v2 tokens used']}
        rows={data.paretoSweepTierL.map((p) => [
          p.budgetTokens.toLocaleString(),
          pct(p.flatTopKAnsAccPct),
          pct(p.mcpKgServerAnsAccPct),
          pct(p.hippoRagPprAnsAccPct),
          pct(p.engramAnsAccPct),
          `${p.engramTokensUsed.toLocaleString()}${p.engramWithinBudget ? '' : ' (over budget)'}`,
        ])}
      />

      <Table
        title="Table 5 — Concurrent writers (real engine, 100 logical commits each)"
        head={['Agents', 'Stale', 'Auto-merged', 'Rejected', 'Rebased OK', 'Lost (OCC)', 'Silent overwrites (no OCC)']}
        rows={data.occConcurrencyBenchmarks.map((o) => [
          o.concurrentAgents,
          o.staleCommits,
          o.autoMerged,
          o.rejectedConflicts,
          o.rebaseResolved,
          o.lostUpdatesOcc,
          o.silentOverwritesUnguarded,
        ])}
      />

      <div className="space-y-1.5 pt-2 border-t border-slate-500/15">
        <h3 className="text-sm font-bold">Methodology and limitations</h3>
        <ul className="list-disc pl-5 space-y-1 text-xs theme-text-secondary leading-relaxed">
          {data.methodology.notes.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      </div>
    </div>
  );
}
