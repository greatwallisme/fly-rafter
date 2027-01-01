/** The Automation tasks main panel (LEDGER B4 list + B5 "New" action).
 *
 * dsh opens Automation tasks as a center panel (`dom/05-automation-empty.html`):
 * `All / Enabled / Inactive` filter tabs, a search field, and a `New` button;
 * opening a row shows its detail. The New button does NOT open a creation
 * form — dsh's `TaskManagerPage` "deliberately has no creation form of its own"
 * (`onNewTask` starts a new Session where the user asks the model to schedule a
 * reminder). This mirror reads the real `schedule.catalog` host catalog (the
 * same source the header catalog uses) and filters/searches it; `New` starts a
 * fresh session via the caller's `onNewTask`. An unrecognized/empty catalog
 * renders the honest empty state — no fabricated task rows.
 */

import { useMemo, useState, type JSX } from 'react'
import {
  formatScheduleFrequency,
  formatScheduleRelative,
  orderScheduleRecords,
  scheduleEdit,
  scheduleHistory,
  scheduleTargetSessionId,
  scheduleTaskName,
  type ScheduleCatalogEntry,
  type ScheduleDeliveryRecord,
} from '../../api/schedule.ts'
import { useScheduleCatalog, type ScheduleEvents } from '../ScheduleCatalog.tsx'
import type { RpcCaller } from '../../transport/rpc.ts'

/** The status filter the panel offers. */
type StatusFilter = 'all' | 'active' | 'inactive'

/** Props for the automation panel. */
export interface AutomationPanelProps {
  readonly rpc: RpcCaller
  readonly events: ScheduleEvents | undefined
  /** The `New` action: dsh starts a new session (no creation form). */
  readonly onNewTask: () => void
  /** Open the task's original session (the dsh detail's session link). */
  readonly onOpenSession?: (sessionId: string) => void
}

/** The filter button row copy. */
const FILTERS: readonly { readonly id: StatusFilter, readonly label: string }[] = [
  { id: 'all', label: '全部' },
  { id: 'active', label: '已启用' },
  { id: 'inactive', label: '未启用' },
]

/** One catalog row's filter/search predicate (0.4 statuses: active,
 * paused, ended — the inactive tab matches paused and ended). */
function matches(record: ScheduleCatalogEntry, filter: StatusFilter, query: string): boolean {
  if (filter === 'active' && record.status !== 'active') return false
  if (filter === 'inactive' && record.status === 'active') return false
  const needle = query.trim().toLowerCase()
  if (needle === '') return true
  const sessionId = (scheduleTargetSessionId(record) ?? '').toLowerCase()
  return record.title.toLowerCase().includes(needle)
    || record.prompt.toLowerCase().includes(needle)
    || sessionId.includes(needle)
}

/** The zh status label of one catalog entry. */
function statusLabel(status: ScheduleCatalogEntry['status']): string {
  switch (status) {
    case 'active':
      return '已启用'
    case 'paused':
      return '已暂停'
    case 'ended':
      return '未启用'
  }
}

