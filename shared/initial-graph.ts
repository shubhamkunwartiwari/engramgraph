// Seed data for the browser fallback engine.
//
// `shared/seed-graph.json` is the single source of truth: it is the initial graph state the Rust engine
// loads with include_str! (backend/src/seed.rs). This module only adds the helpers the frontend needs.
// `estimateTokens` ports backend/src/seed.rs exactly (UTF-16 length of the trimmed text, / 3.8, min 8).

import seedGraph from './seed-graph.json';
import {
  CustomWorkflow,
  GraphMemoryState,
  MemoryNodeKind,
  SUPPORTED_AGENT_MODELS,
} from '../src/types/memory.ts';

export function estimateTokens(text: string): number {
  return Math.max(8, Math.ceil(text.trim().length / 3.8));
}

export const INITIAL_GRAPH_STATE: GraphMemoryState = seedGraph as unknown as GraphMemoryState;

export const DEFAULT_WORKFLOWS: CustomWorkflow[] = INITIAL_GRAPH_STATE.workflows;

export function createBlankWorkspaceState(params: {
  id: string;
  name: string;
  description: string;
}): GraphMemoryState {
  const now = new Date().toISOString();
  return {
    rootGraphId: params.id,
    rootGraphName: params.name,
    rootGraphDescription:
      params.description ||
      'Custom corporate multi-agent graph workspace with hierarchical sub-topic paging.',
    dbConnected: false,
    dbEndpoint: INITIAL_GRAPH_STATE.dbEndpoint,
    availableModels: structuredClone(SUPPORTED_AGENT_MODELS),
    workflows: [],
    subtopics: [
      {
        id: 'sub_core',
        name: 'Core Architecture & Context',
        domain: 'Primary Knowledge',
        color: '#10B981',
        summary:
          'Initial root sub-topic partition for this workspace. Ingest documents, add custom sub-topics, or run agents to populate nodes.',
        version: 1,
        updatedAt: now,
        lastUpdatedBy: 'agent_lead',
        lastUpdatedByModel: 'Gemini 4 Hydrogen',
        summaryTokenCount: 28,
        fullTokenCount: 64,
        activeLeases: [],
        revisionHistory: [
          {
            version: 1,
            summary:
              'Initial root sub-topic partition for this workspace. Ingest documents, add custom sub-topics, or run agents to populate nodes.',
            updatedByAgentId: 'agent_lead',
            authoredByModel: 'Gemini 4 Hydrogen',
            updatedAt: now,
            commitNote: 'Workspace initialized',
          },
        ],
      },
    ],
    nodes: [
      {
        id: 'node_welcome_1',
        subtopicId: 'sub_core',
        title: 'Workspace Root Anchor',
        content: `Workspace "${params.name}" initialized. Use "Ingest Docs" to auto-partition company documentation into graph sub-topics or connect external agents via the REST / MCP API.`,
        kind: MemoryNodeKind.FACT,
        confidence: 1.0,
        createdByAgentId: 'agent_lead',
        authoredByModel: 'Gemini 4 Hydrogen',
        updatedAt: now,
        tokenCount: 36,
      },
    ],
    edges: [],
    savedPaths: [],
    agents: [
      {
        id: 'agent_lead',
        name: 'Architect',
        role: 'Lead Systems Agent',
        specialty: 'Knowledge partitioning, graph updates, and cross-topic synthesis',
        accentColor: '#10B981',
        activeModelId: 'gemini-4-hydrogen',
        activeModelLabel: 'Gemini 4 Hydrogen',
        activeProvider: 'Google Gemini',
        modelSwitchCount: 0,
        status: 'idle',
        mountedSubtopicIds: [],
        activePathIds: [],
        totalTasksCompleted: 0,
        totalCommits: 1,
        lastActiveAt: now,
      },
      {
        id: 'agent_reviewer',
        name: 'Verifier',
        role: 'Compliance & QA Agent',
        specialty: 'Constraint verification, edge validation, and summary auditing',
        accentColor: '#38BDF8',
        activeModelId: 'gemini-3.1-flash-lite',
        activeModelLabel: 'Gemini 3.1 Flash Lite',
        activeProvider: 'Google Gemini',
        modelSwitchCount: 0,
        status: 'idle',
        mountedSubtopicIds: [],
        activePathIds: [],
        totalTasksCompleted: 0,
        totalCommits: 0,
        lastActiveAt: now,
      },
    ],
    traceHistory: [
      {
        id: `trace_init_${Date.now()}`,
        stepNumber: 1,
        timestamp: now,
        agentId: 'agent_lead',
        agentName: 'Architect',
        activeModel: 'Gemini 4 Hydrogen',
        phase: 'INDEX_SCAN',
        summary: `Initialized workspace [${params.name}] with 1 root sub-topic.`,
        detail: 'Ready for document ingestion, custom agent workflows, and external SDK requests.',
        cypherQuery: `CREATE (g:RootGraph {id: '${params.id}', name: ${JSON.stringify(params.name)}})-[:HAS_SUBTOPIC]->(:SubTopic {id: 'sub_core', name: 'Core Architecture & Context', version: 1})`,
        activeTokensBefore: 28,
        activeTokensAfter: 28,
      },
    ],
    runHistory: [],
  };
}

