import test, { before, after } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import type { AddressInfo } from 'node:net';

const TOKEN = 'test-token';
let server: http.Server;
let base = '';
let dataDir = '';

before(async () => {
  dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'engram-api-'));
  process.env.ENGRAM_DATA_DIR = dataDir;
  process.env.ENGRAM_API_TOKEN = TOKEN;
  process.env.ENGRAM_NO_LISTEN = '1';
  const { app } = await import('../server.ts');
  server = http.createServer(app);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
});

after(async () => {
  await new Promise((r) => server.close(r));
  fs.rmSync(dataDir, { recursive: true, force: true });
});

const auth = { Authorization: `Bearer ${TOKEN}`, 'Content-Type': 'application/json' };

test('reads are public, writes need the bearer token', async () => {
  assert.equal((await fetch(`${base}/api/graph/state`)).status, 200);
  assert.equal((await fetch(`${base}/api/graph/reset`, { method: 'POST' })).status, 401);
  const bad = await fetch(`${base}/api/graph/reset`, { method: 'POST', headers: { Authorization: 'Bearer nope' } });
  assert.equal(bad.status, 401);
  assert.equal((await fetch(`${base}/api/graph/reset`, { method: 'POST', headers: auth })).status, 200);
});

test('no wildcard CORS and unknown API routes return JSON 404', async () => {
  const res = await fetch(`${base}/api/graph/state`, { headers: { Origin: 'https://evil.example' } });
  assert.equal(res.headers.get('access-control-allow-origin'), null);
  const missing = await fetch(`${base}/api/does-not-exist`);
  assert.equal(missing.status, 404);
  assert.match(missing.headers.get('content-type') || '', /json/);
});

test('stale overlapping commits return 409 with conflicting keys', async () => {
  const state = await (await fetch(`${base}/api/graph/state`)).json();
  const agentId = state.agents[0].id;
  const sub = state.subtopics[0];
  const node = state.nodes.find((n: any) => n.subtopicId === sub.id);
  const body = (content: string) =>
    JSON.stringify({ agentId, subtopicId: sub.id, baseVersion: sub.version, updatedNodes: [{ nodeId: node.id, content }], commitMessage: 'x' });
  const first = await fetch(`${base}/api/graph/mutate`, { method: 'POST', headers: auth, body: body('one') });
  assert.equal(first.status, 200);
  const second = await fetch(`${base}/api/graph/mutate`, { method: 'POST', headers: auth, body: body('two') });
  assert.equal(second.status, 409);
  const err = await second.json();
  assert.equal(err.code, 'OCC_CONFLICT');
  assert.ok(err.conflictingKeys.includes(node.id));
});

test('workspace import rejects malformed graphs', async () => {
  const res = await fetch(`${base}/api/workspaces/import`, {
    method: 'POST',
    headers: auth,
    body: JSON.stringify({ subtopics: [{ id: 's1', name: 'S', summary: '' }], nodes: [{ id: 'n1', subtopicId: 'missing', title: 't', content: 'c' }] }),
  });
  assert.equal(res.status, 400);
});

test('benchmark endpoint serves the cached deterministic result', async () => {
  const res = await fetch(`${base}/api/benchmark`);
  assert.equal(res.status, 200);
  const b = await res.json();
  assert.equal(b.scaleTiers.length, 5);
});
