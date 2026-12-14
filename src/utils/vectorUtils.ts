/**
 * Vector and Keyword Indexing Engine for EngramGraph
 * Replaces lossy prose summaries with deterministic high-signal keywords
 * and 16-dimensional semantic dense embedding vectors.
 */

// Common English stopwords to ignore when extracting query keywords
const STOP_WORDS = new Set([
  'a', 'an', 'and', 'are', 'as', 'at', 'be', 'by', 'for', 'from',
  'has', 'he', 'in', 'is', 'it', 'its', 'of', 'on', 'that', 'the',
  'to', 'was', 'were', 'will', 'with', 'what', 'which', 'who', 'how',
  'why', 'when', 'where', 'can', 'should', 'could', 'would', 'do',
  'does', 'did', 'this', 'these', 'those', 'i', 'we', 'you', 'they',
  'my', 'our', 'your', 'their', 'me', 'us', 'him', 'her', 'them',
  'about', 'into', 'over', 'after', 'before', 'between', 'under',
  'above', 'subtopic', 'subtopics', 'node', 'nodes', 'graph', 'memory',
]);

/**
 * Extracts normalized, unique technical keywords from a text query or document.
 */
export function extractKeywords(text: string): string[] {
  if (!text) return [];
  const tokens = text
    .toLowerCase()
    .replace(/[^a-z0-9_-]/g, ' ')
    .split(/\s+/)
    .map((t) => t.trim())
    .filter((t) => t.length >= 2 && !STOP_WORDS.has(t));

  const unique = Array.from(new Set(tokens));
  return unique.slice(0, 24);
}

/**
 * Deterministic hash-based semantic embedding generator.
 * Maps keywords and technical text into a unit-normalized `dim`-dimensional hypersphere.
 * Similar technical terminology projects into close vector angles.
 */
export function generateSemanticVector(
  input: string | string[],
  dim = 16
): number[] {
  const vec = new Array<number>(dim).fill(0);
  const words = Array.isArray(input)
    ? input.map((w) => w.toLowerCase().trim())
    : extractKeywords(input);

  if (words.length === 0) {
    vec[0] = 1.0;
    return vec;
  }

  for (const word of words) {
    // Primary token hash
    let h1 = 2166136261;
    for (let i = 0; i < word.length; i++) {
      h1 ^= word.charCodeAt(i);
      h1 = Math.imul(h1, 16777619);
    }

    // Secondary hash for orthogonal distribution
    let h2 = 0x811c9dc5;
    for (let i = word.length - 1; i >= 0; i--) {
      h2 ^= word.charCodeAt(i);
      h2 = Math.imul(h2, 0x01000193);
    }

    const idx1 = Math.abs(h1) % dim;
    const idx2 = Math.abs(h2) % dim;
    const sign1 = (h1 & 0x80000000) === 0 ? 1 : -1;
    const sign2 = (h2 & 0x80000000) === 0 ? 1 : -1;

    // Weight words by length and domain specificity
    const weight = 1 + Math.log2(Math.max(1, word.length));
    vec[idx1] += sign1 * weight;
    vec[idx2] += sign2 * (weight * 0.6);

    // Also distribute character n-grams (sub-word signal for terms like 'envoy', 'jwt', 'circuit-breaker')
    for (let i = 0; i < word.length - 2; i++) {
      const trigram = word.slice(i, i + 3);
      let th = 0;
      for (let j = 0; j < 3; j++) th = (th << 5) - th + trigram.charCodeAt(j);
      const tidx = Math.abs(th) % dim;
      vec[tidx] += 0.25 * ((th & 1) === 0 ? 1 : -1);
    }
  }

  // L2 Normalization to unit length (||v|| = 1)
  let normSq = 0;
  for (let i = 0; i < dim; i++) {
    normSq += vec[i] * vec[i];
  }
  const norm = Math.sqrt(normSq);
  if (norm > 1e-9) {
    for (let i = 0; i < dim; i++) {
      vec[i] = Number((vec[i] / norm).toFixed(4));
    }
  } else {
    vec[0] = 1.0;
  }

  return vec;
}

/**
 * Computes Cosine Similarity between two normalized vectors: cos(θ) = A · B
 * Returns value in range [-1, 1], typically [0, 1] for positive similarity.
 */
export function cosineSimilarity(vecA: number[], vecB: number[]): number {
  if (!vecA || !vecB || vecA.length === 0 || vecB.length === 0) return 0;
  const len = Math.min(vecA.length, vecB.length);
  let dot = 0;
  let normA = 0;
  let normB = 0;

  for (let i = 0; i < len; i++) {
    dot += vecA[i] * vecB[i];
    normA += vecA[i] * vecA[i];
    normB += vecB[i] * vecB[i];
  }

  const denominator = Math.sqrt(normA) * Math.sqrt(normB);
  if (denominator < 1e-9) return 0;
  const sim = dot / denominator;
  return Math.max(-1, Math.min(1, Number(sim.toFixed(4))));
}

/**
 * Computes Keyword Overlap Score between query keywords and a subtopic's keyword list.
 */
export function computeKeywordOverlap(
  queryKeywords: string[],
  targetKeywords: string[]
): { score: number; matched: string[]; missing: string[] } {
  if (!queryKeywords || queryKeywords.length === 0) {
    return { score: 0, matched: [], missing: [] };
  }
  if (!targetKeywords || targetKeywords.length === 0) {
    return { score: 0, matched: [], missing: [...queryKeywords] };
  }

  const targetLower = targetKeywords.map((k) => k.toLowerCase().trim());
  const matched: string[] = [];
  const missing: string[] = [];

  for (const qk of queryKeywords) {
    const qkLower = qk.toLowerCase().trim();
    const isDirectMatch = targetLower.some(
      (tk) => tk === qkLower || tk.includes(qkLower) || qkLower.includes(tk)
    );
    if (isDirectMatch) {
      matched.push(qk);
    } else {
      missing.push(qk);
    }
  }

  const score = Number((matched.length / queryKeywords.length).toFixed(4));
  return { score, matched, missing };
}

/**
 * Hybrid Keyword + Vector Router:
 * Combines exact keyword matching with dense vector cosine similarity.
 */
export function hybridRouteSubtopic(
  query: string,
  subtopicKeywords: string[],
  subtopicVector: number[]
): {
  hybridScore: number;
  keywordScore: number;
  vectorScore: number;
  matchedKeywords: string[];
} {
  const queryKeywords = extractKeywords(query);
  const queryVector = generateSemanticVector(query);

  const { score: keywordScore, matched: matchedKeywords } = computeKeywordOverlap(
    queryKeywords,
    subtopicKeywords
  );

  const rawCos = cosineSimilarity(queryVector, subtopicVector);
  // Normalize cosine similarity from [-1, 1] to [0, 1]
  const vectorScore = Number((Math.max(0, rawCos)).toFixed(4));

  // Balanced hybrid score: 55% keyword precision + 45% dense semantic similarity
  let hybridScore = 0.55 * keywordScore + 0.45 * vectorScore;
  if (matchedKeywords.length > 0 && vectorScore > 0.6) {
    // Synergy bonus when both keyword and vector agree
    hybridScore = Math.min(1.0, hybridScore + 0.1);
  }

  return {
    hybridScore: Number(hybridScore.toFixed(4)),
    keywordScore,
    vectorScore,
    matchedKeywords,
  };
}
