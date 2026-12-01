/** The right dock's document preview (dsh `ui-sidebar-documentpreview`).
 *
 * One file, rendered by the arm its suffix selects. The heavy renderers are
 * the verbatim ports: spreadsheets (xlsx/xls/csv/tsv) parse in a disposable
 * Worker and render through FortuneSheet; PDFs (including the office-to-pdf
 * service's output) render through pdf.js with the zoom viewport. A converter
 * absent deployment still answers the office arm's structured failure
 * honestly. Everything else is a line-numbered text page; Markdown through the
 * shared `MarkdownText`; images through `workspaceFiles/readBytes`.
 */
import { useEffect, useMemo, useRef, useState } from 'react'
import type { JSX, ReactNode } from 'react'
import { MarkdownText } from '../ui-primitives/markdown/MarkdownText.tsx'
import { MARKDOWN_LABELS } from '../markdown-labels.ts'
import { workspaceFileRead, workspaceFileReadBytes } from '../../api/workspace.ts'
import { officeRender } from '../../api/office.ts'
import type { RpcCaller } from '../../transport/rpc.ts'
import { LazyExcelBody } from '../documentpreview/excel/LazyExcelBody.tsx'
import { LazyPdfBody } from '../documentpreview/pdf/LazyPdfBody.tsx'
import { createPdfStore, type PdfStoreInstance } from '../documentpreview/pdf/store.ts'
import { retainDocumentTabs, TabLifetime } from '../documentpreview/tab-lifetime.ts'
import type { TabId } from '../dockkit/contract/types.ts'

/** One live PDF store instance per mount site (the document owner calls create()). */
export function newPdfStoreInstance(): PdfStoreInstance {
  return createPdfStore().create()
}

/** Parser limits (dsh Config.excel defaults). */
export const EXCEL_LIMITS = { maxBytes: 16 * 1024 * 1024, maxCells: 250_000, timeoutMs: 15_000 } as const

/** Spreadsheet suffixes parsed in the browser (binary workbooks and delimited text). */
const EXCEL_SUFFIXES = new Set(['xlsx', 'xls', 'csv', 'tsv'])
/** Image suffixes rendered through the byte-reader. */
const IMAGE_SUFFIXES = new Set(['png', 'jpg', 'jpeg', 'gif', 'webp', 'svg', 'bmp'])
/** Text/Markdown suffixes highlighted as Markdown. */
const MARKDOWN_SUFFIXES = new Set(['md', 'markdown', 'mdx'])
/** Suffixes the office converter renders (the service arm ahead of pdf.js). */
const OFFICE_SUFFIXES = new Set(['doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx'])

/** The lowercased suffix of one path (no dot), or the empty string. */
function suffixOf(path: string): string {
  const name = path.split('/').at(-1) ?? path
  const dot = name.lastIndexOf('.')
  return dot === -1 ? '' : name.slice(dot + 1).toLowerCase()
}

/** The media type for one image suffix (the `data:` URL's type). */
function imageMediaType(suffix: string): string {
  if (suffix === 'jpg' || suffix === 'jpeg') return 'image/jpeg'
  if (suffix === 'svg') return 'image/svg+xml'
  if (suffix === 'bmp') return 'image/bmp'
  return `image/${suffix}`
}

/** The body's load state. */
type BodyState =
  | { readonly kind: 'loading' }
  | { readonly kind: 'markdown', readonly text: string }
  | { readonly kind: 'image', readonly url: string }
  | { readonly kind: 'text', readonly text: string }
  | { readonly kind: 'excel', readonly data: Uint8Array<ArrayBuffer> }
  | { readonly kind: 'pdf', readonly data: Uint8Array<ArrayBuffer> }
  | { readonly kind: 'failed', readonly message: string }

/** One document preview's props. */
export interface DocumentBodyProps {
  readonly rpc: RpcCaller
  readonly sessionId: string
  readonly path: string
  /** The owning dock tab; view state (PDF page/zoom) keys on it. */
  readonly tabId: TabId
  /** Ends when the tab closes or the surface tears down. */
  readonly lifetime: TabLifetime
  /** The per-session live PDF store instance (one create() per RightDock mount). */
  readonly pdfStore: PdfStoreInstance
}

