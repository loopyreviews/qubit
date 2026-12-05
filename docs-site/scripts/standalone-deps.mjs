// Spiceflow traces the server's npm dependencies into dist/node_modules so dist runs on its own,
// but the trace misses `scheduler` (react-dom's dependency, required from the SSR bundle). Every
// page then answers 500 "Cannot find module 'scheduler'" outside this directory, as in the Docker
// image; locally it hides, because Node finds ../node_modules. Copy what the trace missed.
import { cpSync, existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';

const MISSED = ['scheduler'];

const root = path.resolve(import.meta.dirname, '..');
const target = path.join(root, 'dist', 'node_modules');
// Resolve each package the way react-dom would, so a nested copy wins over a hoisted one.
const fromReactDom = createRequire(createRequire(path.join(root, 'package.json')).resolve('react-dom/package.json'));

for (const name of MISSED) {
  const dest = path.join(target, name);
  if (existsSync(dest)) continue;
  const pkg = fromReactDom.resolve(`${name}/package.json`);
  cpSync(path.dirname(pkg), dest, { recursive: true });
  const { version } = JSON.parse(readFileSync(pkg, 'utf8'));
  console.log(`standalone deps: copied ${name}@${version} into dist/node_modules`);
}
