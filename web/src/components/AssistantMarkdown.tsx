/** Assistant message body: the dsh `AssistantMarkdown` block model, ported onto
 * the copied markdown primitives. A message is a sequence of
 * {@link AssistantBlock}s — text, reasoning, image, tool-call, other — and this
 * renders each kind the way dsh does: text and reasoning go through the
 * full mdast markdown renderer ({@link MarkdownText}), consecutive images tile
 * into one gallery, and an unmapped block falls back to a {@link JsonBlock}.
 *
 * Tool-call blocks render nothing here (the chat view groups them into tool
 * rows elsewhere; a node that is only tool-calls paints no empty body). The
 * renderer is React-escaped throughout — untrusted assistant Markdown never
 * becomes raw HTML.
 */

import { memo, type ReactNode } from 'react'
import { MarkdownText } from './ui-primitives/markdown/MarkdownText.tsx'
import type { MarkdownFileMentions, MarkdownPathImages } from './ui-primitives/markdown/render.tsx'
import { JsonBlock } from './ui-primitives/markdown/JsonBlock.tsx'
import { MARKDOWN_LABELS } from './markdown-labels.ts'

/** One ordered block of an assistant message (dsh `AssistantBlock`). */
export type AssistantBlock =
  | { readonly kind: 'text', readonly text: string }
  | { readonly kind: 'reasoning', readonly text: string }
  | { readonly kind: 'image', readonly attachment: ImageAttachment }
  | { readonly kind: 'tool-call', readonly callId: string, readonly name: string, readonly argsRaw: string }
  | { readonly kind: 'other', readonly block: unknown }

/** The intrinsic reference one image block carries (dsh `ImageAttachmentRef`,
 * the wire subset this view reads; other fields ride the stored attachment). */
export interface ImageAttachment {
  readonly attachmentId: string
  readonly mediaType?: string
  readonly bytes?: number
  readonly name?: string
  readonly width?: number
  readonly height?: number
  readonly originalDimensions?: { readonly width: number, readonly height: number }
}

/** Props of one assistant message body. */
export interface AssistantMarkdownProps {
  readonly blocks: readonly AssistantBlock[]
  /** The message is still streaming (incremental parse + highlighted fences). */
  readonly streaming: boolean
  /** A frozen partial of an aborted turn, rendered with the stopped marker. */
  readonly interrupted?: boolean
  /** Resolve one image attachment reference to a displayable URL (an object
   * URL the owner revokes, or a served route). Absent renders a placeholder. */
  readonly loadImage?: ((attachment: ImageAttachment) => string | undefined) | undefined
  /** Resolve inline-code file mentions to an opener (the dsh `chatFileMentions`
   * face, built by the closing turn's produced files). Absent leaves inline
   * code inert. */
  readonly fileMentions?: MarkdownFileMentions | undefined
  /** Rewrite authored local-path image destinations to `/api/file` (the dsh
   * `localPathMediaUrl`). Absent leaves authored local paths as inert alt. */
  readonly pathImages?: MarkdownPathImages | undefined
}

/** Render a non-blank reasoning block. The dsh ReasoningRow owns the
 * disclosure chrome; fr folds reasoning into the turn-process disclosure at the
 * timeline layer, so a standalone reasoning block renders its Markdown body in
 * secondary (compact) typography — never a fabricated disclosure header. */
function ReasoningBody({ text }: { readonly text: string }): ReactNode {
  return (
    <div className="reasoningBody">
      <MarkdownText text={text} labels={MARKDOWN_LABELS} variant="compact" />
    </div>
  )
}

/** Render one image block. A resolved URL becomes a lazy, no-referrer image; an
 * unresolved reference stays the attachment's display name so the message never
 * silently drops its picture. */
function ImageBlock({ attachment, loadImage }: {
  readonly attachment: ImageAttachment
  readonly loadImage: AssistantMarkdownProps['loadImage']
}): ReactNode {
  const src = loadImage?.(attachment)
  if (src === undefined) return null
  return (
    <img
      className="assistantImage"
      src={src}
      alt={attachment.name ?? ''}
      loading="lazy"
      decoding="async"
      referrerPolicy="no-referrer"
    />
  )
}

