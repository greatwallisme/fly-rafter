/** The header schedule-catalog face (W4-b; the dsh schedule-ui
 * `schedTrigger`/`schedMenu`/`schedRow`/`schedBody`/`schedTitle`/
 * `schedMetadata`/`schedNextRunRelative`/`schedDeleteButton` geometry;
 * the earlier provenance).
 *
 * The catalog consumes `schedule/catalog` (the bare entry array) +
 * `$events schedule/changed` superseding re-reads (the dsh
 * `createCatalogSource` invalidate arm) and deletes through the 0.4
 * `schedule/edit` `{id, action:'delete'}` face with the in-flight
 * disabled state. The popover's clock ticks only while it is open (the
 * dsh one-second interval arm). Errors render as status rows verbatim —
 * no fabricated rows.
 */

import { useCallback, useEffect, useMemo, useRef, useState, type JSX } from 'react'
import {
  formatScheduleAbsolute,
  formatScheduleFrequency,
  formatScheduleRelative,
  orderScheduleRecords,
  scheduleCatalog,
  scheduleEdit,
  scheduleTaskName,
  type ScheduleCatalogEntry,
} from '../api/schedule.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** The caller type the schedule helpers consume. */
type ScheduleCaller = RpcCaller

/** The refresh trigger the `schedule/changed` edge rides (the catalog
 * re-read subscribes through the component's own event face). */
export interface ScheduleEvents {
  /** Subscribes one `$events` emit; the disposer drops the listener. */
  subscribeChanged(listener: () => void): () => void
}

/** The catalog hook: the records plus the read/deletion state (the dsh
 * `CatalogSnapshot` shape fr serves). */
export function useScheduleCatalog(
  rpc: ScheduleCaller,
  events: ScheduleEvents | undefined,
): {
  records: readonly ScheduleCatalogEntry[]
  status: 'loading' | 'ready' | 'error'
  error: string | undefined
  deleting: readonly string[]
  refresh: () => Promise<void>
  remove: (id: string) => Promise<boolean>
} {
  const [records, setRecords] = useState<readonly ScheduleCatalogEntry[]>([])
  const [status, setStatus] = useState<'loading' | 'ready' | 'error'>('loading')
  const [error, setError] = useState<string | undefined>(undefined)
  const [deleting, setDeleting] = useState<readonly string[]>([])

  const refresh = useCallback(async () => {
    try {
      setRecords(await scheduleCatalog(rpc))
      setStatus('ready')
      setError(undefined)
    } catch (reason) {
      setStatus('error')
      setError(reason instanceof Error && 'code' in reason
        ? `${String(reason.code)}: ${reason.message}`
        : String(reason))
    }
  }, [rpc])

  useEffect(() => {
    void refresh()
  }, [refresh])

  // The `schedule/changed` superseding re-read: a change states that the
  // authoritative set moved, so its read supersedes whatever is in
  // flight instead of joining it (the dsh invalidate arm).
  useEffect(() => {
    if (events === undefined) return
    return events.subscribeChanged(() => { void refresh() })
  }, [events, refresh])

  const remove = useCallback(async (id: string) => {
    if (deleting.includes(id)) return false
    setDeleting((current) => [...current, id])
    try {
      const outcome = await scheduleEdit(rpc, { id, action: 'delete' })
      if (!('deleted' in outcome) || outcome.deleted !== true) {
        setDeleting((current) => current.filter((row) => row !== id))
        return false
      }
      // The authoritative set moved (the durable write), so this
      // readback supersedes (the dsh post-deletion readback arm).
      await refresh()
      setDeleting((current) => current.filter((row) => row !== id))
      return true
    } catch (reason) {
      setDeleting((current) => current.filter((row) => row !== id))
      // A transport-failed delete is not a domain refusal: it surfaces
      // through the same error row the read failures ride (the
      // code-review pin — silent re-enable conflated the two).
      setError(reason instanceof Error && 'code' in reason
        ? `删除失败 ${String(reason.code)}: ${reason.message}`
        : `删除失败: ${String(reason)}`)
      return false
    }
  }, [deleting, refresh, rpc])

  return { records, status, error, deleting, refresh, remove }
}

/** The view's render inputs (the hook's state snapshot plus the clock
 * sample; the pure face the tests pin). */
export interface ScheduleCatalogViewProps {
  records: readonly ScheduleCatalogEntry[]
  status: 'loading' | 'ready' | 'error'
  error: string | undefined
  deleting: readonly string[]
  now: number
  open: boolean
  /** The root element ref (the container's dismissal containment test
   * reads the same element the view renders). */
  rootRef: React.Ref<HTMLDivElement>
  onToggle: () => void
  onRetry: () => void
  onDelete: (id: string) => void
}

/** The header trigger + popover (the sample geometry; the clock sample
 * rides the props, so the pure face renders synchronously). */
