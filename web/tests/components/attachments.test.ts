/** Attachment face behavior pins (W6-a; vitest, the web gate owns the TS face).
 *
 * Every case drives a real module with injected seams: the upload carriers
 * through a fake transport, the draft registry through a fake API and host,
 * and the prompt assembly through the registry. No DOM is involved — the
 * same shape the rest of this suite uses.
 */

import { describe, expect, it } from 'vitest'
import {
  bytesToBase64,
  createFileUploadApi,
  FILE_UPLOAD_PATH,
  parseFileUploadResult,
  type FileUploadTransport,
} from '../../src/api/upload.ts'
import { createDraftRegistry, isImageMediaType, type DraftHost } from '../../src/api/drafts.ts'
import {
  admitDrafts,
  serializeDrafts,
  submitDrafts,
  type ImageLimits,
} from '../../src/api/prompt-attachments.ts'
import {
  attachmentFailureText,
  copyForReason,
  copyOf,
  imageSizeText,
} from '../../src/api/attachment-copy.ts'
import { createWebConnectionRpc } from '../../src/api/index.ts'
import { fakeFetch, jsonResponse, type RecordedCall } from '../transport/doubles.ts'

const LIMITS: ImageLimits = {
  maxImageBytes: 20 * 1024 * 1024,
  maxImagesPerMessage: 20,
  maxMessageImageBytes: 200 * 1024 * 1024,
  maxImagePixels: 64_000_000,
  maxImageDimension: 8192,
  mediaTypes: ['image/png', 'image/jpeg', 'image/webp', 'image/gif'],
}

/** A browser File stand-in with just the fields the registry reads. */
function fakeFile(name: string, type: string, size: number): File {
  return { name, type, size } as File
}

/** A deterministic host: ids count up, preview URLs are synthetic. */
function fakeHost(overrides: Partial<DraftHost> = {}): DraftHost {
  let counter = 0
  return {
    newId: () => `d${String(++counter)}`,
    createPreviewUrl: (file) => `blob:${(file as File).name}`,
    revokePreviewUrl: () => {},
    concurrency: 2,
    ...overrides,
  }
}

/** One recorded unary call's `{args}` payload. */
function argsOf(call: RecordedCall): Record<string, unknown> {
  const payload = JSON.parse(call.init.body as string) as { rpcId: string, payload: { args: Record<string, unknown> } }
  return payload.payload.args
}

/** A server-response envelope for one recorded unary call. */
function okEnvelope(call: RecordedCall, value: unknown): Response {
  const request = JSON.parse(call.init.body as string) as { rpcId: string }
  return jsonResponse({ type: 'server-response', rpcId: request.rpcId, result: { ok: true, value } })
}

describe('upload carriers', () => {
  it('sends exact bytes through the unary endpoint as canonical base64', async () => {
    const { impl, calls } = fakeFetch([
      (call) => okEnvelope(call, {
        receiptId: 'receipt-1',
        file: { attachmentId: 'att-1', name: 'a.txt', bytes: 3 },
      }),
    ])
    const api = createFileUploadApi(createWebConnectionRpc(impl))
    const value = await api.upload('s1', new Uint8Array([104, 105, 33]), 'a.txt')
    expect(value.receiptId).toBe('receipt-1')
    expect(calls).toHaveLength(1)
    expect(calls[0].route).toContain('fileUploads/upload')
    const args = argsOf(calls[0])
    expect(args.agentId).toBe('s1')
    expect((args.request as Record<string, unknown>).data).toBe(bytesToBase64(new Uint8Array([104, 105, 33])))
    expect((args.request as Record<string, unknown>).name).toBe('a.txt')
  })

  it('sends a Blob through the raw route with credentials and the session query', async () => {
    const requests: Array<{ path: string, body: unknown, headers: Record<string, string>, signal?: AbortSignal }> = []
    const transport: FileUploadTransport = (request) => {
      requests.push({ path: request.path, body: request.body, headers: request.headers, ...(request.signal === undefined ? {} : { signal: request.signal }) })
      return Promise.resolve({
        status: 200,
        body: JSON.stringify({
          ok: true,
          value: { receiptId: 'receipt-2', file: { attachmentId: 'att-2', name: 'b.pdf', bytes: 9 } },
        }),
      })
    }
    const api = createFileUploadApi(createWebConnectionRpc(), transport)
    const blob = new Blob(['hi'], { type: 'application/pdf' })
    const value = await api.upload('s2', blob, 'b.pdf')
    expect(value.receiptId).toBe('receipt-2')
    expect(requests).toHaveLength(1)
    expect(requests[0].path.startsWith(`${FILE_UPLOAD_PATH.slice(1)}?`)).toBe(true)
    expect(requests[0].path).toContain('sessionId=s2')
    expect(requests[0].path).toContain('name=b.pdf')
    expect(requests[0].headers['content-type']).toBe('application/octet-stream')
  })

  it('rejects a malformed success envelope instead of returning undefined fields', () => {
    expect(() => parseFileUploadResult(JSON.stringify({ ok: true, value: { receiptId: 'r' } })))
      .toThrow(/invalid receipt/u)
  })

  it('raises the business triple for a {ok:false} arm', () => {
    expect(() => parseFileUploadResult(JSON.stringify({
      ok: false,
      error: { code: 'session/not-found', message: 'no such session', details: {} },
    }))).toThrow(/no such session/u)
  })

  it('refuses a non-200 raw-route status with the dsh text', async () => {
    const transport: FileUploadTransport = () => Promise.resolve({ status: 502, body: '' })
    const api = createFileUploadApi(createWebConnectionRpc(), transport)
    await expect(api.upload('s1', new Blob(['x']))).rejects.toThrow(
      'file upload transport failed with HTTP 502',
    )
  })
})

