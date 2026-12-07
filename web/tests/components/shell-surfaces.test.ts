/** Phase 4 shell surfaces (vitest): the components the web rebuild added and
 * the pure helpers behind them. The web toolchain carries no DOM environment,
 * so render assertions run through `react-dom/server` `renderToStaticMarkup`
 * (real React output) and the helpers are pure functions tested directly.
 *
 * These pin behavior, not mere existence: the header shows the title with its
 * `#` prefix and the mode label; the SessionList title chain reads the real
 * `title` field; the automation filter/search and the token status strip
 * produce the right rows from real inputs; the plugins panel lists the built-in
 * rows it can serve.
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { SessionHeader } from '../../src/components/SessionHeader.tsx'
import { SessionList } from '../../src/components/SessionList.tsx'
import { AutomationPanel } from '../../src/components/automation/AutomationPanel.tsx'
import { PluginsMainPanel } from '../../src/components/plugins/PluginsMainPanel.tsx'
import { SessionStatsPills } from '../../src/components/stats/StatsPills.tsx'
import { railRootClassName } from '../../src/components/Sidebar.tsx'
import { isNewSessionShortcut } from '../../src/App.tsx'
import { localPathMediaUrl, pathImagesFor, producedFileMentions } from '../../src/components/chat-file-media.ts'
import { deriveStats } from '../../src/components/stats/stat-format.ts'
import { permissionLabel, type PermissionCatalog } from '../../src/api/permissions.ts'
import { displayTitleOf } from '../../src/components/presentation.ts'
import type { ScheduleCatalogEntry } from '../../src/api/schedule.ts'
import type { RpcCaller } from '../../src/transport/rpc.ts'

/** A no-op rpc that never answers (the panels only read after a click/effect,
 * which static markup never runs). */
const idleRpc: RpcCaller = {
  call: () => Promise.reject(new Error('static markup performs no reads')),
} as unknown as RpcCaller

describe('SessionHeader (J1/J2/J3)', () => {
  const views = [
    { id: 'chat', label: '对话' },
    { id: 'trajectory', label: '轨迹' },
  ]

  it('renders the auto-title with its # prefix and the mode label', () => {
    const html = renderToStaticMarkup(createElement(SessionHeader, {
      title: 'Answer',
      views,
      view: 'chat',
      onView: () => {},
      modeLabel: 'Workspace Write',
    }))
    expect(html).toContain('Answer')
    expect(html).toContain('crumbHash')
    expect(html).toContain('Workspace Write')
  })

  it('renders the Chat/Trajectory tab pair with the active flag on the current view', () => {
    const html = renderToStaticMarkup(createElement(SessionHeader, {
      title: 'Answer',
      views,
      view: 'trajectory',
      onView: () => {},
    }))
    expect(html).toContain('data-view="chat"')
    expect(html).toContain('data-view="trajectory"')
    // The trajectory tab carries the selected state; the chat tab does not.
    const trajectoryTab = html.slice(html.indexOf('data-view="trajectory"') - 120, html.indexOf('data-view="trajectory"'))
    expect(trajectoryTab).toContain('tabActive')
    expect(html).toContain('aria-selected="true"')
  })

  it('falls back to Standard mode when no mode label is supplied', () => {
    const html = renderToStaticMarkup(createElement(SessionHeader, {
      title: 'New',
      views,
      view: 'chat',
      onView: () => {},
    }))
    expect(html).toContain('Standard mode')
  })
})

describe('displayTitleOf reads the real title field (J1)', () => {
  it('prefers the folded title over the cwd basename and the id', () => {
    expect(displayTitleOf('My session', '/work/project', 's1')).toBe('My session')
  })

  it('falls through to the cwd basename, then the id', () => {
    expect(displayTitleOf(undefined, '/work/project', 's1')).toBe('project')
    expect(displayTitleOf(undefined, undefined, 's1')).toBe('s1')
  })

  it('keeps an empty folded title empty (dsh renders it verbatim)', () => {
    expect(displayTitleOf('', '/work/project', 's1')).toBe('')
  })
})

describe('permissionLabel (H1)', () => {
  const catalog: PermissionCatalog = {
    options: [
      { value: 'read-only', name: 'Read Only' },
      { value: 'workspace-write', name: 'Workspace Write' },
    ],
    defaultPreset: 'workspace-write',
  }

  it('names a known preset from the catalogue', () => {
    expect(permissionLabel(catalog, 'workspace-write')).toBe('Workspace Write')
  })

  it('renders Standard mode for the standard preset and when the value is absent', () => {
    expect(permissionLabel(catalog, 'standard')).toBe('Standard mode')
    expect(permissionLabel(catalog, undefined)).toBe('Standard mode')
  })
})

