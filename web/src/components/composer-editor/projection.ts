/** dsh Composer editor projections, specialized to fr's plain-text Lexical
 * grammar. Every function runs under editor.read()/update().
 */
import type { ElementNode, LexicalNode, Point } from 'lexical'
import {
  $getRoot, $getSelection, $isElementNode, $isLineBreakNode, $isRangeSelection, $isTextNode,
} from 'lexical'

interface Segment {
  readonly node: LexicalNode
  readonly start: number
  readonly length: number
}

interface Layout {
  readonly text: string
  readonly segments: readonly Segment[]
  readonly children: ReadonlyMap<string, readonly string[]>
  readonly bounds: ReadonlyMap<string, { start: number; end: number }>
}

function layout(): Layout {
  const segments: Segment[] = []
  const children = new Map<string, readonly string[]>()
  const bounds = new Map<string, { start: number; end: number }>()
  let text = ''
  const walk = (element: ElementNode): void => {
    const start = text.length
    const kids = element.getChildren()
    children.set(element.getKey(), kids.map(kid => kid.getKey()))
    for (const node of kids) {
      if ($isTextNode(node) || $isLineBreakNode(node)) {
        const piece = node.getTextContent()
        segments.push({ node, start: text.length, length: piece.length })
        text += piece
      } else if ($isElementNode(node)) walk(node)
    }
    bounds.set(element.getKey(), { start, end: text.length })
  }
  const root = $getRoot()
  const blocks = root.getChildren()
  children.set(root.getKey(), blocks.map(block => block.getKey()))
  const start = text.length
  blocks.forEach((block, index) => {
    if (index > 0) text += '\n'
    if ($isElementNode(block)) walk(block)
  })
  bounds.set(root.getKey(), { start, end: text.length })
  return { text, segments, children, bounds }
}

function pointOffset(current: Layout, point: Point): number | null {
  if (point.type === 'text') {
    const segment = current.segments.find(item => item.node.getKey() === point.key)
    return segment === undefined ? null : segment.start + Math.min(point.offset, segment.length)
  }
  const kids = current.children.get(point.key)
  const bounds = current.bounds.get(point.key)
  if (kids === undefined || bounds === undefined) return null
  if (point.offset >= kids.length) return bounds.end
  const key = kids[point.offset]
  if (key === undefined) return bounds.end
  const segment = current.segments.find(item => item.node.getKey() === key)
  return segment?.start ?? current.bounds.get(key)?.start ?? null
}

export interface ComposerTextProjection {
  readonly text: string
  readonly selection: { start: number; end: number } | null
  readonly caret: number | null
}

export function $projectComposerText(): ComposerTextProjection {
  const current = layout()
  const selection = $getSelection()
  if (!$isRangeSelection(selection)) return { text: current.text, selection: null, caret: null }
  const anchor = pointOffset(current, selection.anchor)
  const focus = pointOffset(current, selection.focus)
  if (anchor === null || focus === null) return { text: current.text, selection: null, caret: null }
  const range = { start: Math.min(anchor, focus), end: Math.max(anchor, focus) }
  return { text: current.text, selection: range, caret: range.start === range.end ? range.start : null }
}
