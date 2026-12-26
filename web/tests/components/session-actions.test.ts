/** The W6-c session row actions and fork orchestration contract (the vitest
 * half; the Rust probe in `crates/fr/tests/web_components_contract.rs` reads
 * these sources and pins the wire shapes).
 *
 * The pins: the title arithmetic's three regex arms, the fork's
 * create-then-rename ordering and its no-rollback rule, the row menu's five
 * fixed entries and their archived/pinned/access conditions, the notice
 * presentations, and the branch button's `turn/end` boundary.
 */

import { describe, expect, it, vi } from 'vitest'
import { renderToStaticMarkup } from 'react-dom/server'
import { createElement, type JSX } from 'react'
import {
  increasedForkTitle,
  forkSession,
  SessionForkError,
  copySessionId,
} from '../../src/api/session-actions.ts'
import {
  ArchiveSessionMenuItem,
  ArchiveSessionRowButton,
  ForkSessionMenuItem,
  PinSessionMenuItem,
  PinSessionRowButton,
  presentNotice,
  RenameSessionMenuItem,
  SessionIdMenuItem,
  SessionRenameDialog,
  type RowActionProps,
  type RowActions,
  type SessionRowState,
} from '../../src/components/session-actions/rows.tsx'
import { MenuItemButton } from '../../src/components/menu/Menu.tsx'
import { ApiError } from '../../src/api/rpc.ts'
import type { RpcCaller } from '../../src/transport/index.ts'

// ---------------------------------------------------------------------------
// Title arithmetic
// ---------------------------------------------------------------------------

describe('increasedForkTitle', () => {
  it('increments a half-width trailing number in place', () => {
    expect(increasedForkTitle('abc (2)')).toBe('abc (3)')
    expect(increasedForkTitle('abc (9)')).toBe('abc (10)')
  })

  it('increments a full-width trailing number in place', () => {
    expect(increasedForkTitle('计划（9）')).toBe('计划（10）')
  })

  it('appends the first suffix to an unnumbered title', () => {
    expect(increasedForkTitle('abc')).toBe('abc (1)')
  })

  it('leaves a non-trailing number untouched and appends', () => {
    expect(increasedForkTitle('v2 notes')).toBe('v2 notes (1)')
  })
})

// ---------------------------------------------------------------------------
// Fork orchestration
// ---------------------------------------------------------------------------

/** A call recorder that answers the fork and rename endpoints. */
function forkCaller(overrides: {
  fork?: (args: Record<string, unknown>) => unknown
  rename?: (args: Record<string, unknown>) => unknown
} = {}): { rpc: RpcCaller, calls: { endpoint: string, args: Record<string, unknown> }[] } {
  const calls: { endpoint: string, args: Record<string, unknown> }[] = []
  const rpc = {
    call: async (channel: string, endpoint: string, payload: { args: Record<string, unknown> }) => {
      void channel
      calls.push({ endpoint, args: payload.args })
      const answer = endpoint === 'session/fork'
        ? overrides.fork ?? (() => ({ ok: true, value: { sessionId: 'session-child' } }))
        : overrides.rename ?? (() => ({ ok: true, value: { title: 'x', seq: 1 } }))
      return answer(payload.args)
    },
  } as unknown as RpcCaller
  return { rpc, calls }
}

describe('forkSession', () => {
  it('forks then renames the child with the increased title', async () => {
    const { rpc, calls } = forkCaller()
    const child = await forkSession(rpc, { sessionId: 's1', allowMigration: false }, 'abc')
    expect(child).toBe('session-child')
    expect(calls.map((call) => call.endpoint)).toEqual(['session/fork', 'session/rename'])
    expect(calls[0]?.args).toEqual({ sessionId: 's1', allowMigration: false })
    expect(calls[1]?.args).toEqual({ sessionId: 'session-child', title: 'abc (1)' })
  })

  it('skips the rename when no source title is known', async () => {
    const { rpc, calls } = forkCaller()
    await forkSession(rpc, { sessionId: 's1' }, undefined)
    expect(calls.map((call) => call.endpoint)).toEqual(['session/fork'])
  })

  it('carries the boundary when atSeq is supplied', async () => {
    const { rpc, calls } = forkCaller()
    await forkSession(rpc, { sessionId: 's1', atSeq: 17 }, undefined)
    expect(calls[0]?.args).toEqual({ sessionId: 's1', atSeq: 17 })
  })

  it('raises ForkChildRenameError (carrying the ApiError) and never re-forks when the rename fails', async () => {
    const { rpc, calls } = forkCaller({
      rename: () => { throw new ApiError('session/title-invalid', 'bad title', {}) },
    })
    // The rename refusal is distinguishable from a fork refusal: the branch
    // exists, so callers refresh and report the title inheritance alone.
    await expect(forkSession(rpc, { sessionId: 's1' }, 'abc')).rejects.toMatchObject({
      name: 'ForkChildRenameError',
      rpcError: { code: 'session/title-invalid' },
    })
    // The child was created once; a failed rename must not fork again.
    expect(calls.filter((call) => call.endpoint === 'session/fork')).toHaveLength(1)
  })

  it('wraps a host fork refusal as SessionForkError with the code', async () => {
    const { rpc } = forkCaller({
      fork: () => ({
        ok: false,
        error: { code: 'session/fork-unavailable', message: 'no completed turn', details: {} },
      }),
    })
    await expect(forkSession(rpc, { sessionId: 's1' }, undefined))
      .rejects.toSatisfy((error: unknown) =>
        error instanceof SessionForkError && error.rpcError.code === 'session/fork-unavailable')
  })

  it('calls the creation observer before the rename', async () => {
    const { rpc } = forkCaller()
    const order: string[] = []
    await forkSession(rpc, {
      sessionId: 's1',
      onCreated: (childId) => { order.push(`created:${childId}`) },
    }, 'abc')
    order.push('returned')
    expect(order).toEqual(['created:session-child', 'returned'])
  })
})

