import React, { useState } from 'react';
import {
  AgentProfile,
  GraphMemoryState,
  SubTopic,
} from '../types/memory.ts';
import {
  extractKeywords,
  generateSemanticVector,
  hybridRouteSubtopic,
} from '../utils/vectorUtils.ts';
import { Hash, Sparkles, Plus, RefreshCw } from 'lucide-react';

interface KeywordsVectorsViewProps {
  state: GraphMemoryState;
  selectedAgentId: string;
  activeAgent?: AgentProfile;
  onCheckoutSubtopic: (agentId: string, subtopicId: string, reason?: string) => Promise<void>;
  onReleaseSubtopic: (agentId: string, subtopicId: string, reason?: string) => Promise<void>;
  onUpdateKeywords: (subtopicId: string, keywords: string[]) => Promise<void>;
  onOpenNewSubtopic: () => void;
}

export const KeywordsVectorsView: React.FC<KeywordsVectorsViewProps> = ({
  state,
  selectedAgentId,
  activeAgent,
  onCheckoutSubtopic,
  onReleaseSubtopic,
  onUpdateKeywords,
  onOpenNewSubtopic,
}) => {
  const [vectorQuery, setVectorQuery] = useState(
    'Envoy circuit breaker 150ms timeout and gRPC routing mesh'
  );
  const [activeEditingSubtopicId, setActiveEditingSubtopicId] = useState<string | null>(null);
  const [newKeywordInput, setNewKeywordInput] = useState('');

  const queryKeywords = extractKeywords(vectorQuery);
  const queryVector = generateSemanticVector(vectorQuery);

  const subtopicEmbeddings = (state.subtopics || []).map((sub: SubTopic) => {
    const keywords =
      sub.keywords && sub.keywords.length > 0
        ? sub.keywords
        : extractKeywords(`${sub.name} ${sub.domain} ${sub.summary}`);
    const vector =
      sub.vector && sub.vector.length > 0
        ? sub.vector
        : generateSemanticVector(keywords);
    return { subtopic: sub, keywords, vector };
  });

  const ranked = subtopicEmbeddings
    .map(({ subtopic: sub, keywords, vector }) => {
      const analysis = hybridRouteSubtopic(vectorQuery, keywords, vector);
      return {
        subtopic: sub,
        keywords,
        vector,
        ...analysis,
      };
    })
    .sort((a, b) => b.hybridScore - a.hybridScore);

  const totalKeywords = subtopicEmbeddings.reduce(
    (acc, item) => acc + item.keywords.length,
    0
  );

  return (
    <div className="space-y-6 max-w-6xl mx-auto">
      {/* Header Hero */}
      <div className="rounded-3xl theme-surface p-7 sm:p-9 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2.5 text-xs font-semibold text-emerald-500">
            <span className="flex items-center gap-1.5 px-3 py-1 rounded-full bg-emerald-500/10 border border-emerald-500/25">
              <Hash className="w-3.5 h-3.5" />
              Keywords & Vectors Index
            </span>
            <span className="opacity-40">•</span>
            <span className="font-mono">16-Dimensional Hypercube</span>
            <span className="opacity-40">•</span>
            <span>Zero Summary Compression Loss</span>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onOpenNewSubtopic}
              className="bubble-emerald inline-flex items-center gap-1.5 px-4 py-2 text-xs font-semibold"
            >
              <Plus className="w-3.5 h-3.5" />
              New Partition
            </button>
          </div>
        </div>

        <div className="space-y-2">
          <h1 className="text-2xl sm:text-3xl font-bold tracking-tight">
            Sub-Topic Keyword & Dense Vector Index
          </h1>
          <p className="text-xs sm:text-sm theme-text-secondary leading-relaxed max-w-4xl">
            Instead of relying on lossy prose summaries that compress away vital service IDs, port numbers, and metric thresholds, EngramGraph indexes each sub-topic with explicit high-signal keywords and 16-dimensional dense semantic vectors. Autonomous agents match exact query tokens and compute real-time vector cosine similarity for deterministic context checkout.
          </p>
        </div>

        {/* Key Metrics Stats */}
        <div className="grid grid-cols-2 sm:grid-cols-4 gap-3 pt-2">
          <div className="rounded-2xl theme-elevated p-3.5">
            <div className="text-xs theme-text-muted">Indexed Subtopics</div>
            <div className="text-lg font-bold text-emerald-500 mt-0.5">
              {state.subtopics?.length || 0} Partitions
            </div>
          </div>
          <div className="rounded-2xl theme-elevated p-3.5">
            <div className="text-xs theme-text-muted">Total Keywords</div>
            <div className="text-lg font-bold text-sky-400 mt-0.5">
              {totalKeywords} Terms
            </div>
          </div>
          <div className="rounded-2xl theme-elevated p-3.5">
            <div className="text-xs theme-text-muted">Vector Embedding</div>
            <div className="text-lg font-bold text-amber-400 mt-0.5">
              16-D Unit Normalized
            </div>
          </div>
          <div className="rounded-2xl theme-elevated p-3.5">
            <div className="text-xs theme-text-muted">Index Token Cost</div>
            <div className="text-lg font-bold text-purple-400 mt-0.5">
              ~12 tok / Subtopic
            </div>
          </div>
        </div>
      </div>

      {/* SECTION 1: LIVE QUERY & VECTOR COSINE ROUTER TESTER */}
      <div className="rounded-3xl theme-surface p-6 sm:p-8 space-y-6">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-500/15 pb-4">
          <div>
            <h2 className="text-base font-bold flex items-center gap-2">
              <Sparkles className="w-4 h-4 text-emerald-500" />
              Live Query Router & Cosine Similarity Simulator
            </h2>
            <p className="text-xs theme-text-secondary mt-0.5">
              Enter any agent task prompt to see live keyword tokenization, query vector projection, and cosine similarity rankings across all sub-topics.
            </p>
          </div>
        </div>

        {/* Query Input + Quick Example Buttons */}
        <div className="space-y-3">
          <div className="flex flex-col sm:flex-row gap-2">
            <input
              type="text"
              value={vectorQuery}
              onChange={(e) => setVectorQuery(e.target.value)}
              placeholder="Type agent query e.g., Envoy circuit breaker 150ms timeout or Ed25519 JWT verification..."
              className="flex-1 rounded-2xl theme-elevated px-4 py-3 text-xs font-mono focus:outline-none focus:ring-2 focus:ring-emerald-500/50"
            />
            <button
              type="button"
              onClick={() => setVectorQuery('Envoy circuit breaker 150ms timeout and gRPC routing mesh')}
              className="bubble-btn px-4 py-2 text-xs font-semibold whitespace-nowrap"
            >
              Reset
            </button>
          </div>

          {/* Preset quick test chips */}
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span className="theme-text-muted text-[11px] font-semibold">Test Queries:</span>
            {[
              'Envoy circuit breaker 150ms timeout',
              'Zero-Trust Ed25519 mTLS authentication',
              'INC-409 connection pool failover runbook',
              'Graph paging and OCC lease concurrency',
              'Tenant SLA quotas and cost budget ceilings',
            ].map((preset) => (
              <button
                key={preset}
                type="button"
                onClick={() => setVectorQuery(preset)}
                className={`px-3 py-1 rounded-xl text-[11px] font-medium transition-all ${
                  vectorQuery === preset
                    ? 'bg-emerald-500/20 text-emerald-400 border border-emerald-500/40'
                    : 'theme-elevated theme-text-secondary hover:opacity-85'
                }`}
              >
                {preset}
              </button>
            ))}
          </div>
        </div>

        {/* Query Decomposition Breakdown */}
        <div className="space-y-5 pt-2">
          {/* Query Keyword & Vector Display */}
          <div className="grid grid-cols-1 md:grid-cols-2 gap-4 rounded-2xl theme-elevated p-4">
            <div className="space-y-2">
              <div className="text-[11px] font-semibold uppercase tracking-wider text-emerald-500">
                Extracted Query Keywords ({queryKeywords.length})
              </div>
              <div className="flex flex-wrap gap-1.5">
                {queryKeywords.map((k) => (
                  <span
                    key={k}
                    className="px-2.5 py-1 rounded-lg bg-emerald-500/15 text-emerald-300 font-mono text-xs font-semibold"
                  >
                    #{k}
                  </span>
                ))}
                {queryKeywords.length === 0 && (
                  <span className="text-xs theme-text-muted">No keywords extracted</span>
                )}
              </div>
            </div>

            <div className="space-y-2">
              <div className="text-[11px] font-semibold uppercase tracking-wider text-sky-400">
                Query 16-D Semantic Vector Coordinates
              </div>
              <div className="grid grid-cols-8 gap-1">
                {queryVector.map((val, idx) => {
                  const pos = val >= 0;
                  const heightPct = Math.min(100, Math.round(Math.abs(val) * 100));
                  return (
                    <div
                      key={idx}
                      className="flex flex-col items-center gap-1 group relative cursor-help"
                      title={`Dim ${idx}: ${val.toFixed(4)}`}
                    >
                      <div className="w-full h-8 bg-slate-800/40 rounded flex items-end justify-center p-0.5 overflow-hidden">
                        <div
                          style={{ height: `${Math.max(12, heightPct)}%` }}
                          className={`w-full rounded-xs transition-all ${
                            pos ? 'bg-sky-500' : 'bg-rose-500'
                          }`}
                        />
                      </div>
                      <span className="text-[9px] font-mono text-slate-400">d{idx}</span>
                    </div>
                  );
                })}
              </div>
            </div>
          </div>

          {/* Ranked Subtopics Table */}
          <div className="space-y-2">
            <div className="text-xs font-bold theme-text-muted uppercase tracking-wider">
              Sub-Topic Match & Routing Rankings
            </div>

            <div className="overflow-x-auto rounded-2xl border border-slate-500/15">
              <table className="w-full text-left text-xs">
                <thead className="theme-elevated border-b border-slate-500/15">
                  <tr>
                    <th className="py-3 px-3 font-semibold">Rank</th>
                    <th className="py-3 px-3 font-semibold">Sub-Topic</th>
                    <th className="py-3 px-3 font-semibold">Keywords & Matches</th>
                    <th className="py-3 px-3 font-semibold text-center">Keyword Match</th>
                    <th className="py-3 px-3 font-semibold text-center">Cosine Sim</th>
                    <th className="py-3 px-3 font-semibold text-center">Hybrid Score</th>
                    <th className="py-3 px-3 font-semibold text-right">Action</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-500/10">
                  {ranked.map((item, idx) => {
                    const isTop = idx === 0;
                    const isMounted = activeAgent?.mountedSubtopicIds.includes(
                      item.subtopic.id
                    );
                    return (
                      <tr
                        key={item.subtopic.id}
                        className={`transition-colors ${
                          isTop ? 'bg-emerald-500/5' : 'hover:bg-slate-500/5'
                        }`}
                      >
                        <td className="py-3 px-3 font-mono font-bold">
                          {isTop ? (
                            <span className="inline-flex items-center justify-center w-5 h-5 rounded-full bg-emerald-500 text-slate-950 text-[11px] font-black">
                              1
                            </span>
                          ) : (
                            <span className="text-slate-400">#{idx + 1}</span>
                          )}
                        </td>
                        <td className="py-3 px-3">
                          <div className="font-bold flex items-center gap-1.5">
                            <span
                              className="w-2 h-2 rounded-full"
                              style={{ backgroundColor: item.subtopic.color }}
                            />
                            <span>{item.subtopic.name}</span>
                          </div>
                          <div className="text-[11px] theme-text-secondary">
                            {item.subtopic.domain}
                          </div>
                        </td>
                        <td className="py-3 px-3 max-w-xs">
                          <div className="flex flex-wrap gap-1">
                            {item.keywords.slice(0, 6).map((k) => {
                              const isMatch = item.matchedKeywords.includes(k);
                              return (
                                <span
                                  key={k}
                                  className={`px-1.5 py-0.5 rounded text-[10px] font-mono ${
                                    isMatch
                                      ? 'bg-emerald-500 text-slate-950 font-bold'
                                      : 'theme-elevated theme-text-secondary'
                                  }`}
                                >
                                  {k}
                                </span>
                              );
                            })}
                            {item.keywords.length > 6 && (
                              <span className="text-[10px] theme-text-muted self-center">
                                +{item.keywords.length - 6} more
                              </span>
                            )}
                          </div>
                        </td>
                        <td className="py-3 px-3 text-center font-mono font-semibold">
                          <span
                            className={
                              item.keywordScore > 0 ? 'text-emerald-400 font-bold' : 'text-slate-400'
                            }
                          >
                            {(item.keywordScore * 100).toFixed(0)}%
                          </span>
                        </td>
                        <td className="py-3 px-3 text-center font-mono">
                          <span className="text-sky-400 font-bold">
                            {(item.vectorScore * 100).toFixed(1)}%
                          </span>
                        </td>
                        <td className="py-3 px-3 text-center">
                          <span
                            className={`inline-block px-2.5 py-1 rounded-full font-mono text-xs font-bold ${
                              isTop
                                ? 'bg-emerald-500/20 text-emerald-400 border border-emerald-500/40'
                                : 'bg-slate-500/15 theme-text-secondary'
                            }`}
                          >
                            {(item.hybridScore * 100).toFixed(1)}%
                          </span>
                        </td>
                        <td className="py-3 px-3 text-right">
                          <button
                            type="button"
                            onClick={() => {
                              if (isMounted) {
                                onReleaseSubtopic(
                                  selectedAgentId,
                                  item.subtopic.id,
                                  'Evicting subtopic context back to graph'
                                );
                              } else {
                                onCheckoutSubtopic(
                                  selectedAgentId,
                                  item.subtopic.id,
                                  `Vector router matched with hybrid score ${(item.hybridScore * 100).toFixed(1)}%`
                                );
                              }
                            }}
                            className={`px-3 py-1.5 rounded-xl text-xs font-semibold transition-all ${
                              isMounted
                                ? 'bg-rose-500/20 text-rose-400 hover:bg-rose-500/30'
                                : 'bubble-emerald'
                            }`}
                          >
                            {isMounted ? 'Release Lease' : 'Page In / Mount'}
                          </button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </div>
        </div>
      </div>

      {/* SECTION 2: SUB-TOPIC KEYWORD & VECTOR DIRECTORY */}
      <div className="rounded-3xl theme-surface p-6 sm:p-8 space-y-6">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-slate-500/15 pb-4">
          <div>
            <h2 className="text-base font-bold flex items-center gap-2">
              <Hash className="w-4 h-4 text-emerald-500" />
              Active Sub-Topic Keywords & Embedding Directory
            </h2>
            <p className="text-xs theme-text-secondary mt-0.5">
              Directly inspect, add, or delete keywords for each partition. Updating keywords instantly re-embeds its 16-D semantic unit vector.
            </p>
          </div>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-5">
          {subtopicEmbeddings.map(({ subtopic: sub, keywords, vector }) => {
            const isMounted = activeAgent?.mountedSubtopicIds.includes(sub.id);
            const isEditing = activeEditingSubtopicId === sub.id;

            return (
              <div
                key={sub.id}
                className="rounded-2xl theme-elevated p-5 space-y-4 border border-slate-500/15 hover:border-emerald-500/35 transition-all"
              >
                {/* Header */}
                <div className="flex items-start justify-between gap-3">
                  <div className="space-y-1">
                    <div className="flex items-center gap-2">
                      <span
                        className="w-2.5 h-2.5 rounded-full"
                        style={{ backgroundColor: sub.color }}
                      />
                      <h3 className="text-sm font-bold">{sub.name}</h3>
                      <span className="text-[10px] font-mono px-2 py-0.5 rounded-md bg-slate-500/15 theme-text-muted">
                        v{sub.version}
                      </span>
                    </div>
                    <div className="text-xs theme-text-secondary">{sub.domain}</div>
                  </div>

                  <span
                    className={`px-2.5 py-1 rounded-full text-[11px] font-semibold ${
                      isMounted
                        ? 'bg-emerald-500/20 text-emerald-400 border border-emerald-500/30'
                        : 'theme-surface theme-text-muted'
                    }`}
                  >
                    {isMounted ? 'Mounted in Context' : 'Paged Out'}
                  </span>
                </div>

                {/* Token Footprint Comparison */}
                <div className="flex items-center justify-between text-xs rounded-xl theme-surface p-2.5 px-3">
                  <span className="theme-text-muted font-medium">Index Token Cost:</span>
                  <span className="font-mono font-bold text-emerald-400">
                    {sub.summaryTokenCount} tok{' '}
                    <span className="font-normal text-slate-400">
                      (vs. {sub.fullTokenCount} full graph tokens)
                    </span>
                  </span>
                </div>

                {/* Keywords List with interactive delete / add */}
                <div className="space-y-2">
                  <div className="flex items-center justify-between">
                    <span className="text-[11px] font-semibold uppercase tracking-wider text-slate-400">
                      Keywords ({keywords.length})
                    </span>
                    <button
                      type="button"
                      onClick={() => {
                        if (isEditing) {
                          setActiveEditingSubtopicId(null);
                          setNewKeywordInput('');
                        } else {
                          setActiveEditingSubtopicId(sub.id);
                          setNewKeywordInput('');
                        }
                      }}
                      className="text-xs text-emerald-500 hover:underline font-semibold"
                    >
                      {isEditing ? 'Done' : '+ Add Keyword'}
                    </button>
                  </div>

                  <div className="flex flex-wrap gap-1.5">
                    {keywords.map((kw) => (
                      <span
                        key={kw}
                        className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-emerald-500/15 text-emerald-300 font-mono text-xs font-semibold group"
                      >
                        <span>#{kw}</span>
                        <button
                          type="button"
                          onClick={() => {
                            const nextKeywords = keywords.filter((k) => k !== kw);
                            onUpdateKeywords(sub.id, nextKeywords);
                          }}
                          className="opacity-40 group-hover:opacity-100 hover:text-rose-400 transition-opacity"
                          title="Remove keyword"
                        >
                          ×
                        </button>
                      </span>
                    ))}
                  </div>

                  {/* Inline Add Keyword Box */}
                  {isEditing && (
                    <div className="flex items-center gap-2 pt-1">
                      <input
                        type="text"
                        value={newKeywordInput}
                        onChange={(e) => setNewKeywordInput(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' && newKeywordInput.trim()) {
                            e.preventDefault();
                            const clean = newKeywordInput.toLowerCase().trim().replace(/[^a-z0-9_-]/g, '');
                            if (clean && !keywords.includes(clean)) {
                              onUpdateKeywords(sub.id, [...keywords, clean]);
                              setNewKeywordInput('');
                            }
                          }
                        }}
                        placeholder="new-tag (press Enter)"
                        className="flex-1 rounded-xl theme-surface px-3 py-1.5 text-xs font-mono focus:outline-none focus:ring-1 focus:ring-emerald-500"
                      />
                      <button
                        type="button"
                        onClick={() => {
                          const clean = newKeywordInput.toLowerCase().trim().replace(/[^a-z0-9_-]/g, '');
                          if (clean && !keywords.includes(clean)) {
                            onUpdateKeywords(sub.id, [...keywords, clean]);
                            setNewKeywordInput('');
                          }
                        }}
                        className="bubble-emerald px-3 py-1.5 text-xs font-semibold"
                      >
                        Add
                      </button>
                    </div>
                  )}
                </div>

                {/* Vector Sparkline Visualizer */}
                <div className="space-y-1.5 pt-1">
                  <div className="flex items-center justify-between text-[11px] font-semibold uppercase tracking-wider text-slate-400">
                    <span>16-D Semantic Vector</span>
                    <span className="font-mono text-sky-400 text-[10px]">||v|| = 1.0</span>
                  </div>

                  <div className="grid grid-cols-16 gap-0.5">
                    {vector.map((val, idx) => {
                      const pos = val >= 0;
                      const heightPct = Math.min(100, Math.round(Math.abs(val) * 100));
                      return (
                        <div
                          key={idx}
                          className="h-7 bg-slate-800/40 rounded-xs flex items-end justify-center p-0.5 overflow-hidden"
                          title={`d${idx}: ${val.toFixed(4)}`}
                        >
                          <div
                            style={{ height: `${Math.max(15, heightPct)}%` }}
                            className={`w-full rounded-xs ${
                              pos ? 'bg-sky-400' : 'bg-rose-400'
                            }`}
                          />
                        </div>
                      );
                    })}
                  </div>
                </div>

                {/* Actions */}
                <div className="flex items-center justify-between pt-2 border-t border-slate-500/10">
                  <button
                    type="button"
                    onClick={() => {
                      onUpdateKeywords(sub.id, keywords);
                    }}
                    className="text-xs theme-text-secondary hover:text-emerald-400 flex items-center gap-1 font-medium"
                  >
                    <RefreshCw className="w-3 h-3" />
                    Re-embed Vector
                  </button>

                  <button
                    type="button"
                    onClick={() => {
                      if (isMounted) {
                        onReleaseSubtopic(
                          selectedAgentId,
                          sub.id,
                          'Manual evict from keyword directory'
                        );
                      } else {
                        onCheckoutSubtopic(
                          selectedAgentId,
                          sub.id,
                          'Manual checkout from keyword directory'
                        );
                      }
                    }}
                    className={`px-3.5 py-1.5 rounded-xl text-xs font-semibold ${
                      isMounted
                        ? 'bg-rose-500/20 text-rose-400 hover:bg-rose-500/30'
                        : 'bubble-emerald'
                    }`}
                  >
                    {isMounted ? 'Evict / Release' : 'Page In / Mount'}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </div>

      {/* SECTION 3: ARCHITECTURAL ADVANTAGES */}
      <div className="rounded-3xl theme-surface p-6 sm:p-8 space-y-4">
        <h2 className="text-base font-bold">
          Why Keyword & Dense Vector Indexing Beats Prose Summaries
        </h2>
        <div className="grid grid-cols-1 md:grid-cols-3 gap-4 text-xs">
          <div className="rounded-2xl theme-elevated p-4 space-y-2">
            <div className="font-bold text-emerald-400 text-sm">
              1. Zero Compression Loss
            </div>
            <p className="theme-text-secondary leading-relaxed">
              Prose summaries frequently compress away exact technical identifiers like service IDs (<code className="font-mono text-emerald-300">SVC-0412</code>), port numbers, or metric thresholds. A keyword list preserves discrete tokens directly in the index.
            </p>
          </div>
          <div className="rounded-2xl theme-elevated p-4 space-y-2">
            <div className="font-bold text-sky-400 text-sm">
              2. Semantic Vector Fallback
            </div>
            <p className="theme-text-secondary leading-relaxed">
              When query terms do not match exact keyword tokens, cosine similarity over the 16-D unit embedding measures semantic proximity, ensuring synonym queries (e.g. &ldquo;auth tokens&rdquo; vs. &ldquo;jwt&rdquo;) still route reliably.
            </p>
          </div>
          <div className="rounded-2xl theme-elevated p-4 space-y-2">
            <div className="font-bold text-amber-400 text-sm">
              3. 73% Token Reduction
            </div>
            <p className="theme-text-secondary leading-relaxed">
              A 10-term keyword list and vector representation consumes ~12 tokens per sub-topic, compared to 45–50 tokens for a two-sentence prose summary. This saves context budget on every agent turn across large graphs.
            </p>
          </div>
        </div>
      </div>
    </div>
  );
};
