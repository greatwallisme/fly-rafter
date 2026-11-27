/** Attachment failure and limit copy (W6-a; the dsh
 * `ui-conversation/src/client/image-labels.ts` + `locales.ts` strings).
 *
 * Two vocabularies the browser must speak:
 *
 * - the **backend's** admission refusal vocabulary (`session/attachment-invalid`
 *   with `details.reason`). fr-attachment's error codes are the dsh names
 *   verbatim, so the mapping is a straight transcription.
 * - the **local** admission refusals this build raises before the wire
 *   (`AdmissionRefusal`), whose keys are copy keys rather than backend codes.
 *
 * Every string is the dsh zh dictionary line verbatim. An unknown reason is
 * never swallowed: it surfaces inside the generic send-failed line with the
 * reason intact, so an operator can see what the backend actually said.
 */

import type { AdmissionRefusal } from './prompt-attachments.ts'

/** The attachment copy table (the dsh `conversation` namespace zh lines). */
export const ATTACHMENT_COPY = {
  'attachment.dropTitle': '文件或图片拖动到此处即可添加',
  'attachment.dropDesc': '图片限制：最多 {count} 张，每张 {size}',
  'attachment.dropBlocked': '当前无法添加文件或图片',
  'attachment.directoryDesktopOnly': '只有桌面端支持添加文件夹，浏览器里请添加单个文件',
  'image.unsupportedType': '仅支持 PNG、JPG、WebP、GIF 格式的图片',
  'image.tooMany': '一条消息最多添加 {count} 张图片',
  'image.fileTooLarge': '单张图片不能超过 {size}',
  'image.totalTooLarge': '图片总大小超过 {size}，请移除部分图片',
  'image.tooManyPixels': '图片分辨率过大，请压缩后重试',
  'image.dimensionTooLarge': '图片宽高不能超过 {size}px，请缩小后重试',
  'image.modelUnsupported': '当前模型不支持图片，请切换支持图片的模型',
  'image.sendFailed': '图片发送失败（{reason}），请重新添加图片后再试',
  'file.pending': '待发送文件',
  'file.remove': '移除文件 {name}',
  'file.uploading': '上传中…',
  'file.uploadFailed': '上传失败，点击重试',
  'file.retry': '重试上传 {name}',
  'file.stillUploading': '文件还在上传，请等待上传完成后发送',
  'file.sessionUnavailable': '会话不可用，无法上传文件',
  'file.notStaged': '文件尚未上传成功，请重新添加后再试',
  'file.label': '文件',
  'image.pending': '待发送图片',
  'image.openOriginal': '查看原图',
  'image.original': '原图',
  'image.label': '图片',
} as const

/** One copy key. */
export type AttachmentCopyKey = keyof typeof ATTACHMENT_COPY

/** Substitute a copy line's interpolation slots from `values`. */
export function interpolate(
  line: string,
  values: Readonly<Record<string, string | number>> | undefined,
): string {
  if (values === undefined) return line
  return line.replace(/\{(\w+)\}/gu, (match, key: string) => {
    const value = values[key]
    return value === undefined ? match : String(value)
  })
}

/** Read one copy line, interpolated. */
export function copyOf(
  key: AttachmentCopyKey,
  values?: Readonly<Record<string, string | number>>,
): string {
  return interpolate(ATTACHMENT_COPY[key], values)
}

/** Human byte size (the dsh `imageSizeText`: one decimal place above a KiB). */
export function imageSizeText(bytes: number): string {
  if (bytes < 1024) return `${String(bytes)} B`
  const kib = bytes / 1024
  if (kib < 1024) return `${kib.toFixed(1)} KB`
  return `${(kib / 1024).toFixed(1)} MB`
}

/** One deployment limit a copy line names. The unit differs per line, which
 * is why the caller passes the specific value rather than a byte ceiling. */
export type NamedLimit =
  | { readonly unit: 'bytes', readonly value: number }
  | { readonly unit: 'count', readonly value: number }
  | { readonly unit: 'pixels', readonly value: number }

/** Render one named limit into a copy line's size slot. */
function renderLimit(limit: NamedLimit): string {
  return limit.unit === 'bytes' ? imageSizeText(limit.value) : String(limit.value)
}

