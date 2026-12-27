// Rust guideline compliant 2026-11-26
/** The right-pane terminal page (W4-c; the sample's `rightTerminal`
 * geometry in roster.css — `dkStrip`/`dkTab`/`dkTabActive`/`dkTabClose`/
 * `dkStripFill`/`dkStripChrome`/`dkAddTab` plus `termRoot`/`termScreen`/
 * `termCursor`/`termStatus`).
 *
 * The data flow: environment read (cwd + limits) → create (dimensions
 * derived from the container, clamped inside the limits) → attach
 * stream (snapshot first, uplink write/resize, polled output) with
 * plain-text rendering (the PRD 19.2 W4-c deviation: no xterm.js). A
 * broken stream shows the disconnected line and reconnect recovers
 * from the screen snapshot (list → attach, never a duplicate process).
 */

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  terminalClose,
  terminalCreate,
  terminalEnvironment,
  terminalList,
  type TerminalEnvironment,
  type TerminalFrame,
  type TerminalInput,
  type TerminalStreams,
  type WebTerminalInfo,
} from '../api/terminal.ts'
import { useAppState } from '../state/hooks.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** The zh dictionary (ui-sidebar-terminal `locales.ts` verbatim; the
 * keys the page consumes). */
const zh = {
  title: '终端',
  new: '新建终端',
  close: '关闭终端',
  menu: '终端菜单',
  connecting: '正在连接…',
  disconnected: '连接已断开。',
  reconnect: '重新连接',
  readonly: '此页面当前只读。',
  closed: '终端已关闭。',
  exited: (code: number | null): string => code === null ? '进程未正常退出' : `进程已退出（${code}）`,
  failed: '终端错误',
  terminalLimit: '终端数量已达上限，请关闭不用的终端后重试。已退出的终端也计入数量。',
  workdir: (cwd: string): string => `工作目录 ${cwd}`,
} as const

