// Rust guideline compliant 2026-11-26
/** The right-pane terminal page (W4-c; the sample's `rightTerminal`
 * geometry in roster.css — `dkStrip`/`dkTab`/`dkTabActive`/`dkTabClose`/
 * `dkStripFill`/`dkStripChrome`/`dkAddTab` plus `termRoot`/`termScreen`/
 * `termStatus`).
 *
 * The data flow: environment read (cwd + limits) → create (dimensions
 * derived from the container, clamped inside the limits) → attach
 * stream (snapshot first, uplink write/resize, polled output) rendered by
 * xterm.js over the backend's raw ANSI projection (`projection: "ansi"`).
 * A broken stream shows the disconnected line and reconnect recovers
 * from the screen snapshot (list → attach, never a duplicate process).
 */

import { useEffect, useMemo, useRef, useState } from 'react'
import { Terminal } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import '@xterm/xterm/css/xterm.css'
import {
  terminalClose,
  terminalCreate,
  terminalEnvironment,
  terminalList,
  type TerminalEnvironment,
  type TerminalFrame,
  type TerminalInput,
  type TerminalStreams,
} from '../api/terminal.ts'
import { useAppState } from '../state/hooks.ts'
import type { RpcCaller } from '../transport/rpc.ts'
import { TerminalHandBack } from './TerminalHandBack.tsx'
import {
  agentControlledIds,
  applyTerminalRoster,
  drainTerminalFocus,
  type TerminalTab,
} from './terminal-roster.ts'

/** The zh dictionary (ui-sidebar-terminal `locales.ts` verbatim; the
 * keys the page consumes). */
const zh = {
  title: '终端',
  new: '新建终端',
  close: '关闭终端',
  connecting: '正在连接…',
  disconnected: '连接已断开。',
  reconnect: '重新连接',
  readonly: '此页面当前只读。',
  closed: '终端已关闭。',
  exited: (code: number | null): string => code === null ? '进程未正常退出' : `进程已退出（${code}）`,
  failed: '终端错误',
  terminalLimit: '终端数量已达上限，请关闭不用的终端后重试。已退出的终端也计入数量。',
  workdir: (cwd: string): string => `工作目录 ${cwd}`,
  badgeAgent: 'Agent',
  badgeAgentHint: '由 Agent 打开。你一输入就由你接管，交还之前 Agent 只能读取。',
  badgeSandbox: '沙箱',
  readOnlyHint: '命令在 Agent 的只读沙箱里运行，包括你在这里输入的命令。',
  workspaceWriteHint: '命令在 Agent 的工作区沙箱里运行，包括你在这里输入的命令。',
} as const

/** Person-input gesture window and the gesture event family (the dsh
 * `TYPED_INPUT_WINDOW_MS`/`INPUT_GESTURES`). Focus reports (DECSET 1004)
 * arrive from xterm on focus changes and do not count as typing. */
const TYPED_INPUT_WINDOW_MS = 250
const INPUT_GESTURES = ['keydown', 'beforeinput', 'paste', 'compositionend', 'drop', 'mousedown', 'touchstart'] as const
const FOCUS_REPORTS = new Set(['\x1b[I', '\x1b[O'])

/** One input command before the attach generation stamps its sequence. */
type TerminalInputCommand =
  | { readonly type: 'write'; readonly data: string; readonly typed?: boolean }
  | { readonly type: 'resize'; readonly cols: number; readonly rows: number }

/** Localized copy for the terminal service's stable English refusals (the
 * dsh wire texts; the page renders Chinese like the rest of the terminal
 * chrome). Unknown messages pass through verbatim. */
const TERMINAL_ERROR_COPY: Readonly<Record<string, string>> = {
  'the terminal spawn failed in this execution environment': '当前执行环境无法创建终端',
  'Selected shell is not available in this execution environment': '所选 Shell 在当前执行环境中不可用',
  'the terminal session could not be read in this execution environment': '当前执行环境无法读取终端会话',
  'Terminal is not running': '终端未运行',
  'Session terminal limit reached': '已达到会话终端数量上限',
  'Invalid terminal identity': '终端标识无效',
  'Terminal dimensions exceed the configured limits': '终端尺寸超出配置上限',
  'Terminal title must contain 1–120 characters': '终端标题需为 1–120 个字符',
}