/**
 * Map one backend admission reason to its copy line (the dsh
 * `attachmentErrorText` switch, transcribed arm for arm).
 *
 * @param reason - the `details.reason` a refusal carried.
 * @param limit - the deployment limit the line names, when it names one.
 * @returns the copy line, or `undefined` when the reason is not one of the
 * known arms or the line needs a limit that was not supplied (the caller then
 * falls back to the generic line, as dsh does).
 */
export function copyForReason(reason: string, limit?: NamedLimit): string | undefined {
  switch (reason) {
    case 'MODEL_DOES_NOT_SUPPORT_IMAGES':
      return copyOf('image.modelUnsupported')
    case 'FILE_NOT_STAGED':
      return copyOf('file.notStaged')
    case 'IMAGE_TOO_MANY_PIXELS':
      return copyOf('image.tooManyPixels')
    case 'IMAGE_DIMENSION_TOO_LARGE':
      return limit === undefined ? undefined : copyOf('image.dimensionTooLarge', { size: renderLimit(limit) })
    case 'INVALID_IMAGE':
    case 'INVALID_IMAGE_BASE64':
    case 'IMAGE_TYPE_MISMATCH':
      return copyOf('image.unsupportedType')
    case 'TOO_MANY_IMAGES':
      return limit === undefined ? undefined : copyOf('image.tooMany', { count: renderLimit(limit) })
    case 'IMAGE_TOO_LARGE':
      return limit === undefined ? undefined : copyOf('image.fileTooLarge', { size: renderLimit(limit) })
    case 'IMAGES_TOO_LARGE':
      return limit === undefined ? undefined : copyOf('image.totalTooLarge', { size: renderLimit(limit) })
    default:
      return undefined
  }
}

/**
 * Render one local admission refusal (this build's pre-wire gate).
 *
 * @param refusal - the refusal the gate raised.
 * @returns the copy line.
 */
export function copyForRefusal(refusal: AdmissionRefusal): string {
  const { key, values } = refusal
  if (key === 'file.stillUploading') return copyOf('file.stillUploading')
  // Only the byte-named lines render their value through the size formatter.
  // `image.dimensionTooLarge` names PIXELS, so a byte format would print
  // "8.0 KB" where the copy says "…{size}px".
  const bytesNamed = key === 'image.fileTooLarge' || key === 'image.totalTooLarge'
  const rendered = bytesNamed && values !== undefined && typeof values.size === 'number'
    ? { ...values, size: imageSizeText(values.size) }
    : values
  return copyOf(key, rendered)
}

/** The live limits a backend refusal's line may name. */
export interface FailureLimits {
  readonly maxImageBytes: number
  readonly maxImagesPerMessage: number
  readonly maxMessageImageBytes: number
  readonly maxImageDimension: number
}

/** The limit one reason names, in that reason's own unit. */
function limitForReason(reason: string, limits: FailureLimits | undefined): NamedLimit | undefined {
  if (limits === undefined) return undefined
  switch (reason) {
    case 'TOO_MANY_IMAGES':
      return { unit: 'count', value: limits.maxImagesPerMessage }
    case 'IMAGE_DIMENSION_TOO_LARGE':
      return { unit: 'pixels', value: limits.maxImageDimension }
    case 'IMAGES_TOO_LARGE':
      return { unit: 'bytes', value: limits.maxMessageImageBytes }
    default:
      return { unit: 'bytes', value: limits.maxImageBytes }
  }
}

/**
 * Render one attachment failure for display.
 *
 * A known backend reason maps through the dsh switch; an unknown one falls
 * back to the generic send-failed line **with the reason intact**, so the
 * operator sees what actually came back instead of a swallowed detail.
 *
 * @param input - either a local refusal, or a backend `{code, reason?}` pair.
 * @param limits - the live limits, for the lines that name a size.
 * @returns the display line.
 */
export function attachmentFailureText(
  input:
    | { readonly kind: 'refusal', readonly refusal: AdmissionRefusal }
    | { readonly kind: 'backend', readonly code: string, readonly reason?: string },
  limits?: FailureLimits,
): string {
  if (input.kind === 'refusal') return copyForRefusal(input.refusal)
  const reason = input.reason ?? input.code
  const known = copyForReason(reason, limitForReason(reason, limits))
  return known ?? copyOf('image.sendFailed', { reason })
}
