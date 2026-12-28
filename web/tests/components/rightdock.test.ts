/**
 * The right dock's tab families and embedder (LEDGER I: I3 start page, I4
 * chrome, I5 files, I6 terminal, I7 browser, I8 documentpreview, I9 the
 * presentation rule). The engine itself is covered by `dockkit-engine.test.ts`;
 * here each body is exercised through its real render or its pure decisions,
 * the classes a presence-only assertion cannot see: an upload of a bad URL that
 * should be refused, an office/absent converter that must render the honest
 * failure rather than a fabricated PDF, a byte-read image that must become a
 * real `data:` URL, the guide that must open a real page in place.
 *
 * No DOM environment in the toolchain (the W1-e-1 judgment): static-render the
 * pure bodies and drive the pure parsers/dispatchers directly.
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { GuideBody, GUIDE_ENTRIES } from '../../src/components/rightdock/guide-body.tsx'
import { openTabContentId, TERMINAL_KIND } from '../../src/components/rightdock/RightDock.tsx'
import { CHANGES_REVIEW_KIND } from '../../src/components/deliverables/review-definition.ts'
import { BrowserBody, parseBrowserAddress } from '../../src/components/rightdock/browser-body.tsx'
import { orderEntries, childPath, FilesBody } from '../../src/components/rightdock/files-body.tsx'
import { loadDocument, DocumentBody } from '../../src/components/rightdock/document-body.tsx'
import { TabLifetime } from '../../src/components/documentpreview/tab-lifetime.ts'
import { createPdfStore } from '../../src/components/documentpreview/pdf/store.ts'
import { createIdMinter } from '../../src/components/dockkit/engine/initial.ts'
import type { RpcCaller } from '../../src/transport/rpc.ts'
import type { WorkspaceDirectoryEntry } from '../../src/api/workspace.ts'

describe('right dock guide (I3)', () => {
  it('renders one capsule per door out of a fresh dock', () => {
    const html = renderToStaticMarkup(createElement(GuideBody, { onPick: () => {} }))
    expect(html).toContain('data-right-dock-guide')
    for (const entry of GUIDE_ENTRIES) {
      expect(html).toContain(`data-right-dock-guide-entry="${entry.kind}"`)
      expect(html).toContain(entry.title)
    }
    // LEDGER I3: exactly the Workspace files / New terminal pair.
    expect(GUIDE_ENTRIES.map((entry) => entry.kind)).toEqual(['files', 'terminal'])
  })
})

describe('right dock openers', () => {
  it('keeps the terminal auto-create query but strips the changes-review index', () => {
    // The sidebar terminal entry opens `sidebar://terminal?new=1`; the
    // TerminalPage auto-create gate reads that query, so the opener must not
    // strip it (stripping opened a blank terminal page).
    expect(openTabContentId(TERMINAL_KIND, 'sidebar://terminal?new=1')).toBe('sidebar://terminal?new=1')
    // The changes-review index is view state, not part of the address.
    expect(openTabContentId(CHANGES_REVIEW_KIND, 'changes-review:s:1:2?index=3')).toBe('changes-review:s:1:2')
  })
})

describe('right dock browser (I7): the address allowlist', () => {
  it('accepts http(s), inferring https when no scheme is typed', () => {
    expect(parseBrowserAddress('example.com')).toEqual({ ok: true, url: 'https://example.com/', host: 'example.com' })
    const http = parseBrowserAddress('http://example.com/x')
    expect(http.ok && http.url).toBe('http://example.com/x')
  })

  it('refuses credentials, non-http schemes, and its own origin', () => {
    expect(parseBrowserAddress('')).toEqual({ ok: false, reason: 'empty' })
    expect(parseBrowserAddress('http://user:pass@example.com')).toEqual({ ok: false, reason: 'credentials' })
    expect(parseBrowserAddress('file:///etc/passwd')).toEqual({ ok: false, reason: 'protocol' })
    expect(parseBrowserAddress('javascript:alert(1)')).toEqual({ ok: false, reason: 'protocol' })
    expect(parseBrowserAddress('https://app.test/x', 'https://app.test')).toEqual({ ok: false, reason: 'application-origin' })
  })

  it('renders an empty prompt with no iframe until an address is entered', () => {
    const html = renderToStaticMarkup(createElement(BrowserBody, {}))
    expect(html).toContain('data-right-dock-browser')
    expect(html).not.toContain('<iframe')
    expect(html).toContain('在上面输入网址开始浏览')
  })
})

describe('right dock files (I5): listing decisions', () => {
  const entries: WorkspaceDirectoryEntry[] = [
    { name: 'z.txt', type: 'file' },
    { name: 'app', type: 'directory' },
    { name: 'file10', type: 'file' },
    { name: 'file2', type: 'file' },
    { name: 'link', type: 'other' },
  ]

  it('orders directories first, then natural name order (file2 before file10)', () => {
    const ordered = orderEntries(entries).map((entry) => entry.name)
    expect(ordered[0]).toBe('app')
    expect(ordered.indexOf('file2')).toBeLessThan(ordered.indexOf('file10'))
  })

  it('joins a child path without doubling the separator', () => {
    expect(childPath('/root', 'a')).toBe('/root/a')
    expect(childPath('/root/', 'a')).toBe('/root/a')
  })
})

/** A scripted rpc: one handler per endpoint, recording which endpoint ran. The
 * handler returns the domain value; the shim wraps it in the transport's
 * `{ok:true, value}` envelope the real `rpc.call('/api', …)` yields. */