function terminalErrorText(message: string): string {
  return TERMINAL_ERROR_COPY[message] ?? message
}

/** Clamps the derived dimensions inside the environment's limits (the
 * dsh resize validation bounds; floors at the create minimums). */
function clampDimensions(
  container: { width: number; height: number },
  environment: TerminalEnvironment,
): { cols: number; rows: number } {
  const charWidth = 8
  const lineHeight = 18
  const cols = Math.min(environment.maxCols, Math.max(2, Math.floor(container.width / charWidth)))
  const rows = Math.min(environment.maxRows, Math.max(1, Math.floor(container.height / lineHeight)))
  return { cols, rows }
}

/** The page's own props (the rpc face for the unary calls and the mux
 * face for the attach stream; the schedule catalog's rpc prop
 * judgment). */
export interface TerminalPageProps {
  readonly rpc: RpcCaller
  readonly streams: TerminalStreams | undefined
  readonly sessionId: string | undefined
  /** The guide's "New terminal" door: create one terminal when the page
   * opens with no existing terminal to restore. */
  readonly autoCreate?: boolean
}

/** The terminal page (the right pane's terminal tab body). */
export function TerminalPage({ rpc, streams, sessionId, autoCreate = false }: TerminalPageProps): React.ReactNode {
  const connection = useAppState().connection
  const connected = connection.state === 'connected'
  const [environment, setEnvironment] = useState<TerminalEnvironment | undefined>(undefined)
  const [tabs, setTabs] = useState<readonly TerminalTab[]>([])
  const tabsRef = useRef<readonly TerminalTab[]>([])
  const agentControlledRef = useRef<ReadonlySet<string>>(new Set())
  const setTabsNow = (next: readonly TerminalTab[] | ((current: readonly TerminalTab[]) => readonly TerminalTab[])): void => {
    const value = typeof next === 'function' ? next(tabsRef.current) : next
    tabsRef.current = value
    setTabs(value)
  }
  const [activeId, setActiveId] = useState<string | undefined>(undefined)
  const [stateLine, setStateLine] = useState<string | undefined>(undefined)
  const [disconnected, setDisconnected] = useState(false)
  const [limitReached, setLimitReached] = useState(false)
  const [createError, setCreateError] = useState<string | undefined>(undefined)
  const [reconnectNonce, setReconnectNonce] = useState(0)
  const termHostRef = useRef<HTMLDivElement | null>(null)
  const bodyRef = useRef<HTMLDivElement | null>(null)
  const termRef = useRef<Terminal | null>(null)
  const fitNowRef = useRef<(() => void) | null>(null)
  const pushInputRef = useRef<((command: TerminalInputCommand) => void) | null>(null)
  const pendingInputRef = useRef<TerminalInputCommand[]>([])

  const activeTab = useMemo(
    () => tabs.find((tab) => tab.id === activeId),
    [tabs, activeId],
  )

  // The attach generation loop: reopen on flip, recover from the list
  // (never a duplicate create). The attach binds to the tab's IDENTITY: its
  // deps carry the tab id, not the `activeTab` object — `consumeFrame` folds
  // every info update into `tabs`, and an object dep here would abort and
  // reopen the stream on each of those (a self-abort loop that outran the
  // snapshot on every generation).
  const activeTabId = activeTab?.id
  const restored = useRef(false)
  const [restoreDone, setRestoreDone] = useState(false)
  useEffect(() => {
    if (sessionId === undefined || restored.current) return
    restored.current = true
    let cancelled = false
    void terminalList(rpc, sessionId).then((rows) => {
      if (cancelled) return
      setTabsNow(rows.map(row => ({ id: row.id, info: row })))
      agentControlledRef.current = agentControlledIds(rows)
      const focused = drainTerminalFocus(sessionId).at(-1)
      setActiveId(rows.some(row => row.id === focused) ? focused : rows[0]?.id)
      setRestoreDone(true)
    }, (_error: unknown) => {
      if (!cancelled) {
        setStateLine(zh.disconnected)
        setRestoreDone(true)
      }
    })
    // The environment read supplies the scrollback budget for restored
    // terminals; a failure leaves the xterm default in place.
    void terminalEnvironment(rpc, sessionId).then((read) => {
      if (!cancelled) setEnvironment(read)
    }, () => {})
    return () => { cancelled = true; restored.current = false }
  }, [rpc, sessionId])

  // The whole-roster watch (the dsh `terminal/watch` stream): a newly
  // started Agent terminal opens a tab without a reconnect, and a tab of
  // an Agent-controlled terminal that left the roster closes (the dsh
  // `openAgentTerminals`/`closeEndedAgentTerminals` rules).
  useEffect(() => {
    const openWatch = streams?.openTerminalWatch
    if (!connected || sessionId === undefined || streams === undefined || openWatch === undefined || !restoreDone) return
    const controller = new AbortController()
    let disposed = false
    void (async () => {
      try {
        for await (const roster of openWatch.call(streams, sessionId, controller.signal)) {
          if (disposed) return
          const next = applyTerminalRoster(tabsRef.current, roster, agentControlledRef.current)
          agentControlledRef.current = next.agentControlled
          setTabsNow(next.tabs)
          const focused = drainTerminalFocus(sessionId).at(-1)
          if (focused !== undefined && next.tabs.some(tab => tab.id === focused)) setActiveId(focused)
          else if (next.added.length > 0) setActiveId(next.added.at(-1))
        }
      } catch (error) {
        if (disposed || controller.signal.aborted) return
        console.error('[terminal] roster watch failed:', error)
      }
    })()
    return () => { disposed = true; controller.abort() }
  }, [connected, streams, sessionId, restoreDone])

  // The xterm instance owns the screen, cursor, ANSI parsing and key
  // encoding (Backspace, Ctrl+C, Tab, arrows, paste, IME). It lives for
  // the active tab, not for one attach generation: a connection flip
  // re-attaches the stream without discarding the screen or the input
  // handler.
  useEffect(() => {
    if (activeTabId === undefined) return
    const host = termHostRef.current
    if (host === null) return
    let disposed = false
    const term = new Terminal({
      cursorBlink: true,
      fontSize: 13,
      fontFamily: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
      scrollback: environment?.scrollback ?? 1000,
      convertEol: false,
    })
    const fit = new FitAddon()
    term.loadAddon(fit)
    term.open(host)
    const textarea = term.textarea
    if (textarea !== undefined) {
      textarea.setAttribute('role', 'terminal')
      textarea.setAttribute('aria-label', zh.title)
    }
    // Match the terminal surface to the page's light/dark tokens.
    const style = getComputedStyle(host)
    term.options.theme = {
      background: style.backgroundColor,
      foreground: style.color,
      cursor: style.color,
    }
    let gestureAt = Number.NEGATIVE_INFINITY
    const gesture = (): void => { gestureAt = performance.now() }
    for (const type of INPUT_GESTURES) host.addEventListener(type, gesture, { capture: true, passive: true })
    const dataDisposable = term.onData((data) => {
      const typed = performance.now() - gestureAt < TYPED_INPUT_WINDOW_MS && !FOCUS_REPORTS.has(data)
      const command: TerminalInputCommand = typed ? { type: 'write', data, typed: true } : { type: 'write', data }
      const push = pushInputRef.current
      if (push === null) pendingInputRef.current.push(command)
      else push(command)
    })
    const resizeDisposable = term.onResize(({ cols, rows }) => {
      const push = pushInputRef.current
      if (push === null) pendingInputRef.current.push({ type: 'resize', cols, rows })
      else push({ type: 'resize', cols, rows })
    })
    const fitNow = (): void => {
      if (disposed || host.clientWidth === 0 || host.clientHeight === 0) return
      try {
        fit.fit()
      } catch {
        // A hidden or zero-sized host cannot be measured; the next
        // ResizeObserver tick retries.
      }
    }
    fitNow()
    const observer = new ResizeObserver(fitNow)
    observer.observe(host)
    termRef.current = term
    fitNowRef.current = fitNow
    return () => {
      disposed = true
      observer.disconnect()
      for (const type of INPUT_GESTURES) host.removeEventListener(type, gesture, { capture: true })
      dataDisposable.dispose()
      resizeDisposable.dispose()
      term.dispose()
      if (termRef.current === term) termRef.current = null
      if (fitNowRef.current === fitNow) fitNowRef.current = null
    }
  }, [activeTabId])

  // The attach generation loop: reopen on flip, recover from the list
  // (never a duplicate create). The attach binds to the tab's IDENTITY: its
  // deps carry the tab id, not the `activeTab` object — `consumeFrame` folds
  // every info update into `tabs`, and an object dep here would abort and
  // reopen the stream on each of those (a self-abort loop that outran the
  // snapshot on every generation).
  useEffect(() => {
    if (!connected || streams === undefined || activeTabId === undefined || sessionId === undefined) return
    const term = termRef.current
    if (term === null) return
    const xterm = term
    const controller = new AbortController()
    let disposed = false
    setDisconnected(false)
    setStateLine(zh.connecting)

    // Per-generation uplink: the backend expects consecutive input
    // sequences starting at 1 for every attach generation, so the queue
    // and counter belong to this generation, not the page.
    let sequence = 0
    const pending: TerminalInput[] = []
    const resolvers: Array<(value: IteratorResult<TerminalInput>) => void> = []
    const enqueue = (command: TerminalInputCommand): void => {
      sequence += 1
      const item: TerminalInput = command.type === 'write'
        ? { type: 'write', sequence, data: command.data, ...(command.typed === true ? { typed: true } : {}) }
        : { type: 'resize', sequence, cols: command.cols, rows: command.rows }
      const resolve = resolvers.shift()
      if (resolve === undefined) {
        pending.push(item)
        return
      }
      resolve({ value: item, done: false })
    }
    // Carry over input typed before this generation attached (a connection
    // flip can re-run the attach while the user is already typing); the new
    // generation re-stamps the sequences.
    const carried = pendingInputRef.current
    pendingInputRef.current = []
    for (const command of carried) enqueue(command)
    const pushInput = (command: TerminalInputCommand): void => { enqueue(command) }
    pushInputRef.current = pushInput
    const uplink: AsyncIterable<TerminalInput> = {
      [Symbol.asyncIterator](): AsyncIterator<TerminalInput> {
        return {
          next: (): Promise<IteratorResult<TerminalInput>> => {
            const queued = pending.shift()
            if (queued !== undefined) return Promise.resolve({ value: queued, done: false })
            return new Promise((resolve) => { resolvers.push(resolve) })
          },
          return: (): Promise<IteratorResult<TerminalInput>> => {
            resolvers.length = 0
            return Promise.resolve({ value: undefined, done: true })
          },
        }
      },
    }

    void (async () => {
      try {
        for await (const frame of streams.openTerminalStream(
          'terminal/attach',
          { agentId: sessionId, id: activeTabId, projection: 'ansi' },
          controller.signal,
          uplink,
        )) {
          consumeFrame(frame)
        }
      } catch (error) {
        if (disposed || controller.signal.aborted || error instanceof DOMException && error.name === 'AbortError') return
        const detail = typeof error === 'object' && error !== null && 'details' in error
          ? JSON.stringify(error.details)
          : undefined
        // The reconnect arm: the screen snapshot recovers the state (the list
        // → attach discipline), so the error text goes to the console only —
        // never a fabricated closed state.
        console.error('[terminal] attach failed:', error, detail === undefined ? '' : detail)
        setDisconnected(true)
        setStateLine(zh.disconnected)
      }
    })()
    return () => {
      disposed = true
      controller.abort()
      if (pushInputRef.current === pushInput) pushInputRef.current = null
      if (pending.length > 0) {
        pendingInputRef.current = pending.map((item) => item.type === 'write'
          ? (item.typed === true
              ? { type: 'write' as const, data: item.data, typed: true }
              : { type: 'write' as const, data: item.data })
          : { type: 'resize' as const, cols: item.cols, rows: item.rows })
        pending.length = 0
      }
    }
    // The frame consumer writes raw ANSI to xterm and folds state into the tab.
    function consumeFrame(frame: TerminalFrame): void {
      if (disposed) return
      switch (frame.type) {
        case 'snapshot':
          xterm.options.disableStdin = !frame.writable
          xterm.resize(frame.info.cols, frame.info.rows)
          xterm.write(frame.screen)
          setTabsNow((current) => current.map((tab) =>
            tab.id === frame.info.id ? { ...tab, info: frame.info } : tab))
          setStateLine(undefined)
          fitNowRef.current?.()
          break
        case 'output':
          xterm.write(frame.data)
          break
        case 'state':
          xterm.options.disableStdin = !frame.writable
          setTabsNow((current) => current.map((tab) =>
            tab.id === frame.info.id ? { ...tab, info: frame.info } : tab))
          if (frame.info.state === 'exited') setStateLine(zh.exited(frame.info.exitCode))
          else if (frame.info.state === 'failed') setStateLine(zh.failed)
          else setStateLine(undefined)
          break
        case 'ack':
        case 'retained':
          break
      }
    }
  }, [connected, streams, activeTabId, sessionId, reconnectNonce])

  const openNew = async (): Promise<void> => {
    if (sessionId === undefined || sessionId === '' || streams === undefined) return
    const container = bodyRef.current?.getBoundingClientRect()
    const environmentRead = environment ?? await terminalEnvironment(rpc, sessionId)
    if (environment === undefined) setEnvironment(environmentRead)
    const derived = clampDimensions(
      { width: container?.width ?? 800, height: container?.height ?? 400 },
      environmentRead,
    )
    const identity = `t-${Date.now().toString(36)}-${Math.floor(Math.random() * 1e4).toString(36)}`
    try {
      const info = await terminalCreate(rpc, sessionId, {
        id: identity,
        cols: derived.cols,
        rows: derived.rows,
      })
      setLimitReached(false)
      setCreateError(undefined)
      setTabsNow((current) => [...current, { id: info.id, info }])
      setActiveId(info.id)
    } catch (error) {
      // The refusal arm follows the dsh code word: only the
      // limit-reached shape renders the limit guidance; every other
      // failure (identity collision, spawn refusal, transport) reports
      // its own message honestly.
      const code = error instanceof Error && 'code' in error ? String((error as { code?: unknown }).code) : ''
      if (code === 'terminal/limit-reached') {
        setLimitReached(true)
        setCreateError(undefined)
      } else {
        setLimitReached(false)
        setCreateError(terminalErrorText(error instanceof Error ? error.message : String(error)))
      }
    }
  }

  // The guide's "New terminal" door creates one terminal once the restore
  // list has settled and found nothing to reuse.
  const autoCreated = useRef(false)
  const openNewRef = useRef(openNew)
  openNewRef.current = openNew
  useEffect(() => {
    if (!autoCreate || autoCreated.current || !restoreDone) return
    autoCreated.current = true
    if (tabs.length === 0) void openNewRef.current()
  }, [autoCreate, restoreDone, tabs.length])

  const closeTab = async (identity: string): Promise<void> => {
    if (sessionId === undefined) return
    try {
      await terminalClose(rpc, sessionId, identity)
    } catch {
      // The dsh close is idempotent; a transport failure leaves the tab
      // for the retry (never a fabricated closed state).
      return
    }
    setTabsNow((current) => current.filter((tab) => tab.id !== identity))
    setActiveId((current) => {
      if (current !== identity) return current
      return tabsRef.current.find((tab) => tab.id !== identity)?.id
    })
  }

  const reconnect = async (): Promise<void> => {
    if (sessionId === undefined || activeTab === undefined) return
    // The recovery arm: list (no activation) → attach reuses the live
    // process; a gone identity reports the closed line honestly.
    const rows = await terminalList(rpc, sessionId)
    const recovered = rows.find((row) => row.id === activeTab.id)
    if (recovered === undefined) {
      setStateLine(zh.closed)
      return
    }
    setTabsNow((current) => current.map((tab) =>
      tab.id === recovered.id ? { ...tab, info: recovered } : tab))
    setDisconnected(false)
    setReconnectNonce((value) => value + 1)
  }

  return (
    <div className="termRoot" ref={bodyRef}>
      <div className="dkStrip">
        {tabs.map((tab, index) => (
          <span key={tab.id} style={{ position: 'relative', display: 'inline-flex' }}>
            <button
              type="button"
              className={`dkTab${tab.id === activeId ? ' dkTabActive' : ''}`}
              onClick={() => setActiveId(tab.id)}
            >
              {(() => {
                const info = tab.info
                const agentControl = info?.origin === 'agent' && info.control === 'agent'
                const sandboxHint = info?.origin === 'agent'
                  ? (info.sandboxMode === 'read-only' ? zh.readOnlyHint : info.sandboxMode === 'workspace-write' ? zh.workspaceWriteHint : undefined)
                  : undefined
                const badge = agentControl
                  ? { text: zh.badgeAgent, title: sandboxHint === undefined ? zh.badgeAgentHint : `${zh.badgeAgentHint} ${sandboxHint}` }
                  : sandboxHint !== undefined ? { text: zh.badgeSandbox, title: sandboxHint } : undefined
                return badge === undefined ? null : <span className="termAgentBadge" title={badge.title}>{badge.text}</span>
              })()}
              <span className="dkTabTitle">{tab.info?.title ?? zh.title}</span>
            </button>
            <span
              className="dkTabClose"
              role="button"
              tabIndex={0}
              aria-label={`${zh.close} ${index + 1}`}
              onClick={() => { void closeTab(tab.id) }}
            >
              <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4"><path d="m3 3 6 6M9 3l-6 6" strokeLinecap="round" /></svg>
            </span>
          </span>
        ))}
        <span className="dkStripFill" />
        <div className="dkStripChrome">
          <button type="button" className="dkAddTab" aria-label={zh.new} onClick={() => { void openNew() }}>
            <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.4"><path d="M7 2.5v9M2.5 7h9" strokeLinecap="round" /></svg>
          </button>
        </div>
      </div>
      {activeTab !== undefined && activeTab.info?.state === 'running' && activeTab.info.origin === 'agent'
        && activeTab.info.control === 'user' && activeTab.info.agentReleased !== true && sessionId !== undefined
        ? <TerminalHandBack rpc={rpc} sessionId={sessionId} terminalId={activeTab.id} />
        : null}
      <div className="termScreen" ref={termHostRef} />
      {limitReached ? <p className="termError">{zh.terminalLimit}</p> : null}
      {createError !== undefined ? <p className="termError">{createError}</p> : null}
      <div className="termStatus">
        <span>
          {activeTab?.info === undefined
            ? (stateLine ?? zh.title)
            : `${activeTab.info.shell.name} · ${zh.workdir(activeTab.info.cwd)}`}
        </span>
        {disconnected
          ? (
              <button type="button" className="button buttonOutline" style={{ height: 24, padding: '0 8px', fontSize: 12 }} onClick={() => { void reconnect() }}>
                {zh.reconnect}
              </button>
            )
          : null}
        {activeTab?.info !== undefined && activeTab.info.state === 'running' && disconnected
          ? <span>{zh.readonly}</span>
          : null}
      </div>
    </div>
  )
}