describe('draft registry', () => {
  it('splits images from files: images get a preview, files start uploading', () => {
    const uploaded: string[] = []
    const api = {
      upload: (sessionId: string, data: Blob | Uint8Array | ReadableStream<Uint8Array>) => {
        uploaded.push(sessionId)
        void data
        return Promise.resolve({
          receiptId: 'r',
          file: { attachmentId: 'a', name: 'f', bytes: 1 },
        })
      },
    }
    const registry = createDraftRegistry(api, fakeHost())
    const drafts = registry.addFiles('s1', [
      fakeFile('shot.png', 'image/png', 100),
      fakeFile('doc.pdf', 'application/pdf', 200),
    ])
    expect(drafts.map((draft) => draft.kind)).toEqual(['image', 'file'])
    const image = drafts[0]
    if (image.kind !== 'image') throw new Error('expected an image draft')
    expect(image.previewUrl).toBe('blob:shot.png')
    // Exactly one upload: the file arm. The image keeps its bytes in-page.
    expect(uploaded).toEqual(['s1'])
  })

  it('keeps at most the concurrency cap in flight and drains the queue in order', async () => {
    let active = 0
    let peak = 0
    const order: string[] = []
    const api = {
      upload: async (_sessionId: string, data: Blob | Uint8Array | ReadableStream<Uint8Array>) => {
        const name = (data as File).name
        order.push(name)
        active += 1
        peak = Math.max(peak, active)
        await new Promise((resolve) => { setTimeout(resolve, 5) })
        active -= 1
        return { receiptId: `r-${name}`, file: { attachmentId: `a-${name}`, name, bytes: 1 } }
      },
    }
    const registry = createDraftRegistry(api, fakeHost({ concurrency: 2 }))
    registry.addFiles('s1', [
      fakeFile('1.txt', 'text/plain', 1),
      fakeFile('2.txt', 'text/plain', 1),
      fakeFile('3.txt', 'text/plain', 1),
      fakeFile('4.txt', 'text/plain', 1),
      fakeFile('5.txt', 'text/plain', 1),
    ])
    await new Promise((resolve) => { setTimeout(resolve, 80) })
    expect(peak).toBe(2)
    expect(order).toEqual(['1.txt', '2.txt', '3.txt', '4.txt', '5.txt'])
    for (const draft of registry.drafts('s1')) {
      expect(registry.upload(draft.id)?.status).toBe('ready')
    }
  })

  it('aborts an in-flight upload and revokes its preview on remove / dispose', async () => {
    const revoked: string[] = []
    const signals: AbortSignal[] = []
    const api = {
      upload: (_sessionId: string, data: Blob | Uint8Array | ReadableStream<Uint8Array>, _name?: string, signal?: AbortSignal) => {
        signals.push(signal as AbortSignal)
        void data
        return new Promise<never>(() => {}) // never settles: stays in flight
      },
    }
    const registry = createDraftRegistry(api, fakeHost({
      revokePreviewUrl: (url) => { revoked.push(url) },
    }))
    const drafts = registry.addFiles('s1', [
      fakeFile('shot.png', 'image/png', 10),
      fakeFile('slow.txt', 'text/plain', 10),
    ])
    const file = drafts[1]
    registry.remove(file.id)
    expect(signals[0].aborted).toBe(true)
    registry.dispose()
    // The image draft's preview is revoked on dispose.
    expect(revoked).toContain('blob:shot.png')
    expect(registry.drafts('s1')).toHaveLength(0)
  })

  it('retries only an errored upload', async () => {
    let attempts = 0
    const api = {
      upload: async (_sessionId: string, data: Blob | Uint8Array | ReadableStream<Uint8Array>) => {
        attempts += 1
        const name = (data as File).name
        if (attempts === 1) throw new Error('first attempt failed')
        return { receiptId: `r-${name}`, file: { attachmentId: 'a', name, bytes: 1 } }
      },
    }
    const registry = createDraftRegistry(api, fakeHost({ concurrency: 1 }))
    const [draft] = registry.addFiles('s1', [fakeFile('x.txt', 'text/plain', 1)])
    await new Promise((resolve) => { setTimeout(resolve, 20) })
    expect(registry.upload(draft.id)?.status).toBe('error')
    registry.retry(draft.id)
    await new Promise((resolve) => { setTimeout(resolve, 20) })
    expect(registry.upload(draft.id)?.status).toBe('ready')
    // A ready draft is not retried again.
    registry.retry(draft.id)
    await new Promise((resolve) => { setTimeout(resolve, 10) })
    expect(attempts).toBe(2)
  })

  it('accepts exactly the four raster media types as images', () => {
    for (const type of ['image/png', 'image/jpeg', 'image/webp', 'image/gif']) {
      expect(isImageMediaType(type)).toBe(true)
    }
    for (const type of ['image/svg+xml', 'image/bmp', 'application/pdf', '']) {
      expect(isImageMediaType(type)).toBe(false)
    }
  })
})