function scriptedRpc(handlers: Readonly<Record<string, (args: unknown) => unknown>>): {
  readonly rpc: RpcCaller
  readonly calls: string[]
} {
  const calls: string[] = []
  const rpc: RpcCaller = {
    call(_channel, endpoint, _payload) {
      calls.push(endpoint)
      const handler = handlers[endpoint]
      if (handler === undefined) return Promise.reject(new Error(`unscripted ${endpoint}`))
      try {
        return Promise.resolve({ ok: true, value: handler(_payload) })
      } catch (error) {
        return Promise.reject(error)
      }
    },
  }
  return { rpc, calls }
}

describe('right dock document (I8): suffix dispatch', () => {
  it('renders Markdown through the markdown arm and plain text through the text arm', async () => {
    const { rpc } = scriptedRpc({
      'workspaceFiles/read': () => ({ absolutePath: '/a.md', version: '1', offset: 0, text: '# Hi', lines: 1, eof: true }),
    })
    const md = await loadDocument(rpc, 's', 'notes.md')
    expect(md).toEqual({ kind: 'markdown', text: '# Hi' })
    const txt = await loadDocument(rpc, 's', 'notes.txt')
    expect(txt).toEqual({ kind: 'text', text: '# Hi' })
  })

  it('turns a byte-read image into a real data: URL of the right media type', async () => {
    const { rpc, calls } = scriptedRpc({
      'workspaceFiles/readBytes': () => ({ absolutePath: '/p.png', version: '1', offset: 0, data: 'QUJD', eof: true }),
    })
    const image = await loadDocument(rpc, 's', 'photo.png')
    expect(image).toEqual({ kind: 'image', url: 'data:image/png;base64,QUJD' })
    // The byte reader, not the text reader, served it.
    expect(calls).toEqual(['workspaceFiles/readBytes'])
    // JPEG maps to image/jpeg, not image/jpg.
    expect(await loadDocument(rpc, 's', 'a.jpg')).toEqual({ kind: 'image', url: 'data:image/jpeg;base64,QUJD' })
  })

  it('renders the office converter-absent failure honestly, never a fabricated PDF', async () => {
    const { rpc, calls } = scriptedRpc({
      'officeToPdf/render': () => ({
        ok: false,
        error: { code: 'unavailable', message: 'Office file rendering requires a converter engine.' },
      }),
    })
    const doc = await loadDocument(rpc, 's', 'report.docx')
    expect(doc).toEqual({ kind: 'failed', message: 'Office file rendering requires a converter engine.' })
    expect(calls).toEqual(['officeToPdf/render'])
  })

  it('surfaces a transport failure as the failed arm rather than throwing', async () => {
    const rpc: RpcCaller = { call: () => Promise.reject(new Error('boom')) }
    const doc = await loadDocument(rpc, 's', 'notes.md')
    expect(doc).toEqual({ kind: 'failed', message: 'boom' })
  })
})

describe('right dock bodies compose (I5/I8)', () => {
  it('FilesBody mounts its header + tree scaffolding before the listing resolves', () => {
    // Static render runs no effects, so the root level is still loading; the
    // header (the cwd basename) and the tree container must be present. The
    // interactive list/toggle path is exercised in the Playwright e2e.
    const rpc: RpcCaller = { call: () => Promise.resolve({ ok: true, value: { path: '/r', entries: [], truncated: false } }) }
    const html = renderToStaticMarkup(createElement(FilesBody, {
      rpc, sessionId: 's', root: '/home/proj/repo', onOpen: () => {},
    }))
    expect(html).toContain('data-right-dock-files')
    expect(html).toContain('repo')
    expect(html).toContain('role="tree"')
    expect(html).toContain('data-files-status="loading"')
  })

  it('DocumentBody mounts the loading state before the read resolves', () => {
    const rpc: RpcCaller = { call: () => Promise.resolve({ ok: true, value: { text: 'x', lines: 1, offset: 0, eof: true, version: '1', absolutePath: '/x' } }) }
    const html = renderToStaticMarkup(createElement(DocumentBody, {
      rpc, sessionId: 's', path: '/dir/notes.md',
      tabId: createIdMinter().next('tab'), lifetime: new TabLifetime(), pdfStore: createPdfStore().create(),
    }))
    expect(html).toContain('data-right-dock-document')
    expect(html).toContain('notes.md')
    expect(html).toContain('data-doc-status="loading"')
  })
})
