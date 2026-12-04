import test from 'node:test';
import assert from 'node:assert/strict';
import { mcnemarExactPValue, wilsonCi, createRng } from '../server/realBenchmarkRunner.ts';
import { cypherString, composeSummary } from '../server/graphStore.ts';

test('exact McNemar matches known binomial values', () => {
  assert.equal(mcnemarExactPValue(0, 0), 1);
  assert.equal(mcnemarExactPValue(5, 5), 1);
  // b=20, c=4: two-sided exact binomial on n=24 is ~0.0015
  const p = mcnemarExactPValue(20, 4);
  assert.ok(p > 0.001 && p < 0.003, `unexpected p=${p}`);
  // symmetric
  assert.equal(mcnemarExactPValue(4, 20), p);
});

test('Wilson interval brackets the point estimate', () => {
  assert.match(wilsonCi(50, 50), /^\[9\d\.\d, 100\.0\]$/);
  assert.equal(wilsonCi(0, 0), '[0.0, 0.0]');
});

test('seeded RNG is deterministic', () => {
  const a = createRng(42);
  const b = createRng(42);
  assert.deepEqual([a(), a(), a()], [b(), b(), b()]);
});

test('cypherString escapes quotes, backslashes and newlines', () => {
  assert.equal(cypherString("a'b"), "'a\\'b'");
  assert.equal(cypherString('a\\b'), "'a\\\\b'");
  assert.equal(cypherString('a\nb'), "'a\\nb'");
  // the injected quote must stay escaped so it cannot terminate the literal
  assert.equal(cypherString("x' DETACH DELETE n //"), "'x\\' DETACH DELETE n //'");
});

test('composeSummary keeps existing text and trims oldest sentences', () => {
  const out = composeSummary('First sentence. Second sentence.', 'Third sentence.', 1000);
  assert.equal(out, 'First sentence. Second sentence. Third sentence.');
  const long = composeSummary('A'.repeat(300) + '. ' + 'B'.repeat(300) + '.', 'Latest note.', 420);
  assert.ok(long.endsWith('Latest note.'));
  assert.ok(long.length <= 420);
});