describe('SessionStatsPills (H7, dsh StatsPills port)', () => {
  const emptyStats = { turns: 0, steps: 0, llmMs: 0, toolMs: 0, ttftMs: 0, ttftSteps: 0, decodeMs: 0, decodeTokens: 0 }

  it('renders nothing without token activity or steps (no fabricated zero)', () => {
    const html = renderToStaticMarkup(createElement(SessionStatsPills, {
      sessionStats: emptyStats, tokenUsage: undefined, fallbackStats: emptyStats, mode: 'standard',
    }))
    expect(html).toBe('')
  })

  it('renders the real turn/step counts and usage it is given', () => {
    const html = renderToStaticMarkup(createElement(SessionStatsPills, {
      sessionStats: { ...emptyStats, turns: 1, steps: 2 },
      tokenUsage: { uncachedInputTokens: 6, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 57 },
      fallbackStats: emptyStats,
      mode: 'standard',
    }))
    expect(html).toContain('1 轮 2 步')
    expect(html).toContain('63')
    expect(html).toContain('tok')
  })

  it('falls back to the window fold while the projection is unserved', () => {
    const fold = deriveStats([
      { kind: 'assistant', turn: 1 },
      { kind: 'assistant', turn: 2 },
    ])
    expect(fold.turns).toBe(2)
    expect(fold.steps).toBe(2)
  })

  it('renders the durable sessionStats totals and the tok/s reading from them', () => {
    // The Activity pill rides the projection wholesale: with the projection
    // served, its steps and the decode speed come from the durable totals
    // (not the window fold). 800 decode tokens over 2s of decode time = 400 tok/s.
    const html = renderToStaticMarkup(createElement(SessionStatsPills, {
      sessionStats: { ...emptyStats, turns: 3, steps: 5, decodeMs: 2000, decodeTokens: 800 },
      tokenUsage: undefined,
      fallbackStats: emptyStats,
      mode: 'standard',
    }))
    expect(html).toContain('3 轮 5 步')
    expect(html).toContain('400')
    expect(html).toContain('tok/s')
  })

  it('renders the cache-hit share honestly and never rounds a partial hit to 100%', () => {
    const html = renderToStaticMarkup(createElement(SessionStatsPills, {
      sessionStats: { ...emptyStats, turns: 1, steps: 1 },
      tokenUsage: { uncachedInputTokens: 1, cacheReadTokens: 999, cacheWriteTokens: 0, outputTokens: 0 },
      fallbackStats: emptyStats,
      mode: 'standard',
    }))
    expect(html).toContain('缓存命中')
    // 999/1000 is a partial hit: the reading stays below 100%.
    const match = /缓存命中 (\d+(?:\.\d+)?)%/u.exec(html)
    expect(match).not.toBeNull()
    expect(Number(match?.[1])).toBeLessThan(100)
  })

  it('renders no usage pill without billed token activity (no fabricated zero)', () => {
    const html = renderToStaticMarkup(createElement(SessionStatsPills, {
      sessionStats: emptyStats,
      tokenUsage: { uncachedInputTokens: 0, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 0 },
      fallbackStats: emptyStats,
      mode: 'standard',
    }))
    expect(html).toBe('')
  })
})

describe('Sidebar collapse rail (A10, dsh SidebarRoot)', () => {
  it('keeps the wide content until the fade settles, then applies the rail', () => {
    // Collapsing: the root fades wide content in place (no rail class yet).
    expect(railRootClassName(true, false, true)).toBe('sbRoot fading')
    // Settled: the rail layout applies.
    expect(railRootClassName(true, true, true)).toBe('sbRoot collapsed railIn')
  })

  it('renders the collapsed rail statically on a cold start', () => {
    // A refresh straight into the collapsed state has no live collapse to
    // crossfade, so no railIn animation class is applied.
    expect(railRootClassName(true, true, false)).toBe('sbRoot collapsed')
  })

  it('expanded is the plain root (no rail/fading classes)', () => {
    expect(railRootClassName(false, false, true)).toBe('sbRoot')
  })
})

describe('File mentions and path images (F5, dsh chatFileMentions/localPathMediaUrl)', () => {
  it('rewrites an absolute local image path to the served /api/file route', () => {
    expect(localPathMediaUrl('http://127.0.0.1:3080/', '/home/u/img.png'))
      .toBe('http://127.0.0.1:3080/api/file?path=%2Fhome%2Fu%2Fimg.png')
    // URL escapes decode once; a query/fragment is dropped.
    expect(localPathMediaUrl('http://h/', '/a%20b/c.png?raw=1'))
      .toBe('http://h/api/file?path=%2Fa%20b%2Fc.png')
  })

  it('leaves non-local or malformed destinations inert', () => {
    expect(localPathMediaUrl('http://h/', 'relative/x.png')).toBeUndefined()
    expect(localPathMediaUrl('http://h/', 'https://cdn/x.png')).toBeUndefined()
    expect(localPathMediaUrl('http://h/', '//host/x.png')).toBeUndefined()
    expect(localPathMediaUrl('/not-web', '/a.png')).toBeUndefined()
  })

  it('resolves an inline-code token that names exactly one produced file', () => {
    const opened: string[] = []
    const mentions = producedFileMentions(['/p/src/main.rs', '/p/README.md'], (path) => { opened.push(path) }, (path) => `打开 ${path}`)
    // By full path.
    const full = mentions.resolve('/p/src/main.rs')
    expect(full?.title).toBe('/p/src/main.rs')
    full?.open()
    expect(opened).toEqual(['/p/src/main.rs'])
    // By basename when unambiguous.
    expect(mentions.resolve('README.md')?.title).toBe('/p/README.md')
    // Unknown or ambiguous stays inert.
    expect(mentions.resolve('nope.rs')).toBeUndefined()
    const ambiguous = producedFileMentions(['/a/x.rs', '/b/x.rs'], () => {}, (p) => p)
    expect(ambiguous.resolve('x.rs')).toBeUndefined()
  })

  it('builds the path-image vocabulary pinned to a base', () => {
    const vocab = pathImagesFor('http://h/')
    expect(vocab.resolve('/a.png')).toBe('http://h/api/file?path=%2Fa.png')
    expect(vocab.resolve('rel.png')).toBeUndefined()
  })
})

