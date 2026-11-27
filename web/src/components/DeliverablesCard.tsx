/** The deliverables cards (W5-e-3; the sample's `presentedCard` +
 * `changedFilesCard` transcribed value-for-value from
 * `doc/appendix-web-sample/app.js` and `roster.css`).
 *
 * Both cards ride one closing turn's data: the presented rows come from the
 * durable `deliverables/presented` events, and the changed-files summary is
 * fetched per turn from `/api/changes.summary` once an `workspace/changes`
 * announcement names its sequence. Neither card fabricates a row: a turn
 * with no presented files renders no presented card, and a summary the route
 * no longer serves (404) renders no changed-files card.
 *
 * The open affordance reports what actually happened. fr has no native
 * desktop opener, so `/api/present.open` answers `409` by construction
 * (PRD 19.2 item 59(7)); the card surfaces that refusal text through the
 * toast instead of implying the file opened.
 */

import { useEffect, useState, type JSX } from 'react'
import { appStore } from '../state/app-store.ts'
import {
  fetchChangesSummary,
  requestPresentedOpen,
  type ChangesSummary,
  type PresentedRow,
  type TurnDeliverables,
} from '../api/deliverables.ts'

/** The number of presented files shown before the collapse toggle (the dsh
 * `COLLAPSED_PRESENTED_COUNT`). */
const COLLAPSED_PRESENTED_COUNT = 4

/** The number of changed-file rows shown before the collapse toggle (the dsh
 * `COLLAPSED_ROWS`). */
const COLLAPSED_CHANGED_ROWS = 4

/** The changed-files preview hint the sample carries (the dsh
 * `presented.preview` copy). */
const PREVIEW_HINT = '在侧边栏预览'

/** The file glyph the sample uses for a presented card and a changed-files
 * tile (the same document glyph). */
function FileGlyph(): JSX.Element {
  return (
    <svg width="18" height="18" viewBox="0 0 18 18" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
      <path d="M4.5 2.5h6l3 3v10h-9z" strokeLinejoin="round" />
      <path d="M10.5 2.5v3h3" strokeLinejoin="round" />
    </svg>
  )
}

/** The file-extension tag (the dsh `fileExtension(name).toUpperCase()`, falling
 * back to the `presented.file` copy `文件`). */