describe('copySessionId', () => {
  it('reports success through the clipboard', async () => {
    const writeText = vi.fn(async () => {})
    vi.stubGlobal('navigator', { clipboard: { writeText } })
    try {
      await expect(copySessionId('abc')).resolves.toBe(true)
      expect(writeText).toHaveBeenCalledWith('abc')
    } finally {
      vi.unstubAllGlobals()
    }
  })

  it('reports failure when the clipboard write throws', async () => {
    vi.stubGlobal('navigator', {
      clipboard: { writeText: async () => { throw new Error('denied') } },
    })
    try {
      await expect(copySessionId('abc')).resolves.toBe(false)
    } finally {
      vi.unstubAllGlobals()
    }
  })
})

// ---------------------------------------------------------------------------
// Row menu entries
// ---------------------------------------------------------------------------

const rowActions: RowActions = {
  pinSession: vi.fn(),
  unpinSession: vi.fn(),
  archiveSession: vi.fn(),
  unarchiveSession: vi.fn(),
  forkSession: vi.fn(),
  copySessionId: vi.fn(),
  requestSessionRename: vi.fn(),
}

function rowProps(state: Partial<SessionRowState> = {}, actions: RowActions = rowActions): RowActionProps {
  return {
    sessionId: 's1',
    displayTitle: 'Session one',
    renameTitle: 'Session one',
    state: { pinned: false, archived: false, forkAllowed: true, ...state },
    actions,
    setMenuOpen: vi.fn(),
  }
}

function markup(element: JSX.Element | null): string {
  if (element === null) return ''
  return renderToStaticMarkup(element)
}

describe('session row menu entries', () => {
  it('offers pin on an unarchived unpinned row', () => {
    const html = markup(createElement(PinSessionMenuItem, rowProps()))
    expect(html).toContain('置顶会话')
  })

  it('offers unpin on a pinned row', () => {
    const html = markup(createElement(PinSessionMenuItem, rowProps({ pinned: true })))
    expect(html).toContain('取消置顶')
  })

  it('renders no pin entry on an archived row', () => {
    expect(PinSessionMenuItem(rowProps({ archived: true }))).toBeNull()
    expect(PinSessionRowButton(rowProps({ archived: true }))).toBeNull()
  })

  it('renders the fork entry only when the access allows it', () => {
    expect(ForkSessionMenuItem(rowProps({ forkAllowed: false }))).toBeNull()
    expect(markup(ForkSessionMenuItem(rowProps()))).toContain('分叉会话')
  })

  it('toggles archive and unarchive by state', () => {
    expect(markup(createElement(ArchiveSessionMenuItem, rowProps()))).toContain('归档会话')
    expect(markup(createElement(ArchiveSessionMenuItem, rowProps({ archived: true }))))
      .toContain('取消归档')
  })

  it('always offers rename and copy-id', () => {
    expect(markup(createElement(RenameSessionMenuItem, rowProps()))).toContain('重命名')
    expect(markup(createElement(SessionIdMenuItem, rowProps()))).toContain('复制 Session ID')
  })

  it('closes the menu before running the entry action', () => {
    const actions: RowActions = { ...rowActions, copySessionId: vi.fn() }
    const setMenuOpen = vi.fn()
    const props = { ...rowProps({}, actions), setMenuOpen }
    const element = SessionIdMenuItem(props)
    // Drive the rendered row's onClick directly: the ordering is the contract.
    const button = element.props as { onSelect: () => void }
    button.onSelect()
    expect(setMenuOpen).toHaveBeenCalledWith(false)
    expect(actions.copySessionId).toHaveBeenCalledWith('s1')
    expect(setMenuOpen.mock.invocationCallOrder[0])
      .toBeLessThan((actions.copySessionId as ReturnType<typeof vi.fn>).mock.invocationCallOrder[0] ?? 0)
  })

  it('renders the hover buttons with their accessible labels', () => {
    expect(markup(createElement(PinSessionRowButton, rowProps()))).toContain('aria-label="置顶会话"')
    expect(markup(createElement(ArchiveSessionRowButton, rowProps()))).toContain('aria-label="归档会话"')
  })

  it('renders the menu item through the shared primitive', () => {
    const html = markup(createElement(MenuItemButton, {
      onSelect: () => {},
      children: 'Row',
    }))
    expect(html).toContain('role="menuitem"')
  })
})

