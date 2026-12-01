// 由 Python 导出页生成对拍 golden：抹掉导出时间戳，抽出 payload JSON。
// 用法：node gen_golden.cjs <python导出的html> <payload输出> [整页golden输出]
const fs = require('fs');

const [, , src, payloadOut, htmlOut] = process.argv;
const FIXED = '"generated_at": "1970-01-01 00:00"';
let html = fs.readFileSync(src, 'utf8').replace(/"generated_at": "[^"]*"/, FIXED);
if (htmlOut) fs.writeFileSync(htmlOut, html, 'utf8');

const start = html.indexOf('{"seed":');
if (start < 0) throw new Error('找不到 payload 起点');
const end = html.indexOf('</script>', start);
if (end < 0) throw new Error('找不到 payload 终点');
// HTML 里的 payload 做了 XSS 转义（< > & 与 2028/2029）；payload golden 保存
// 未转义的原始 JSON，才能与 rust 的 python_json 直接比较。
const payload = html
  .slice(start, end)
  .replace(/\\u003c/g, '<')
  .replace(/\\u003e/g, '>')
  .replace(/\\u0026/g, '&')
  .replace(/\\u2028/g, '\u2028')
  .replace(/\\u2029/g, '\u2029');
fs.writeFileSync(payloadOut, payload + '\n', 'utf8');
console.log(`${src} -> ${payloadOut} (${end - start} chars)`);
