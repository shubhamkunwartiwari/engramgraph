import 'dotenv/config';
import express from 'express';
import path from 'path';
import crypto from 'crypto';
import { GraphMemoryEngine, OccConflictError } from './server/graphStore.ts';
import {
  runAgentMemoryTask,
  runCustomWorkflow,
  partitionDocumentIntoGraph,
} from './server/agentOrchestrator.ts';
import { runAcademicBenchmarkSuite } from './server/realBenchmarkRunner.ts';
import type { AcademicBenchmarkSuiteResult } from './src/types/benchmark.ts';
import { OFFICIAL_PAPER_DOI, OFFICIAL_AUTHOR_ORCID } from './src/utils/paperMeta.ts';
import {
  EdgeRelationType,
  MemoryNodeKind,
  ModelProvider,
  IdeClientType,
  GraphMemoryState,
} from './src/types/memory.ts';

export const app = express();
const engine = new GraphMemoryEngine();

app.disable('x-powered-by');
app.set('trust proxy', 1);
app.use(express.json({ limit: '10mb' }));

// --- CORS: same-origin by default. Set ENGRAM_CORS_ORIGINS="https://a.example,https://b.example" to allow others.
const allowedOrigins = (process.env.ENGRAM_CORS_ORIGINS || '')
  .split(',')
  .map((o) => o.trim())
  .filter(Boolean);
app.use((req, res, next) => {
  const origin = req.headers.origin;
  if (origin && allowedOrigins.includes(origin)) {
    res.header('Access-Control-Allow-Origin', origin);
    res.header('Vary', 'Origin');
  } else if (!origin || process.env.NODE_ENV === 'production') {
    // no CORS headers: browsers enforce same-origin
  } else {
    res.header('Access-Control-Allow-Origin', '*'); // local development only
  }
  res.header(
    'Access-Control-Allow-Headers',
    'Origin, X-Requested-With, Content-Type, Accept, X-Engram-Client, Authorization'
  );
  res.header('Access-Control-Allow-Methods', 'GET, POST, PUT, DELETE, OPTIONS');
  if (req.method === 'OPTIONS') {
    res.sendStatus(204);
    return;
  }
  next();
});

// --- Authentication for state-changing requests.
// Set ENGRAM_API_TOKEN and send "Authorization: Bearer <token>". Without a token, mutations are only
// allowed outside production (or when ENGRAM_ALLOW_UNAUTHENTICATED=true is set explicitly).
const API_TOKEN = process.env.ENGRAM_API_TOKEN || '';
function tokenMatches(provided: string): boolean {
  const a = Buffer.from(provided);
  const b = Buffer.from(API_TOKEN);
  return a.length === b.length && crypto.timingSafeEqual(a, b);
}
app.use('/api', (req, res, next) => {
  const isRead = req.method === 'GET' || req.method === 'HEAD';
  if (isRead) return next();
  if (API_TOKEN) {
    const header = String(req.headers.authorization || '');
    const bearer = header.startsWith('Bearer ') ? header.slice(7) : '';
    if (bearer && tokenMatches(bearer)) return next();
    res.status(401).json({ error: 'Missing or invalid API token.' });
    return;
  }
  if (process.env.NODE_ENV === 'production' && process.env.ENGRAM_ALLOW_UNAUTHENTICATED !== 'true') {
    res.status(503).json({
      error: 'Mutations are disabled: set ENGRAM_API_TOKEN (or ENGRAM_ALLOW_UNAUTHENTICATED=true to opt out).',
    });
    return;
  }
  next();
});

// --- Small in-memory rate limiter for routes that spend LLM quota.
function rateLimit(maxPerMinute: number): express.RequestHandler {
  const hits = new Map<string, number[]>();
  return (req, res, next) => {
    const key = req.ip || 'unknown';
    const now = Date.now();
    const recent = (hits.get(key) || []).filter((t) => now - t < 60_000);
    if (recent.length >= maxPerMinute) {
      res.status(429).json({ error: 'Too many requests; slow down.' });
      return;
    }
    recent.push(now);
    hits.set(key, recent);
    next();
  };
}

