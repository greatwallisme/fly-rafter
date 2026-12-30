/** Synchronous image-attachment resolver (dsh `loadImage`) over the async
 * `session.attachment` read face.
 *
 * The Markdown gallery renders synchronously, so {@link loadImage} answers from
 * a cache: the first call kicks off the base64 read and returns `undefined`
 * (no picture this frame), and once the read settles the cache fills and a
 * state bump re-renders the message with the `data:` URL. Reads are keyed by
 * session + attachment id and never repeated for a settled id. The base64 read
 * is the exact bytes the attachment service stored, so a logged image renders
 * verbatim.
 */

import { useCallback, useEffect, useRef, useState } from 'react'
import { callApi } from '../api/rpc.ts'
import type { RpcCaller } from '../transport/index.ts'
import type { ImageAttachment } from './AssistantMarkdown.tsx'

/** The `session.attachment` value (the dsh `SessionAttachmentReply` subset). */
interface AttachmentReply {
  readonly attachment?: { readonly mediaType?: string }
  readonly data?: string
}

/** The resolver face the chat body consumes. */
export interface ImageResolver {
  /** Resolve one attachment to a `data:` URL, or undefined until it loads. */
  loadImage(attachment: ImageAttachment): string | undefined
}

/** Build a resolver bound to one session (re-reads on session switch). */
export function useImageResolver(
  rpc: RpcCaller,
  sessionId: string | undefined,
): ImageResolver {
  /** Settled `attachmentId → data: URL`. */
  const cache = useRef<Map<string, string>>(new Map())
  /** In-flight ids so a second frame does not re-request one already loading. */
  const inflight = useRef<Set<string>>(new Set())
  // Bumped when a read settles: re-renders so the gallery picks up the URL.
  const [, setVersion] = useState(0)
  // A key names the cache's owning session; switching sessions starts fresh.
  const ownerRef = useRef<string | undefined>(sessionId)

  useEffect(() => {
    if (ownerRef.current === sessionId) return
    ownerRef.current = sessionId
    cache.current = new Map()
    inflight.current = new Set()
    setVersion((value) => value + 1)
  }, [sessionId])

  const loadImage = useCallback((attachment: ImageAttachment): string | undefined => {
    if (sessionId === undefined) return undefined
    const cached = cache.current.get(attachment.attachmentId)
    if (cached !== undefined) return cached
    inflight.current.add(attachment.attachmentId)
    const reference: Record<string, unknown> = {
      attachmentId: attachment.attachmentId,
    }
    if (attachment.mediaType !== undefined) reference.mediaType = attachment.mediaType
    if (attachment.bytes !== undefined) reference.bytes = attachment.bytes
    if (attachment.width !== undefined) reference.width = attachment.width
    if (attachment.height !== undefined) reference.height = attachment.height
    if (attachment.name !== undefined) reference.name = attachment.name
    if (attachment.originalDimensions !== undefined) {
      reference.originalDimensions = attachment.originalDimensions
    }
    void callApi<AttachmentReply>(rpc, 'session/attachment', {
      sessionId,
      attachment: reference,
    })
      .then((reply) => {
        const data = reply.data
        if (typeof data !== 'string') return
        const mediaType = reply.attachment?.mediaType ?? attachment.mediaType ?? 'image/png'
        cache.current.set(attachment.attachmentId, `data:${mediaType};base64,${data}`)
        setVersion((value) => value + 1)
      })
      .catch(() => {
        // A failed read leaves the attachment out of the gallery (fail-quiet:
        // the message still shows its text; nothing fabricated is drawn).
      })
      .finally(() => {
        inflight.current.delete(attachment.attachmentId)
      })
    return undefined
  }, [rpc, sessionId])

  return { loadImage }
}
