#!/usr/bin/env node
// 文档护栏：禁止文档里出现已删除的入口名与过时命令写法。
//
// 0.6.0 移除了 Python 引擎，但 README/SKILL 曾经整篇还在教 `python scripts/arch_cli.py`。
// 这类漂移靠人记不住，交给 CI 拦：出现即失败，附文件名与行号。
//
// 单独可跑：node scripts/check-docs.mjs
import { readFileSync, existsSync } from 'node:fs';
import { execFileSync } from 'node:child_process';

// 只查会被用户当作操作指引的文件。
const TARGETS = [
  'README.md',
  'SKILL.md',
  'AGENTS.md',
  'setup/SKILL.md',
  'references',
];

// 每条规则：正则 + 说明 + 正确写法。
const RULES = [
  {
    re: /\barch_cli\.py\b|\barch_mcp\.py\b/g,
    why: 'Python 引擎入口已在 0.6.0 移除',
    fix: '改用 arch-grower <子命令>',
  },
  {
    re: /\bpython3?\s+(?:\.\/)?(?:scripts\/|\.arch\/scripts\/)?arch_(?:cli|mcp)\b/g,
    why: '同上：不再有可执行的 Python 入口',
    fix: '改用 arch-grower <子命令>',
  },
  {
    re: /\bunittest\s+discover\b|\bpython\s+-m\s+unittest\b/g,
    why: 'Python 测试套件已删除',
    fix: '改用 cargo test --all-targets / node --test test/',
  },
  {
    re: /\bscripts\/arch_engine\b|\barch_engine\/[a-z_]+\.py\b/g,
    why: 'Python 引擎目录已删除',
    fix: '引擎在 rust/src/',
  },
  {
    re: /--embed\b/g,
    why: 'init 不再有 --embed（引擎随包分发，无需内嵌）',
    fix: '去掉该参数',
  },
  {
    re: /\bARCH_ROOT\b/g,
    why: 'MCP 用的是 ARCH_STATE_DIR',
    fix: '改用 ARCH_STATE_DIR=<项目>/.arch',
  },
  {
    // 行首裸 `arch <子命令>`：在 Linux 上 arch 是 coreutils 的架构打印命令
    re: /(?<![\w-])arch\s+(?:init|focus|status|collapse|connect|add-node|export-ui|export-ir|serve|verify|commit-node)\b/g,
    why: '命令名应为 arch-grower（裸 arch 在 Linux 上是 coreutils）',
    fix: '改成 arch-grower <子命令>',
  },
];

function expand(paths) {
  const out = [];
  for (const p of paths) {
    if (!existsSync(p)) continue;
    if (p.endsWith('references')) {
      // 目录：列出其中的 markdown
      const listing = execFileSync('node', [
        '-e',
        `const{readdirSync}=require('fs');console.log(readdirSync(${JSON.stringify(p)}).filter(f=>f.endsWith('.md')).map(f=>${JSON.stringify(p)}+'/'+f).join('\\n'))`,
      ], { encoding: 'utf8' });
      out.push(...listing.split('\n').filter(Boolean));
    } else {
      out.push(p);
    }
  }
  return out;
}

const files = expand(TARGETS);
let failures = 0;

for (const file of files) {
  const lines = readFileSync(file, 'utf8').split(/\r?\n/);
  lines.forEach((line, i) => {
    for (const rule of RULES) {
      rule.re.lastIndex = 0;
      if (rule.re.test(line)) {
        failures += 1;
        console.error(`${file}:${i + 1}  ${rule.why}`);
        console.error(`    ${line.trim()}`);
        console.error(`    → ${rule.fix}`);
      }
    }
  });
}

if (failures > 0) {
  console.error(`\n文档检查失败：${failures} 处过时引用。`);
  process.exit(1);
}
console.log(`文档检查通过（${files.length} 个文件）。`);