describe('session-owned submission claims', () => {
  it('keeps B attachments out of A and releases only the claimed submission', () => {
    const registry = createDraftRegistry({ upload: () => new Promise<never>(() => {}) }, fakeHost())
    registry.addFiles('a', [fakeFile('a.png', 'image/png', 1)])
    registry.addFiles('b', [fakeFile('b.png', 'image/png', 1)])
    const a = registry.claim('a')
    registry.addFiles('b', [fakeFile('later.png', 'image/png', 1)])
    registry.releaseClaimed(a)
    expect(registry.drafts('a')).toHaveLength(0)
    expect(registry.drafts('b').map((draft) => draft.file.name)).toEqual(['b.png', 'later.png'])
  })

  it('a refusal restores the claim to its own session and disposal covers pending claims', () => {
    const revoked: string[] = []
    const registry = createDraftRegistry({ upload: () => new Promise<never>(() => {}) }, fakeHost({
      revokePreviewUrl: (url) => { revoked.push(url) },
    }))
    registry.addFiles('a', [fakeFile('a.png', 'image/png', 1)])
    const claimed = registry.claim('a')
    expect(registry.drafts('a')).toHaveLength(0)
    registry.restore(claimed)
    expect(registry.drafts('a')).toEqual(claimed)
    registry.dispose()
    expect(revoked).toContain('blob:a.png')
  })
})