export function fileTagOf(path: string): string {
  const name = path.slice(Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\')) + 1)
  const dot = name.lastIndexOf('.')
  if (dot <= 0 || dot === name.length - 1) return '文件'
  return name.slice(dot + 1).toUpperCase()
}

/** One presented card (the sample's `presentedCard`). */
function PresentedCard(props: {
  readonly sessionId: string
  readonly row: PresentedRow
}): JSX.Element {
  const { sessionId, row } = props
  const name = row.path.slice(Math.max(row.path.lastIndexOf('/'), row.path.lastIndexOf('\\')) + 1)
  const tag = fileTagOf(row.path)
  const description = row.description === undefined || row.description.trim() === ''
    ? tag
    : row.description.trim()
  const open = (): void => {
    void requestPresentedOpen(sessionId, row.seq, row.index).then((outcome) => {
      if (outcome.kind === 'opened') return
      if (outcome.kind === 'refused') {
        appStore.toast(`无法打开 ${name}：${outcome.text}`)
        return
      }
      appStore.toast(`无法打开 ${name}：${outcome.reason}`)
    })
  }
  return (
    <div className="presentedCard" data-presented-file="">
      <span className="presentedCardIcon" aria-hidden="true"><FileGlyph /></span>
      <span className="presentedFileBody">
        <span className="presentedFileName" title={row.path}>{name}</span>
        <span className="presentedFileDesc">{description}</span>
      </span>
      <span className="presentedCardActions">
        <button type="button" className="planCardOpen" onClick={open}>打开</button>
      </span>
    </div>
  )
}

/** The presented-files group for one turn (the dsh `Deliverables`
 * presented-row band with its own collapse toggle). */
function PresentedGroup(props: {
  readonly sessionId: string
  readonly rows: readonly PresentedRow[]
}): JSX.Element {
  const [expanded, setExpanded] = useState(false)
  const collapsible = props.rows.length > COLLAPSED_PRESENTED_COUNT
  const shown = collapsible && !expanded ? props.rows.slice(0, COLLAPSED_PRESENTED_COUNT) : props.rows
  return (
    <div className="planCards" data-presented-files-row="">
      {shown.map((row) => (
        <PresentedCard
          key={`${String(row.seq)}:${String(row.index)}`}
          sessionId={props.sessionId}
          row={row}
        />
      ))}
      {collapsible
        ? (
            <button
              type="button"
              className="changedFilesToggle"
              aria-expanded={expanded}
              aria-label={expanded
                ? '收起交付文件列表'
                : `展开全部 ${String(props.rows.length)} 个交付文件`}
              onClick={() => { setExpanded((value) => !value) }}
            >
              <span>{expanded ? '收起' : `全部 ${String(props.rows.length)} 个文件`}</span>
            </button>
          )
        : null}
    </div>
  )
}

/** One changed-files card (the sample's `changedFilesCard`). A single-file
 * turn renders only the header (the dsh single-file arm). */
function ChangedFilesCard(props: {
  readonly summary: ChangesSummary
}): JSX.Element {
  const [expanded, setExpanded] = useState(false)
  const { summary } = props
  const singleFile = summary.total === 1 ? summary.files[0] : undefined
  const foldable = summary.files.length > COLLAPSED_CHANGED_ROWS
  const rows = foldable && !expanded ? summary.files.slice(0, COLLAPSED_CHANGED_ROWS) : summary.files
  const counts = (added: number, deleted: number): JSX.Element => (
    <>
      <span className="added">{`+${String(added)}`}</span>
      <span className="deleted">{`-${String(deleted)}`}</span>
    </>
  )
  const stat = (file: { readonly binary?: boolean, readonly oversized?: boolean, readonly added: number, readonly deleted: number }): JSX.Element => (
    file.binary === true ? <>二进制</> : file.oversized === true ? <>过大</> : counts(file.added, file.deleted)
  )
  return (
    <div className="changedFilesCard" data-changed-files="" data-single={singleFile === undefined ? undefined : true}>
      <div className="changedFilesHeader">
        <span className="changedFilesTile" aria-hidden="true"><FileGlyph /></span>
        <span className="changedFilesTitles">
          <span className="changedFilesTitle">
            {singleFile === undefined
              ? `${String(summary.total)} 个文件已变更`
              : `已编辑 ${singleFile.display}`}
          </span>
          <span className="changedFilesStat">
            {singleFile === undefined ? counts(summary.added, summary.deleted) : stat(singleFile)}
            <span className="previewHint">{PREVIEW_HINT}</span>
          </span>
        </span>
      </div>
      {singleFile === undefined && rows.length > 0
        ? (
            <div className="changedFilesList">
              {rows.map((file) => (
                <div className="changedFileRow" key={file.display}>
                  <span className="changedFilePath" title={file.display}>{file.display}</span>
                  <span className="changedFileCounts">{stat(file)}</span>
                </div>
              ))}
            </div>
          )
        : null}
      {singleFile === undefined && foldable
        ? (
            <button
              type="button"
              className="changedFilesToggle"
              aria-expanded={expanded}
              aria-label={expanded
                ? '收起改动文件列表'
                : `展开全部 ${String(summary.files.length)} 个改动文件`}
              onClick={() => { setExpanded((value) => !value) }}
            >
              <span>{expanded ? '收起' : `展开其余 ${String(summary.files.length - COLLAPSED_CHANGED_ROWS)} 个`}</span>
              <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true">
                <path d="m3.5 5.5 3.5 3.5 3.5-3.5" strokeLinecap="round" strokeLinejoin="round" />
              </svg>
            </button>
          )
        : null}
    </div>
  )
}

/** The per-turn changed-files summary, fetched once an announcement names its
 * sequence (the dsh `useChangesSummary` + `loadChangesSummary` pair). A 404
 * claim renders no card; a read failure surfaces no card either (the fetch
 * error is reported through the timeline, not as a fabricated summary). */
function ChangedFilesForTurn(props: {
  readonly sessionId: string
  readonly seq: number
}): JSX.Element | null {
  const [summary, setSummary] = useState<ChangesSummary | 'missing' | 'error' | undefined>(undefined)
  useEffect(() => {
    let current = true
    setSummary(undefined)
    void fetchChangesSummary(props.sessionId, props.seq).then(
      (value) => { if (current) setSummary(value) },
      () => { if (current) setSummary('error') },
    )
    return () => { current = false }
  }, [props.sessionId, props.seq])
  if (summary === undefined || summary === 'missing' || summary === 'error') return null
  if (summary.files.length === 0) return null
  return <ChangedFilesCard summary={summary} />
}

/** One turn's deliverables (the presented rows plus the changed-files card,
 * in the dsh order: changed files first, then presented files). The caller
 * decides which turns to render; a turn with neither renders nothing. */
export function TurnDeliverablesCards(props: {
  readonly sessionId: string
  readonly deliverables: TurnDeliverables
}): JSX.Element | null {
  const { deliverables, sessionId } = props
  const hasChanges = deliverables.changesSeq !== undefined
  const hasPresented = deliverables.presented.length > 0
  if (!hasChanges && !hasPresented) return null
  return (
    <div className="flowItem">
      {hasChanges
        ? <ChangedFilesForTurn sessionId={sessionId} seq={deliverables.changesSeq ?? 0} />
        : null}
      {hasPresented
        ? <PresentedGroup sessionId={sessionId} rows={deliverables.presented} />
        : null}
    </div>
  )
}
