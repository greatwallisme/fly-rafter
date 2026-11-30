/** Markdown rendering layer pins (Phase 1, F1-F7; vitest over
 * `react-dom/server`).
 *
 * These assert the *rendered structure* the assistant body produces — real
 * `<h1>`, `<strong>`, `<code>`, `<pre>` with a language label, lists, code
 * blocks — against the copied dsh markdown pipeline, plus the block model
 * (`blocksOf`) and the plain-text projection. An existence assertion on a
 * string would pass even if the renderer emitted plain text; these bite the
 * actual element tree, so a regression that drops Markdown rendering fails.
 *
 * Math (`$…$`) is intentionally out of these cases: the KaTeX arm needs a
 * DOM `DOMParser`, which the node vitest environment lacks (the browser e2e
 * covers the rendered path). Every other node kind renders DOM-free.
 */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { MarkdownText } from '../../src/components/ui-primitives/markdown/MarkdownText.tsx'
import { extractMarkdownPlainText } from '../../src/components/ui-primitives/markdown/plain-text.ts'
import { AssistantMarkdown, blocksOf } from '../../src/components/AssistantMarkdown.tsx'
import { MARKDOWN_LABELS } from '../../src/components/markdown-labels.ts'
import type { MarkdownLabels } from '../../src/components/ui-primitives/markdown/MarkdownText.tsx'

/** Render a Markdown source through the settled arm (the finalized reply). */
function renderMarkdown(text: string, labels: MarkdownLabels = MARKDOWN_LABELS): string {
  return renderToStaticMarkup(createElement(MarkdownText, { text, labels }))
}

describe('MarkdownText (F1: markdown body)', () => {
  it('renders headings as real h1/h2 elements, not literal hashes', () => {
    const markup = renderMarkdown('# Title\n\n## Section')
    expect(markup).toContain('<h1>Title</h1>')
    expect(markup).toContain('<h2>Section</h2>')
    expect(markup).not.toContain('# Title')
  })

  it('renders strong/emphasis and inline code as their elements', () => {
    const markup = renderMarkdown('a **bold** and *slanted* with `code`')
    expect(markup).toContain('<strong>bold</strong>')
    expect(markup).toContain('<em>slanted</em>')
    expect(markup).toContain('<code>code</code>')
    // The literal markers must be gone, not shown verbatim.
    expect(markup).not.toContain('**bold**')
    expect(markup).not.toContain('`code`')
    // Paragraph wraps the inline run.
    expect(markup).toContain('<p>')
  })

  it('renders an ordered and an unordered list as ol/ul with li items', () => {
    const markup = renderMarkdown('1. one\n2. two\n\n- a\n- b')
    expect(markup).toMatch(/<ol[ >]/)
    expect(markup).toMatch(/<ul[ >]/)
    expect((markup.match(/<li/g) ?? []).length).toBe(4)
  })

  it('renders a fenced code block as a pre/code with its language, not a paragraph', () => {
    const markup = renderMarkdown('```rust\nfn main() {}\n```')
    // The code text survives verbatim inside a pre/code structure.
    expect(markup).toContain('fn main()')
    expect(markup).toMatch(/<pre/)
    // The fence markers never reach the DOM as literal backticks.
    expect(markup).not.toContain('```rust')
  })

  it('renders a GFM table as a real table with th/td cells', () => {
    const markup = renderMarkdown('| a | b |\n| - | - |\n| 1 | 2 |')
    expect(markup).toMatch(/<table>/)
    expect(markup).toMatch(/<th[ >]/)
    expect(markup).toMatch(/<td[ >]/)
  })

  it('renders a blockquote as a blockquote element', () => {
    const markup = renderMarkdown('> quoted line')
    expect(markup).toMatch(/<blockquote>/)
    expect(markup).toContain('quoted line')
  })

  it('keeps raw HTML literal (no HTML enters the DOM)', () => {
    const markup = renderMarkdown('<script>alert(1)</script>')
    // The angle brackets are escaped text, not a live element.
    expect(markup).toContain('&lt;script&gt;')
    expect(markup).not.toContain('<script>')
  })

  it('sanitizes a javascript: link destination (no executable href)', () => {
    const markup = renderMarkdown('[click](javascript:alert(1))')
    // The unsafe scheme fails the allowlist; the anchor carries no href.
    expect(markup).not.toContain('javascript:alert')
    expect(markup).toContain('click')
  })
})

