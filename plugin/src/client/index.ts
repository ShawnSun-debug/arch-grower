// `.js` 后缀是 NodeNext 的硬要求：编译后就是 lib/client/Panel.js。
import { ArchPanel } from './Panel.js'

export const id = 'arch-grower'

export const inject = ['slots', 'sidebarRightTabs']

/**
 * 只声明本插件真正用到的那几个能力，而不是去猜客户端包的模块扩展路径。
 * 运行时由 DSH 的 cordis 上下文提供，字段名与官方插件用法一致。
 */
interface ClientContext {
  effect(fn: () => (() => void) | void, label?: string): void
  sidebarRightTabs: {
    register(definition: Record<string, unknown>): () => void
  }
  slots: {
    inject(name: string, register: () => (() => void) | void): void
    register(definition: Record<string, unknown>, component: unknown): () => void
  }
}

export function apply(ctx: ClientContext): void {
  ctx.effect(
    () =>
      ctx.sidebarRightTabs.register({
        id,
        kind: id,
        priority: 'extension',
        title: () => '架构',
      }),
    'arch-grower: sidebar page',
  )

  ctx.slots.inject('sidebar.right.pane.tab', () =>
    ctx.slots.register(
      {
        name: 'sidebar.right.pane.tab',
        key: id,
      },
      ArchPanel,
    ),
  )
}
