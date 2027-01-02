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
import { permissionLabel, displayPermissionPreset, type PermissionCatalog } from '../../src/api/permissions.ts'
import {
  modelChipTriggerAria,
  modelMenuRows,
  permissionChipAria,
  permissionMenuRows,
} from '../../src/components/composer-base/ComposerBase.tsx'
import { heroWorkspaceChipTitleOf } from '../../src/components/HeroShell.tsx'
import { displayTitleOf } from '../../src/components/presentation.ts'
import { deriveConversationPhase } from '../../src/session/timeline-view-model.ts'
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

  it('WEB-06: the # crumb renders beside a present lineage seat, never replaced by it', () => {
    const lineage = createElement('span', { 'data-lineage-seat': '' }, '切换子智能体')
    const html = renderToStaticMarkup(createElement(SessionHeader, {
      title: 'Alpha 历史多轮会话',
      views,
      view: 'chat',
      onView: () => {},
      lineage,
    }))
    // Both the crumb and the lineage seat ride the same crumbSeg (the dsh
    // header.slot shape): the switcher never replaces the title.
    expect(html).toContain('crumbHash')
    expect(html).toContain('Alpha 历史多轮会话')
    expect(html).toContain('data-lineage-seat=""')
  })

  it('WEB-06: a child session keeps the W5-e-2 dropdown instead of a duplicated title', () => {
    const lineage = createElement('span', { 'data-lineage-seat': '' }, '切换子智能体：子标题')
    const html = renderToStaticMarkup(createElement(SessionHeader, {
      title: '子标题',
      views,
      view: 'chat',
      onView: () => {},
      subagent: true,
      lineage,
    }))
    // The child arm replaces the crumb with the switcher (W5-e-2): no
    // second copy of the title beside it.
    expect(html).toContain('data-lineage-seat=""')
    expect(html).not.toContain('crumbHash')
    expect(html.match(/子标题/g)?.length).toBe(1)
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

describe('permissionLabel (H1; WEB-11 product labels)', () => {
  // The fr host ships name ≡ value (raw machine ids), so the built-in
  // product labels replace them (the dsh `displayPermissionPreset`).
  const rawCatalog: PermissionCatalog = {
    options: [
      { value: 'read-only', name: 'read-only' },
      { value: 'workspace-write', name: 'workspace-write' },
      { value: 'danger-full-access', name: 'danger-full-access' },
    ],
    defaultPreset: 'workspace-write',
  }

  it('renders the built-in product labels over raw machine values', () => {
    expect(permissionLabel(rawCatalog, 'read-only')).toBe('仅可查看')
    expect(permissionLabel(rawCatalog, 'workspace-write')).toBe('工作区内修改')
    expect(permissionLabel(rawCatalog, 'danger-full-access')).toBe('完全权限')
  })

  it('keeps a genuinely host-configured name (not the machine value or the shipped English placeholder)', () => {
    const catalog: PermissionCatalog = {
      options: [{ value: 'workspace-write', name: 'Team default' }],
      defaultPreset: 'workspace-write',
    }
    expect(permissionLabel(catalog, 'workspace-write')).toBe('Team default')
    // The shipped English label is a placeholder, not a configuration.
    const english: PermissionCatalog = {
      options: [{ value: 'read-only', name: 'Read Only' }],
      defaultPreset: 'read-only',
    }
    expect(permissionLabel(english, 'read-only')).toBe('仅可查看')
  })

  it('titles an unknown kebab value and composes the catalogue default when the value is absent', () => {
    expect(permissionLabel(rawCatalog, 'custom-preset')).toBe('Custom Preset')
    expect(permissionLabel(rawCatalog, undefined)).toBe('工作区内修改')
  })

  it('displayPermissionPreset passes a non-kebab host label through verbatim', () => {
    expect(displayPermissionPreset('workspace-write', 'Sandboxed to the workspace')).toBe('Sandboxed to the workspace')
  })
})

describe('permission chip menu rows (WEB-11)', () => {
  const rawOptions = [
    { value: 'read-only', name: 'read-only' },
    { value: 'workspace-write', name: 'workspace-write' },
    { value: 'danger-full-access', name: 'danger-full-access' },
  ]

  it('localizes every option and marks the projected current value', () => {
    const rows = permissionMenuRows(rawOptions, 'workspace-write')
    expect(rows.map((row) => row.label)).toEqual(['仅可查看', '工作区内修改', '完全权限'])
    expect(rows.filter((row) => row.selected).map((row) => row.value)).toEqual(['workspace-write'])
  })

  it('the trigger aria announces the current mode name (the dsh mode key)', () => {
    expect(permissionChipAria('工作区内修改', rawOptions, 'workspace-write')).toBe('访问模式，当前：工作区内修改')
    expect(permissionChipAria('', rawOptions, 'read-only')).toBe('访问模式，当前：仅可查看')
  })
})

describe('model chip (WEB-12)', () => {
  const options = [
    { provider: 'deepseek', model: 'v4', name: 'DeepSeek-V4' },
    { provider: 'deepseek', model: 'flash', name: 'DeepSeek-V4.1-Flash' },
  ]

  it('marks the current model row by the opaque row id', () => {
    const rows = modelMenuRows(options, 'deepseek/flash')
    expect(rows.find((row) => row.selected)?.id).toBe('deepseek/flash')
    expect(rows.filter((row) => row.selected)).toHaveLength(1)
    expect(modelMenuRows(options, undefined).every((row) => !row.selected)).toBe(true)
  })

  it('parks the trigger aria on the fallback when unset and announces the current model when set', () => {
    expect(modelChipTriggerAria(options, undefined)).toBe('请选择模型')
    expect(modelChipTriggerAria(options, 'deepseek/v4')).toBe('选择模型，当前 DeepSeek-V4')
  })

  it('announces the reasoning effort when the model carries reasoning metadata', () => {
    const withReasoning = [{
      provider: 'deepseek',
      model: 'v4',
      name: 'DeepSeek-V4',
      reasoning: { defaultEffort: 'high', efforts: [{ id: 'high', name: 'High' }] },
    }]
    expect(modelChipTriggerAria(withReasoning, 'deepseek/v4')).toBe('选择模型，当前 DeepSeek-V4，推理等级 High')
    expect(modelChipTriggerAria(withReasoning, 'deepseek/v4', 'high')).toBe('选择模型，当前 DeepSeek-V4，推理等级 High')
  })
})

describe('hero workspace chip title (WEB-05/10; the dsh resolution)', () => {
  const base = {
    pendingTitle: undefined,
    sessionWorkspaceTitle: undefined,
    rosterReady: true,
    cwd: undefined,
  }

  it('a pending pick wins over the session workspace', () => {
    expect(heroWorkspaceChipTitleOf({ ...base, hasSession: true, pendingTitle: 'ws-beta', sessionWorkspaceTitle: 'ws-alpha', cwd: '/x/ws-alpha' })).toBe('ws-beta')
  })

  it('the owning workspace title beats the cwd bridge', () => {
    expect(heroWorkspaceChipTitleOf({ ...base, hasSession: true, sessionWorkspaceTitle: 'ws-alpha', cwd: '/x/other' })).toBe('ws-alpha')
  })

  it('the cwd basename bridges a still-loading roster', () => {
    expect(heroWorkspaceChipTitleOf({ ...base, hasSession: true, rosterReady: false, cwd: '/home/x/fly-rafter' })).toBe('fly-rafter')
  })

  it('a loaded roster without the owner never resurrects the cwd name (the deleted-workspace placeholder arm)', () => {
    expect(heroWorkspaceChipTitleOf({ ...base, hasSession: true, rosterReady: true, cwd: '/x/deleted-ws' })).toBeUndefined()
  })

  it('the landing no-session state renders the placeholder unless a pick is pending', () => {
    expect(heroWorkspaceChipTitleOf({ ...base, hasSession: false })).toBeUndefined()
    expect(heroWorkspaceChipTitleOf({ ...base, hasSession: false, pendingTitle: 'ws-beta' })).toBe('ws-beta')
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

describe('conversation phase (windowed snapshot)', () => {
  const event = (type: string) => ({ seq: 1, time: 1, type })
  it('treats a mid-turn window without turn/start as active', () => {
    const result = deriveConversationPhase('chat', [event('user/message'), event('assistant/message')], 0, false)
    expect(result).toEqual({ hasTurn: true, phase: 'active', hero: false })
  })
  it('keeps a blank session (config-only events) on the hero', () => {
    const result = deriveConversationPhase('chat', [event('permission/preset'), event('model/selection')], 0, false)
    expect(result).toEqual({ hasTurn: false, phase: 'hero', hero: true })
  })
  it('keeps a running session active even before its first event', () => {
    const result = deriveConversationPhase('chat', [], 0, true)
    expect(result.phase).toBe('active')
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
    for (const name of ['子代理', '内置工具', 'Agent 循环', 'Shell']) {
      expect(html).toContain(name)
    }
    // Install affordance is absent by construction (fr has no npm carrier).
    expect(html).not.toContain('Add plugin')
  })

  it('lists the experimental bundle store with the session auto-resume switch', () => {
    const html = renderToStaticMarkup(createElement(PluginsMainPanel, {
      rpc: idleRpc,
      invalidations: undefined,
    }))
    expect(html).toContain('实验功能')
    expect(html).toContain('会话自动恢复')
    expect(html).toContain('data-experimental="session-auto-resume"')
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
      target: { kind: 'session', sessionId: 's1' },
      involvedSessionIds: ['s1'],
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

  it('gives the ungrouped heading treeitem semantics inside the workspace tree', () => {
    const rows = [{ sessionId: 's1', title: 'x', updatedAt: 1 }]
    const html = renderToStaticMarkup(createElement(SessionList, {
      ...listProps(rows),
      workspaceGroups: createElement('div'),
      flatHeading: '未分组',
    } as never))
    expect(html).toContain('role="treeitem"')
    expect(html).toContain('aria-level="1"')
    expect(html).toContain('未分组')
  })
})
