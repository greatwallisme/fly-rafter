/** The right dock's document preview (dsh `ui-sidebar-documentpreview`). One
 * file, rendered by the arm its suffix selects: Markdown through the shared
 * `MarkdownText`, an image through `workspaceFiles/readBytes` (base64), an
 * office document through `officeToPdf/render` (a converter-absent deployment
 * answers its structured failure, rendered honestly), everything else as a
 * line-numbered text page through `workspaceFiles/read`. The excel/PDF-direct
 * arms dsh renders with pdfjs/fortune-sheet are Phase 7 reconciliation (the
 * office arm here is the office-to-pdf service, fr's real converter face).
 */

import { useEffect, useMemo, useState } from 'react'
import type { JSX, ReactNode } from 'react'
import { MarkdownText } from '../ui-primitives/markdown/MarkdownText.tsx'
import { MARKDOWN_LABELS } from '../markdown-labels.ts'
import { workspaceFileRead, workspaceFileReadBytes } from '../../api/workspace.ts'
import { officeRender } from '../../api/office.ts'
import type { RpcCaller } from '../../transport/rpc.ts'

/** The document suffixes the office converter renders (fr-office-to-pdf gate). */
const OFFICE_SUFFIXES = new Set(['doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx'])
/** Image suffixes rendered through the byte-reader. */
const IMAGE_SUFFIXES = new Set(['png', 'jpg', 'jpeg', 'gif', 'webp', 'svg', 'bmp'])
/** Text/Markdown suffixes highlighted as Markdown. */
const MARKDOWN_SUFFIXES = new Set(['md', 'markdown', 'mdx'])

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
  | { readonly kind: 'office-pdf', readonly url: string }
  | { readonly kind: 'failed', readonly message: string }

/** One document preview's props. */
export interface DocumentBodyProps {
  readonly rpc: RpcCaller
  readonly sessionId: string
  readonly path: string
}

/** Load one document by its suffix arm. */
/** Load one document by its suffix arm. Exported for the dispatch test. */
export async function loadDocument(rpc: RpcCaller, sessionId: string, path: string): Promise<BodyState> {
  const suffix = suffixOf(path)
  try {
    if (IMAGE_SUFFIXES.has(suffix)) {
      const bytes = await workspaceFileReadBytes(rpc, sessionId, path)
      return { kind: 'image', url: `data:${imageMediaType(suffix)};base64,${bytes.data}` }
    }
    if (OFFICE_SUFFIXES.has(suffix)) {
      const result = await officeRender(rpc, sessionId, path)
      if (result.ok) {
        if (typeof result.url === 'string') return { kind: 'office-pdf', url: result.url }
        if (typeof result.data === 'string') {
          return { kind: 'office-pdf', url: `data:application/pdf;base64,${result.data}` }
        }
        return { kind: 'failed', message: 'Office rendering returned no document.' }
      }
      return { kind: 'failed', message: result.error.message }
    }
    const text = await workspaceFileRead(rpc, sessionId, path)
    return MARKDOWN_SUFFIXES.has(suffix)
      ? { kind: 'markdown', text: text.text }
      : { kind: 'text', text: text.text }
  } catch (error) {
    return { kind: 'failed', message: error instanceof Error ? error.message : String(error) }
  }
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
export function DocumentBody({ rpc, sessionId, path }: DocumentBodyProps): JSX.Element {
  const [state, setState] = useState<BodyState>({ kind: 'loading' })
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
    case 'office-pdf':
      body = <div className="rdDocFrame" data-doc-arm="pdf"><iframe title={name} src={state.url} /></div>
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
