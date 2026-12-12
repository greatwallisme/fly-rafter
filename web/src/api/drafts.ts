/** The composer's draft attachment registry (W6-a; the dsh
 * `ConversationController` draft half, transcribed to this project's
 * single-client build).
 *
 * Two arms, and the split is the backend's:
 *
 * - an accepted raster image keeps its browser bytes in the page and rides
 *   the prompt as `{type:'image', data, mediaType}` — the backend promotes it
 *   through `attachments#save-images` at admission time. No upload happens.
 * - every other file uploads immediately to the durable store and rides the
 *   prompt as `{type:'file', receiptId}`, which the backend claims through
 *   its per-session receipt table.
 *
 * File uploads run through a bounded FIFO queue (dsh's default cap of 2
 * concurrent uploads). Each draft publishes one observable state so a card
 * can render progress, failure, and readiness without guessing. Removing a
 * draft aborts its upload and revokes its preview; releasing the registry
 * aborts everything and leaves nothing in flight.
 *
 * DOM-free by construction: object URLs and size probes are injected seams so
 * the node-only web gate can drive the whole state machine.
 */

import type { FileAttachmentRef, FileUploadApi, FileUploadProgress } from './upload.ts'

/** One draft's live upload state. */
export type DraftFileUpload =
  | { readonly status: 'uploading', readonly loaded: number, readonly total?: number }
  | { readonly status: 'ready', readonly receiptId: string, readonly file: FileAttachmentRef }
  | { readonly status: 'error', readonly message: string }

/** One draft attachment: an image kept in the page, or a file being uploaded. */
export type DraftAttachment =
  | {
      readonly kind: 'image'
      readonly id: string
      readonly file: File
      readonly previewUrl: string
      readonly width?: number
      readonly height?: number
    }
  | { readonly kind: 'file', readonly id: string, readonly file: File }

/** The media types the image arm accepts (the dsh `isImageMediaType`). */
const IMAGE_MEDIA_TYPES: ReadonlySet<string> = new Set([
  'image/png',
  'image/jpeg',
  'image/webp',
  'image/gif',
])

/** Whether a browser-declared MIME selects the image draft arm. */
export function isImageMediaType(value: string): boolean {
  return IMAGE_MEDIA_TYPES.has(value)
}

/** The seams the registry needs from its host page. */
export interface DraftHost {
  /** A fresh identity. */
  readonly newId: () => string
  /** An object URL for a preview. */
  readonly createPreviewUrl: (file: Blob) => string
  /** Release an object URL. */
  readonly revokePreviewUrl: (url: string) => void
  /** Read one image's intrinsic size, when the platform reports it. */
  readonly probeSize?: (url: string) => Promise<{ readonly width: number, readonly height: number } | undefined>
  /** The concurrent-upload cap (dsh's `2`). */
  readonly concurrency?: number
}

/** The browser host implementation the app installs. */
export const browserDraftHost: DraftHost = {
  newId: () => (
    typeof crypto !== 'undefined' && 'randomUUID' in crypto
      ? crypto.randomUUID()
      : `${String(Date.now())}-${String(Math.random())}`
  ),
  createPreviewUrl: (file) => URL.createObjectURL(file),
  revokePreviewUrl: (url) => { URL.revokeObjectURL(url) },
  probeSize: (url) => new Promise((resolve) => {
    const image = new Image()
    image.onload = () => { resolve({ width: image.naturalWidth, height: image.naturalHeight }) }
    image.onerror = () => { resolve(undefined) }
    image.src = url
  }),
  concurrency: 2,
}

/** The registry's observable faces. */
export interface DraftRegistry {
  /** Register one intake batch for a session; answers the ordered drafts. */
  addFiles(sessionId: string, files: readonly File[]): readonly DraftAttachment[]
  /** Current drafts for this session in intake order. */
  drafts(sessionId: string): readonly DraftAttachment[]
  /** Claim one submission's owned drafts; later claims/current additions cannot consume it. */
  claim(sessionId: string): readonly DraftAttachment[]
  /** Drop one successful submission's claim, by identity, without touching later drafts. */
  releaseClaimed(drafts: readonly DraftAttachment[]): void
  /** One draft's upload state, when it is a file draft. */
  upload(id: string): DraftFileUpload | undefined
  /** Restart one failed upload for its last-bound session. */
  retry(id: string): void
  /** Drop one draft (aborting its upload, revoking its preview). */
  remove(id: string): void
  /** Drop the drafts one accepted submission consumed. */
  release(ids: readonly string[]): void
  /** Restore one rejected submission's claim beside its original session. */
  restore(drafts: readonly DraftAttachment[]): void
  /** Drop every draft and abort every upload (service teardown). */
  dispose(): void
}

/**
 * Create the draft registry.
 * @param api - the upload face.
 * @param host - the page seams (ids, preview URLs, concurrency).
 * @param onChange - notified whenever the draft list or an upload state moves.
 * @returns the registry.
 */
