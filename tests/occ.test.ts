import test from 'node:test';
import assert from 'node:assert/strict';
import { GraphMemoryEngine, OccConflictError } from '../server/graphStore.ts';

function setup() {
  const engine = new GraphMemoryEngine({ persist: false });
  const state = engine.getState();
  const agent = state.agents[0];
  const sub = state.subtopics[0];
  return { engine, agent, sub };
}

const commit = (engine: GraphMemoryEngine, agentId: string, subtopicId: string, extra: object) =>
  engine.mutateSubtopicGraph({
    agentId,
    subtopicId,
    newNodes: [],
    updatedSummary: '',
    commitMessage: 'test',
    ...extra,
  } as any);

test('a stale commit touching the same node is rejected and writes nothing', async () => {
  const { engine, agent, sub } = setup();
  const node = engine.getState().nodes.find((n) => n.subtopicId === sub.id)!;
  const base = sub.version;
  await commit(engine, agent.id, sub.id, { updatedNodes: [{ nodeId: node.id, content: 'first' }], baseVersion: base });
  const before = engine.getState().nodes.find((n) => n.id === node.id)!.content;
  await assert.rejects(
    commit(engine, agent.id, sub.id, { updatedNodes: [{ nodeId: node.id, content: 'second' }], baseVersion: base }),
    (e: unknown) => e instanceof OccConflictError && e.conflictingKeys.includes(node.id)
  );
  assert.equal(engine.getState().nodes.find((n) => n.id === node.id)!.content, before);
});

test('a stale commit touching different nodes is auto-merged', async () => {
  const { engine, agent, sub } = setup();
  const nodes = engine.getState().nodes.filter((n) => n.subtopicId === sub.id);
  assert.ok(nodes.length >= 2);
  const base = sub.version;
  await commit(engine, agent.id, sub.id, { updatedNodes: [{ nodeId: nodes[0].id, content: 'a' }], baseVersion: base });
  const res = await commit(engine, agent.id, sub.id, {
    updatedNodes: [{ nodeId: nodes[1].id, content: 'b' }],
    baseVersion: base,
  });
  assert.equal(res.occ.status, 'auto_merged');
});

test('commits without baseVersion stay unchecked and a future baseVersion is invalid', async () => {
  const { engine, agent, sub } = setup();
  const res = await commit(engine, agent.id, sub.id, { updatedSummary: 'A fresh summary sentence.' });
  assert.equal(res.occ.status, 'unchecked');
  await assert.rejects(commit(engine, agent.id, sub.id, { baseVersion: 9999 }), /newer than/);
});

test('unknown model ids are rejected', async () => {
  const { engine, agent } = setup();
  await assert.rejects(engine.switchAgentModel(agent.id, "x'}) DETACH DELETE n //"), /Unknown model/);
});
