/** Load the PDF renderer only when a binary document is opened. */
import { lazy, Suspense, type ReactNode } from 'react'
import type { TabId } from '../../dockkit/contract/types.ts'
import { LoadingIndicator } from '../LoadingIndicator.tsx'
import { ZoomViewport, zoomSurfaceClass } from '../zoom/ZoomViewport.tsx'
import type { PdfBodyInjected } from './pdf.tsx'
import type { RefCallback } from 'react'

const LoadedPdfBody = lazy(async () => ({ default: (await import('./pdf.tsx')).PdfBody }))

/** The PDF body's seats minus what the owner layer supplies. */
export type LazyPdfBodyProps = Omit<PdfBodyInjected,
  'ZoomViewport' | 'zoomSurfaceClass' | 'loading'> & {
  /** Complete PDF bytes, or nothing while the read is in flight. */
  readonly data: Uint8Array<ArrayBuffer> | undefined
}

/**
 * Mount the lazy PDF reader with its session-scoped store instance.
 * @param props - complete bytes, the tab identity, and its lifetime signal.
 * @returns the PDF reader, or the shared loading state while the chunk lands.
 */
export function LazyPdfBody(props: LazyPdfBodyProps & { readonly loading?: undefined }): ReactNode {
  return <Suspense fallback={<LoadingIndicator label="文档渲染中..." />}>
    <LoadedPdfBody {...props} ZoomViewport={ZoomViewport} zoomSurfaceClass={zoomSurfaceClass}
      loading={<LoadingIndicator label="文档渲染中..." />} />
  </Suspense>
}

/** The tab-id parameter the owner keys view state with (type re-export seat). */
export type PdfTabId = TabId

/** The scrollport ref parameter shape (type re-export seat). */
export type PdfScrollportRef = RefCallback<HTMLElement>
