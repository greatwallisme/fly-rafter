/** Load the spreadsheet renderer only when a supported workbook is opened. */
import { lazy, Suspense, type ReactNode } from 'react'
import { excelFormat } from './format.ts'
import type { ExcelLimits } from './model.ts'
import { LoadingIndicator } from '../LoadingIndicator.tsx'

/** The spreadsheet body's seats: complete bytes plus parser limits. */
export interface ExcelBodyProps {
  /** Complete workbook bytes, or nothing while the read is in flight. */
  readonly data: Uint8Array<ArrayBuffer> | undefined
  /** The file path the format resolves from. */
  readonly path: string
  /** Parser and matrix limits. */
  readonly limits: ExcelLimits
}

const LoadedExcelBody = lazy(async () => ({ default: (await import('./excel.tsx')).ExcelBody }))

/**
 * Load the browser spreadsheet renderer for every registered format.
 * @param props - Complete file bytes and standard document seats.
 * @returns Localized loading state or Excel preview.
 */
export function LazyExcelBody(props: ExcelBodyProps): ReactNode {
  const format = excelFormat(props.path)
  const loading = <LoadingIndicator label="文档渲染中..." />
  return <Suspense fallback={loading}>
    <LoadedExcelBody {...props} format={format} loading={loading} />
  </Suspense>
}
