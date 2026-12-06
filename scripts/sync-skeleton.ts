import fs from 'node:fs';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import AppSkeleton from '../src/components/AppSkeleton.tsx';

const START = /(<!-- SKELETON:START[^>]*-->)[\s\S]*?(<!-- SKELETON:END -->)/;

/** The skeleton markup index.html should contain, rendered from the React component. */
export function renderSkeleton(): string {
  return renderToStaticMarkup(createElement(AppSkeleton));
}

export function syncedIndexHtml(html: string): string {
  return html.replace(START, (_m, a, b) => `${a}\n      ${renderSkeleton()}\n      ${b}`);
}

if (process.argv[1]?.endsWith('sync-skeleton.ts')) {
  const html = fs.readFileSync('index.html', 'utf-8');
  fs.writeFileSync('index.html', syncedIndexHtml(html));
  console.log('index.html skeleton updated');
}