/** Load one document by its suffix arm. Exported for the dispatch test. */
export async function loadDocument(rpc: RpcCaller, sessionId: string, path: string): Promise<BodyState> {
  const suffix = suffixOf(path)
  try {
    if (EXCEL_SUFFIXES.has(suffix)) {
      const bytes = await workspaceFileReadBytes(rpc, sessionId, path)
      return { kind: 'excel', data: base64ToBytes(bytes.data) }
    }
    if (suffix === 'pdf') {
      const bytes = await workspaceFileReadBytes(rpc, sessionId, path)
      return { kind: 'pdf', data: base64ToBytes(bytes.data) }
    }
    if (OFFICE_SUFFIXES.has(suffix)) {
      const result = await officeRender(rpc, sessionId, path)
      if (result.ok) {
        if (typeof result.url === 'string') {
          const response = await fetch(result.url)
          if (!response.ok) return { kind: 'failed', message: `Office rendering fetch failed: ${String(response.status)}` }
          return { kind: 'pdf', data: new Uint8Array(await response.arrayBuffer()) }
        }
        if (typeof result.data === 'string') return { kind: 'pdf', data: base64ToBytes(result.data) }
        return { kind: 'failed', message: 'Office rendering returned no document.' }
      }
      return { kind: 'failed', message: result.error.message }
    }
    if (IMAGE_SUFFIXES.has(suffix)) {
      const bytes = await workspaceFileReadBytes(rpc, sessionId, path)
      return { kind: 'image', url: `data:${imageMediaType(suffix)};base64,${bytes.data}` }
    }
    const text = await workspaceFileRead(rpc, sessionId, path)
    return MARKDOWN_SUFFIXES.has(suffix)
      ? { kind: 'markdown', text: text.text }
      : { kind: 'text', text: text.text }
  } catch (error) {
    return { kind: 'failed', message: error instanceof Error ? error.message : String(error) }
  }
}

/** Decode one base64 payload into its bytes (workspaceFileReadBytes' wire form). */
function base64ToBytes(data: string): Uint8Array<ArrayBuffer> {
  const binary = atob(data)
  const bytes = new Uint8Array(binary.length)
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index)
  return bytes
}

/** The line-numbered text page (the dsh text arm's reading discipline). */
function TextPage({ text }: { readonly text: string }): JSX.Element {
  const lines = useMemo(() => text.split('\n'), [text])
  return (
    <div className="rdDocText" data-doc-arm="text">
      <table className="rdDocTextTable">
        <tbody>
          {lines.map((line, index) => (
            <tr key={index}>
              <td className="rdDocLineNo" aria-hidden="true">{index + 1}</td>
              <td className="rdDocLineText"><span>{line === '' ? '\u00a0' : line}</span></td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

/** The document preview body. */
export function DocumentBody({ rpc, sessionId, path, tabId, lifetime, pdfStore }: DocumentBodyProps): JSX.Element {
  const [state, setState] = useState<BodyState>({ kind: 'loading' })
  const scrollportRef = useRef<HTMLElement | null>(null)
  const retainTab = useMemo(() => {
    const retain = retainDocumentTabs()
    return (id: TabId, signal: AbortSignal): void => {
      retain(id, signal, () => { pdfStore.actions.forget(id) })
    }
  }, [pdfStore])
  useEffect(() => {
    let live = true
    setState({ kind: 'loading' })
    void loadDocument(rpc, sessionId, path).then((next) => { if (live) setState(next) })
    return () => { live = false }
  }, [rpc, sessionId, path])

  const name = path.split('/').at(-1) ?? path
  let body: ReactNode
  switch (state.kind) {
    case 'loading':
      body = <div className="rdDocStatus" data-doc-status="loading">正在加载…</div>
      break
    case 'failed':
      body = <div className="rdDocError" role="alert" data-doc-status="failed">{state.message}</div>
      break
    case 'markdown':
      body = <div className="rdDocMarkdown" data-doc-arm="markdown"><MarkdownText text={state.text} labels={MARKDOWN_LABELS} /></div>
      break
    case 'image':
      body = <div className="rdDocImage" data-doc-arm="image"><img src={state.url} alt={name} /></div>
      break
    case 'excel':
      body = <LazyExcelBody data={state.data} path={path} limits={EXCEL_LIMITS} />
      break
    case 'pdf':
      body = <LazyPdfBody
        data={state.data} tabId={tabId} signal={lifetime.signal}
        store={pdfStore} retainTab={retainTab}
        scrollportRef={(node: HTMLElement | null) => { scrollportRef.current = node }} />
      break
    case 'text':

      body = <TextPage text={state.text} />
      break
  }
  return (
    <div className="rdDoc" data-right-dock-document>
      <div className="rdDocHeader" title={path}>{name}</div>
      <div className="rdDocBody">{body}</div>
    </div>
  )
}
