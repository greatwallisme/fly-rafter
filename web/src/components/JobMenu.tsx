// Rust guideline compliant 2026-11-26
/** The background-jobs menu (W4-c; the sample's `jobTrigger`/`jobMenu`
 * geometry in roster.css — `jobRow`/`jobMain`/`jobPrimary`/`jobLabel`/
 * `jobSecondary`/`jobKind`/`jobStatus`/`jobDuration`/`jobStop`).
 *
 * The roster rides the `job/list` mux stream (whole-set replacement
 * frames); the header trigger counts the live rows and the menu lists
 * them with the ui-jobs zh dictionary verbatim. The stop button runs
 * the two-click confirm (the dsh `kill.confirm` arm) and surfaces the
 * failure honestly; the settled section folds by default.
 */

import { useEffect, useRef, useState } from 'react'
import { jobKill, type JobView, type JobStreams } from '../api/jobs.ts'
import type { RpcCaller } from '../transport/rpc.ts'

/** The zh dictionary (ui-jobs `locales.ts` verbatim; the keys the
 * menu surface consumes). */
const zh = {
  countLive: (count: number): string => `${count} 个后台任务运行中`,
  countIdle: (count: number): string => `${count} 个后台任务`,
  listAria: '后台任务',
  sectionLive: '进行中',
  sectionSettled: (count: number): string => `已结束 ${count}`,
  killStop: (label: string): string => `停止任务 ${label}`,
  killConfirm: '再次点击确认停止',
  killFailed: '停止失败',
  statusRunning: '运行中',
  statusStopping: '正在停止',
  statusCompleted: '已完成',
  statusKilled: '已取消',
  statusFailed: '已失败',
} as const

/** The status word (the dsh status.* keys). */
function statusWord(status: JobView['status']): string {
  switch (status) {
    case 'running': return zh.statusRunning
    case 'stopping': return zh.statusStopping
    case 'completed': return zh.statusCompleted
    case 'killed': return zh.statusKilled
    case 'failed': return zh.statusFailed
  }
}

/** The state-dot class (the sample's dotRunning/dotCompleted family). */
function dotClass(status: JobView['status']): string {
  if (status === 'running' || status === 'stopping') return 'stateDot dotRunning jobRowDot'
  if (status === 'completed' || status === 'killed') return 'stateDot dotCompleted jobRowDot'
  return 'stateDot dotFailed jobRowDot'
}

/** The duration line (the dsh duration.seconds/minutes/hours arms). */
export function jobDuration(job: JobView, now: number): string {
  const end = job.finishedAt ?? now
  const seconds = Math.max(1, Math.floor((end - job.startedAt) / 1000))
  if (seconds < 60) return `${seconds}秒`
  const minutes = Math.floor(seconds / 60)
  const rest = seconds % 60
  if (minutes < 60) return `${minutes}分${rest}秒`
  const hours = Math.floor(minutes / 60)
  return `${hours}小时${minutes % 60}分`
}

/** The menu's own props (the rpc face for the kill and the mux face
 * for the roster stream). */
export interface JobMenuProps {
  readonly rpc: RpcCaller
  readonly streams: JobStreams | undefined
  readonly sessionId: string | undefined
}

/** The pure view's render inputs (the container's state snapshot plus the
 * expanded/confirming/failed selections; the face the tests pin without a
 * DOM environment). */
export interface JobMenuViewProps {
  readonly jobs: readonly JobView[]
  readonly open: boolean
  readonly confirming: string | undefined
  readonly failed: string | undefined
  readonly settledExpanded: boolean
  readonly now: number
  readonly rootRef: React.Ref<HTMLDivElement>
  readonly onToggle: () => void
  readonly onStop: (job: JobView) => void
  readonly onToggleSettled: () => void
}

/** The header trigger + popover (the sample's composerSeat top row). Renders
 * nothing while the roster is empty (dsh `JobListAction`:
 * `if (visibleCount === 0) return null`) — an empty job list draws no header
 * control, never a permanent "0" button. */
