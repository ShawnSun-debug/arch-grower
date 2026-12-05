//! Archify 渲染接缝的行为测试：核心保证是「没有它照样能工作」。
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
    checkNodeRuntime,
    renderArchitecture,
    renderWithArchify,
    resolveRendererConfig,
    ARCHIFY_DIAGRAM_TYPES,
} from '../lib/archify-render.js';
test('默认不启用：未设置 ARCH_RENDERER 时不介入主流程', async () => {
    const result = await renderWithArchify({ schema_version: 1 }, { env: {} });
    assert.equal(result.skipped, true);
    assert.match(result.reason, /未启用/);
});

test('ARCH_RENDERER 为其它值时不启用（不做隐式猜测）', async () => {
    assert.equal(resolveRendererConfig({ ARCH_RENDERER: 'dashboard' }), null);
    assert.equal(resolveRendererConfig({ ARCH_RENDERER: 'svg' }), null);
});

test('ARCH_ARCHIFY_BIN 指向不存在的文件时不启用', () => {
    const config = resolveRendererConfig({
        ARCH_RENDERER: 'archify',
        ARCH_ARCHIFY_BIN: 'C:/definitely/not/here/archify.mjs',
    });
    assert.equal(config, null);
});

test('ARCH_ARCHIFY_BIN 未设置时不启用', () => {
    assert.equal(resolveRendererConfig({ ARCH_RENDERER: 'archify' }), null);
});

test('renderArchitecture 在未启用时返回 null，调用方可直接回落', async () => {
    const out = await renderArchitecture({ schema_version: 1 }, { env: {} });
    assert.equal(out, null);
});

test('IR 缺失时安全跳过而不是抛错', async () => {
    const result = await renderWithArchify(null, { env: {} });
    assert.equal(result.skipped, true);
});

test('Node 版本检测：18 及以上通过，17 及以下拒绝', () => {
    assert.equal(checkNodeRuntime('18.0.0').ok, true);
    assert.equal(checkNodeRuntime('20.11.1').ok, true);
    assert.equal(checkNodeRuntime('17.9.0').ok, false);
    assert.equal(checkNodeRuntime('nonsense').ok, false);
});

test('渲染失败也不 reject，只回报 skipped/ok', async () => {
    const result = await renderWithArchify(
        { schema_version: 1, diagram_type: 'architecture' },
        { env: {} },
    );
    assert.equal(result.skipped, true);
});

test('启用但可执行文件缺失时回落，不抛错', async () => {
    const result = await renderWithArchify(
        { schema_version: 1, diagram_type: 'architecture' },
        { env: { ARCH_RENDERER: 'archify', ARCH_ARCHIFY_BIN: 'C:/nope/archify.mjs' } },
    );
    assert.equal(result.skipped, true);
    assert.match(result.reason, /未启用/);
});

test('图类型清单覆盖我们画不出的那几类', () => {
    for (const type of ['sequence', 'erd', 'class', 'timeline']) {
        assert.ok(ARCHIFY_DIAGRAM_TYPES.includes(type), `缺少图类型 ${type}`);
    }
});
