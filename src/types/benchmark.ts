/**
 * Result types for the EngramGraph benchmark suite (server/realBenchmarkRunner.ts).
 * Every number in these structures is computed by running the algorithms; none are typed in by hand.
 */

export interface BenchmarkScaleRow {
  tier: string;
  /** Number of multi-hop queries actually evaluated on this tier. */
  queries: number;
  subtopics: number;
  nodes: number;
  edges: number;
  avgMountedTopics: number;
  fullContextCompactTokens: number;
  fullContextVerboseJsonTokens: number;
  fullContextPathCovPct: number;
  fullContextAnsAccPct: number;
  fullContextAnsCi: string;
  topKRagTokens: number;
  topKRagPathCovPct: number;
  topKRagAnsAccPct: number;
  budgetMatchedTopKTokens: number;
  budgetMatchedTopKNodes: number;
  budgetMatchedTopKPathCovPct: number;
  budgetMatchedTopKAnsAccPct: number;
  mcpKgServerTokens: number;
  mcpKgServerAnsAccPct: number;
  hippoRagPprTokens: number;
  hippoRagPprPathCovPct: number;
  hippoRagPprAnsAccPct: number;
  hippoRagPprAnsCi: string;
  engramSummaryTokens: number;
  engramMountedTokens: number;
  engramTotalActiveTokens: number;
  engramTwoCallTotalTokens: number;
  tokenReductionCompactPct: number;
  tokenReductionTwoCallPct: number;
  tokenReductionJsonPct: number;
  routingAccuracyPct: number;
  pureSummaryV1RoutingPct: number;
  pureSummaryV1AnsAccPct: number;
  noBridgeAnsAccPct: number;
  unprojectedAnsAccPct: number;
  engramPathCovPct: number;
  engramAnsAccPct: number;
  engramAnsCi: string;
  ansGainVsPprPp: number;
  ansGainVsBudgetTopKPp: number;
  ansGainVsCompactFullPp: number;
  /** Exact two-sided McNemar (binomial) p-value, EngramGraph v2 vs. budget-matched PPR. */
  mcnemarPValueVsPpr: string;
  /** Exact two-sided McNemar (binomial) p-value, EngramGraph v2 vs. budget-matched flat Top-K. */
  mcnemarPValueVsBudgetTopK: string;
}

export interface AblationStudyRow {
  variant: string;
  activeTokens: number;
  routingAccPct: number;
  /** Accuracy on queries whose endpoints share a sub-topic (null when the tier has none). */
  intraHopAccPct: number | null;
  /** Accuracy on queries spanning sub-topics (null when the tier has none). */
  crossHopAccPct: number | null;
  overallAnsAccPct: number;
  /** Exact McNemar p-value of this variant vs. full EngramGraph v2 on the same queries. */
  mcnemarPValue: string;
}

/** One row of the concurrency experiment, driven through the real GraphMemoryEngine.mutateSubtopicGraph. */
export interface OccConcurrencyRow {
  concurrentAgents: number;
  /** Logical commits (each is retried after a rebase until it lands). */
  totalCommits: number;
  /** Commits whose baseVersion was stale when they reached the engine. */
  staleCommits: number;
  /** Stale commits touching disjoint nodes that the engine merged automatically. */
  autoMerged: number;
  /** Stale commits overlapping newer changes; rejected with OccConflictError. */
  rejectedConflicts: number;
  /** Rejected commits that landed after re-reading the sub-topic (rebase). */
  rebaseResolved: number;
  /** Committed writes missing from the final graph state under OCC (should be 0). */
  lostUpdatesOcc: number;
  /** Writes that would be silently overwritten by the same schedule applied without OCC. */
  silentOverwritesUnguarded: number;
}

export interface ParetoPointRow {
  budgetTokens: number;
  flatTopKAnsAccPct: number;
  hippoRagPprAnsAccPct: number;
  mcpKgServerAnsAccPct: number;
  engramAnsAccPct: number;
  /** Average active tokens EngramGraph v2 actually used at this budget (<= budgetTokens when feasible). */
  engramTokensUsed: number;
  /** Projection cap (max full nodes per mounted sub-topic) selected for this budget. */
  engramProjectionCap: number;
  /** False when even the smallest projection exceeds the budget (the sub-topic index alone is too large). */
  engramWithinBudget: boolean;
}

export interface BenchmarkMethodology {
  tokensPerNode: number;
  querySeeds: Record<string, number>;
  maxQueriesPerTier: number;
  totalQueries: number;
  notes: string[];
}

export interface AcademicBenchmarkSuiteResult {
  timestamp: string;
  doi: string;
  orcid: string;
  methodology: BenchmarkMethodology;
  scaleTiers: BenchmarkScaleRow[];
  ablations: AblationStudyRow[];
  occConcurrencyBenchmarks: OccConcurrencyRow[];
  paretoSweepTierL: ParetoPointRow[];
}