const EDGE_RELATIONS = new Set<string>(Object.values(EdgeRelationType));
const NODE_KINDS = new Set<string>(Object.values(MemoryNodeKind));

function sendError(res: express.Response, err: any, status: number, fallback: string) {
  if (err instanceof OccConflictError) {
    res.status(409).json({
      error: err.message,
      code: err.code,
      subtopicId: err.subtopicId,
      baseVersion: err.baseVersion,
      currentVersion: err.currentVersion,
      conflictingKeys: err.conflictingKeys,
    });
    return;
  }
  if (status >= 500) {
    console.error(fallback, err);
    res.status(status).json({ error: fallback });
    return;
  }
  res.status(status).json({ error: err?.message || fallback });
}

function registerApiRoutes() {
  // 1. Get complete graph & multi-agent memory state
  app.get('/api/graph/state', (_req, res) => {
    try {
      res.json(engine.getState());
    } catch (err: any) {
      sendError(res, err, 500, 'Failed to read graph state');
    }
  });

  // 2. Get the strict Agent-Scoped Context View (proves agent only holds summary index + explicitly checked-out sub-topics)
  app.get('/api/graph/agent-view/:agentId', (req, res) => {
    try {
      const view = engine.getAgentScopedGraphView(req.params.agentId);
      res.json(view);
    } catch (err: any) {
      sendError(res, err, 404, 'Agent not found');
    }
  });

  // 3. Page-In (Checkout) a Sub-Topic into an Agent's active working context
  app.post('/api/graph/checkout', async (req, res) => {
    try {
      const { agentId, subtopicId, reason } = req.body;
      if (!agentId || !subtopicId) {
        res.status(400).json({ error: 'agentId and subtopicId are required' });
        return;
      }
      const result = await engine.checkoutSubtopic(
        String(agentId),
        String(subtopicId),
        String(reason || 'Manual context page-in request')
      );
      res.json({
        ...result,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to checkout sub-topic');
    }
  });

  // 4. Page-Out (Release / Evict) a Sub-Topic back into the FalkorDB graph
  app.post('/api/graph/release', async (req, res) => {
    try {
      const { agentId, subtopicId, reason } = req.body;
      if (!agentId || !subtopicId) {
        res.status(400).json({ error: 'agentId and subtopicId are required' });
        return;
      }
      const result = await engine.releaseSubtopic(
        String(agentId),
        String(subtopicId),
        String(reason || 'Agent finished reasoning; context sent back into FalkorDB')
      );
      res.json({
        ...result,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to release sub-topic');
    }
  });

  // 5. Release all active sub-topic leases across all agents (Garbage Collection Sweep)
  app.post('/api/graph/release-all', (_req, res) => {
    try {
      const steps = engine.releaseAllLeases();
      res.json({
        steps,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 500, 'Failed to release all leases');
    }
  });

  // 6. Commit updates to a Sub-Topic (Add/Update MemoryNodes, Edges, and regenerate Sub-Topic Summary)
  app.post('/api/graph/mutate', async (req, res) => {
    try {
      const {
        agentId,
        subtopicId,
        newNodes,
        updatedNodes,
        updatedSummary,
        commitMessage,
        baseVersion,
      } = req.body;

      if (!agentId || !subtopicId) {
        res.status(400).json({ error: 'agentId and subtopicId are required' });
        return;
      }

      const result = await engine.mutateSubtopicGraph({
        agentId: String(agentId),
        subtopicId: String(subtopicId),
        newNodes: Array.isArray(newNodes)
          ? newNodes.map((n: any) => ({
              title: String(n.title || 'Untitled Memory'),
              content: String(n.content || ''),
              kind: NODE_KINDS.has(n.kind) ? (n.kind as MemoryNodeKind) : MemoryNodeKind.FACT,
              confidence: Math.min(1, Math.max(0, Number(n.confidence ?? 0.96) || 0.96)),
              connectToNodeId: n.connectToNodeId ? String(n.connectToNodeId) : undefined,
              relationType: EDGE_RELATIONS.has(n.relationType)
                ? (n.relationType as EdgeRelationType)
                : EdgeRelationType.RELATES_TO,
              edgeRationale: n.edgeRationale ? String(n.edgeRationale) : undefined,
            }))
          : [],
        updatedNodes: Array.isArray(updatedNodes)
          ? updatedNodes
              .filter((u: any) => u && u.nodeId)
              .map((u: any) => ({
                nodeId: String(u.nodeId),
                title: u.title ? String(u.title) : undefined,
                content: String(u.content ?? ''),
              }))
          : undefined,
        updatedSummary: String(updatedSummary || ''),
        commitMessage: String(commitMessage || 'Manual graph memory commit'),
        baseVersion:
          baseVersion !== undefined && baseVersion !== null && Number.isFinite(Number(baseVersion))
            ? Number(baseVersion)
            : undefined,
      });

      res.json({
        ...result,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to mutate sub-topic graph');
    }
  });

  // 7. Create a new distinct Sub-Topic branch in the Main Graph
  app.post('/api/graph/subtopic', async (req, res) => {
    try {
      const { name, domain, summary, color, createdByAgentId, initialNodes } = req.body;
      if (!name || !summary) {
        res.status(400).json({ error: 'Sub-topic name and summary are required' });
        return;
      }
      const result = await engine.createSubtopic({
        name: String(name),
        domain: String(domain || 'Specialized Context'),
        summary: String(summary),
        color: color ? String(color) : undefined,
        createdByAgentId: createdByAgentId ? String(createdByAgentId) : undefined,
        initialNodes: Array.isArray(initialNodes) ? initialNodes : [],
      });
      res.json({
        ...result,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to create sub-topic');
    }
  });

  // 8. Run Gemini Autonomous Agent or Multi-Agent Coordinated Memory Paging Task
  app.post('/api/agent/run', rateLimit(10), async (req, res) => {
    try {
      const { taskPrompt, agentIds, autoEvictOnFinish, simulateMidRunModelSwitch } = req.body;
      if (!taskPrompt || !Array.isArray(agentIds) || agentIds.length === 0) {
        res.status(400).json({ error: 'taskPrompt and at least one agentId are required' });
        return;
      }
      const runResult = await runAgentMemoryTask(engine, {
        taskPrompt: String(taskPrompt),
        agentIds: agentIds.map(String),
        autoEvictOnFinish: autoEvictOnFinish !== false,
        simulateMidRunModelSwitch:
          simulateMidRunModelSwitch && simulateMidRunModelSwitch.targetModelId
            ? { targetModelId: String(simulateMidRunModelSwitch.targetModelId) }
            : undefined,
      });
      res.json({
        run: runResult,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 500, 'Agent memory execution failed');
    }
  });

  // 8b. Hot-swap an agent's LLM model (Claude <-> ChatGPT <-> Gemini <-> Llama) with ZERO context loss
  app.post('/api/agent/switch-model', async (req, res) => {
    try {
      const { agentId, modelId } = req.body;
      if (!agentId || !modelId) {
        res.status(400).json({ error: 'agentId and modelId are required' });
        return;
      }
      const result = await engine.switchAgentModel(String(agentId), String(modelId));
      res.json({
        ...result,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to switch agent model');
    }
  });

  // 8c. Persist a new multi-hop traversal path in the graph so all models can access it
  app.post('/api/graph/path', async (req, res) => {
    try {
      const { title, description, nodeIds, agentId } = req.body;
      if (!title || !Array.isArray(nodeIds) || nodeIds.length < 2) {
        res.status(400).json({ error: 'Path title and at least 2 nodeIds are required' });
        return;
      }
      const savedPath = await engine.saveGraphPath({
        title: String(title),
        description: String(description || ''),
        nodeIds: nodeIds.map(String),
        agentId: String(agentId || 'agent_atlas'),
      });
      res.json({
        savedPath,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to save graph path');
    }
  });

  // 9. Connect to external FalkorDB instance (local Docker or FalkorDB Cloud)
  app.post('/api/falkordb/connect', async (req, res) => {
    try {
      const { url, graphName } = req.body;
      if (!url) {
        res.status(400).json({ error: 'FalkorDB connection URL is required (e.g. redis://localhost:6379)' });
        return;
      }
      const status = await engine.connectFalkorDB(String(url), graphName ? String(graphName) : undefined);
      res.json({
        ...status,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to connect to FalkorDB');
    }
  });

  // 10. Export complete FalkorDB Cypher Script
  app.get('/api/graph/export-cypher', (_req, res) => {
    try {
      res.json({ cypher: engine.generateExportCypherScript() });
    } catch (err: any) {
      sendError(res, err, 500, 'Failed to generate Cypher script');
    }
  });

  // 11. Reset graph to clean seed state
  app.post('/api/graph/reset', (_req, res) => {
    try {
      const state = engine.resetToDefault();
      res.json({ state });
    } catch (err: any) {
      sendError(res, err, 500, 'Failed to reset graph');
    }
  });

  // 12. Multi-Workspace Management (Create Blank / Switch / Import JSON)
  app.post('/api/workspaces/create', (req, res) => {
    try {
      const { name, description, template } = req.body;
      if (!name) {
        res.status(400).json({ error: 'Workspace name is required' });
        return;
      }
      const state = engine.createWorkspace({
        name: String(name),
        description: String(description || ''),
        template: template === 'enterprise_sample' ? 'enterprise_sample' : 'blank',
      });
      res.json({ state });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to create workspace');
    }
  });

  app.post('/api/workspaces/switch', (req, res) => {
    try {
      const { workspaceId } = req.body;
      if (!workspaceId) {
        res.status(400).json({ error: 'workspaceId is required' });
        return;
      }
      const state = engine.switchWorkspace(String(workspaceId));
      res.json({ state });
    } catch (err: any) {
      sendError(res, err, 404, 'Workspace not found');
    }
  });

  app.post('/api/workspaces/import', (req, res) => {
    try {
      const state = engine.importWorkspaceJson(req.body);
      res.json({ state });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to import workspace JSON');
    }
  });

  // 13. AI Document / Codebase Auto-Partitioner into Graph Sub-Topics
  app.post('/api/graph/ingest-document', rateLimit(10), async (req, res) => {
    try {
      const { documentTitle, rawText, agentId } = req.body;
      if (!rawText || !String(rawText).trim()) {
        res.status(400).json({ error: 'Document text is required' });
        return;
      }
      const result = await partitionDocumentIntoGraph(engine, {
        documentTitle: String(documentTitle || 'Corporate Document'),
        rawText: String(rawText),
        agentId: agentId ? String(agentId) : undefined,
      });
      res.json({
        ...result,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to ingest document into graph');
    }
  });

  // 14. Custom Model Registry (Bring Your Own Models)
  app.post('/api/models', (req, res) => {
    try {
      const { id, label, provider, endpointRoute, contextBudgetTokens } = req.body;
      if (!id || !label) {
        res.status(400).json({ error: 'Model ID and Label are required' });
        return;
      }
      const model = engine.registerCustomModel({
        id: String(id),
        label: String(label),
        provider: (provider as ModelProvider) || 'Self-Hosted vLLM / Ollama',
        endpointRoute: endpointRoute ? String(endpointRoute) : undefined,
        contextBudgetTokens: Number(contextBudgetTokens) || 8192,
      });
      res.json({
        model,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to register custom model');
    }
  });

  // 15. Custom Corporate Agent Builder
  app.post('/api/agents', (req, res) => {
    try {
      const { name, role, specialty, modelId, accentColor } = req.body;
      if (!name || !role) {
        res.status(400).json({ error: 'Agent name and role are required' });
        return;
      }
      const agent = engine.createCustomAgent({
        name: String(name),
        role: String(role),
        specialty: String(specialty || ''),
        modelId: String(modelId || 'claude-3-7-sonnet'),
        accentColor: accentColor ? String(accentColor) : undefined,
      });
      res.json({
        agent,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to create agent');
    }
  });

  app.delete('/api/agents/:agentId', (req, res) => {
    try {
      engine.deleteAgent(req.params.agentId);
      res.json({ state: engine.getState() });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to delete agent');
    }
  });

  // 16. Custom Multi-Stage Workflow Builder & Runner
  app.post('/api/workflows', (req, res) => {
    try {
      const { id, name, description, stages } = req.body;
      const workflow = engine.saveWorkflow({
        id: id ? String(id) : undefined,
        name: String(name || ''),
        description: String(description || ''),
        stages: Array.isArray(stages) ? stages : [],
      });
      res.json({
        workflow,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to save workflow');
    }
  });

  app.delete('/api/workflows/:workflowId', (req, res) => {
    try {
      engine.deleteWorkflow(req.params.workflowId);
      res.json({ state: engine.getState() });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to delete workflow');
    }
  });

  app.post('/api/workflows/:workflowId/run', rateLimit(10), async (req, res) => {
    try {
      const run = await runCustomWorkflow(engine, req.params.workflowId);
      res.json({
        run,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Workflow execution failed');
    }
  });

  // 17. Developer v1 REST SDK API (For external Cursor, Claude MCP, LangGraph, Python & TypeScript clients)
  app.get('/api/v1/index', (req, res) => {
    try {
      const state = engine.getState();
      const agentId = String(req.query.agentId || state.agents[0]?.id || 'agent_atlas');
      res.json(engine.getAgentScopedGraphView(agentId));
    } catch (err: any) {
      sendError(res, err, 400, 'Request failed');
    }
  });

  app.post('/api/v1/checkout', async (req, res) => {
    try {
      const state = engine.getState();
      const agentId = req.body.agentId || state.agents[0]?.id;
      const subtopicId = req.body.subtopicId || state.subtopics[0]?.id;
      if (!agentId || !subtopicId) {
        res.status(400).json({ error: 'agentId and subtopicId are required' });
        return;
      }
      const reason = String(req.body.reason || 'External SDK checkout');
      const result = await engine.checkoutSubtopic(String(agentId), String(subtopicId), reason);
      res.json({ status: 'MOUNTED', version: result.subtopic.version, subtopic: result.subtopic, nodes: result.nodes, edges: result.edges });
    } catch (err: any) {
      sendError(res, err, 400, 'Request failed');
    }
  });

  app.post('/api/v1/release', async (req, res) => {
    try {
      const state = engine.getState();
      const agentId = req.body.agentId || state.agents[0]?.id;
      const subtopicId = req.body.subtopicId || state.subtopics[0]?.id;
      if (!agentId || !subtopicId) {
        res.status(400).json({ error: 'agentId and subtopicId are required' });
        return;
      }
      const reason = String(req.body.reason || 'External SDK release');
      const result = await engine.releaseSubtopic(String(agentId), String(subtopicId), reason);
      res.json({ status: 'RELEASED', subtopicId: result.subtopic.id, activeTokensAfter: result.step.activeTokensAfter });
    } catch (err: any) {
      sendError(res, err, 400, 'Request failed');
    }
  });

  // 18. Model Context Protocol (MCP) JSON-RPC 2.0 Server Endpoint
  // Connects Claude Code CLI, OpenAI Codex CLI, Cursor, VS Code Copilot, and Windsurf directly to this workspace
  app.post('/api/mcp', async (req, res) => {
    try {
      const rawClientHeader = String(
        req.headers['x-engram-client'] || req.body?.clientType || 'Claude Code CLI'
      );
      const clientType = (
        [
          'Claude Code CLI',
          'OpenAI Codex CLI',
          'Cursor IDE',
          'VS Code Copilot',
          'Windsurf IDE',
          'Custom MCP Client',
        ].includes(rawClientHeader)
          ? rawClientHeader
          : 'Claude Code CLI'
      ) as IdeClientType;

      const rpcResponse = await engine.handleMcpJsonRpc(req.body || { method: 'tools/list' }, clientType);
      res.json({
        ...rpcResponse,
        _stateSnapshot: engine.getState(),
      });
    } catch (err: any) {
      res.status(400).json({
        jsonrpc: '2.0',
        id: req.body?.id ?? null,
        error: { code: -32603, message: err.message || 'MCP execution error' },
      });
    }
  });

  // 19. Downloadable Zero-Dependency Node.js MCP Stdio Bridge Script for Claude Code & Codex CLI
  app.get('/api/ide/engram-mcp-bridge.mjs', (req, res) => {
    let origin = process.env.APP_URL || `${req.protocol}://${req.get('host')}`;
    if (req.query.origin) {
      try {
        const u = new URL(String(req.query.origin));
        if (u.protocol === 'http:' || u.protocol === 'https:') origin = u.origin;
      } catch {
        /* ignore malformed origin and keep the default */
      }
    }
    const agentId = req.query.agentId ? String(req.query.agentId) : undefined;
    const script = engine.generateStandaloneMcpBridgeScript(origin, agentId);
    res.setHeader('Content-Type', 'application/javascript; charset=utf-8');
    res.setHeader('Content-Disposition', 'attachment; filename="engram-mcp-bridge.mjs"');
    res.send(script);
  });

  // 20. Register / Connect an IDE Workspace Session (Claude Code, OpenAI Codex, Cursor, VS Code, Windsurf)
  app.post('/api/ide/connect', (req, res) => {
    try {
      const { clientType, agentId, repoBranch, toolCalled } = req.body;
      const session = engine.registerOrTouchIdeSession({
        clientType: (clientType as IdeClientType) || 'Claude Code CLI',
        agentId: agentId ? String(agentId) : undefined,
        repoBranch: repoBranch ? String(repoBranch) : 'main',
        toolCalled: toolCalled ? String(toolCalled) : 'engram_get_index',
      });
      res.json({
        session,
        state: engine.getState(),
      });
    } catch (err: any) {
      sendError(res, err, 400, 'Failed to register IDE session');
    }
  });

  // 21. Benchmark suite. Deterministic, so the reproducible result is computed once and cached;
  // POST /api/benchmark/run recomputes it and appends a (non-reproducible) row for the live workspace.
  let cachedBenchmark: Promise<AcademicBenchmarkSuiteResult> | null = null;
  const buildBenchmark = async (liveState?: GraphMemoryState): Promise<AcademicBenchmarkSuiteResult> => ({
    timestamp: new Date().toISOString(),
    doi: OFFICIAL_PAPER_DOI,
    orcid: OFFICIAL_AUTHOR_ORCID,
    ...(await runAcademicBenchmarkSuite({ liveState })),
  });

  app.get('/api/benchmark', async (_req, res) => {
    try {
      cachedBenchmark ??= buildBenchmark();
      res.json(await cachedBenchmark);
    } catch (err: any) {
      cachedBenchmark = null;
      sendError(res, err, 500, 'Benchmark failed');
    }
  });

  app.post('/api/benchmark/run', rateLimit(5), async (_req, res) => {
    try {
      const results = await buildBenchmark(engine.getState());
      res.json({ results, state: engine.getState() });
    } catch (err: any) {
      sendError(res, err, 500, 'Benchmark execution failed');
    }
  });

  // Unknown API routes must not fall through to the SPA's index.html.
  app.use('/api', (_req, res) => {
    res.status(404).json({ error: 'Not found' });
  });
}

registerApiRoutes();

async function bootStandaloneServer() {
  const PORT = Number(process.env.PORT) || 3000;

  if (process.env.NODE_ENV !== 'production') {
    const { createServer: createViteServer } = await import('vite');
    const vite = await createViteServer({
      server: { middlewareMode: true },
      appType: 'spa',
    });
    app.use(vite.middlewares);
  } else {
    const distPath = path.resolve(process.cwd(), 'dist');
    app.use(express.static(distPath));
    app.get('*', (_req, res) => {
      res.sendFile(path.join(distPath, 'index.html'));
    });
  }

  app.listen(PORT, '0.0.0.0', () => {
    console.log(`EngramGraph Server listening on http://0.0.0.0:${PORT}`);
  });
}

if (!process.env.VERCEL) {
  bootStandaloneServer();
}

export default app;
