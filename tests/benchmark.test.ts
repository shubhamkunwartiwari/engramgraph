import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { runAcademicBenchmarkSuite } from '../server/realBenchmarkRunner.ts';

test('benchmark is deterministic and matches results/benchmark.json', async () => {
  const a = await runAcademicBenchmarkSuite();
  const b = await runAcademicBenchmarkSuite();
  assert.deepEqual(a, b);
  const stored = JSON.parse(fs.readFileSync('results/benchmark.json', 'utf-8'));
  const { timestamp, doi, orcid, ...rest } = stored;
  assert.deepEqual(JSON.parse(JSON.stringify(a)), rest);
});

test('OCC loses no updates in the concurrency experiment', async () => {
  const r = await runAcademicBenchmarkSuite();
  assert.ok(r.occConcurrencyBenchmarks.length > 0);
  for (const row of r.occConcurrencyBenchmarks) assert.equal((row as any).lostUpdatesOcc, 0);
});