/** The Automation center panel. */
export function AutomationPanel(props: AutomationPanelProps): JSX.Element {
  const { records, status, error, refresh } = useScheduleCatalog(props.rpc, props.events)
  const [filter, setFilter] = useState<StatusFilter>('all')
  const [query, setQuery] = useState('')
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null)
  const [deleting, setDeleting] = useState(false)
  const [history, setHistory] = useState<readonly ScheduleDeliveryRecord[] | null>(null)
  const [historyError, setHistoryError] = useState<string | null>(null)
  const now = Date.now()
  const rows = useMemo(
    () => orderScheduleRecords(records.filter((record) => matches(record, filter, query)), now),
    [records, filter, query, now],
  )
  const selected = selectedId === null
    ? undefined
    : rows.find(record => record.id === selectedId) ?? records.find(record => record.id === selectedId)
  const selectedSession = selected === undefined ? undefined : scheduleTargetSessionId(selected)
  const emptyTitle = records.length === 0
    ? '暂无任务。在你的会话中创建的任务会显示在这里。'
    : filter === 'inactive' && query.trim() === ''
      ? '暂无未启用的任务'
      : '没有匹配的任务'

  const selectRecord = (id: string): void => {
    setSelectedId(id)
    setConfirmDeleteId(null)
    setHistory(null)
    setHistoryError(null)
  }

  const loadHistory = async (record: ScheduleCatalogEntry): Promise<void> => {
    setHistory(null)
    setHistoryError(null)
    try {
      const result = await scheduleHistory(props.rpc, record.id, 20)
      if ('code' in result) {
        setHistoryError(result.code === 'schedule_not_found' ? '任务不存在' : '投递记录游标失效')
        return
      }
      setHistory(result.records)
    } catch (reason) {
      setHistoryError(reason instanceof Error ? reason.message : String(reason))
    }
  }

  const deleteSelected = async (record: ScheduleCatalogEntry): Promise<void> => {
    if (deleting) return
    setDeleting(true)
    setHistoryError(null)
    try {
      const result = await scheduleEdit(props.rpc, { id: record.id, action: 'delete' })
      if (!('deleted' in result) || result.deleted !== true) {
        const conflicted = 'code' in result && result.code === 'schedule_conflict'
        setHistoryError(conflicted ? '删除失败：任务已变更' : '删除失败：任务不存在')
        return
      }
      await refresh()
      setSelectedId(null)
      setConfirmDeleteId(null)
    } catch (reason) {
      setHistoryError(reason instanceof Error ? reason.message : String(reason))
    } finally {
      setDeleting(false)
    }
  }

  return (
    <div className="automationPage" data-testid="automation-page">
      <div className="automationHeading">
        <h1 className="automationHeadingTitle">自动化任务</h1>
        <button type="button" className="automationNew" onClick={props.onNewTask}>
          <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true"><path d="M7 2.5v9M2.5 7h9" strokeLinecap="round" /></svg>
          新建
        </button>
      </div>
      <div className="automationFilters" role="group" aria-label="状态筛选">
        {FILTERS.map((entry) => {
          const active = entry.id === filter
          return (
            <button
              key={entry.id}
              type="button"
              className={active ? 'automationFilter automationFilterActive' : 'automationFilter'}
              aria-pressed={active}
              onClick={() => { setFilter(entry.id) }}
            >
              {entry.label}
            </button>
          )
        })}
      </div>
      <label className="automationSearch">
        <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><circle cx="6.2" cy="6.2" r="3.9" /><path d="m9.4 9.4 2.6 2.6" strokeLinecap="round" /></svg>
        <input
          type="search"
          placeholder="搜索自动化任务"
          aria-label="搜索自动化任务"
          value={query}
          onChange={(event) => { setQuery(event.currentTarget.value) }}
        />
        {query !== ''
          ? (
              <button
                type="button"
                className="automationSearchClear"
                aria-label="清除搜索"
                onClick={() => { setQuery('') }}
              >
                ×
              </button>
            )
          : null}
      </label>
      {status === 'error'
        ? (
            <div className="automationError" role="alert">
              <span>{error ?? '读取失败'}</span>
              <button type="button" onClick={() => { void refresh() }}>重试</button>
            </div>
          )
        : null}
      {status === 'ready' && rows.length === 0
        ? (
            <div className="automationEmpty" role="status">
              <svg className="automationEmptyGlyph" width="26" height="26" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.2" aria-hidden="true"><circle cx="8" cy="8" r="5.8" /><path d="M8 5v3.2l2.2 1.4" strokeLinecap="round" strokeLinejoin="round" /></svg>
              <p>{emptyTitle}</p>
              <button type="button" className="automationEmptyAction" onClick={props.onNewTask}>新建自动化任务</button>
            </div>
          )
        : null}
      <ul className="automationList" aria-busy={status === 'loading'}>
        {rows.map((record) => (
          <li key={record.id} className="automationRow" data-status={record.status}>
            <button
              type="button"
              className="automationRowButton"
              aria-expanded={selectedId === record.id}
              aria-controls={selectedId === record.id ? 'automation-detail' : undefined}
              onClick={() => { selectRecord(record.id) }}
            >
              <span className="automationRowGlyph" aria-hidden="true">
                <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3"><circle cx="8" cy="8" r="5.8" /><path d="M8 5v3.2l2.2 1.4" strokeLinecap="round" strokeLinejoin="round" /></svg>
              </span>
              <span className="automationRowMain">
                <span className="automationRowTitle">{scheduleTaskName(record)}</span>
                <span className="automationRowMeta">
                  {record.status !== 'active' ? <span className="automationTag">{statusLabel(record.status)}</span> : null}
                  <span>{formatScheduleFrequency(record)}</span>
                  {record.status === 'active'
                    ? <span>下次 <time dateTime={record.scheduledAt}>{formatScheduleRelative(record.scheduledAt, now)}</time></span>
                    : null}
                </span>
              </span>
            </button>
          </li>
        ))}
      </ul>
      {selected !== undefined
        ? (
            <section className="automationDetail" id="automation-detail" aria-label="任务详情">
              <header className="automationDetailHeader">
                <h2>{scheduleTaskName(selected)}</h2>
                <button type="button" className="automationDetailClose" aria-label="关闭任务详情" onClick={() => { setSelectedId(null) }}>×</button>
              </header>
              <dl className="automationDetailMeta">
                <div><dt>状态</dt><dd>{statusLabel(selected.status)}</dd></div>
                <div><dt>频率</dt><dd>{formatScheduleFrequency(selected)}</dd></div>
                <div><dt>下次运行</dt><dd>{formatScheduleRelative(selected.scheduledAt, now)}</dd></div>
                <div><dt>会话</dt><dd>{selectedSession ?? '—'}</dd></div>
              </dl>
              <p className="automationDetailPrompt">{selected.prompt}</p>
              <div className="automationDetailActions">
                {props.onOpenSession === undefined || selectedSession === undefined
                  ? null
                  : (
                      <button type="button" onClick={() => { props.onOpenSession?.(selectedSession) }}>
                        打开会话
                      </button>
                    )}
                <button type="button" onClick={() => { void loadHistory(selected) }}>投递记录</button>
                {confirmDeleteId === selected.id
                  ? (
                      <>
                        <button type="button" disabled={deleting} onClick={() => { void deleteSelected(selected) }}>确认删除</button>
                        <button type="button" disabled={deleting} onClick={() => { setConfirmDeleteId(null) }}>取消</button>
                      </>
                    )
                  : (
                      <button type="button" onClick={() => { setConfirmDeleteId(selected.id) }}>删除</button>
                    )}
              </div>
              {historyError === null ? null : <p className="automationDetailError" role="alert">{historyError}</p>}
              {history === null
                ? null
                : history.length === 0
                  ? <p className="automationDetailEmpty">暂无投递记录</p>
                  : (
                      <ul className="automationHistory">
                        {history.map((record, index) => (
                          <li key={`${record.scheduledAt}:${String(index)}`}>
                            <span>{record.deliveredAt}</span>
                            <span>{record.scheduledAt}</span>
                          </li>
                        ))}
                      </ul>
                    )}
            </section>
          )
        : null}
    </div>
  )
}
