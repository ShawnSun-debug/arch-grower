// 校验 package-lock.json 与 package.json 的声明一致。
import { readFileSync } from 'node:fs';

const pkg = JSON.parse(readFileSync('package.json', 'utf8'));
const lock = JSON.parse(readFileSync('package-lock.json', 'utf8'));

const declared = new Set([
  ...Object.keys(pkg.dependencies ?? {}),
  ...Object.keys(pkg.devDependencies ?? {}),
]);

const root = lock.packages?.[''];
const inLock = new Set([
  ...Object.keys(root?.dependencies ?? {}),
  ...Object.keys(root?.devDependencies ?? {}),
]);

const missing = [...declared].filter((d) => !inLock.has(d));
const extra = [...inLock].filter((d) => !declared.has(d));
const total = Object.keys(lock.packages ?? {}).filter((k) => k !== '').length;

console.log(`lockfileVersion: ${lock.lockfileVersion}`);
console.log(`lock 内包总数: ${total}`);
console.log(`声明依赖: ${declared.size} 个`);
console.log(`缺失: ${missing.length ? missing.join(', ') : '无'}`);
console.log(`多余: ${extra.length ? extra.join(', ') : '无'}`);
console.log(`name/version 一致: ${lock.name === pkg.name && lock.version === pkg.version}`);

process.exit(missing.length || extra.length ? 1 : 0);
