/** Prompt assembly over draft attachments (W6-a; the dsh
 * `ConversationController.sendSession` + `InputBar` admission half).
 *
 * One submission does three things, in this order, and each is a separate
 * seam so the node-only gate can pin them:
 *
 * 1. **admit** — with an `imageLimits` projection in hand, refuse an image
 *    batch that exceeds the deployment's numbers before anything crosses the
 *    wire. Without one, admit everything: the backend still fail-closes, and
 *    refusing on guessed numbers would be worse than letting the real
 *    authority answer.
 * 2. **serialize** — image drafts become `{type:'image', data, mediaType,
 *    name?}`, file drafts become `{type:'file', receiptId}` in draft order,
 *    and the prompt text rides last (the dsh `sendSession` content order).
 *    A file draft that has not finished uploading refuses the whole
 *    submission rather than sending a receipt the backend would reject.
 * 3. **submit** — one `session.prompt` call. Only success releases the
 *    drafts; a refusal keeps them so the user can fix and retry.
 */

import type { DraftAttachment, DraftRegistry } from './drafts.ts'
import { isImageMediaType } from './drafts.ts'
import type { FileAttachmentRef } from './upload.ts'

/** The live admission limits (the `imageLimits` projection's wire value). */
export interface ImageLimits {
  readonly maxImageBytes: number
  readonly maxImagesPerMessage: number
  readonly maxMessageImageBytes: number
  readonly maxImagePixels: number
  readonly maxImageDimension: number
  readonly mediaTypes: readonly string[]
}

/** One admission refusal: a copy key plus its interpolation values. */
export interface AdmissionRefusal {
  readonly key:
    | 'image.tooMany'
    | 'image.fileTooLarge'
    | 'image.totalTooLarge'
    | 'image.dimensionTooLarge'
    | 'image.unsupportedType'
    | 'file.stillUploading'
  readonly values?: Readonly<Record<string, string | number>>
}

/** One prompt content part (the dsh wire union). */
export type PromptContentPart =
  | { readonly type: 'image', readonly data: string, readonly mediaType: string, readonly name?: string }
  | { readonly type: 'file', readonly receiptId: string }
  | { readonly type: 'text', readonly text: string }

/** The byte read a submission needs for one image draft. */
export type ImageEncoder = (file: File) => Promise<{ readonly data: string, readonly mediaType: string }>

/** The browser encoder: a `FileReader` data-URL read, then the base64 tail. */
export const browserImageEncoder: ImageEncoder = async (file) => {
  const data = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => { resolve(String(reader.result)) }
    reader.onerror = () => { reject(reader.error ?? new Error('image read failed')) }
    reader.readAsDataURL(file)
  })
  const comma = data.indexOf(',')
  return { data: comma < 0 ? data : data.slice(comma + 1), mediaType: file.type }
}

/** A draft's image draft narrowed for the size probe. */
function imageDraftsOf(drafts: readonly DraftAttachment[]): readonly (DraftAttachment & { kind: 'image' })[] {
  return drafts.filter((draft): draft is DraftAttachment & { kind: 'image' } => draft.kind === 'image')
}

/**
 * Decide whether one intake batch may be admitted (the dsh `InputBar`
 * `canAccept` gate).
 *
 * Every arm mirrors the dsh checks in the same order. An absent limits
 * projection answers `undefined` — "admit" — because the backend is the real
 * authority and a local guess must never refuse a file the deployment would
 * accept.
 *
 * @param drafts - the drafts a submission would carry (usually all of them).
 * @param limits - the live limits, or `undefined` when the projection is absent.
 * @returns the first refusal, or `undefined` when admitted.
 */
export function admitDrafts(
  drafts: readonly DraftAttachment[],
  limits: ImageLimits | undefined,
): AdmissionRefusal | undefined {
  if (limits === undefined) return undefined
  const images = imageDraftsOf(drafts)
  if (images.length > limits.maxImagesPerMessage) {
    return { key: 'image.tooMany', values: { count: limits.maxImagesPerMessage } }
  }
  let total = 0
  for (const image of images) {
    if (!limits.mediaTypes.includes(image.file.type) || !isImageMediaType(image.file.type)) {
      return { key: 'image.unsupportedType' }
    }
    if (image.file.size > limits.maxImageBytes) {
      return { key: 'image.fileTooLarge', values: { size: limits.maxImageBytes } }
    }
    total += image.file.size
    if (image.width !== undefined && image.height !== undefined) {
      const longest = Math.max(image.width, image.height)
      if (longest > limits.maxImageDimension) {
        return { key: 'image.dimensionTooLarge', values: { size: limits.maxImageDimension } }
      }
    }
  }
  if (total > limits.maxMessageImageBytes) {
    return { key: 'image.totalTooLarge', values: { size: limits.maxMessageImageBytes } }
  }
  return undefined
}

