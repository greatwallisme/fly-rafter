/** Live subagent catalogue tree (dsh SubagentHeaderLineage/CatalogRows). */
import { useCallback, useEffect, useRef, useState, type JSX } from 'react'
import { activityDuration, formatDuration, formatExactDuration, formatTokens, subagentTimingOf,
  tokenTotal, tokenUsageOf } from '../components/subagent-activity.ts'
import { useProjection } from './hooks.ts'
import { projectionStores } from './projections.ts'
import { refreshSessionProjections } from '../api/projection-refresh.ts'
import { catalogueOf, joinActivity, type SubagentRow } from '../api/subagents.ts'
import type { SessionSummaryRow } from '../api/rpc.ts'
import type { RpcCaller } from '../transport/rpc.ts'
export interface SubagentTreeProps {
  readonly rootSessionId: string, readonly currentSessionId?: string
  readonly rows: readonly SessionSummaryRow[], readonly rpc: RpcCaller
  readonly onOpenChild: (id: string) => void, readonly onOpenAside: (id: string) => void
}

export function SubagentTree(props: SubagentTreeProps): JSX.Element {
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set())
  const [clock, setClock] = useState(Date.now())
  const [failed, setFailed] = useState<ReadonlySet<string>>(new Set())
  const refreshVersion = useRef(0)
  const [, setVersion] = useState(0)
  const refreshControllers = useRef(new Map<string, AbortController>())
  useEffect(() => () => {
    refreshVersion.current += 1
    for (const controller of refreshControllers.current.values()) controller.abort()
    refreshControllers.current.clear()
  }, [])
  useProjection(props.rootSessionId, 'subagentCatalog')
  const running = props.rows.some(row => row.running)
  useEffect(() => {
    if (!running) return
    const timer = setInterval(() => { setClock(Date.now()) }, 1000)
    return () => { clearInterval(timer) }
  }, [running])
  const refresh = useCallback((id: string): void => {
    const generation = ++refreshVersion.current
    refreshControllers.current.get(id)?.abort()
    const controller = new AbortController()
    refreshControllers.current.set(id, controller)
    setFailed(current => { const next = new Set(current); next.delete(id); return next })
    void refreshSessionProjections(props.rpc, id, controller.signal).then(() => {
      if (!controller.signal.aborted && generation === refreshVersion.current) setVersion(current => current + 1)
    }).catch(() => {
      if (!controller.signal.aborted && generation === refreshVersion.current) setFailed(current => new Set(current).add(id))
    }).finally(() => { if (refreshControllers.current.get(id) === controller) refreshControllers.current.delete(id) })
  }, [props.rpc])
  const renderLevel = (parentId: string, level: number): JSX.Element => {
    const raw = projectionStores.store(parentId).get('subagentCatalog')
    const entries = catalogueOf(raw)
    if (failed.has(parentId)) return <div className="saError" role="alert"><span>无法加载子智能体</span>
      <button type="button" className="saRefresh" onClick={() => { refresh(parentId) }}>重试</button></div>
    if (entries === undefined) return <div className="saNotice" role="status">正在加载子智能体…</div>
    const catalog = joinActivity(entries, id => props.rows.find(row => row.sessionId === id)?.running)
    const reserve = catalog.some(entry => entry.mode !== 'external' && catalogueOf(projectionStores.store(entry.id).get('subagentCatalog'))?.length !== 0)
    return <>{catalog.map((entry: SubagentRow) => {
      const child = catalogueOf(projectionStores.store(entry.id).get('subagentCatalog'))
      const expandable = entry.mode !== 'external' && child?.length !== 0
      const open = expandable && expanded.has(entry.id)
      const current = props.currentSessionId === entry.id
      const summary = props.rows.find(row => row.sessionId === entry.id)
      const timing = subagentTimingOf(projectionStores.store(entry.id).get('subagentTiming'))
      const usage = tokenUsageOf(projectionStores.store(entry.id).get('tokenUsage'))
      const total = tokenTotal(usage)
      const duration = activityDuration(timing, entry.activity === 'running', clock)
      const complete = entry.activity === 'inactive' && timing?.lastTurnCompleted === true
      const mode = entry.mode === 'external' ? '外部任务' : entry.mode === 'unknown' ? '模式未知'
        : entry.mode === 'one-shot' ? '一次性' : '可继续'
      const activity = entry.activity === 'running' ? '正在运行' : complete ? '已完成' : '当前未运行'
      const label = entry.label ?? entry.id
      const secondary = [summary?.title, mode, activity].filter(value => value !== undefined).join(' · ')
      const metrics = [total === undefined ? undefined : `${formatTokens(total)} tok`,
        duration === undefined ? undefined : formatExactDuration(duration)].filter(value => value !== undefined).join(' · ')
      return <div key={entry.id} className="saNode">
        <div className="saRow" role="treeitem" aria-level={level} aria-current={current || undefined}
          aria-disabled={entry.mode === 'external' || undefined} aria-expanded={expandable ? open : undefined}
          aria-label={[label, secondary, metrics].join(' ')} tabIndex={entry.mode === 'external' ? -1 : 0}
          onClick={() => { if (entry.mode !== 'external') props.onOpenChild(entry.id) }}
          onKeyDown={event => {
            if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); if (entry.mode !== 'external') props.onOpenChild(entry.id) }
            if ((event.key === 'ArrowRight' && !open) || (event.key === 'ArrowLeft' && open)) {
              event.preventDefault()
              setExpanded(old => { const next = new Set(old); if (open) { for (const id of old) if (id === entry.id) next.delete(id) } else next.add(entry.id); return next })
              refresh(entry.id)
            }
          }}>
          {expandable ? <button type="button" tabIndex={-1} aria-label={`${open ? '收起' : '展开'} ${label} 的下级子智能体`}
            className={`saDisclosure${open ? ' saDisclosureOpen' : ''}`} onClick={event => {
              event.stopPropagation()
              setExpanded(old => { const next = new Set(old); if (open) { for (const id of old) if (id === entry.id) next.delete(id) } else next.add(entry.id); return next })
              refresh(entry.id)
            }}><ChevronRight /></button> : reserve ? <span className="saDisclosureSpace" /> : null}
          <div className="saClickarea"><span className="saRowActivitySlot"><span className={`stateDot ${entry.activity === 'running' ? 'dotRunning' : complete ? 'dotDone' : 'dotIdle'}`} /></span>
            <span className="saContent"><span className={current ? 'saLabel saCurrentLabel' : 'saLabel'}>{label}</span><span className="saSummary">{secondary}</span></span>
            {metrics === '' ? null : <span className="saMetrics">{total === undefined ? null : <span>{formatTokens(total)} tok</span>}
              {duration === undefined ? null : <span title={`总活跃耗时：${formatExactDuration(duration)}`}>{formatDuration(duration)}</span>}</span>}
            {!current && entry.mode !== 'external' ? <button type="button" className="saSidebarButton" aria-label={`在侧边栏打开 ${label}`}
              onClick={event => { event.stopPropagation(); props.onOpenAside(entry.id) }}><ChevronRight /></button> : null}
          </div>
        </div>
        {open ? <div className="saChildren" role="group" aria-busy={child === undefined}>{renderLevel(entry.id, level + 1)}</div> : null}
      </div>
    })}</>
  }
  return <div className="saMenuBody" role="tree" aria-label="子智能体会话">{renderLevel(props.rootSessionId, 1)}</div>
}
function ChevronRight(): JSX.Element {
  return <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m4.5 3 3 3-3 3" strokeLinecap="round" strokeLinejoin="round" /></svg>
}
