/**
 * Regenerates results/benchmark.json (and the Markdown tables used in the README) from the live code.
 *   npm run benchmark
 */
import fs from 'fs';
import path from 'path';
import { runAcademicBenchmarkSuite } from '../server/realBenchmarkRunner.ts';
import { renderMarkdownTables } from '../src/utils/benchmarkTables.ts';
import { generateLatexPaper } from '../src/utils/researchPaperGenerator.ts';
import { OFFICIAL_PAPER_DOI, OFFICIAL_AUTHOR_ORCID } from '../src/utils/paperMeta.ts';

const outDir = path.resolve(process.cwd(), 'results');
fs.mkdirSync(outDir, { recursive: true });

const core = await runAcademicBenchmarkSuite();
const result = {
  // Fixed so that regenerating produces a byte-identical file when nothing changed.
  timestamp: 'deterministic',
  doi: OFFICIAL_PAPER_DOI,
  orcid: OFFICIAL_AUTHOR_ORCID,
  ...core,
};
fs.writeFileSync(path.join(outDir, 'benchmark.json'), JSON.stringify(result, null, 2) + '\n');
fs.writeFileSync(path.join(outDir, 'benchmark.md'), renderMarkdownTables(result));

// The paper and README tables are regenerated from the same result object.
fs.writeFileSync(
  path.resolve(process.cwd(), 'PAPER.tex'),
  generateLatexPaper('Shubham Kunwar Tiwary', 'Department of Artificial Intelligence and Data Science', 'shubhamkunwartiwari@gmail.com', result)
);
const readmePath = path.resolve(process.cwd(), 'README.md');
const readme = fs.readFileSync(readmePath, 'utf-8');
const start = '<!-- BENCHMARK:START -->';
const end = '<!-- BENCHMARK:END -->';
if (readme.includes(start) && readme.includes(end)) {
  const updated =
    readme.slice(0, readme.indexOf(start) + start.length) +
    '\n\n' +
    renderMarkdownTables(result) +
    '\n' +
    readme.slice(readme.indexOf(end));
  fs.writeFileSync(readmePath, updated);
}
console.log(`Wrote results/, PAPER.tex and README tables (${core.methodology.totalQueries} queries).`);