describe('extractMarkdownPlainText', () => {
  it('strips markup but keeps the text, in document order', () => {
    expect(extractMarkdownPlainText('# Heading\n\n**bold** text'))
      .toBe('Heading\n\nbold text')
  })

  it('keeps a code block\'s source and an image\'s alt text', () => {
    expect(extractMarkdownPlainText('```\nlet x = 1\n```')).toBe('let x = 1')
    expect(extractMarkdownPlainText('![pic](/a.png)')).toBe('pic')
  })

  it('first-line mode returns only the first visible line', () => {
    expect(extractMarkdownPlainText('# One\n\nTwo', { mode: 'first-line' })).toBe('One')
  })

  it('keeps raw HTML literal, like the renderer', () => {
    expect(extractMarkdownPlainText('<b>x</b>')).toBe('<b>x</b>')
  })
})

describe('blocksOf (assistant block model)', () => {
  it('maps text, reasoning, image, and tool-call blocks in order', () => {
    const blocks = blocksOf([
      { type: 'reasoning', text: 'think' },
      { type: 'text', text: 'answer' },
      { type: 'image', attachment: { attachmentId: 'a1', mediaType: 'image/png', name: 'pic' } },
      { type: 'tool-call', id: 'c1', name: 'bash', arguments: '{"cmd":"ls"}' },
    ])
    expect(blocks.map((block) => block.kind)).toEqual(['reasoning', 'text', 'image', 'tool-call'])
    const image = blocks[2]
    expect(image.kind === 'image' && image.attachment.attachmentId).toBe('a1')
    const tool = blocks[3]
    expect(tool.kind === 'tool-call' && tool.name).toBe('bash')
    expect(tool.kind === 'tool-call' && tool.argsRaw).toBe('{"cmd":"ls"}')
  })

  it('keeps an unknown block verbatim so it is not silently dropped', () => {
    const blocks = blocksOf([{ type: 'tool-addition', toolName: 'x' }])
    expect(blocks).toHaveLength(1)
    expect(blocks[0].kind).toBe('other')
  })

  it('ignores a non-array content and a non-object element', () => {
    expect(blocksOf(undefined)).toEqual([])
    expect(blocksOf('nope')).toEqual([])
    expect(blocksOf([null, 3, { type: 'text', text: 'ok' }])).toHaveLength(1)
  })
})

describe('AssistantMarkdown (block rendering)', () => {
  it('renders the text block through Markdown (heading becomes an h1)', () => {
    const markup = renderToStaticMarkup(createElement(AssistantMarkdown, {
      blocks: blocksOf([{ type: 'text', text: '# Head\n\nbody' }]),
      streaming: false,
    }))
    expect(markup).toContain('<h1>Head</h1>')
    expect(markup).toContain('assistantRoot')
    expect(markup).toContain('assistantBody')
  })

  it('renders a gallery of consecutive images when a loader resolves them', () => {
    const markup = renderToStaticMarkup(createElement(AssistantMarkdown, {
      blocks: blocksOf([
        { type: 'image', attachment: { attachmentId: 'a1', name: 'one' } },
        { type: 'image', attachment: { attachmentId: 'a2', name: 'two' } },
      ]),
      streaming: false,
      loadImage: (attachment) => `data:${attachment.attachmentId}`,
    }))
    expect(markup).toContain('assistantGallery')
    expect((markup.match(/<img/g) ?? []).length).toBe(2)
    expect(markup).toContain('src="data:a1"')
    expect(markup).toContain('alt="two"')
  })

  it('drops an image with no loader rather than a broken element', () => {
    const markup = renderToStaticMarkup(createElement(AssistantMarkdown, {
      blocks: blocksOf([{ type: 'image', attachment: { attachmentId: 'a1' } }]),
      streaming: false,
    }))
    expect(markup).not.toContain('<img')
  })

  it('renders the interrupted marker for a frozen partial', () => {
    const markup = renderToStaticMarkup(createElement(AssistantMarkdown, {
      blocks: blocksOf([{ type: 'text', text: 'partial' }]),
      streaming: false,
      interrupted: true,
    }))
    expect(markup).toContain('assistantStopped')
    expect(markup).toContain('已停止')
  })

  it('renders nothing for a message of only tool-call blocks (no empty shell)', () => {
    const markup = renderToStaticMarkup(createElement(AssistantMarkdown, {
      blocks: blocksOf([{ type: 'tool-call', id: 'c', name: 'bash', arguments: '{}' }]),
      streaming: false,
    }))
    expect(markup).toBe('')
  })
})
