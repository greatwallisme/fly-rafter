/** One turn's changed files behind a file selector and the shared comparison view. */
import { useState } from 'react'
import type { ReactNode } from 'react'
import { IconChevronDownOutlineRegular, IconCompareSplitOutlineRegular, IconInspectOutlineRegular, IconNowrapFillRegular, IconWrapFillRegular } from '../ui-primitives/icons/index.tsx'
import { Button } from '../ui-primitives/Button.tsx'
import { Menu } from '../ui-primitives/Menu.tsx'
import { PathLabel } from '../ui-primitives/PathLabel.tsx'
import { Tooltip } from '../ui-primitives/Tooltip.tsx'
import { type ChangedFileRow } from '../../api/deliverables.ts'
import { deliverablesT } from '../conversation-locale.ts'
import { parseChangesReviewAddress } from './changes.ts'
import { useChangesDiff } from './changes-diff.ts'
import { loadChangesSummary, useChangesSummary } from './changes-summary.ts'
import { useReviewView } from './review-state.ts'
import { FileDiff } from './FileDiff.tsx'
import diffCss from './FileDiff.module.css'
import css from './ReviewTab.module.css'

const GROUPED = new Intl.NumberFormat('en-US')

function Counts({ file }: { readonly file: ChangedFileRow }): ReactNode {
  if (file.binary === true) return <span className={css.label}>{deliverablesT('changes.binary')}</span>
  if (file.oversized === true) return <span className={css.label}>{deliverablesT('changes.oversized')}</span>
  return <><span className={css.added}>{deliverablesT('changes.added', { count: GROUPED.format(file.added) })}</span><span className={css.deleted}>{deliverablesT('changes.deleted', { count: GROUPED.format(file.deleted) })}</span></>
}

/** A live comparison tab; every tab keeps its own index and layout choices. */
export function ReviewTab({ contentId, initialIndex, reviewKey, onOpenFile }: {
  readonly contentId: string
  readonly initialIndex: number
  readonly reviewKey: string
  readonly onOpenFile: (path: string) => void
}): ReactNode {
  const coordinates = parseChangesReviewAddress(contentId)
  const view = useReviewView(reviewKey, initialIndex)
  const index = view.value.index
  const split = view.value.split
  const wrap = view.value.wrap
  const summary = useChangesSummary(coordinates?.sessionId ?? '', coordinates?.seq ?? 0)
  const [menuOpen, setMenuOpen] = useState(false)
  const files = typeof summary === 'object' ? summary.files : []
  const selected = files[index] !== undefined ? index : 0
  const file = files[selected]
  const diff = useChangesDiff(coordinates?.sessionId ?? '', coordinates?.seq ?? 0, file === undefined ? undefined : selected)
  const summaryState = summary === 'loading' ? 'loading' : summary === 'missing' ? 'missing' : summary === 'error' ? 'error' : 'ready'
  return <div className={`${diffCss.root} ${css.root}`} data-changes-review data-review-state={summaryState}>
    <div className={diffCss.header}>
      {file === undefined ? <span className={css.selectorLabel}>{deliverablesT('review.title', { turn: String(coordinates?.turn ?? 0) })}</span>
        : <Menu className={css.selector} open={menuOpen} autoFocus portal align="start" dense onClose={() => { setMenuOpen(false) }}
          anchor={<button type="button" className={css.selectorButton} aria-haspopup="menu" aria-expanded={menuOpen} aria-label={deliverablesT('review.selectFile')} title={file.display} data-review-file={file.path} onClick={() => { setMenuOpen(value => !value) }}><PathLabel path={file.display} /><IconChevronDownOutlineRegular size={12} /></button>}
          items={files.map((entry, at) => ({ id: String(at), label: <span className={css.item}><span className={css.itemPath}>{entry.display}</span><span className={css.itemCounts}><Counts file={entry} /></span></span> }))}
          selectedId={String(selected)} onSelect={id => { view.update({ index: Number(id) }); setMenuOpen(false) }} />}
      {file !== undefined && <span className={css.counts}><Counts file={file} /></span>}
      <span className={css.tools}>
        <Tooltip label={deliverablesT(split ? 'review.unified' : 'review.split')} side="bottom" delayMs={500}><button type="button" className={css.tool} aria-pressed={split} aria-label={deliverablesT('review.splitAria')} data-review-tool="split" onClick={() => { view.update({ split: !split }) }}><IconCompareSplitOutlineRegular className={css.compareIcon} /></button></Tooltip>
        <Tooltip label={deliverablesT(wrap ? 'review.nowrap' : 'review.wrap')} side="bottom" delayMs={500}><button type="button" className={css.tool} aria-pressed={wrap} aria-label={deliverablesT('review.wrapAria')} data-review-tool="wrap" onClick={() => { view.update({ wrap: !wrap }) }}>{wrap ? <IconNowrapFillRegular /> : <IconWrapFillRegular />}</button></Tooltip>
        {file !== undefined && <Tooltip label={deliverablesT('review.openFile')} side="bottom" delayMs={500}><button type="button" className={css.tool} aria-label={deliverablesT('review.openFileAria', { name: file.display })} data-review-tool="open-file" onClick={() => { onOpenFile(file.path) }}><IconInspectOutlineRegular /></button></Tooltip>}
      </span>
    </div>
    {summaryState === 'loading' && <p className={diffCss.status} role="status">{deliverablesT('diff.loading')}</p>}
    {summaryState === 'missing' && <p className={diffCss.status}>{deliverablesT('diff.missing')}</p>}
    {summaryState === 'error' && coordinates !== undefined && <div className={diffCss.status}><span>{deliverablesT('diff.error')}</span><Button size="sm" onClick={() => { loadChangesSummary(coordinates.sessionId, coordinates.seq, true) }}>{deliverablesT('presented.retry')}</Button></div>}
    {file !== undefined && <FileDiff state={diff.state} split={split} wrap={wrap} t={deliverablesT} retry={diff.retry} />}
  </div>
}