/** Render the assistant message body (dsh `AssistantMarkdown`). */
export const AssistantMarkdown = memo(function AssistantMarkdown({
  blocks, streaming, interrupted = false, loadImage, fileMentions, pathImages,
}: AssistantMarkdownProps): ReactNode {
  const hasVisible = streaming || interrupted || blocks.some((block) => block.kind !== 'tool-call')
  if (!hasVisible) return null
  // Stable per module: the labels object never changes identity, so the
  // markdown renderer keeps its streaming cache across chunks.
  const labels = MARKDOWN_LABELS
  const rendered: ReactNode[] = []
  for (let i = 0; i < blocks.length; i += 1) {
    const block = blocks[i]
    if (block === undefined) continue
    switch (block.kind) {
      case 'text':
        rendered.push(
          <MarkdownText key={i} text={block.text} streaming={streaming} labels={labels} fileMentions={fileMentions} pathImages={pathImages} />,
        )
        break
      case 'reasoning':
        if (block.text.trim() === '') break
        rendered.push(<ReasoningBody key={i} text={block.text} />)
        break
      case 'image': {
        // Consecutive images share one gallery keyed by the first index so a
        // streaming append grows the group instead of remounting it.
        const start = i
        const group: ImageAttachment[] = [block.attachment]
        while (i + 1 < blocks.length) {
          const next = blocks[i + 1]
          if (next === undefined || next.kind !== 'image') break
          group.push(next.attachment)
          i += 1
        }
        rendered.push(
          <div key={`g${String(start)}`} className="assistantGallery">
            {group.map((attachment, index) => (
              <ImageBlock key={index} attachment={attachment} loadImage={loadImage} />
            ))}
          </div>,
        )
        break
      }
      case 'tool-call':
        // Grouped into tool rows by the timeline; nothing painted here.
        break
      default:
        rendered.push(
          <JsonBlock
            key={i}
            label="未知内容块"
            payload={block.block}
            truncatedLabel={(total) => `已截断 · 共 ${String(total)} 字符`}
          />,
        )
    }
  }
  return (
    <div className="assistantRoot" data-streaming={streaming || undefined}>
      <div className="assistantBody">
        {rendered}
        {interrupted
          ? <span className="assistantStopped">已停止</span>
          : null}
      </div>
    </div>
  )
})

/** Join one content array's ordered blocks (dsh `assistantBlocksOf`): text and
 * reasoning keep their text, an image keeps its attachment reference, a
 * tool-call keeps id/name/arguments, and any other block rides verbatim so the
 * JsonBlock fallback can show it. */
export function blocksOf(content: unknown): AssistantBlock[] {
  if (!Array.isArray(content)) return []
  const blocks: AssistantBlock[] = []
  for (const raw of content) {
    if (typeof raw !== 'object' || raw === null) continue
    const record = raw as Record<string, unknown>
    const type = record.type
    if (type === 'text' && typeof record.text === 'string') {
      blocks.push({ kind: 'text', text: record.text })
      continue
    }
    if (type === 'reasoning' && typeof record.text === 'string') {
      blocks.push({ kind: 'reasoning', text: record.text })
      continue
    }
    if (type === 'image') {
      const attachment = record.attachment
      if (typeof attachment === 'object' && attachment !== null) {
        const ref = attachment as Record<string, unknown>
        if (typeof ref.attachmentId === 'string') {
          blocks.push({ kind: 'image', attachment: imageAttachmentOf(ref) })
          continue
        }
      }
      blocks.push({ kind: 'other', block: raw })
      continue
    }
    if (type === 'tool-call') {
      const callId = typeof record.id === 'string' ? record.id : ''
      const name = typeof record.name === 'string' ? record.name : ''
      const argsRaw = typeof record.arguments === 'string' ? record.arguments : ''
      blocks.push({ kind: 'tool-call', callId, name, argsRaw })
      continue
    }
    // file / tool-addition / tool-removal / unknown plugin blocks: retained so
    // the JsonBlock fallback shows them rather than dropping content.
    blocks.push({ kind: 'other', block: raw })
  }
  return blocks
}

/** Narrow one `attachment` reference object onto {@link ImageAttachment}. */
function imageAttachmentOf(ref: Record<string, unknown>): ImageAttachment {
  const attachment: {
    attachmentId: string
    mediaType?: string
    bytes?: number
    name?: string
    width?: number
    height?: number
    originalDimensions?: { readonly width: number, readonly height: number }
  } = { attachmentId: ref.attachmentId as string }
  if (typeof ref.mediaType === 'string') attachment.mediaType = ref.mediaType
  if (typeof ref.bytes === 'number') attachment.bytes = ref.bytes
  if (typeof ref.name === 'string') attachment.name = ref.name
  if (typeof ref.width === 'number') attachment.width = ref.width
  if (typeof ref.height === 'number') attachment.height = ref.height
  const original = ref.originalDimensions
  if (typeof original === 'object' && original !== null) {
    const dims = original as Record<string, unknown>
    if (typeof dims.width === 'number' && typeof dims.height === 'number') {
      attachment.originalDimensions = { width: dims.width, height: dims.height }
    }
  }
  return attachment
}

/** The first assistant-content carrier of one event payload (direct content,
 * then the assistant message's nested one) — mirrors the message readers. */
export function assistantContentOf(payload: Record<string, unknown>): unknown {
  if (Array.isArray(payload.content)) return payload.content
  const message = payload.message
  if (typeof message === 'object' && message !== null) {
    return (message as Record<string, unknown>).content
  }
  return undefined
}