describe('prompt assembly', () => {
  it('orders attachments before the text part and never sends an unready receipt', async () => {
    const api = {
      upload: (_sessionId: string, data: Blob | Uint8Array | ReadableStream<Uint8Array>) => {
        void data
        return Promise.resolve({ receiptId: 'r-file', file: { attachmentId: 'a', name: 'f.pdf', bytes: 1 } })
      },
    }
    const registry = createDraftRegistry(api, fakeHost({ concurrency: 1 }))
    const drafts = registry.addFiles('s1', [
      fakeFile('shot.png', 'image/png', 100),
      fakeFile('f.pdf', 'application/pdf', 1),
    ])
    await new Promise((resolve) => { setTimeout(resolve, 20) })
    const encode = () => Promise.resolve({ data: 'AAAA', mediaType: 'image/png' })
    const serialized = await serializeDrafts(drafts, registry, encode, 'look')
    expect(serialized.ok).toBe(true)
    if (!serialized.ok) throw new Error('expected serialization to succeed')
    expect(serialized.content.map((part) => part.type)).toEqual(['image', 'file', 'text'])
    expect(serialized.content[1]).toEqual({ type: 'file', receiptId: 'r-file' })
    expect(serialized.content[2]).toEqual({ type: 'text', text: 'look' })
  })

  it('refuses the submission while a file draft is still uploading', async () => {
    const api = {
      upload: () => new Promise<never>(() => {}),
    }
    const registry = createDraftRegistry(api, fakeHost({ concurrency: 1 }))
    const drafts = registry.addFiles('s1', [fakeFile('slow.txt', 'text/plain', 1)])
    const encode = () => Promise.resolve({ data: '', mediaType: '' })
    const serialized = await serializeDrafts(drafts, registry, encode, 'hi')
    expect(serialized.ok).toBe(false)
    if (serialized.ok) throw new Error('expected a refusal')
    expect(serialized.refusal.key).toBe('file.stillUploading')
  })

  it('releases drafts only after the backend accepts', async () => {
    const registry = createDraftRegistry({ upload: () => new Promise<never>(() => {}) }, fakeHost())
    const drafts = registry.addFiles('s1', [fakeFile('shot.png', 'image/png', 100)])
    const encode = () => Promise.resolve({ data: 'AAAA', mediaType: 'image/png' })
    const accepted = await submitDrafts(drafts, 'hi', registry, LIMITS, encode, () => Promise.resolve({ accepted: true }))
    expect(accepted.kind).toBe('success')
    expect(registry.drafts('s1')).toHaveLength(0)
  })

  it('keeps drafts when the backend refuses', async () => {
    const registry = createDraftRegistry({ upload: () => new Promise<never>(() => {}) }, fakeHost())
    const drafts = registry.addFiles('s1', [fakeFile('shot.png', 'image/png', 100)])
    const encode = () => Promise.resolve({ data: 'AAAA', mediaType: 'image/png' })
    const refused = await submitDrafts(drafts, 'hi', registry, LIMITS, encode, () => Promise.reject(new Error('busy')))
    expect(refused.kind).toBe('error')
    expect(registry.drafts('s1')).toHaveLength(1)
  })
})

describe('admission limits', () => {
  it('admits everything when the projection is absent', () => {
    const drafts = Array.from({ length: 30 }, (_, index) => ({
      kind: 'image' as const,
      id: `i${String(index)}`,
      file: fakeFile('x.png', 'image/png', 1),
      previewUrl: 'blob:x',
    }))
    expect(admitDrafts(drafts, undefined)).toBeUndefined()
  })

  it('refuses over the image count with the count in the copy values', () => {
    const drafts = Array.from({ length: 21 }, (_, index) => ({
      kind: 'image' as const,
      id: `i${String(index)}`,
      file: fakeFile('x.png', 'image/png', 1),
      previewUrl: 'blob:x',
    }))
    const refusal = admitDrafts(drafts, LIMITS)
    expect(refusal?.key).toBe('image.tooMany')
    expect(refusal?.values).toEqual({ count: 20 })
  })

  it('refuses an oversized single image and an unsupported type', () => {
    const big = [{ kind: 'image' as const, id: 'i', file: fakeFile('big.png', 'image/png', 21 * 1024 * 1024), previewUrl: 'blob:big' }]
    expect(admitDrafts(big, LIMITS)?.key).toBe('image.fileTooLarge')
    const svg = [{ kind: 'image' as const, id: 'i', file: fakeFile('x.svg', 'image/svg+xml', 1), previewUrl: 'blob:x' }]
    expect(admitDrafts(svg, LIMITS)?.key).toBe('image.unsupportedType')
  })
})

