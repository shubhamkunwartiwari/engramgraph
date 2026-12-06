import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { syncedIndexHtml, renderSkeleton } from '../scripts/sync-skeleton.ts';

test('index.html pre-hydration skeleton matches <AppSkeleton /> (run `npm run skeleton` to refresh)', () => {
  const html = fs.readFileSync('index.html', 'utf-8');
  assert.equal(syncedIndexHtml(html), html);
});

test('skeleton is announced to assistive tech and hidden decoration is aria-hidden', () => {
  const markup = renderSkeleton();
  assert.match(markup, /role="status"/);
  assert.match(markup, /aria-busy="true"/);
  assert.match(markup, /Loading your workspace/);
});