export function ScheduleCatalogView(props: ScheduleCatalogViewProps): JSX.Element {
  const { records, status, error, deleting, now, open, rootRef, onToggle, onRetry, onDelete } = props
  const menuRef = useRef<HTMLUListElement | null>(null)
  const rows = useMemo(() => orderScheduleRecords(records, now), [records, now])

  // The trigger renders only when the catalog holds a record or the read
  // failed (dsh `ScheduleCatalogAction`: `if (records.length === 0 && status
  // !== 'error') return null`). An empty host catalog draws no header control
  // — never a permanent clock button; an errored read still surfaces its
  // retry row (the spec's error row is reachable from the cold-boot failure
  // too, where records are empty and status is 'error').
  if (records.length === 0 && status !== 'error') {
    return <div ref={rootRef} className="schedRoot" />
  }

  const known = records.length
  const triggerLabel = known === 0
    ? '定时任务'
    : known === 1 ? '定时任务 1 个' : `定时任务 ${known} 个`

  return (
    <div ref={rootRef} className="schedRoot">
      <button
        type="button"
        className="schedTrigger"
        aria-expanded={open}
        aria-label={triggerLabel}
        title="定时任务"
        onClick={onToggle}
      >
        <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><circle cx="8" cy="8" r="5.8" /><path d="M8 5v3.2l2.2 1.4" strokeLinecap="round" strokeLinejoin="round" /></svg>
      </button>
      {open
        ? (
            <ul ref={menuRef} className="schedMenu" role="dialog" aria-label="定时任务">
              {status === 'loading' && <li className="schedRow" role="status">读取中</li>}
              {status === 'error' && (
                <li className="schedRow">
                  <span role="alert">{error ?? '读取失败'}</span>
                  <button type="button" onClick={onRetry}>重试</button>
                </li>
              )}
              {rows.map((record) => {
                const overdue = Date.parse(record.scheduledAt) <= now
                return (
                  <li
                    key={record.id}
                    className={overdue ? 'schedRow schedRowTask schedRowOverdue' : 'schedRow schedRowTask'}
                  >
                    <span className="schedBody">
                      <span className="schedTitle">{scheduleTaskName(record)}</span>
                      <span className={overdue ? 'schedMetadata schedMetadataOverdue' : 'schedMetadata'}>
                        <span>{formatScheduleFrequency(record)}</span>
                      </span>
                      <span className={overdue ? 'schedMetadata schedMetadataOverdue' : 'schedMetadata'}>
                        <span>下次运行 </span>
                        <time dateTime={record.scheduledAt}>{formatScheduleAbsolute(record.scheduledAt)}</time>
                        <span className="schedNextRunRelative">· {formatScheduleRelative(record.scheduledAt, now)}</span>
                      </span>
                    </span>
                    <button
                      type="button"
                      className="schedDeleteButton"
                      aria-label={`删除 ${scheduleTaskName(record)}`}
                      title={deleting.includes(record.id) ? '删除中' : '删除'}
                      disabled={deleting.includes(record.id)}
                      onClick={() => onDelete(record.id)}
                    >
                      <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M2.5 4h9M5.5 4V2.8h3V4M3.5 4l.6 7.2h5.8l.6-7.2" strokeLinecap="round" strokeLinejoin="round" /></svg>
                    </button>
                  </li>
                )
              })}
            </ul>
          )
        : null}
    </div>
  )
}


/** The wired container: the hook state, the open clock, the outside-
 * pointer dismissal, and the deletion/retry callbacks into the pure
 * view (the dsh ScheduleCatalogAction composition). */
export function ScheduleCatalog(props: {
  rpc: ScheduleCaller
  events: ScheduleEvents | undefined
}): JSX.Element {
  const { records, status, error, deleting, refresh, remove } =
    useScheduleCatalog(props.rpc, props.events)
  const [open, setOpen] = useState(false)
  const [now, setNow] = useState(() => Date.now())
  const rootRef = useRef<HTMLDivElement | null>(null)

  // The popover's clock ticks while it is open (the dsh arm) — never
  // while closed, so a hidden menu burns no timers.
  useEffect(() => {
    if (!open) return
    setNow(Date.now())
    const timer = setInterval(() => { setNow(Date.now()) }, 1_000)
    return () => { clearInterval(timer) }
  }, [open])

  // Outside-pointer dismissal (the dsh useDismissOnOutsidePointer arm).
  useEffect(() => {
    if (!open) return
    const dismiss = (event: PointerEvent) => {
      const root = rootRef.current
      if (root !== null && root.contains(event.target as Node)) return
      setOpen(false)
    }
    document.addEventListener('pointerdown', dismiss)
    return () => { document.removeEventListener('pointerdown', dismiss) }
  }, [open])

  return (
    <ScheduleCatalogView
      records={records}
      status={status}
      error={error}
      deleting={deleting}
      now={now}
      open={open}
      rootRef={rootRef}
      onToggle={() => {
        setNow(Date.now())
        setOpen((current) => !current)
      }}
      onRetry={() => { void refresh() }}
      onDelete={(id) => { void remove(id) }}
    />
  )
}