export function createDraftRegistry(
  api: FileUploadApi,
  host: DraftHost = browserDraftHost,
  onChange: () => void = () => {},
): DraftRegistry {
  const drafts = new Map<string, DraftAttachment>()
  const uploads = new Map<string, DraftFileUpload>()
  const submissions = new Map<string, DraftAttachment>()
  const operations = new Map<string, AbortController>()
  /** The session each file draft was last bound to (the retry arm). */
  const sessions = new Map<string, string>()
  /** Queued uploads in FIFO order; the pump runs at most `concurrency` of them. */
  const queue: Array<() => Promise<void>> = []
  let active = 0
  const concurrency = Math.max(1, host.concurrency ?? 2)

  const notify = (): void => { onChange() }

  const pump = (): void => {
    while (active < concurrency) {
      const run = queue.shift()
      if (run === undefined) return
      active += 1
      void run().finally(() => {
        active -= 1
        pump()
      })
    }
  }

  const forget = (id: string): void => {
    const operation = operations.get(id)
    operations.delete(id)
    operation?.abort()
    const draft = drafts.get(id) ?? submissions.get(id)
    drafts.delete(id)
    submissions.delete(id)
    if (draft?.kind === 'image') host.revokePreviewUrl(draft.previewUrl)
    uploads.delete(id)
    sessions.delete(id)
  }

  const beginUpload = (sessionId: string, draft: DraftAttachment & { kind: 'file' }): void => {
    operations.get(draft.id)?.abort()
    const controller = new AbortController()
    operations.set(draft.id, controller)
    sessions.set(draft.id, sessionId)
    uploads.set(draft.id, { status: 'uploading', loaded: 0 })
    notify()
    const live = (): boolean => operations.get(draft.id) === controller
    const run = async (): Promise<void> => {
      if (controller.signal.aborted || !live()) return
      try {
        const result = await api.upload(
          sessionId,
          draft.file,
          draft.file.name === '' ? undefined : draft.file.name,
          controller.signal,
          (progress: FileUploadProgress) => {
            if (!live()) return
            uploads.set(draft.id, {
              status: 'uploading',
              loaded: progress.loaded,
              ...(progress.total === undefined ? {} : { total: progress.total }),
            })
            notify()
          },
        )
        if (!live()) return
        uploads.set(draft.id, { status: 'ready', receiptId: result.receiptId, file: result.file })
        notify()
      } catch (error) {
        if (!live()) return
        uploads.set(draft.id, {
          status: 'error',
          message: error instanceof Error ? error.message : String(error),
        })
        notify()
      } finally {
        if (live()) operations.delete(draft.id)
      }
    }
    queue.push(run)
    pump()
  }

  return {
    addFiles(sessionId, files) {
      const added: DraftAttachment[] = []
      for (const file of files) {
        const id = host.newId()
        if (isImageMediaType(file.type)) {
          const draft: DraftAttachment = {
            kind: 'image',
            id,
            file,
            previewUrl: host.createPreviewUrl(file),
          }
          drafts.set(id, draft)
          sessions.set(id, sessionId)
          added.push(draft)
          void host.probeSize?.(draft.previewUrl).then((size) => {
            if (size === undefined) return
            const current = drafts.get(id)
            if (current === undefined || current.kind !== 'image') return
            drafts.set(id, { ...current, width: size.width, height: size.height })
            notify()
          })
          continue
        }
        const draft: DraftAttachment = { kind: 'file', id, file }
        drafts.set(id, draft)
        added.push(draft)
        beginUpload(sessionId, draft)
      }
      notify()
      return added
    },
    drafts: (sessionId) => [...drafts.values()].filter((draft) => sessions.get(draft.id) === sessionId),
    claim(sessionId) {
      const owned: DraftAttachment[] = []
      for (const [id, draft] of drafts) {
        if (sessions.get(id) !== sessionId) continue
        drafts.delete(id)
        submissions.set(id, draft)
        owned.push(draft)
      }
      notify()
      return owned
    },
    releaseClaimed(owned) {
      // Claims removed from the current rail are the only ones released here;
      // an awaited transmission never deletes a later attachment.
      for (const draft of owned) forget(draft.id)
      notify()
    },
    upload: (id) => uploads.get(id),
    retry(id) {
      const draft = drafts.get(id)
      if (draft === undefined || draft.kind !== 'file') return
      if (uploads.get(id)?.status !== 'error') return
      beginUpload(sessions.get(id) ?? '', draft)
    },
    remove(id) {
      forget(id)
      notify()
    },
    release(ids) {
      for (const id of ids) forget(id)
      notify()
    },
    restore(owned) {
      for (const draft of owned) {
        drafts.set(draft.id, draft)
        submissions.delete(draft.id)
      }
      // Continue restoring entries created after the submission without
      // relocating them ahead of newer user attachments.
      // Restore in FIFO order, preserving a claim's original relative order.
      for (const draft of owned) {
        drafts.delete(draft.id)
        drafts.set(draft.id, draft)
      }
      notify()
    },
    dispose() {
      for (const operation of operations.values()) operation.abort()
      operations.clear()
      queue.length = 0
      for (const draft of [...drafts.values(), ...submissions.values()]) {
        if (draft.kind === 'image') host.revokePreviewUrl(draft.previewUrl)
      }
      drafts.clear()
      uploads.clear()
      submissions.clear()
      sessions.clear()
      notify()
    },
  }
}
