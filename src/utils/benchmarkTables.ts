import type {
  AcademicBenchmarkSuiteResult,
  BenchmarkScaleRow,
} from '../types/benchmark.ts';

const f = (n: number | null, digits = 1): string => (n === null ? 'n/a' : `${n.toFixed(digits)}%`);
const int = (n: number): string => n.toLocaleString('en-US');

export const tierL = (r: AcademicBenchmarkSuiteResult): BenchmarkScaleRow | undefined =>
  r.scaleTiers.find((t) => t.tier.startsWith('Tier-L'));

/** Markdown tables embedded in the README and results/benchmark.md. */
export function renderMarkdownTables(r: AcademicBenchmarkSuiteResult): string {
  const lines: string[] = [];

  lines.push('### Complete-chain accuracy (every node of the causal chain present in the context)', '');
  lines.push(
    '| Tier | Queries | Nodes | Full context | Flat Top-5 | Budget Top-K | 1-hop | Budget PPR | EngramGraph v1 | EngramGraph v2 [95% CI] | v2 vs PPR | v2 vs Top-K |',
    '| :-- | --: | --: | --: | --: | --: | --: | --: | --: | --: | :-- | :-- |'
  );
  for (const t of r.scaleTiers) {
    lines.push(
      `| ${t.tier} | ${t.queries} | ${t.nodes} | ${f(t.fullContextAnsAccPct)} | ${f(t.topKRagAnsAccPct)} | ${f(t.budgetMatchedTopKAnsAccPct)} | ${f(t.mcpKgServerAnsAccPct)} | ${f(t.hippoRagPprAnsAccPct)} | ${f(t.pureSummaryV1AnsAccPct)} | **${f(t.engramAnsAccPct)}** ${t.engramAnsCi} | ${t.mcnemarPValueVsPpr} | ${t.mcnemarPValueVsBudgetTopK} |`
    );
  }

  lines.push('', '### Active tokens per query (compact serialization, 25 tok/node)', '');
  lines.push(
    '| Tier | Full ctx (compact) | Full ctx (JSON) | v2 index | v2 mounted | v2 total | Reduction vs compact | Reduction vs JSON |',
    '| :-- | --: | --: | --: | --: | --: | --: | --: |'
  );
  for (const t of r.scaleTiers) {
    lines.push(
      `| ${t.tier} | ${int(t.fullContextCompactTokens)} | ${int(t.fullContextVerboseJsonTokens)} | ${int(t.engramSummaryTokens)} | ${int(t.engramMountedTokens)} | ${int(t.engramTotalActiveTokens)} | ${f(t.tokenReductionCompactPct)} | ${f(t.tokenReductionJsonPct)} |`
    );
  }

  lines.push('', '### Ablation (Tier-L)', '');
  lines.push(
    '| Variant | Active tokens | Routing | Intra-topic | Cross-topic | Complete-chain | McNemar vs v2 |',
    '| :-- | --: | --: | --: | --: | --: | :-- |'
  );
  for (const a of r.ablations) {
    lines.push(
      `| ${a.variant} | ${int(a.activeTokens)} | ${f(a.routingAccPct)} | ${f(a.intraHopAccPct)} | ${f(a.crossHopAccPct)} | ${f(a.overallAnsAccPct)} | ${a.mcnemarPValue} |`
    );
  }

  lines.push('', '### Token-budget sweep (Tier-L, complete-chain accuracy)', '');
  lines.push(
    '| Budget | Flat Top-K | 1-hop | PPR | EngramGraph v2 | v2 tokens used | v2 within budget |',
    '| --: | --: | --: | --: | --: | --: | :-- |'
  );
  for (const p of r.paretoSweepTierL) {
    lines.push(
      `| ${int(p.budgetTokens)} | ${f(p.flatTopKAnsAccPct)} | ${f(p.mcpKgServerAnsAccPct)} | ${f(p.hippoRagPprAnsAccPct)} | ${f(p.engramAnsAccPct)} | ${int(p.engramTokensUsed)} | ${p.engramWithinBudget ? 'yes' : 'no (index alone exceeds it)'} |`
    );
  }

  lines.push('', '### Concurrent writers (real engine, 100 logical commits each)', '');
  lines.push(
    '| Agents | Stale commits | Auto-merged | Rejected (conflict) | Rebased OK | Lost updates (OCC) | Silent overwrites (no OCC) |',
    '| --: | --: | --: | --: | --: | --: | --: |'
  );
  for (const o of r.occConcurrencyBenchmarks) {
    lines.push(
      `| ${o.concurrentAgents} | ${o.staleCommits} | ${o.autoMerged} | ${o.rejectedConflicts} | ${o.rebaseResolved} | ${o.lostUpdatesOcc} | ${o.silentOverwritesUnguarded} |`
    );
  }

  lines.push('', '### Methodology and limitations', '');
  for (const note of r.methodology.notes) lines.push(`- ${note}`);
  lines.push('');
  return lines.join('\n');
}

// ---------------------------------------------------------------------------------------------
// LaTeX
// ---------------------------------------------------------------------------------------------

