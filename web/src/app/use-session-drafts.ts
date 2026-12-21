import { copyOf } from '../api/attachment-copy.ts'
import type { DraftRegistry } from '../api/drafts.ts'
import { browserDraftHost, createDraftRegistry } from '../api/drafts.ts'
import type { WebClient } from '../api/index.ts'
import { createWebConnectionRpc } from '../api/index.ts'
import type { ImageLimits } from '../api/prompt-attachments.ts'
import { callApi } from '../api/rpc.ts'
import { createFileUploadApi } from '../api/upload.ts'
import type { AppStore } from '../state/app-store.ts'
import { useCallback, useEffect, useRef, useState } from 'react'

/** Parse one `imageLimits` projection value into the typed gate input.
 *
 * The wire document is the `fr-attachment` limits snapshot verbatim. A
 * partially shaped or absent value answers `undefined`, which means "no
 * local gate": the backend remains the authority and a guessed ceiling must
 * never refuse a file the host would accept.
 */
export function parseImageLimits(value: unknown): ImageLimits | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const record = value as Record<string, unknown>
  const number = (key: string): number | undefined => {
    const raw = record[key]
    return typeof raw === 'number' && Number.isSafeInteger(raw) && raw > 0 ? raw : undefined
  }
  const maxImageBytes = number('maxImageBytes')
  const maxImagesPerMessage = number('maxImagesPerMessage')
  const maxMessageImageBytes = number('maxMessageImageBytes')
  const maxImagePixels = number('maxImagePixels')
  const maxImageDimension = number('maxImageDimension')
  const mediaTypes = Array.isArray(record.mediaTypes)
    ? record.mediaTypes.filter((entry): entry is string => typeof entry === 'string')
    : undefined
  if (
    maxImageBytes === undefined
    || maxImagesPerMessage === undefined
    || maxMessageImageBytes === undefined
    || maxImagePixels === undefined
    || maxImageDimension === undefined
    || mediaTypes === undefined
  ) {
    return undefined
  }
  return { maxImageBytes, maxImagesPerMessage, maxMessageImageBytes, maxImagePixels, maxImageDimension, mediaTypes }
}

export interface useSessionDraftsInput {
  appStore: AppStore
  clientRef: import('react').MutableRefObject<WebClient | undefined>
  created: boolean
  selectedId: string | undefined
}

/** Draft attachments, image limits, and the attachment seat for the composer. */
export function useSessionDrafts(input: useSessionDraftsInput) {
  const { appStore, clientRef, created, selectedId } = input

  const [drafts, setDrafts] = useState<readonly import('../api/drafts.ts').DraftAttachment[]>([])
  const registryRef = useRef<DraftRegistry | undefined>(undefined)
  const [registry, setRegistry] = useState<DraftRegistry | undefined>(undefined)
  const [previewImage, setPreviewImage] = useState<string | undefined>(undefined)

  useEffect(() => {
    setDrafts(registryRef.current?.drafts(selectedId ?? '') ?? [])
  }, [selectedId])

  useEffect(() => {
    const client = clientRef.current
    if (client === undefined) return
    const uploadApi = createFileUploadApi(createWebConnectionRpc())
    const registry = createDraftRegistry(
      uploadApi,
      browserDraftHost,
      // `drafts()` answers a fresh array every notification, so this one
      // state set both refreshes the rail and re-reads each upload's live
      // state through the seat below.
      () => { setDrafts(registry.drafts(appStore.getSnapshot().sessions.selectedId ?? '')) },
    )
    registryRef.current = registry
    setRegistry(registry)
    return () => {
      registry.dispose()
      registryRef.current = undefined
      setRegistry(undefined)
      setDrafts([])
    }
  }, [appStore, created])

  const [imageLimits, setImageLimits] = useState<ImageLimits | undefined>(undefined)
  useEffect(() => {
    const client = clientRef.current
    if (!created || client === undefined) return
    const controller = new AbortController()
    void (async () => {
      try {
        const raw = await callApi<unknown>(createWebConnectionRpc(), 'fileUploads/limits', {}, controller.signal)
        if (!controller.signal.aborted) setImageLimits(parseImageLimits(raw))
      } catch {
        // An unreachable limits face leaves the gate open: the backend is
        // the authority and a local refusal on guessed numbers is worse.
      }
    })()
    return () => { controller.abort() }
  }, [created])

  const addFiles = useCallback((files: readonly File[]) => {
    const registry = registryRef.current
    const sessionId = appStore.getSnapshot().sessions.selectedId
    if (registry === undefined || sessionId === undefined) return
    const added = registry.addFiles(sessionId, files)
    setDrafts(registry.drafts(sessionId))
    void added
  }, [appStore])

  const attachmentSeat = selectedId === undefined || registry === undefined
    ? undefined
    : {
        registry,
        drafts,
        upload: (id: string) => registry.upload(id),
        limits: imageLimits,
        onAddFiles: addFiles,
        onRemove: (id: string) => {
          registry.remove(id)
          setDrafts(registry.drafts(selectedId))
        },
        onRetry: (id: string) => {
          registry.retry(id)
          setDrafts(registry.drafts(selectedId))
        },
        onDirectoryRefused: () => { appStore.toast(copyOf('attachment.directoryDesktopOnly')) },
        onPreview: (url: string) => { setPreviewImage(url) },
      }

  return {
    addFiles,
    attachmentSeat,
    drafts,
    imageLimits,
    previewImage,
    registry,
    registryRef,
    setDrafts,
    setImageLimits,
    setPreviewImage,
    setRegistry,
  }
}