// ---------------------------------------------------------------------------
// Rename dialog
// ---------------------------------------------------------------------------

describe('SessionRenameDialog', () => {
  it('renders nothing without a pending request', () => {
    const html = markup(createElement(SessionRenameDialog, {
      request: null,
      settle: () => {},
      renameSession: async () => {},
    }))
    expect(html).toBe('')
  })

  it('seeds the draft with the current title', () => {
    const html = markup(createElement(SessionRenameDialog, {
      request: { sessionId: 's1', currentTitle: 'Existing' },
      settle: () => {},
      renameSession: async () => {},
    }))
    expect(html).toContain('value="Existing"')
    expect(html).toContain('role="dialog"')
  })
})

// ---------------------------------------------------------------------------
// Row notices
// ---------------------------------------------------------------------------

describe('presentNotice', () => {
  it('WEB-16 forkFailed: the no-completed-turn refusal gets the tailored zh guidance and a 6s hold', () => {
    const presented = presentNotice(
      { kind: 'forkFailed', sessionId: 's1', reason: 'session "s1" has no completed turn to fork from' },
      () => {},
      actions,
    )
    expect(presented.text).toBe('该会话还没有可分支的已完成轮次，无法创建分支')
    expect(presented.tone).toBe('warning')
    expect(presented.holdMs).toBe(6000)
  })

  it('WEB-16 other fork refusals carry the reason verbatim; the child-rename failure names the branch as created', () => {
    const refused = presentNotice(
      { kind: 'forkFailed', sessionId: 's1', reason: 'event 5 does not exist' },
      () => {},
      actions,
    )
    expect(refused.text).toBe('分叉失败：event 5 does not exist')
    expect(refused.holdMs).toBe(6000)
    const renamed = presentNotice(
      { kind: 'forkChildRenameFailed', reason: 'session "c1" is not live in this store' },
      () => {},
      actions,
    )
    expect(renamed.text).toBe('分支已创建；子会话标题改名未生效（session "c1" is not live in this store）')
    expect(renamed.holdMs).toBe(6000)
  })

  const actions = {
    undoArchive: vi.fn(),
    showArchived: vi.fn(),
    openForkSource: vi.fn(),
  }

  it('presents the archived notice with undo and filter', () => {
    const presented = presentNotice({ kind: 'archived', sessionId: 's1' }, () => {}, actions)
    expect(presented.text).toContain('会话已归档，可')
    expect(presented.tone).toBe('success')
    expect(presented.holdMs).toBe(6000)
    expect(presented.actions?.map((action) => action.label)).toEqual(['撤销', '筛选已归档会话'])
  })

  it('presents the stopped-and-archived notice with the same actions', () => {
    const presented = presentNotice({ kind: 'stoppedAndArchived', sessionId: 's1' }, () => {}, actions)
    expect(presented.text).toContain('已停止并归档，可')
  })

  it('presents the fork-requires-open warning with an open action', () => {
    const presented = presentNotice({ kind: 'forkRequiresOpen', sessionId: 's1' }, () => {}, actions)
    expect(presented.tone).toBe('warning')
    expect(presented.holdMs).toBe(6000)
    expect(presented.actions?.[0]?.label).toBe('打开原会话')
  })

  it('presents the fixed-text notices with their tones', () => {
    expect(presentNotice({ kind: 'sessionIdCopied' }, () => {}, actions))
      .toMatchObject({ text: 'Session ID 已复制', tone: 'success' })
    expect(presentNotice({ kind: 'sessionIdCopyFailed' }, () => {}, actions))
      .toMatchObject({ text: '复制失败，请重试', tone: 'plain' })
    expect(presentNotice({ kind: 'pinFailed' }, () => {}, actions))
      .toMatchObject({ text: '置顶失败，请稍后重试', tone: 'plain' })
    expect(presentNotice({ kind: 'unpinFailed' }, () => {}, actions))
      .toMatchObject({ text: '取消置顶失败，请稍后重试', tone: 'plain' })
    expect(presentNotice({ kind: 'archivedNotOpenable' }, () => {}, actions))
      .toMatchObject({ text: '已归档对话暂时无法查看，请取消归档后查看', tone: 'plain' })
  })

  it('runs the notice action after dismissing', () => {
    const dismiss = vi.fn()
    const presented = presentNotice({ kind: 'forkRequiresOpen', sessionId: 's1' }, dismiss, actions)
    presented.actions?.[0]?.onClick()
    expect(dismiss).toHaveBeenCalled()
    expect(actions.openForkSource).toHaveBeenCalledWith('s1')
  })
})
