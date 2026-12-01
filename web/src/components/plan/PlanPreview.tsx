/** Read-only Markdown viewer for submitted plans (the dsh
 * `ui-plan/src/client/PlanPreview.tsx` port). The right-dock `document` tab
 * carries a plan as `plan:<callId>` content, and this body renders its
 * Markdown; an absent or unreadable plan renders the localized status line,
 * never a fabricated document. */

import { useMemo, type ReactNode } from 'react'
import { MarkdownText } from '../ui-primitives/index.ts'
import css from './PlanPreview.module.css'
import { planZh, type PlanKey } from './PlanModeControl.tsx'

/** One submitted plan as the dock tab carries it. */
export interface PlanPreviewDocument {
  /** Plain-text first-line title (the tab title). */
  readonly title: string
  /** The plan markdown body under review. */
  readonly markdown: string
  /** The logged tool invocation, when the plan is a submitted one. */
  readonly callId?: string
}

/** Resolve one plan document by its address (absent while loading or on a
 * missing call). */
export type PlanResolver = (callId: string) => PlanPreviewDocument | undefined

function planT(key: PlanKey): string {
  return planZh[key]
}

/** Render one submitted plan's Markdown. */
export function PlanPreview({ document, t = planT }: {
  readonly document: PlanPreviewDocument | undefined
  readonly t?: (key: PlanKey) => string
}): ReactNode {
  const labels = useMemo(() => ({
    code: { copyLabel: '复制', copiedLabel: '已复制', toolbarLabels: { codeLabel: '代码', wrapLabel: '换行', unwrapLabel: '不换行' } },
    footnotes: '脚注',
  }), [])
  if (document === undefined) {
    return <div className={css.message} role="status">{t('preview.unavailable')}</div>
  }
  return (
    <section className={css.preview} data-plan-preview={document.callId ?? 'plan'} aria-label={document.title}>
      <div className={css.document}><MarkdownText text={document.markdown} labels={labels} /></div>
    </section>
  )
}