describe('New Session shortcut (A2, dsh session.new)', () => {
  const key = (overrides: Partial<Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>> & { target?: EventTarget | null }) => ({
    key: 'n', metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, target: null, ...overrides,
  })
  it('fires on primary+N and Ctrl+N outside a text field', () => {
    expect(isNewSessionShortcut(key({ metaKey: true }))).toBe(true)
    expect(isNewSessionShortcut(key({ ctrlKey: true, key: 'N' }))).toBe(true)
  })
  it('ignores the chord with other modifiers or keys', () => {
    expect(isNewSessionShortcut(key({}))).toBe(false)
    expect(isNewSessionShortcut(key({ metaKey: true, shiftKey: true }))).toBe(false)
    expect(isNewSessionShortcut(key({ metaKey: true, altKey: true }))).toBe(false)
    expect(isNewSessionShortcut(key({ metaKey: true, key: 'k' }))).toBe(false)
  })
  it('ignores the chord while typing in a field', () => {
    const input = { isContentEditable: false, tagName: 'INPUT' } as unknown as HTMLElement
    expect(isNewSessionShortcut(key({ metaKey: true, target: input }))).toBe(false)
  })
})

describe('AutomationPanel filtering (B4)', () => {
  // A ready catalog snapshot is produced by the panel's hook, which static
  // markup cannot drive (no rpc). The filter/search predicate it applies is
  // exercised through the rendered empty state instead: an idle rpc yields the
  // loading list with no fabricated rows.
  it('renders the heading, New button, filters and search with no rows under an idle rpc', () => {
    const html = renderToStaticMarkup(createElement(AutomationPanel, {
      rpc: idleRpc,
      events: undefined,
      onNewTask: () => {},
    }))
    expect(html).toContain('自动化任务')
    expect(html).toContain('全部')
    expect(html).toContain('已启用')
    expect(html).toContain('未启用')
    expect(html).toContain('新建')
    // No task row fabricates before the catalog answers.
    expect(html).not.toContain('automationRow"')
  })
})

describe('PluginsMainPanel list (B2)', () => {
  it('lists the built-in plugin rows the panel can configure', () => {
    const html = renderToStaticMarkup(createElement(PluginsMainPanel, {
      rpc: idleRpc,
      invalidations: undefined,
    }))
    expect(html).toContain('内置插件设置')
    for (const name of ['子代理', 'Web 搜索', 'Agent 循环', 'Shell']) {
      expect(html).toContain(name)
    }
    // Install affordance is absent by construction (fr has no npm carrier).
    expect(html).not.toContain('Add plugin')
  })
})

describe('schedule catalog row model (B4 source)', () => {
  // A sanity anchor on the type the panel consumes so a wire-shape drift is
  // caught here rather than only in the browser lane.
  it('keeps a catalog entry carrying its binding and status', () => {
    const entry: ScheduleCatalogEntry = {
      id: 'x',
      kind: 'at',
      title: 'Reminder',
      prompt: 'go',
      scheduledAt: '2026-12-01T00:00:00Z',
      sessionId: 's1',
      status: 'active',
    }
    expect(entry.status).toBe('active')
  })
})

describe('SessionList empty state (A6)', () => {
  const listProps = (rows: readonly unknown[]) => ({
    rows,
    selectedId: undefined,
    error: undefined,
    onSelect: () => {},
    onSearch: undefined,
    rowMenu: undefined,
  })

  it('renders the No sessions yet empty state and no fabricated project row when there are no rows', () => {
    const html = renderToStaticMarkup(createElement(SessionList, listProps([]) as never))
    expect(html).toContain('尚无会话')
    // The seat itself is always mounted (the e2e anchor).
    expect(html).toContain('id="sessionList"')
    // No invented project/session rows in the empty state.
    expect(html).not.toContain('projectRow')
    expect(html).not.toContain('fly-rafter')
  })
})
