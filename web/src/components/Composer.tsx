/** The composer (W1-e-3; sample input-card DOM transcribed; W6-a adds the
 * draft attachment rail, the add-file button, the drop overlay, and paste
 * intake).
 *
 * The input card posts `session.prompt` with the dsh request envelope
 * (`requestId` client-minted, `mode:'queue'`, `clientTimeZone` browser IANA);
 * the cancel button posts `session.cancel`. A `session/agent-busy` refusal
 * renders as an error line — the busy state is never fabricated. The send
 * button disables on an empty input or a disconnected ladder.
 *
 * Attachments follow the backend's two arms (see `api/drafts.ts`): images
 * stay in the page and ride the prompt as base64, files upload immediately
 * and ride as a receipt. Both reach the prompt through `submitDrafts`, which
 * releases them only after the backend accepts.
 */

import { useRef, useState, type JSX } from 'react'
import type { ConnectionState } from '../state/app-store.ts'
import { PlanChip } from './PlanChip.tsx'
import { AttachmentRail } from './AttachmentRail.tsx'
import type { DraftAttachment, DraftFileUpload, DraftRegistry } from '../api/drafts.ts'
import type { ImageLimits } from '../api/prompt-attachments.ts'
import { readClipboard } from './attachment-intake.ts'

/** The composer's presentation inputs. */
export interface ComposerProps {
  readonly sessionId: string | undefined
  readonly connection: ConnectionState
  readonly busyError: string | undefined
  /** Whether a prompt call is in flight (the double-submit gate). */
  readonly prompting: boolean
  readonly onPrompt: (text: string) => void
  readonly onCancel: () => void
  readonly running: boolean
  /** The session's `plan` client view (the chip's value source; W3-c). */
  readonly plan?: { readonly active: boolean, readonly pending: boolean } | undefined
  /** The `/plan off` exit face (the chip composes it). */
  readonly onExitPlanMode?: () => Promise<string | null>
  /** The session-export action (the tools row's export entry; W3-c). */
  readonly onExport?: () => void
  /** The draft attachment registry (W6-a). Absent hides the rail and the
   * add-file button, which is what every non-chat composer wants. */
  readonly attachments?: {
    readonly registry: DraftRegistry
    readonly drafts: readonly DraftAttachment[]
    readonly upload: (id: string) => DraftFileUpload | undefined
    readonly limits: ImageLimits | undefined
    readonly onAddFiles: (files: readonly File[]) => void
    readonly onRemove: (id: string) => void
    readonly onRetry: (id: string) => void
    readonly onPreview: (url: string, name: string) => void
    /** A dropped/pasted directory was refused (the composer has no folder
     * support in the browser). */
    readonly onDirectoryRefused?: () => void
  }
  /** Whether a file drag is over the page right now (the overlay gate). */
  readonly dropActive?: boolean
}

