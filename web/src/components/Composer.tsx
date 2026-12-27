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

import { useEffect, useRef, useState, type JSX, type RefObject } from 'react'
import {
  $getRoot,
  HISTORY_MERGE_TAG,
} from 'lexical'
import { ComposerTextEditor } from './composer-editor/ComposerTextEditor.ts'
import { ComposerContentEditable } from './composer-editor/ComposerContentEditable.tsx'
import { registerComposerKeymap } from './composer-editor/keymap.ts'
import { focusDraftEditor, installDraftWheel, revealDraftSelection } from './composer-editor/view-binding.ts'
import type { ConnectionState } from '../state/app-store.ts'
import { PlanChip } from './plan/PlanModeControl.tsx'
import { AttachmentRail } from './AttachmentRail.tsx'
import type { DraftAttachment, DraftFileUpload, DraftRegistry } from '../api/drafts.ts'
import type { ImageLimits } from '../api/prompt-attachments.ts'
import { SlashMenu } from './SlashMenu.tsx'
import { ModelSelect } from './ModelSelect.tsx'
import { ModelChip, PermissionChip, type ModelOption } from './composer-base/ComposerBase.tsx'
import type { MenuSession, MenuSnapshot } from './slash/session.ts'
import type { PopupController, PopupState } from './slash/popup.ts'
/** The composer's presentation inputs. */
export interface ComposerProps {
  readonly sessionId: string | undefined
  readonly connection: ConnectionState
  readonly busyError: string | undefined
  /** Whether a draft's local preparation (image encoding/upload admission) is in flight. */
  readonly prompting: boolean
  readonly onPrompt: (text: string) => Promise<boolean>
  readonly onCancel: () => void
  readonly running: boolean
  /** The session's `plan` client view (the chip's value source; W3-c). */
  readonly plan?: { readonly active: boolean, readonly pending: boolean } | undefined
  /** The `/plan off` exit face (the chip composes it). */
  readonly onExitPlanMode?: () => Promise<string | null>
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
  /** The App-owned input element handle (the popup returns focus here). */
  readonly inputRef?: RefObject<HTMLDivElement | null>
  /** The trigger menu session (W6-b). Absent leaves the draft plain text. */
  readonly menu?: {
    readonly session: MenuSession
    readonly snapshot: MenuSnapshot
    /** A refusal the Enter adjudication raised (the composer surfaces it). */
    readonly onRefused: (message: string) => void
    /** Registers the composer's draft-span replacer (the session calls it on
     * a pick; the composer owns its own `text` state). */
    readonly bindReplaceSpan: (
      replace: (span: { readonly start: number; readonly end: number }, value: string) => void,
    ) => void
    /** Registers the composer's file-picker (the `/file` contribution's
     * action opens this composer's own file input). */
    readonly bindPickFiles: (pick: () => void) => void
  }
  /** The popupSelect controller for the `/model` contribution (W6-b). */
  readonly popup?: {
    readonly controller: PopupController
    readonly state: PopupState
  }
  /** Whether the composer renders in the centered hero (the dsh `hero`
   * variant: a 52px two-line floor and side clearance that differs from the
   * docked bar). */
  readonly hero?: boolean
  /** The composer base controls (LEDGER H1: the permission + model chips). */
  readonly base?: {
    readonly permissionLabel: string
    readonly permissionOptions: readonly { readonly value: string, readonly name: string }[]
    /** The projected current permission value (the menu's check). */
    readonly permissionSelectedValue?: string
    readonly modelLabel: string | undefined
    readonly modelOptions: readonly ModelOption[]
    /** The current model selection's row id (the menu's check). */
    readonly modelSelectedId?: string
    /** The current selection's reasoning effort id, when one is set. */
    readonly modelEffort?: string
    readonly onPickPermission: (value: string) => void
    readonly onPickModel: (provider: string, model: string, effort?: string) => void
  }
  /** The no-session workspace trigger (WEB-10; the dsh inert arm): the
   * whole card acts as the workspace-picker trigger — the placeholder names
   * the prerequisite and picking a workspace creates the session. */
  readonly workspaceTrigger?: {
    readonly onRequestWorkspace: () => void
  }
  /** The workspace picker's open echo (the trigger's `aria-expanded`). */
  readonly workspacePickerOpen?: boolean
}

