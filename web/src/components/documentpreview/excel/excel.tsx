/** Read-only spreadsheet surface backed by browser-parsed workbook data. */
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { Workbook } from '@fortune-sheet/react'
import { Button, IconWarningTriangleOutlineRegular, Tooltip } from '../../ui-primitives/index.ts'
import fortuneCss from '@fortune-sheet/react/dist/index.css?inline'
import type { ExcelFormat } from './format.ts'
import type { ExcelPreview, ExcelLimits } from './model.ts'
import { parseExcel } from './parse.ts'
import { zh } from './locales.ts'
import css from './ExcelBody.module.css'

type State = { data: Uint8Array<ArrayBuffer>; format: ExcelFormat } & ({ value: ExcelPreview } | { error: string })
const scopedStyles = `@scope ([data-excel-preview]) { ${fortuneCss} }`

/** Substitution over the verbatim dsh zh dictionary: replaces each braced key. */
function t(key: keyof typeof zh, params?: Record<string, string | number>): string {
  const template = zh[key]
  if (params === undefined) return template
  return Object.entries(params).reduce(
    (text, [name, value]) => text.replaceAll(`{${name}}`, String(value)),
    template,
  )
}

/**
 * Display stored spreadsheet values and formats without editing or recalculation.
 * Keep the mounted workbook sized to its preview pane.
 * @param props - Complete workbook bytes, limits, and locale.
 * @returns An isolated spreadsheet surface with cancellable loading.
 */
export function ExcelBody({ data, format, limits, loading }: {
  /** Complete workbook bytes (dsh's `content.kind === 'bytes'` arm). */
  readonly data: Uint8Array<ArrayBuffer> | undefined
  /** Format selected by the registered filename suffix. */
  readonly format: ExcelFormat
  /** Parser and matrix limits. */
  readonly limits: ExcelLimits
  /** Main-bundle loading content (the lazy arm's indicator). */
  readonly loading: ReactNode
}): ReactNode {
  const [state, setState] = useState<State>()
  const [attempt, setAttempt] = useState(0)
  const workbookRef = useRef<HTMLDivElement>(null)
  useEffect(() => {
    if (data === undefined) return
    const controller = new AbortController()
    setState(undefined)
    void parseExcel(data, format, limits, controller.signal).then(
      (value) => { if (!controller.signal.aborted) setState({ data, format, value }) },
      (error: unknown) => { if (!controller.signal.aborted) setState({ data, format, error: error instanceof Error ? error.message : 'invalid' }) },
    )
    return () => { controller.abort() }
  }, [data, format, limits, attempt])
  useEffect(() => {
    const element = workbookRef.current
    if (element === null || typeof ResizeObserver === 'undefined') return
    // FortuneSheet measures its canvas on window resize, but pane resizing
    // does not emit that event. Dispatching from this observer naively feeds
    // back: our resize event makes FortuneSheet relayout, the relayout
    // re-triggers the observer, and the loop outruns React's nested-update
    // limit in production builds. Two gates break the cycle while keeping
    // the pane-resize notification: (1) a settle window after each dispatch
    // during which observer entries are ignored (the synthetic relayout's own
    // echoes), and (2) a real-change threshold so sub-pixel flex jitter never
    // dispatches at all.
    const SETTLE_MS = 250
    const MIN_DELTA_PX = 2
    let lastWidth = 0
    let lastHeight = 0
    let settleTimer: ReturnType<typeof setTimeout> | undefined
    let settled = true
    let frame = 0
    const observer = new ResizeObserver((entries) => {
      const box = entries[0]?.contentRect
      if (box === undefined) return
      if (!settled) return
      if (Math.abs(box.width - lastWidth) < MIN_DELTA_PX
        && Math.abs(box.height - lastHeight) < MIN_DELTA_PX) return
      lastWidth = box.width
      lastHeight = box.height
      settled = false
      cancelAnimationFrame(frame)
      frame = requestAnimationFrame(() => {
        window.dispatchEvent(new Event('resize'))
        clearTimeout(settleTimer)
        settleTimer = setTimeout(() => { settled = true }, SETTLE_MS)
      })
    })
    observer.observe(element)
    return () => {
      cancelAnimationFrame(frame)
      clearTimeout(settleTimer)
      observer.disconnect()
    }
  }, [state])
  if (data === undefined) return <p className={css.status} role="alert">{t('invalid')}</p>
  if (state?.data !== data || state.format !== format) return loading
  if ('error' in state) return <div className={css.status} role="alert">
    <span>{t(state.error === 'tooLarge' || state.error === 'timeout' || state.error === 'encoding' ? state.error : 'invalid')}</span>
    <Button size="sm" onClick={() => { setAttempt(value => value + 1) }}>{t('retry')}</Button>
  </div>
  const hasFormulas = state.value.sheets.some(sheet => sheet.celldata?.some(cell => cell.v?.f !== undefined))
  return <section className={css.body} data-excel-preview aria-label={t('title')}>
    <style>{scopedStyles}</style>
    {state.value.unsupportedFeatures.length > 0 && <div className={css.notice} role="note" data-excel-unsupported-notice>
      <IconWarningTriangleOutlineRegular size={16} />
      <span>{t('unsupportedNotice', { features: state.value.unsupportedFeatures.map(feature => t(feature)).join(t('featureSeparator')) })}</span>
    </div>}
    <div ref={workbookRef} className={`${css.workbook} ${hasFormulas ? css.withFormulaWarning : ''}`}>
      {hasFormulas && <Tooltip portal label={t('formulaWarning')} side="bottom" delayMs={500}>
        <button type="button" className={css.formulaWarning} aria-label={t('formulaWarning')} data-excel-formula-warning>
          <IconWarningTriangleOutlineRegular size={14} />
        </button>
      </Tooltip>}
      <Workbook key={`${attempt}:${t('language')}`} data={state.value.sheets} lang={t('language')}
        allowEdit={false} showToolbar={false} showFormulaBar showSheetTabs forceCalculation={false}
        cellContextMenu={['copy']} headerContextMenu={[]} sheetTabContextMenu={[]} filterContextMenu={[]} />
    </div>
  </section>
}