export function JobMenuView(props: JobMenuViewProps): React.ReactNode {
  const { jobs, open, confirming, failed, settledExpanded, now, rootRef, onToggle, onStop, onToggleSettled } = props
  if (jobs.length === 0) return null
  const live = jobs.filter((job) => job.status === 'running' || job.status === 'stopping')
  const settled = jobs.filter((job) => job.status !== 'running' && job.status !== 'stopping')

  return (
    <div ref={rootRef} style={{ position: 'relative', display: 'inline-block' }}>
      <button
        type="button"
        className="jobTrigger"
        id="jobTrigger"
        aria-expanded={open}
        aria-label={live.length > 0 ? zh.countLive(live.length) : zh.countIdle(jobs.length)}
        onClick={onToggle}
      >
        {live.length > 0 ? <span className="stateDot dotRunning jobTriggerDot" aria-hidden="true" /> : null}
        <span className="jobCount">{jobs.length}</span>
        <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="m3 4.5 3 3 3-3" strokeLinecap="round" strokeLinejoin="round" /></svg>
      </button>
      {open
        ? (
            <div className="jobMenu" role="dialog" aria-label={zh.listAria}>
              <ul className="jobMenuBody">
                {live.length > 0 ? <li className="jobSectionHeader" aria-hidden="true">{zh.sectionLive}</li> : null}
                {live.map((job) => (
                  <li className="jobRowLine" key={job.id}>
                    <div className="jobRow">
                      <span className={dotClass(job.status)} aria-hidden="true" />
                      <span className="jobMain">
                        <span className="jobPrimary"><span className="jobLabel" title={job.label}>{job.label}</span></span>
                        <span className="jobSecondary">
                          <span className="jobKind">{job.kind}</span>
                          <span className="jobStatus">{statusWord(job.status)}</span>
                          <span className="jobDuration">{jobDuration(job, now)}</span>
                        </span>
                      </span>
                      <span className="jobChevronBox" aria-hidden="true"><svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="1.4"><path d="m3 4.5 3 3 3-3" strokeLinecap="round" strokeLinejoin="round" /></svg></span>
                    </div>
                    <button
                      type="button"
                      className="jobStop"
                      aria-label={zh.killStop(job.label)}
                      title={confirming === job.id ? zh.killConfirm : zh.killStop(job.label)}
                      onClick={() => { onStop(job) }}
                    >
                      <svg width="10" height="10" viewBox="0 0 10 10" fill="currentColor" aria-hidden="true"><rect x="2" y="2" width="6" height="6" rx="1" /></svg>
                    </button>
                    {failed === job.id ? <span className="jobStatus">{zh.killFailed}</span> : null}
                  </li>
                ))}
                {settled.length > 0
                  ? (
                      <>
                        <li className="jobSectionHeader">
                          <button
                            type="button"
                            className="sectionToggle"
                            aria-expanded={settledExpanded}
                            onClick={onToggleSettled}
                          >
                            {zh.sectionSettled(settled.length)}
                          </button>
                        </li>
                        {settledExpanded
                          ? settled.map((job) => (
                              <li className="jobRowLine" key={job.id}>
                                <div className="jobRow jobRowSettled">
                                  <span className={dotClass(job.status)} aria-hidden="true" />
                                  <span className="jobMain">
                                    <span className="jobPrimary"><span className="jobLabel" title={job.label}>{job.label}</span></span>
                                    <span className="jobSecondary">
                                      <span className="jobKind">{job.kind}</span>
                                      <span className="jobStatus">{statusWord(job.status)}</span>
                                      <span className="jobDuration">{jobDuration(job, now)}</span>
                                    </span>
                                  </span>
                                </div>
                              </li>
                            ))
                          : null}
                      </>
                    )
                  : null}
              </ul>
            </div>
          )
        : null}
    </div>
  )
}

/** The wired container: the roster stream, the open clock, outside-pointer
 * dismissal, and the two-click stop confirm, delegating the pure render to
 * {@link JobMenuView}. */
export function JobMenu({ rpc, streams, sessionId }: JobMenuProps): React.ReactNode {
  const [jobs, setJobs] = useState<readonly JobView[]>([])
  const [open, setOpen] = useState(false)
  const [confirming, setConfirming] = useState<string | undefined>(undefined)
  const [failed, setFailed] = useState<string | undefined>(undefined)
  const [settledExpanded, setSettledExpanded] = useState(false)
  const rootRef = useRef<HTMLDivElement | null>(null)

  // The roster generation: one whole-set replacement per frame; the
  // caller re-runs on connection flip (the schedule catalog judgment).
  useEffect(() => {
    if (streams === undefined || sessionId === undefined || sessionId === '') return
    const controller = new AbortController()
    void (async () => {
      try {
        for await (const frame of streams.openJobStream('job/list', { sessionId }, controller.signal)) {
          if (frame.type === 'rows') setJobs(frame.jobs)
        }
      } catch {
        // The generation ended (a flip or a refusal); the next effect
        // run reopens — the roster never fabricates rows here.
      }
    })()
    return () => controller.abort()
  }, [streams, sessionId])

  // The one-second clock drives only the live durations (the schedule
  // catalog's expanded-clock judgment).
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    if (!open) return
    const timer = window.setInterval(() => setNow(Date.now()), 1000)
    return () => window.clearInterval(timer)
  }, [open])

  // Dismiss on outside click (the schedule menu's rootRef judgment).
  useEffect(() => {
    if (!open) return
    const dismiss = (event: MouseEvent): void => {
      if (rootRef.current !== null && !rootRef.current.contains(event.target as Node)) {
        setOpen(false)
        setConfirming(undefined)
      }
    }
    document.addEventListener('mousedown', dismiss)
    return () => document.removeEventListener('mousedown', dismiss)
  }, [open])

  const stop = async (job: JobView): Promise<void> => {
    if (sessionId === undefined) return
    if (confirming !== job.id) {
      setConfirming(job.id)
      return
    }
    setConfirming(undefined)
    try {
      await jobKill(rpc, sessionId, job.id)
      setFailed(undefined)
    } catch {
      setFailed(job.id)
    }
  }

  return (
    <JobMenuView
      jobs={jobs}
      open={open}
      confirming={confirming}
      failed={failed}
      settledExpanded={settledExpanded}
      now={now}
      rootRef={rootRef}
      onToggle={() => { setOpen((value) => !value); setConfirming(undefined) }}
      onStop={(job) => { void stop(job) }}
      onToggleSettled={() => setSettledExpanded((value) => !value)}
    />
  )
}