/** The input card (`.inputBarRoot` face). */
export function Composer(props: ComposerProps): JSX.Element {
  const [text, setText] = useState('')
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const [draft] = useState(() => new ComposerTextEditor())
  const fileInputRef = useRef<HTMLInputElement | null>(null)
  const empty = text.trim() === ''
  const disconnected = props.connection === 'disconnected'
  // A raw string containing only spaces/newlines still is user-entered text:
  // dsh hides the prompt while any characters exist, independently of whether
  // the trimmed draft is sendable.
  const placeholderVisible = text.length === 0
  // An attachment-only message is a real prompt (dsh `hasPromptContent`:
  // "non-text part OR non-whitespace text"), so a non-empty draft set makes
  // the send button live with an empty input.
  const hasAttachments = props.attachments !== undefined && props.attachments.drafts.length > 0
  const noSession = props.sessionId === undefined
  const workspaceTrigger = noSession && props.workspaceTrigger !== undefined
    ? props.workspaceTrigger
    : undefined
  const disabled = noSession
    || (empty && !hasAttachments)
    || disconnected
    || props.prompting
  const attachments = props.attachments
  const menu = props.menu
  const popup = props.popup
  // Feed every draft/caret change through the trigger menu (dsh `track`).
  // The session owns the hit and the fetch. The guard mirrors the dsh
  // `guardOf` tiers: an open popup or a submit in flight freezes both
  // triggers (dsh treats `adjudicating`/`submitting` as `frozen`), so typing
  // mid-submit never re-opens the menu the submission closed.
  const track = (value: string, caret: number): void => {
    if (props.menu === undefined) return
    const frozen = (props.popup?.state.open ?? false) || props.prompting
    const guard = frozen ? { tier: 'frozen' as const } : { tier: 'plain' as const }
    props.menu.session.track(value, caret, guard)
  }
  const actions = useRef({ props, disabled, track })
  actions.current = { props, disabled, track }
  function submitDraft(): void {
    const live = actions.current.props
    const owner = live.sessionId
    const value = draft.refresh().text
    const restore = (accepted: boolean): void => {
      if (accepted || actions.current.props.sessionId !== owner || draft.refresh().text !== '') return
      draft.setText(value)
    }
    if (live.menu === undefined) {
      void live.onPrompt(value).then(restore, () => { restore(false) })
      clearDraft()
      return
    }
    void live.menu.session.adjudicateEnter(value, live.attachments?.drafts.length ?? 0).then((consumed) => {
      clearDraft()
      if (!consumed) void live.onPrompt(value).then(restore, () => { restore(false) })
    }, (error: unknown) => {
      live.menu?.onRefused(error instanceof Error ? error.message : String(error))
    })
  }
  function clearDraft(): void {
    draft.editor.update(() => { $getRoot().clear() }, { discrete: true, tag: HISTORY_MERGE_TAG })
    setText('')
  }
  // Replace one trigger span in the draft and put the caret at its end
  // (dsh `slash/input-insert-text` / `insert-reference`; the span CAS is the
  // session's hit, which this mirror simply applies).
  function replaceSpan(span: { readonly start: number; readonly end: number }, value: string): void {
    draft.replaceSpan(span, value)
  }
  // Hand the session this composer's span replacer (it owns `text`, the
  // session only computes the replacement text and the caret).
  const bindReplaceSpan = props.menu?.bindReplaceSpan
  useEffect(() => {
    bindReplaceSpan?.(replaceSpan)
  })
  // The `/file` contribution opens this composer's own file input (dsh
  // `ui-conversation`'s file action `pickFiles`); bound once, the handler
  // reads the live ref at call time.
  const bindPickFiles = props.menu?.bindPickFiles
  useEffect(() => {
    bindPickFiles?.(() => { fileInputRef.current?.click() })
  })
  useEffect(() => {
    const projection = draft.refresh()
    if (props.menu !== undefined && projection.caret !== null) {
      props.menu.session.track(projection.text, projection.caret, { tier: 'plain' })
    }
  }, [draft, props.menu])
  useEffect(() => {
    const unregister = draft.register((projection) => {
      setText(projection.text)
      if (projection.caret !== null) track(projection.text, projection.caret)
      else if (props.menu !== undefined) props.menu.session.track(projection.text, projection.text.length, { tier: 'frozen' })
    })
    const keys = registerComposerKeymap(draft.editor, {
      arbitrate: (key, composing) => {
        const { props: live } = actions.current
        if (composing || key === 'enter' && live.prompting) return false
        return live.menu?.session.arbitrate(key, false) ?? false
      },
      dismissPopup: () => { actions.current.props.popup?.controller.close({ focusComposer: false }) },
      canSubmit: () => !actions.current.disabled,
      submit: submitDraft,
      intakeFiles: (files, directories) => {
        const attachments = actions.current.props.attachments
        if (attachments === undefined) return
        const plain = files.filter(file => directories?.has(file) !== true)
        attachments.onAddFiles(plain)
        if (plain.length === 0 && (directories?.size ?? 0) > 0) attachments.onDirectoryRefused?.()
      },
    })
    const wheel = installDraftWheel(scrollRef)
    return () => { keys(); unregister(); wheel?.() }
  }, [draft])
  useEffect(() => {
    if (!props.sessionId) return
    focusDraftEditor(draft.editor, () => { revealDraftSelection(scrollRef) })
  }, [draft, props.sessionId])
  useEffect(() => { revealDraftSelection(scrollRef) }, [scrollRef, text !== ''])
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
    <div className="composerStack">
      {attachments !== undefined
        ? <AttachmentRail items={railItems} />
        : null}
      <div className={props.hero === true ? 'inputBarRoot hero' : 'inputBarRoot'}>
        <div
        className={workspaceTrigger !== undefined ? 'inputCard inputCardWorkspaceTrigger' : 'inputCard'}
        id="inputCard"
        // The no-session state keeps the resident DOM and acts as the
        // workspace-picker trigger (the dsh inert arm): trigger clicks land
        // on the whole capsule — the toolbar's disabled controls would
        // swallow them otherwise — and pointerdown stops so the picker
        // menu's outside-close cannot race the click's reopen.
        onClick={workspaceTrigger !== undefined ? workspaceTrigger.onRequestWorkspace : undefined}
        onPointerDown={workspaceTrigger !== undefined ? (event) => { event.stopPropagation() } : undefined}
      >
          <input
            ref={fileInputRef}
            id="composer-attachment-input"
            name="attachments"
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
          <div className="overlayAnchor" data-overlay-anchor="">
            {menu !== undefined
              ? (
                  <SlashMenu
                    menu={menu.snapshot.menu}
                    groupTitles={menu.snapshot.groupTitles}
                    crumbs={menu.snapshot.crumbs}
                    onPick={(source, index, action) => { menu.session.pick(source, index, action) }}
                    onCrumb={(source, index) => { menu.session.pickCrumb(source, index) }}
                    onHover={(source, index) => { menu.session.hover(source, index) }}
                  />
                )
              : null}
            {popup !== undefined
              ? (
                  <ModelSelect
                    state={popup.state}
                    onSearch={(value) => { popup.controller.setSearch(value) }}
                    onMove={(direction) => { popup.controller.move(direction) }}
                    onHighlight={(index) => { popup.controller.highlight(index) }}
                    onSelect={() => { void popup.controller.select() }}
                    onDismiss={() => { popup.controller.close({ focusComposer: true }) }}
                    onRetry={() => { popup.controller.retry() }}
                    labels={{
                      searchPlaceholder: '搜索模型…',
                      searchAria: '筛选选项',
                      loading: '正在加载选项…',
                      applying: '正在应用…',
                      empty: '无选项',
                      retry: '重试',
                    }}
                  />
                )
              : null}
          </div>
          <div className="inputScroll" ref={scrollRef} data-input-scroll>
            <div className="inputGrow">
              <ComposerContentEditable
                editor={draft.editor}
                editable={props.sessionId !== undefined && !props.prompting && !disconnected}
                inputRef={props.inputRef}
                className="input"
                id="composerInput"
                suppressContentEditableWarning
                role="textbox"
                aria-multiline="true"
                aria-label={workspaceTrigger !== undefined ? '选择工作区' : '消息输入'}
                aria-disabled={noSession || undefined}
                aria-haspopup={workspaceTrigger !== undefined ? 'menu' : undefined}
                aria-expanded={workspaceTrigger !== undefined ? (props.workspacePickerOpen === true) : undefined}
                tabIndex={workspaceTrigger !== undefined ? 0 : undefined}
                onKeyDown={workspaceTrigger !== undefined
                  ? (event) => {
                      if (event.key === 'Enter' || event.key === ' ') {
                        event.preventDefault()
                        workspaceTrigger?.onRequestWorkspace()
                      }
                    }
                  : undefined}
                data-composer-input
              />
              <div className="placeholder" id="composerPlaceholder" style={placeholderVisible ? undefined : { display: 'none' }}>
                {workspaceTrigger !== undefined
                  ? '选择一个工作区开始'
                  : props.hero === true
                    ? '描述你想要构建的内容, / 调用指令, @ 文件或对话'
                    : '发消息或创建任务'}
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
                      disabled={noSession}
                      onClick={() => { fileInputRef.current?.click() }}
                    >
                      <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
                        <path d="M7 2.5v9M2.5 7h9" strokeLinecap="round" />
                      </svg>
                    </button>
                  )
                : null}
              {props.plan !== undefined && props.onExitPlanMode !== undefined
                ? <PlanChip plan={props.plan} locked={props.prompting} exitPlanMode={props.onExitPlanMode} />
                : null}
              {props.base !== undefined && props.sessionId !== undefined && props.base.permissionLabel !== ''
                ? (
                    <PermissionChip
                      labelText={props.base.permissionLabel}
                      options={props.base.permissionOptions}
                      selectedValue={props.base.permissionSelectedValue}
                      onPick={props.base.onPickPermission}
                    />
                  )
                : null}
            </div>
            <div className="trailing">
              {props.base !== undefined && props.sessionId !== undefined
                ? (
                    <ModelChip
                      labelText={props.base.modelLabel ?? '请选择模型'}
                      options={props.base.modelOptions}
                      selectedId={props.base.modelSelectedId}
                      selectedEffort={props.base.modelEffort}
                      onPick={props.base.onPickModel}
                    />
                  )
                : null}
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
                  submitDraft()
                }}
              >
                <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" aria-hidden="true"><path d="M8 13V3.5M3.8 7.2 8 3l4.2 4.2" strokeLinecap="round" strokeLinejoin="round" /></svg>
              </button>
            </div>
          </div>
        </div>
      </div>
      </div>
  )
}