const tex = (s: string): string =>
  s
    .replace(/\\/g, '\\textbackslash{}')
    .replace(/([%&#_$])/g, '\\$1')
    .replace(/</g, '$<$')
    .replace(/>/g, '$>$')
    .replace(/&amp;/g, '\\&');
const texPct = (n: number | null): string => (n === null ? 'n/a' : `$${n.toFixed(1)}\\%$`);

function table(caption: string, label: string, cols: string, header: string[], rows: string[][]): string {
  return [
    '\\begin{table}[!htbp]',
    '\\centering',
    `\\caption{${caption}}`,
    `\\label{${label}}`,
    '\\vspace{4pt}',
    '\\renewcommand{\\arraystretch}{1.25}',
    '\\resizebox{\\textwidth}{!}{%',
    `\\begin{tabular}{${cols}}`,
    '\\hline',
    header.join(' & ') + ' \\\\',
    '\\hline',
    ...rows.map((r) => r.join(' & ') + ' \\\\'),
    '\\hline',
    '\\end{tabular}%',
    '}',
    '\\end{table}',
  ].join('\n');
}

export function latexAccuracyTable(r: AcademicBenchmarkSuiteResult): string {
  return table(
    'Complete-chain accuracy $\\mathrm{Acc}_{\\mathrm{chain}}$ (every node of the gold causal chain is in the context), computed by \\texttt{server/realBenchmarkRunner.ts}. Budget-matched methods receive the same tokens as EngramGraph v2 on each query; p-values are exact McNemar tests of v2 against the named baseline.',
    'tab:accuracy',
    '|l|c|c|c|c|c|c|c|c|c|',
    ['\\textbf{Tier}', '$N$', 'Flat Top-5', 'Budget Top-$K$', '1-Hop', 'Budget PPR', 'v1', '\\textbf{v2} [95\\% CI]', '$p$ vs PPR', '$p$ vs Top-$K$'],
    r.scaleTiers.map((t) => [
      tex(t.tier),
      String(t.queries),
      texPct(t.topKRagAnsAccPct),
      texPct(t.budgetMatchedTopKAnsAccPct),
      texPct(t.mcpKgServerAnsAccPct),
      texPct(t.hippoRagPprAnsAccPct),
      texPct(t.pureSummaryV1AnsAccPct),
      `\\textbf{${texPct(t.engramAnsAccPct)}} ${tex(t.engramAnsCi)}`,
      `$${t.mcnemarPValueVsPpr.replace(' (n.s.)', '')}$`,
      `$${t.mcnemarPValueVsBudgetTopK.replace(' (n.s.)', '')}$`,
    ])
  );
}

export function latexTokenTable(r: AcademicBenchmarkSuiteResult): string {
  return table(
    'Active tokens per query. Compact serialization is 25 tokens/node, verbose JSON 88; the v2 index uses \\texttt{estimateTokens()} over summaries plus entity-anchor footers.',
    'tab:tokens',
    '|l|c|c|c|c|c|c|c|',
    ['\\textbf{Tier}', '$|V|$', 'Full (JSON)', 'Full (compact)', 'v2 index', 'v2 mounted', 'v2 total', 'Saving vs compact'],
    r.scaleTiers.map((t) => [
      tex(t.tier),
      String(t.nodes),
      int(t.fullContextVerboseJsonTokens),
      int(t.fullContextCompactTokens),
      int(t.engramSummaryTokens),
      int(t.engramMountedTokens),
      `\\textbf{${int(t.engramTotalActiveTokens)}}`,
      texPct(t.tokenReductionCompactPct),
    ])
  );
}

export function latexAblationTable(r: AcademicBenchmarkSuiteResult): string {
  return table(
    'Ablation on Tier-L, measured on the same queries. $p$: exact McNemar test against full EngramGraph v2.',
    'tab:ablation',
    '|l|c|c|c|c|c|c|',
    ['\\textbf{Variant}', 'Tokens', 'Route', 'Intra', 'Cross', '$\\mathrm{Acc}_{\\mathrm{chain}}$', '$p$'],
    r.ablations.map((a) => [
      tex(a.variant),
      int(a.activeTokens),
      texPct(a.routingAccPct),
      texPct(a.intraHopAccPct),
      texPct(a.crossHopAccPct),
      `\\textbf{${texPct(a.overallAnsAccPct)}}`,
      a.mcnemarPValue === 'ref.' ? 'ref.' : `$${a.mcnemarPValue.replace(' (n.s.)', '')}$`,
    ])
  );
}

export function latexParetoTable(r: AcademicBenchmarkSuiteResult): string {
  return table(
    'Token-budget sweep on Tier-L. EngramGraph v2 cannot go below its index cost; rows marked $^\\dagger$ exceed the budget.',
    'tab:pareto',
    '|r|c|c|c|c|c|',
    ['\\textbf{Budget}', 'Flat Top-$K$', '1-Hop', 'PPR', 'v2', 'v2 tokens'],
    r.paretoSweepTierL.map((p) => [
      int(p.budgetTokens),
      texPct(p.flatTopKAnsAccPct),
      texPct(p.mcpKgServerAnsAccPct),
      texPct(p.hippoRagPprAnsAccPct),
      texPct(p.engramAnsAccPct),
      `${int(p.engramTokensUsed)}${p.engramWithinBudget ? '' : '$^\\dagger$'}`,
    ])
  );
}

export function latexOccTable(r: AcademicBenchmarkSuiteResult): string {
  return table(
    'Concurrent writers against the real engine (100 logical commits per row). A stale commit overlapping newer changes is rejected and rebased; disjoint ones auto-merge. \\emph{Silent overwrites} counts newer writes the same schedule would clobber without the version check.',
    'tab:occ',
    '|c|c|c|c|c|c|c|',
    ['\\textbf{Agents}', 'Stale', 'Auto-merged', 'Rejected', 'Rebased OK', 'Lost (OCC)', 'Silent overwrites (no OCC)'],
    r.occConcurrencyBenchmarks.map((o) => [
      String(o.concurrentAgents),
      String(o.staleCommits),
      String(o.autoMerged),
      String(o.rejectedConflicts),
      String(o.rebaseResolved),
      String(o.lostUpdatesOcc),
      String(o.silentOverwritesUnguarded),
    ])
  );
}