describe('failure copy', () => {
  it('maps the known backend reasons to the dsh zh lines', () => {
    expect(copyForReason('FILE_NOT_STAGED')).toBe('文件尚未上传成功，请重新添加后再试')
    expect(copyForReason('INVALID_IMAGE')).toBe('仅支持 PNG、JPG、WebP、GIF 格式的图片')
    expect(copyForReason('MODEL_DOES_NOT_SUPPORT_IMAGES')).toBe('当前模型不支持图片，请切换支持图片的模型')
    expect(copyForReason('TOO_MANY_IMAGES', { unit: 'count', value: 20 }))
      .toBe('一条消息最多添加 20 张图片')
    expect(copyForReason('IMAGE_TOO_LARGE', { unit: 'bytes', value: 20 * 1024 * 1024 }))
      .toBe('单张图片不能超过 20.0 MB')
  })

  it('falls back to the generic line with the reason intact', () => {
    const text = attachmentFailureText({ kind: 'backend', code: 'session/attachment-invalid', reason: 'SOMETHING_NEW' })
    expect(text).toBe('图片发送失败（SOMETHING_NEW），请重新添加图片后再试')
  })

  it('names limits only when the caller supplied the matching unit', () => {
    // No limits: a size-naming reason falls back rather than printing undefined.
    expect(copyForReason('IMAGE_TOO_LARGE')).toBeUndefined()
  })

  it('renders local refusals and sizes the byte arms', () => {
    expect(attachmentFailureText({ kind: 'refusal', refusal: { key: 'file.stillUploading' } }))
      .toBe('文件还在上传，请等待上传完成后发送')
    expect(attachmentFailureText({
      kind: 'refusal',
      refusal: { key: 'image.fileTooLarge', values: { size: 20 * 1024 * 1024 } },
    })).toBe('单张图片不能超过 20.0 MB')
  })

  it('formats byte sizes with one decimal above a KiB', () => {
    expect(imageSizeText(512)).toBe('512 B')
    expect(imageSizeText(1536)).toBe('1.5 KB')
    expect(imageSizeText(3 * 1024 * 1024)).toBe('3.0 MB')
    expect(copyOf('image.tooMany', { count: 20 })).toBe('一条消息最多添加 20 张图片')
  })
})

describe('review follow-ups (W6-a)', () => {
  it('renders pixel and aggregate limits in their own units', () => {
    // A dimension arm names PIXELS: the copy must not run it through the
    // byte formatter ("8.0 KBpx" would be nonsense).
    expect(attachmentFailureText({
      kind: 'refusal',
      refusal: { key: 'image.dimensionTooLarge', values: { size: 8192 } },
    })).toBe('图片宽高不能超过 8192px，请缩小后重试')
    // The byte arms still format.
    expect(attachmentFailureText({
      kind: 'refusal',
      refusal: { key: 'image.totalTooLarge', values: { size: 200 * 1024 * 1024 } },
    })).toBe('图片总大小超过 200.0 MB，请移除部分图片')
  })

  it('refuses a side longer than the dimension cap', () => {
    const drafts = [{
      kind: 'image' as const,
      id: 'i',
      file: fakeFile('big.png', 'image/png', 100),
      previewUrl: 'blob:big',
      width: 9000,
      height: 100,
    }]
    expect(admitDrafts(drafts, LIMITS)?.key).toBe('image.dimensionTooLarge')
  })

  it('refuses an aggregate over the message ceiling', () => {
    // Twelve images each under the 20 MiB per-image cap whose sum (216 MiB)
    // exceeds the 200 MiB aggregate.
    const each = 18 * 1024 * 1024
    const drafts = Array.from({ length: 12 }, (_, index) => ({
      kind: 'image' as const,
      id: `i${String(index)}`,
      file: fakeFile(`p${String(index)}.png`, 'image/png', each),
      previewUrl: 'blob:x',
    }))
    const refusal = admitDrafts(drafts, LIMITS)
    expect(refusal?.key).toBe('image.totalTooLarge')
  })

  it('routes a structured backend refusal through the reason table', async () => {
    const { ApiError } = await import('../../src/api/rpc.ts')
    const registry = createDraftRegistry({ upload: () => new Promise<never>(() => {}) }, fakeHost())
    const drafts = registry.addFiles('s1', [fakeFile('shot.png', 'image/png', 100)])
    const encode = () => Promise.resolve({ data: 'AAAA', mediaType: 'image/png' })
    const refused = await submitDrafts(drafts, 'hi', registry, LIMITS, encode, () => Promise.reject(
      new ApiError('session/attachment-invalid', 'rejected', { reason: 'FILE_NOT_STAGED' }),
    ))
    expect(refused.kind).toBe('error')
    if (refused.kind !== 'error') throw new Error('expected an error outcome')
    expect(refused.backend?.reason).toBe('FILE_NOT_STAGED')
    expect(attachmentFailureText(
      { kind: 'backend', code: reflected(refused), reason: refused.backend?.reason },
      LIMITS,
    )).toBe('文件尚未上传成功，请重新添加后再试')
  })
})

/** Small helper so the test reads the code off the typed outcome without a
 * non-null assertion. */
function reflected(outcome: { readonly backend?: { readonly code: string } }): string {
  return outcome.backend?.code ?? ''
}