/** One open page tab (the identity plus its recovered info). */
interface TerminalTab {
  readonly id: string
  info: WebTerminalInfo | undefined
}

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
  container: { width: number, height: number },
  environment: TerminalEnvironment,
): { cols: number, rows: number } {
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
  const connectionGeneration = connection.generation
  const [environment, setEnvironment] = useState<TerminalEnvironment | undefined>(undefined)
  const [tabs, setTabs] = useState<readonly TerminalTab[]>([])
  const [activeId, setActiveId] = useState<string | undefined>(undefined)
  const [screen, setScreen] = useState('')
  const [stateLine, setStateLine] = useState<string | undefined>(undefined)
  const [disconnected, setDisconnected] = useState(false)
  const [limitReached, setLimitReached] = useState(false)
  const [createError, setCreateError] = useState<string | undefined>(undefined)
  const screenRef = useRef<HTMLDivElement | null>(null)
  const bodyRef = useRef<HTMLDivElement | null>(null)
  const sequenceRef = useRef(0)
  const pendingRef = useRef<Array<TerminalInput>>([])
  const resolversRef = useRef<Array<(value: IteratorResult<TerminalInput>) => void>>([])

  const activeTab = useMemo(
    () => tabs.find((tab) => tab.id === activeId),
    [tabs, activeId],
  )

  // The attach pump: the uplink queue feeds the write/resize commands
  // with consecutive sequences; the caller's push resolves one pending
  // read (the transport ClientUplinkQueue judgment).
  const pushInput = useCallback((command: TerminalInput): void => {
    const resolve = resolversRef.current.shift()
    if (resolve === undefined) {
      pendingRef.current.push(command)
      return
    }
    resolve({ value: command, done: false })
  }, [])

  const uplink = useMemo<AsyncIterable<TerminalInput>>(() => ({
    [Symbol.asyncIterator](): AsyncIterator<TerminalInput> {
      return {
        next: (): Promise<IteratorResult<TerminalInput>> => {
          const pending = pendingRef.current.shift()
          if (pending !== undefined) return Promise.resolve({ value: pending, done: false })
          return new Promise((resolve) => { resolversRef.current.push(resolve) })
        },
        return: (): Promise<IteratorResult<TerminalInput>> => {
          resolversRef.current.length = 0
          return Promise.resolve({ value: undefined, done: true })
        },
      }
    },
  }), [])

  // The attach generation loop: reopen on flip, recover from the list
  // (never a duplicate create). The attach binds to the tab's IDENTITY: its
  // deps carry the tab id, not the `activeTab` object — `consumeFrame` folds
  // every info update into `tabs`, and an object dep here would abort and
  // reopen the stream on each of those (a self-abort loop that outran the
  // snapshot on every generation).
  const activeTabId = activeTab?.id
  const activeInfo = activeTab?.info
  const restored = useRef(false)
  const [restoreDone, setRestoreDone] = useState(false)
  useEffect(() => {
    if (sessionId === undefined || restored.current) return
    restored.current = true
    let cancelled = false
    void terminalList(rpc, sessionId).then((rows) => {
      if (cancelled) return
      setTabs(rows.map(row => ({ id: row.id, info: row })))
      setActiveId(rows[0]?.id)
      setRestoreDone(true)
    }, (_error: unknown) => {
      if (!cancelled) {
        setStateLine(zh.disconnected)
        setRestoreDone(true)
      }
    })
    return () => { cancelled = true; restored.current = false }
  }, [rpc, sessionId])
  useEffect(() => {
    if (!connected || streams === undefined || activeTabId === undefined || activeInfo === undefined) return
    const controller = new AbortController()
    const info = activeInfo
    setScreen('')
    setDisconnected(false)
    setStateLine(zh.connecting)
    void (async () => {
      try {
        for await (const frame of streams.openTerminalStream(
          'terminal/attach',
          { agentId: sessionId, id: info.id },
          controller.signal,
          uplink,
        )) {
          consumeFrame(frame)
        }
      } catch (error) {
        if (controller.signal.aborted || error instanceof DOMException && error.name === 'AbortError') return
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
    return () => controller.abort()
    // The frame consumer appends output and folds state into the tab.
    function consumeFrame(frame: TerminalFrame): void {
      switch (frame.type) {
        case 'snapshot':
          setScreen(frame.screen)
          setTabs((current) => current.map((tab) =>
            tab.id === frame.info.id ? { ...tab, info: frame.info } : tab))
          setStateLine(undefined)
          break
        case 'output':
          setScreen((current) => current + frame.data)
          break
        case 'state':
          setTabs((current) => current.map((tab) =>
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
  }, [connected, connectionGeneration, streams, activeTabId, sessionId, uplink])

  // Autoscroll the plain-text screen on append.
  useEffect(() => {
    const node = screenRef.current
    if (node !== null) node.scrollTop = node.scrollHeight
  }, [screen])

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
      setTabs((current) => [...current, { id: info.id, info }])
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
    setTabs((current) => current.filter((tab) => tab.id !== identity))
    setActiveId((current) => {
      if (current !== identity) return current
      return tabs.find((tab) => tab.id !== identity)?.id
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
    setTabs((current) => current.map((tab) =>
      tab.id === recovered.id ? { ...tab, info: recovered } : tab))
    setDisconnected(false)
  }

  const onKey = (event: React.KeyboardEvent<HTMLDivElement>): void => {
    if (activeTab === undefined || event.key.length !== 1 && event.key !== 'Enter' && event.key !== 'Backspace') return
    event.preventDefault()
    sequenceRef.current += 1
    const data = event.key === 'Enter' ? '\r' : event.key === 'Backspace' ? '\u007f' : event.key
    pushInput({ type: 'write', sequence: sequenceRef.current, data })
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
          <button type="button" className="dkIconBtn" aria-label={zh.menu}>
            <svg width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" strokeWidth="1.3"><path d="M7.5 3v9M3 7.5h9" strokeLinecap="round" /></svg>
          </button>
        </div>
      </div>
      <div
        className="termScreen"
        ref={screenRef}
        tabIndex={0}
        role="terminal"
        aria-label={zh.title}
        onKeyDown={onKey}
      >
        {screen}
        {activeTab !== undefined && activeTab.info?.state === 'running' && !disconnected
          ? <span className="termCursor" aria-hidden="true">▍</span>
          : null}
      </div>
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
