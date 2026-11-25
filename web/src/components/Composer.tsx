/** The composer (W1-e-3; sample input-card DOM transcribed).
 *
 * The input card posts `session.prompt` with the dsh request envelope
 * (`requestId` client-minted, `mode:'queue'`, `clientTimeZone` browser IANA);
 * the cancel button posts `session.cancel`. A `session/agent-busy` refusal
 * renders as an error line — the busy state is never fabricated. The send
 * button disables on an empty input or a disconnected ladder.
 */

import { useState, type JSX } from 'react'
import type { ConnectionState } from '../state/app-store.ts'
import { PlanChip } from './PlanChip.tsx'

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
}

/** The input card (`.inputBarRoot` face). */
export function Composer(props: ComposerProps): JSX.Element {
  const [text, setText] = useState('')
  const [composing, setComposing] = useState(false)
  const empty = text.trim() === ''
  const disconnected = props.connection === 'disconnected'
  const disabled = props.sessionId === undefined || empty || disconnected || props.prompting
  return (
    <div className="composerSeat" data-composer-seat="">
      <div className="composerStack">
        <div className="inputBarRoot">
          <div className="inputCard" id="inputCard">
            <div className="inputScroll">
              <div className="inputGrow">
                <input
                  className="input"
                  id="composerInput"
                  role="textbox"
                  aria-multiline
                  aria-label="消息输入"
                  value={text}
                  onChange={(event) => { setText(event.target.value) }}
                  onCompositionStart={() => { setComposing(true) }}
                  onCompositionEnd={() => { setComposing(false) }}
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
