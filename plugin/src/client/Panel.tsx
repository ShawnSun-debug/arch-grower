import { useCallback, useEffect, useState } from 'react'

const STORAGE_KEY = 'arch-grower:serve-url'
const DEFAULT_URL = 'http://127.0.0.1:8765/'

type Probe = 'checking' | 'up' | 'down'

/** 探测 arch serve 是否在跑：读它自己的 /api/data，最轻且不需要开图。 */
async function probe(base: string): Promise<boolean> {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), 1500)
  try {
    const response = await fetch(new URL('api/data', base).toString(), {
      signal: controller.signal,
      cache: 'no-store',
    })
    return response.ok
  } catch {
    return false
  } finally {
    clearTimeout(timer)
  }
}

export function ArchPanel(): JSX.Element {
  const [base, setBase] = useState(() => localStorage.getItem(STORAGE_KEY) || DEFAULT_URL)
  const [draft, setDraft] = useState(base)
  const [state, setState] = useState<Probe>('checking')

  const recheck = useCallback(async () => {
    setState('checking')
    setState((await probe(base)) ? 'up' : 'down')
  }, [base])

  useEffect(() => {
    void recheck()
  }, [recheck])

  // 初始化后插件会自动拉起服务；面板不要要求用户自己刷新或敲命令。
  useEffect(() => {
    if (state === 'up') return
    const timer = setTimeout(() => void recheck(), 2500)
    return () => clearTimeout(timer)
  }, [state, recheck])

  const save = useCallback(() => {
    const next = draft.trim() || DEFAULT_URL
    localStorage.setItem(STORAGE_KEY, next)
    setBase(next)
  }, [draft])

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%', gap: 8, padding: 8 }}>
      <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
        <input
          aria-label="看板地址"
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          onBlur={save}
          style={{ flex: 1, padding: '4px 6px', borderRadius: 6, border: '1px solid var(--dsw-alias-line-secondary)' }}
        />
        <button type="button" onClick={() => void recheck()}>
          重试
        </button>
      </div>

      {state === 'up' && (
        <iframe
          title="arch-grower 架构图"
          src={base}
          style={{ flex: 1, border: 0, borderRadius: 8, background: 'transparent' }}
        />
      )}

      {state === 'down' && (
        <div style={{ padding: 12, lineHeight: 1.7 }}>
          <p style={{ margin: '0 0 8px' }}>看板还没就绪。插件会在项目初始化后自动启动自带的 Rust 服务。</p>
          <p style={{ margin: '0 0 8px', opacity: 0.8 }}>
            请先确认项目已通过 `arch_init` 初始化。若持续失败，具体启动错误见 DSH 日志；也可以检查下方地址或点击“重试”。
          </p>
          <p style={{ margin: 0, opacity: 0.65 }}>
            归档工具本身不依赖看板——面板只是可选的架构视图。
          </p>
        </div>
      )}

      {state === 'checking' && <div style={{ padding: 12, opacity: 0.7 }}>正在连看板服务…</div>}
    </div>
  )
}
