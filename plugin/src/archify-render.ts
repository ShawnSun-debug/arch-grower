//! 可选的 Archify 渲染接缝。
//!
//! 设计约束（三条，缺一不可）：
//! 1. **可选**：Node 或 archify CLI 任一缺失时静默回落，绝不抛错打断主流程。
//! 2. **零耦合**：核心引擎不认识本模块；它只吃 `export-ir` 产出的 JSON。
//! 3. **不 vendor**：archify 不随插件打包，只按环境变量指向的路径调用外部安装。
//!
//! 用法：
//!   ARCH_RENDERER=archify ARCH_ARCHIFY_BIN=<path>/archify.mjs
//!   未设置 ARCH_RENDERER 时 `renderArchitecture()` 直接返回 null。
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdtemp, writeFile, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

/** Archify 支持的图类型：后 7 种是我们内置看板画不出的。 */
export const ARCHIFY_DIAGRAM_TYPES = [
    'architecture',
    'sequence',
    'workflow',
    'timeline',
    'erd',
    'class',
    'waterfall',
    'lifecycle',
    'tree',
] as const;

export type ArchifyDiagramType = (typeof ARCHIFY_DIAGRAM_TYPES)[number];

export interface RendererConfig {
    bin: string;
    mode: string;
}

export interface NodeRuntimeCheck {
    ok: boolean;
    version: string;
    required: string;
}

export interface RenderResult {
    /** true = 根本没启用，调用方应静默走原路径 */
    skipped: boolean;
    ok?: boolean;
    html?: string;
    outPath?: string;
    irPath?: string;
    diagramType?: string;
    reason?: string;
}

/** Archify IR 的最小结构；不完整定义以免与上游 schema 耦合过紧。 */
export interface ArchifyIr {
    schema_version: number;
    diagram_type: string;
    [key: string]: unknown;
}

export interface RenderOptions {
    env?: NodeJS.ProcessEnv;
    outPath?: string;
    timeoutMs?: number;
}

/**
 * 读渲染器配置。任何一项缺失都返回 null（= 不启用），不做隐式猜测。
 */
export function resolveRendererConfig(
    env: NodeJS.ProcessEnv = process.env,
): RendererConfig | null {
    if (String(env.ARCH_RENDERER || '').toLowerCase() !== 'archify') return null;
    const bin = String(env.ARCH_ARCHIFY_BIN || '').trim();
    if (!bin || !existsSync(bin)) return null;
    return { bin, mode: String(env.ARCH_RENDERER_MODE || 'html').toLowerCase() };
}

/** 探测 Node 运行时是否满足 archify 的最低要求（>=18）。 */
export function checkNodeRuntime(version: string = process.versions.node): NodeRuntimeCheck {
    const major = Number.parseInt(String(version).split('.')[0], 10);
    return {
        ok: Number.isFinite(major) && major >= 18,
        version,
        required: '>=18',
    };
}

interface CliResult {
    ok: boolean;
    code: number | null;
    stdout: string;
    stderr: string;
}

function runCli(
    bin: string,
    args: string[],
    options: { cwd: string; timeoutMs: number },
): Promise<CliResult> {
    return new Promise((resolve) => {
        const child = spawn(process.execPath, [bin, ...args], {
            cwd: options.cwd,
            stdio: ['ignore', 'pipe', 'pipe'],
            windowsHide: true,
        });
        let stdout = '';
        let stderr = '';
        const timer = setTimeout(() => {
            child.kill();
            resolve({ ok: false, code: null, stdout, stderr: `渲染超时（${options.timeoutMs}ms）` });
        }, options.timeoutMs);
        child.stdout.setEncoding('utf8');
        child.stderr.setEncoding('utf8');
        child.stdout.on('data', (chunk: string) => {
            if (stdout.length < 65536) stdout += chunk;
        });
        child.stderr.on('data', (chunk: string) => {
            if (stderr.length < 65536) stderr += chunk;
        });
        child.on('error', (error: Error) => {
            clearTimeout(timer);
            resolve({ ok: false, code: null, stdout, stderr: String(error?.message ?? error) });
        });
        child.on('close', (code: number | null) => {
            clearTimeout(timer);
            resolve({ ok: code === 0, code, stdout, stderr });
        });
    });
}

/**
 * 用 Archify 把 IR 渲染成 HTML（Archify 的 HTML 是自带交互的单文件，可再转 SVG/PNG）。
 *
 * 永远 resolve，绝不 reject：调用方不需要 try/catch，失败就回落内置看板。
 */
export async function renderWithArchify(
    ir: ArchifyIr | null | undefined,
    options: RenderOptions = {},
): Promise<RenderResult> {
    const env = options.env ?? process.env;
    const config = resolveRendererConfig(env);
    if (!config) {
        return {
            skipped: true,
            reason: '未启用 Archify 渲染器（ARCH_RENDERER!=archify 或 ARCH_ARCHIFY_BIN 不可用）',
        };
    }
    const runtime = checkNodeRuntime();
    if (!runtime.ok) {
        return { skipped: true, reason: `Node ${runtime.version} 低于要求的 ${runtime.required}` };
    }
    if (!ir || typeof ir !== 'object') {
        return { skipped: true, reason: '缺少 IR 数据' };
    }
    const timeoutMs = Number.isFinite(options.timeoutMs) ? Number(options.timeoutMs) : 60000;
    const workDir = await mkdtemp(join(tmpdir(), 'archify-render-'));
    const irPath = join(workDir, 'ir.json');
    const outPath = options.outPath || join(workDir, 'out.html');
    try {
        await writeFile(irPath, JSON.stringify(ir, null, 2), 'utf8');
        // 真实契约（archify 3.3.x）：`archify render <type> <input.json> [output.html]`
        // 全部是位置参数，没有 --in/--out。type 取自 IR 的 diagram_type。
        const diagramType = String(ir.diagram_type || 'architecture');
        const result = await runCli(config.bin, ['render', diagramType, irPath, outPath], {
            cwd: workDir,
            timeoutMs,
        });
        if (!result.ok) {
            return {
                skipped: false,
                ok: false,
                reason: result.stderr || `渲染退出码 ${result.code}`,
            };
        }
        const html = existsSync(outPath) ? await readFile(outPath, 'utf8') : '';
        if (!html) {
            return { skipped: false, ok: false, reason: '渲染器没有产出 HTML' };
        }
        return { skipped: false, ok: true, html, outPath, irPath, diagramType: ir.diagram_type };
    } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        return { skipped: false, ok: false, reason: message };
    }
}

/**
 * 统一入口：先试 Archify，不可用或失败就返回 null 让调用方走内置看板。
 * 这是接缝的唯一对外函数，保证"有它更好，没它照常"。
 */
export async function renderArchitecture(
    ir: ArchifyIr | null | undefined,
    options: RenderOptions = {},
): Promise<RenderResult | null> {
    const result = await renderWithArchify(ir, options);
    if (result.skipped || !result.ok) return null;
    return result;
}