/** The input card (`.inputBarRoot` face). */
export function Composer(props: ComposerProps): JSX.Element {
  const [text, setText] = useState('')
  const [composing, setComposing] = useState(false)
  const inputRef = useRef<HTMLInputElement | null>(null)
  const fileInputRef = useRef<HTMLInputElement | null>(null)
  const empty = text.trim() === ''
  const disconnected = props.connection === 'disconnected'
  // An attachment-only message is a real prompt (dsh `hasPromptContent`:
  // "non-text part OR non-whitespace text"), so a non-empty draft set makes
  // the send button live with an empty input.
  const hasAttachments = props.attachments !== undefined && props.attachments.drafts.length > 0
  const disabled = props.sessionId === undefined
    || (empty && !hasAttachments)
    || disconnected
    || props.prompting
  const attachments = props.attachments
  const railItems = attachments === undefined
    ? []
    : attachments.drafts.map((draft) => ({
        draft,
        upload: draft.kind === 'file' ? attachments.upload(draft.id) : undefined,
        onRemove: attachments.onRemove,
        onRetry: attachments.onRetry,
        onPreview: attachments.onPreview,
      }))
  return (
    <div className="composerSeat" data-composer-seat="">
      <div className="composerStack">
        {attachments !== undefined
          ? <AttachmentRail items={railItems} />
          : null}
        <div className="inputBarRoot">
          <div className="inputCard" id="inputCard">
            <input
              ref={fileInputRef}
              type="file"
              multiple
              hidden
              data-attachment-input=""
              onChange={(event) => {
                const files = [...(event.target.files ?? [])]
                if (files.length > 0) attachments?.onAddFiles(files)
                // Re-arm the same selection: choosing the same file twice
                // must still intake it.
                event.target.value = ''
              }}
            />
            <div className="inputScroll">
              <div className="inputGrow">
                <input
                  ref={inputRef}
                  className="input"
                  id="composerInput"
                  role="textbox"
                  aria-multiline
                  aria-label="消息输入"
                  value={text}
                  onChange={(event) => { setText(event.target.value) }}
                  onCompositionStart={() => { setComposing(true) }}
                  onCompositionEnd={() => { setComposing(false) }}
                  onPaste={(event) => {
                    // The composer's input is the one paste seat (no
                    // document-level listener is installed), so this handler
                    // owns the dsh keymap semantics: file items enter intake,
                    // plain text keeps its native paste, and a file-only
                    // clipboard is consumed.
                    if (attachments === undefined) return
                    const { files, text, directories } = readClipboard(event.clipboardData)
                    const plain = files.filter((file) => !directories.has(file))
                    if (plain.length > 0) attachments.onAddFiles(plain)
                    // A directory-only clipboard is refused with the same line
                    // the drop path uses (never a silent swallow).
                    if (plain.length === 0 && directories.size > 0) attachments.onDirectoryRefused?.()
                    if (text === '' && files.length > 0) event.preventDefault()
                  }}
                  onKeyDown={(event) => {
                    // The sample's IME guard: a conversion-confirming Enter
                    // commits the candidate, it never posts the prompt.
                    if (composing || event.nativeEvent.isComposing) return
                    if (event.key === 'Enter' && !event.shiftKey) {
                      event.preventDefault()
                      if (!disabled) {
                        props.onPrompt(text)
                        setText('')
                      }
                    }
                  }}
                />
                <div className="placeholder" id="composerPlaceholder" style={empty ? undefined : { display: 'none' }}>
                  发消息或创建任务
                </div>
              </div>
            </div>
            {props.busyError !== undefined
              ? <div className="searchStatus" data-error="true">{props.busyError}</div>
              : null}
            <div className="row">
              <div className="tools">
                {attachments !== undefined
                  ? (
                      <button
                        type="button"
                        className="add"
                        aria-label="添加文件或调用指令"
                        onClick={() => { fileInputRef.current?.click() }}
                      >
                        <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
                          <path d="M7 2.5v9M2.5 7h9" strokeLinecap="round" />
                        </svg>
                      </button>
                    )
                  : null}
                {props.plan !== undefined && props.onExitPlanMode !== undefined
                  ? <PlanChip plan={props.plan} locked={props.prompting} onExitPlanMode={props.onExitPlanMode} />
                  : null}
                {props.onExport !== undefined && (
                  <button type="button" className="chip" aria-label="导出会话" title="导出会话" onClick={() => { props.onExport?.() }}>
                    导出
                  </button>
                )}
              </div>
              <div className="trailing">
                {props.running
                  ? (
                      <button type="button" className="button buttonOutline qcBtn" onClick={() => { props.onCancel() }}>
                        取消
                      </button>
                    )
                  : null}
                <button
                  type="button"
                  className="primary"
                  id="sendBtn"
                  aria-label="发送消息"
                  disabled={disabled || props.prompting}
                  onClick={() => {
                    if (disabled || props.prompting) return
                    props.onPrompt(text)
                    setText('')
                  }}
                >
                  <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true"><path d="M8 13V3.5M3.8 7.2 8 3l4.2 4.2" strokeLinecap="round" strokeLinejoin="round" /></svg>
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  )
}