/**
 * Serialize the drafts one submission carries into prompt content parts
 * (attachments first, in draft order, then the text).
 *
 * @param drafts - the ordered drafts to serialize.
 * @param uploads - the registry's upload lookup.
 * @param encode - the image byte reader.
 * @param text - the prompt text (empty is dropped).
 * @returns the ordered content parts, or the refusal that blocked assembly.
 */
export async function serializeDrafts(
  drafts: readonly DraftAttachment[],
  uploads: DraftRegistry,
  encode: ImageEncoder,
  text: string,
): Promise<{ readonly ok: true, readonly content: readonly PromptContentPart[] }
  | { readonly ok: false, readonly refusal: AdmissionRefusal }> {
  const parts: PromptContentPart[] = []
  for (const draft of drafts) {
    if (draft.kind === 'image') {
      const { data, mediaType } = await encode(draft.file)
      parts.push({
        type: 'image',
        data,
        mediaType,
        ...(draft.file.name === '' ? {} : { name: draft.file.name }),
      })
      continue
    }
    const upload = uploads.upload(draft.id)
    if (upload === undefined || upload.status !== 'ready') {
      return { ok: false, refusal: { key: 'file.stillUploading' } }
    }
    parts.push({ type: 'file', receiptId: upload.receiptId })
  }
  if (text !== '') parts.push({ type: 'text', text })
  return { ok: true, content: parts }
}

/** The one prompt call a submission makes. */
export type PromptSubmit = (
  content: readonly PromptContentPart[],
) => Promise<{ readonly accepted: true }>

/** The backend failure one submission hit, when the caller's submit raised a
 * structured `/api` failure (the `session/attachment-invalid` arm carries the
 * admission reason under `details.reason`). */
export interface BackendFailure {
  readonly code: string
  readonly reason?: string
}

/** The outcome of one submission attempt. */
export type SubmitOutcome =
  | { readonly kind: 'success' }
  | { readonly kind: 'refused', readonly refusal: AdmissionRefusal }
  | { readonly kind: 'error', readonly reason: string, readonly backend?: BackendFailure }

/**
 * Run one submission end to end.
 *
 * Drafts are released only when the backend answers success: a refusal keeps
 * them (and the failure text) so the user can correct and resubmit — the dsh
 * "an error outcome keeps the draft and attachments" rule.
 *
 * @param drafts - the ordered drafts this submission carries.
 * @param text - the prompt text.
 * @param registry - the draft registry (upload lookup + release).
 * @param limits - the live admission limits, or `undefined`.
 * @param encode - the image byte reader.
 * @param submit - the prompt call.
 * @returns the outcome.
 */
export async function submitDrafts(
  drafts: readonly DraftAttachment[],
  text: string,
  registry: DraftRegistry,
  limits: ImageLimits | undefined,
  encode: ImageEncoder,
  submit: PromptSubmit,
): Promise<SubmitOutcome> {
  const refusal = admitDrafts(drafts, limits)
  if (refusal !== undefined) return { kind: 'refused', refusal }
  const serialized = await serializeDrafts(drafts, registry, encode, text)
  if (!serialized.ok) return { kind: 'refused', refusal: serialized.refusal }
  try {
    await submit(serialized.content)
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error)
    const backend = backendFailureOf(error)
    return backend === undefined
      ? { kind: 'error', reason: message }
      : { kind: 'error', reason: message, backend }
  }
  registry.release(drafts.map((draft) => draft.id))
  return { kind: 'success' }
}

/** Read the structured failure off one raised submit error, when it is the
 * `/api` `ApiError` shape (a duck-typed read keeps this module free of a
 * value import from the rpc layer). */
function backendFailureOf(error: unknown): BackendFailure | undefined {
  if (typeof error !== 'object' || error === null) return undefined
  const record = error as Record<string, unknown>
  if (typeof record.code !== 'string') return undefined
  const details = record.details
  const reason = typeof details === 'object' && details !== null
    && typeof (details as Record<string, unknown>).reason === 'string'
    ? (details as Record<string, string>).reason
    : undefined
  return reason === undefined ? { code: record.code } : { code: record.code, reason }
}

/** One receipt-bearing draft's stored reference, for a card that wants to
 * show the admitted file (the registry's `ready` state carries it). */
export interface AdmittedFile {
  readonly receiptId: string
  readonly file: FileAttachmentRef
}
