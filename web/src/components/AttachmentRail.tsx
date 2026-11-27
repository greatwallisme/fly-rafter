/** The composer's draft attachment rail and drop overlay (W6-a).
 *
 * The rail renders the sample page's `attRail` family value for value
 * (`doc/appendix-web-sample/index.html`, `composer.css`): a 64px thumbnail
 * with its remove affordance for each accepted image, and a 240px file card
 * carrying the upload's state (spinner while uploading, name plus size when
 * ready, the retry line when failed).
 *
 * The overlay is dsh's `DropOverlay`: a full-viewport invitation while a file
 * drag is over the page. It is decoration only (`pointer-events: none`), so
 * the document-level listeners keep their enter/leave count accurate and the
 * composer owns accept/reject.
 *
 * Both components are presentational: the registry owns every state
 * transition, and nothing here fabricates a progress value the upload did not
 * report.
 */

import { createPortal } from 'react-dom'
import type { JSX } from 'react'
import type { DraftAttachment, DraftFileUpload } from '../api/drafts.ts'
import { copyOf, imageSizeText } from '../api/attachment-copy.ts'

/** One rail row's inputs. */
export interface AttachmentRailItem {
  readonly draft: DraftAttachment
  readonly upload: DraftFileUpload | undefined
  readonly onRemove: (id: string) => void
  readonly onRetry: (id: string) => void
  readonly onPreview: (url: string, name: string) => void
}

/** The close glyph shared by both card kinds (the sample's 10px cross). */
function CloseGlyph(): JSX.Element {
  return (
    <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="m2.5 2.5 5 5M7.5 2.5l-5 5" strokeLinecap="round" />
    </svg>
  )
}

/** One image draft: 64px object-URL thumbnail plus its remove button. */
function ImageItem(props: AttachmentRailItem & { readonly draft: DraftAttachment & { kind: 'image' } }): JSX.Element {
  const name = props.draft.file.name === '' ? copyOf('image.pending') : props.draft.file.name
  // The remove control is a SIBLING of the preview button, exactly as the
  // sample renders it: a button may not nest inside another button.
  return (
    <>
      <button
        type="button"
        className="attThumb"
        aria-label={`预览 ${name}`}
        onClick={() => { props.onPreview(props.draft.previewUrl, name) }}
      >
        <img src={props.draft.previewUrl} alt={name} />
      </button>
      <button
        type="button"
        className="attRemove"
        aria-label={`移除 ${name}`}
        onClick={() => { props.onRemove(props.draft.id) }}
      >
        <CloseGlyph />
      </button>
    </>
  )
}

/** One file draft: 240px card carrying the live upload state. */
function FileItem(props: AttachmentRailItem & { readonly draft: DraftAttachment & { kind: 'file' } }): JSX.Element {
  const name = props.draft.file.name === '' ? copyOf('file.label') : props.draft.file.name
  const upload = props.upload
  const failed = upload?.status === 'error'
  const inFlight = upload !== undefined && upload.status === 'uploading' ? upload : undefined
  const uploading = upload === undefined || upload.status === 'uploading'
  const progress = inFlight !== undefined && inFlight.total !== undefined && inFlight.total > 0
    ? Math.min(1, inFlight.loaded / inFlight.total)
    : undefined
  // A ready card names the file's own size: the durable reference reports the
  // stored byte count, so the sample's "64.2 KB" line is a real fact.
  const meta = uploading
    ? copyOf('file.uploading')
    : failed
      ? copyOf('file.uploadFailed')
      : imageSizeText(upload.status === 'ready' ? upload.file.bytes : props.draft.file.size)
  return (
    <div className={failed ? 'fileCard fileCardFailed' : 'fileCard'} title={name}>
      <span className="fileCardIcon" aria-hidden="true">
        {uploading
          ? <span className="fileCardSpinner" />
          : (
              // The sample's document glyph, value for value: the sample's
              // file card carries no type badge, so neither does this one.
              <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
                <path d="M5 2.5h7l3 3v12H5z" strokeLinejoin="round" />
                <path d="M12 2.5v3h3" strokeLinejoin="round" />
              </svg>
            )}
      </span>
      {failed
        ? (
            <button
              type="button"
              className="fileCardBody"
              aria-label={copyOf('file.retry', { name })}
              onClick={() => { props.onRetry(props.draft.id) }}
            >
              <span className="fileCardName">{name}</span>
              <span className="fileCardMeta fileCardMetaFailed">{meta}</span>
            </button>
          )
        : (
            <span className="fileCardBody" aria-label={copyOf('file.pending')}>
              <span className="fileCardName">{name}</span>
              <span className="fileCardMeta">{meta}</span>
            </span>
          )}
      <button
        type="button"
        className="fileCardRemove"
        aria-label={copyOf('file.remove', { name })}
        onClick={() => { props.onRemove(props.draft.id) }}
      >
        <CloseGlyph />
      </button>
      {uploading
        ? (
            <span className="fileCardProgressTrack" aria-hidden="true">
              <span
                className="fileCardProgress"
                style={progress === undefined ? undefined : { width: `${String(progress * 100)}%` }}
              />
            </span>
          )
        : null}
    </div>
  )
}

/** The draft rail (the sample `attRail`). Renders nothing while empty. */
export function AttachmentRail(props: {
  readonly items: readonly AttachmentRailItem[]
}): JSX.Element | null {
  if (props.items.length === 0) return null
  return (
    <div className="attRail" id="attRail">
      {props.items.map((item) => (
        <div className="attItem" key={item.draft.id}>
          {item.draft.kind === 'image'
            ? <ImageItem {...item} draft={item.draft} />
            : <FileItem {...item} draft={item.draft} />}
        </div>
      ))}
    </div>
  )
}

/** The full-viewport drop invitation (the dsh `DropOverlay`, body-portalled).
 *
 * The illustration is the sample's dashed-frame arrow (the app.js `dropMask`
 * markup); the disabled state drops the description line, exactly as the
 * sample does. */
export function DropOverlay(props: {
  readonly disabled: boolean
  readonly limits: { readonly count: number, readonly size: string } | undefined
}): JSX.Element {
  return createPortal(
    (
      <div className="dropMask" role="status">
        <div className="dropWrap">
          <svg className="dropIllustration" viewBox="0 0 115 84" fill="none" aria-hidden="true">
            <rect x="22" y="16" width="71" height="52" rx="8" stroke="var(--dsw-alias-label-tertiary)" strokeWidth="1.5" strokeDasharray="5 4" />
            <path d="M57.5 30v20M50 40l7.5-7.5L65 40" stroke="var(--dsw-alias-label-tertiary)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          <div className="dropTitle">
            {props.disabled ? copyOf('attachment.dropBlocked') : copyOf('attachment.dropTitle')}
          </div>
          {!props.disabled && props.limits !== undefined
            ? (
                <div className="dropDesc">
                  {copyOf('attachment.dropDesc', {
                    count: props.limits.count,
                    size: props.limits.size,
                  })}
                </div>
              )
            : null}
        </div>
      </div>
    ),
    document.body,
  )
}
