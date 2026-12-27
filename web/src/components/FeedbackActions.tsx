/** The message-feedback controls and dialog (W5-e-3; the dsh
 * `MessageFeedbackActions` + `FeedbackDialog`, rendered with the
 * `fbAction`/`fbModal`/`fbDialog`/`fbCategories`/`fbChip`/`fbDetail`/`fbSubmit`
 * geometry).
 *
 * Two ratings sit in a message's action row between copy and branch. Clicking
 * a recorded rating retracts it; clicking an unrecorded one opens the dialog,
 * which records only after submission. The category chips are the seven real
 * durable taxonomy ids (a user ruling: the sample's six illustrative labels
 * cannot map onto seven ids, so the wire vocabulary wins and the divergence is
 * recorded in PRD 19.2). A failure surfaces its own copy beside the controls
 * or in the dialog; nothing is fabricated as success.
 */

import { useCallback, useEffect, useRef, useState, useSyncExternalStore, type JSX } from 'react'
import { appStore } from '../state/app-store.ts'
import {
  FEEDBACK_CATEGORIES,
  FEEDBACK_CATEGORY_LABELS,
  type FeedbackCategory,
  type FeedbackRecord,
} from '../api/feedback.ts'
import type {
  MessageFeedbackActionFailure,
  MessageFeedbackActionResult,
  MessageFeedbackController,
  MessageFeedbackView,
} from '../api/feedback-controller.ts'
import type { MessageFeedbackRating } from '../api/feedback.ts'

/** The like glyph (the sample's thumb-up outline). */
function LikeIcon({ filled }: { readonly filled: boolean }): JSX.Element {
  return (
    <svg width="15" height="15" viewBox="0 0 15 15" fill={filled ? 'currentColor' : 'none'} stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
      <path d="M4.5 6.5 7 2.5c1.2 0 1.8.8 1.6 2l-.3 1.5h2.6c.9 0 1.5.7 1.3 1.6l-.7 4.2c-.1.7-.7 1.2-1.4 1.2H4.5M4.5 6.5v6.5H2.5V6.5h2Z" strokeLinejoin="round" />
    </svg>
  )
}

/** The dislike glyph (the sample's thumb-down outline). */
function DislikeIcon({ filled }: { readonly filled: boolean }): JSX.Element {
  return (
    <svg width="15" height="15" viewBox="0 0 15 15" fill={filled ? 'currentColor' : 'none'} stroke="currentColor" strokeWidth="1.3" aria-hidden="true">
      <path d="M10.5 8.5 8 12.5c-1.2 0-1.8-.8-1.6-2l.3-1.5H4.1c-.9 0-1.5-.7-1.3-1.6l.7-4.2c.1-.7.7-1.2 1.4-1.2h5v6.5M10.5 8.5V2h2v6.5h-2Z" strokeLinejoin="round" />
    </svg>
  )
}

/** Bind one controller's view (the `useSyncExternalStore` subscription). */
function useFeedbackView(controller: MessageFeedbackController): MessageFeedbackView {
  return useSyncExternalStore(controller.subscribe, controller.getSnapshot)
}

/** The failure copy for one settled result (the dsh error.conflict /
 * error.generic split). */
function failureCopy(result: MessageFeedbackActionFailure): string {
  return result.error.code === 'version-conflict'
    ? '这条反馈已在别处改动，已显示最新状态'
    : '反馈保存失败'
}

/** The per-message feedback controls (the dsh `MessageFeedbackActions`).
 * `openDialog` is supplied by the surface so the dialog is one-per-session. */
export function MessageFeedbackActions(props: {
  readonly messageId: string
  readonly controller: MessageFeedbackController
  readonly openDialog: (messageId: string, rating: MessageFeedbackRating) => void
}): JSX.Element {
  const view = useFeedbackView(props.controller)
  const item = view.items.get(props.messageId)
  const rating = item?.rating
  const loadFailed = view.status === 'error'
  const [pending, setPending] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  // The controls mount for every settled message, so the session's feedback is
  // read once on first hover/focus rather than on mount.
  const seeded = useRef(false)
  const seed = useCallback(() => {
    if (seeded.current) return
    seeded.current = true
    void props.controller.ensure()
  }, [props.controller])
  // StrictMode mounts, unmounts and mounts again: the flag must be set back
  // to true on every mount, or the second mount's click handlers would all
  // bail at their first `alive.current` check and the controls would silently
  // stop working after the first teardown.
  const alive = useRef(true)
  useEffect(() => {
    alive.current = true
    return () => { alive.current = false }
  }, [])

  // A recorded rating retracts; an unrecorded one opens the dialog. The
  // decision waits for the seeding read so a click on a cold row sees the
  // stored judgment.
  const choose = useCallback((nextRating: MessageFeedbackRating) => {
    setPending(true)
    setFailure(null)
    void props.controller.ensure().then((loaded) => {
      if (!alive.current) return
      const current = props.controller.getSnapshot().items.get(props.messageId)
      if (!loaded.ok || current?.rating !== nextRating) {
        setPending(false)
        props.openDialog(props.messageId, nextRating)
        return
      }
      void props.controller.retract(props.messageId, nextRating).then((result) => {
        if (!alive.current) return
        setPending(false)
        if (!result.ok) setFailure(failureCopy(result))
      })
    })
  }, [props.controller, props.messageId, props.openDialog])

  const likeLabel = rating === 'positive' ? '取消标记' : '好的回答'
  const dislikeLabel = rating === 'negative' ? '取消标记' : '有问题的回答'
  return (
    <>
      <button
        type="button"
        className="fbAction"
        aria-label={likeLabel}
        title={likeLabel}
        aria-pressed={rating === 'positive'}
        data-active={rating === 'positive' ? 'true' : undefined}
        disabled={pending}
        onFocus={seed}
        onPointerEnter={seed}
        onClick={() => { choose('positive') }}
      >
        <LikeIcon filled={rating === 'positive'} />
      </button>
      <button
        type="button"
        className="fbAction"
        aria-label={dislikeLabel}
        title={dislikeLabel}
        aria-pressed={rating === 'negative'}
        data-active={rating === 'negative' ? 'true' : undefined}
        disabled={pending}
        onFocus={seed}
        onPointerEnter={seed}
        onClick={() => { choose('negative') }}
      >
        <DislikeIcon filled={rating === 'negative'} />
      </button>
      {failure === null && loadFailed && (
        <span className="fbFailure" role="status">反馈状态加载失败</span>
      )}
      {failure !== null && <span className="fbFailure" role="status">{failure}</span>}
    </>
  )
}

/** One open dialog's draft state. */
interface DraftTarget {
  readonly messageId: string
  readonly rating: MessageFeedbackRating
}

/** The feedback dialog (the dsh `FeedbackDialog`). One per session; the
 * surface owns which message it is open for. */
export function FeedbackDialog(props: {
  readonly controller: MessageFeedbackController | undefined
  readonly target: DraftTarget | undefined
  readonly onClose: () => void
}): JSX.Element | null {
  const [category, setCategory] = useState<FeedbackCategory | null>(null)
  const [text, setText] = useState('')
  const [submitting, setSubmitting] = useState(false)
  const [failure, setFailure] = useState<string | null>(null)
  const target = props.target

  // A new target starts an empty draft.
  useEffect(() => {
    setCategory(null)
    setText('')
    setSubmitting(false)
    setFailure(null)
  }, [target])

  useEffect(() => {
    if (target === undefined) return
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      props.onClose()
    }
    document.addEventListener('keydown', onKeyDown)
    return () => { document.removeEventListener('keydown', onKeyDown) }
  }, [target, props.onClose])

  if (target === undefined || props.controller === undefined) return null

  const submit = (): void => {
    const entry: FeedbackRecord = {
      ...text.trim() === '' ? {} : { text: text.trim() },
      ...category === null ? {} : { category },
    }
    setSubmitting(true)
    setFailure(null)
    void props.controller?.rate(target.messageId, target.rating, entry).then((result: MessageFeedbackActionResult) => {
      setSubmitting(false)
      if (result.ok) {
        props.onClose()
        appStore.toast('感谢你的反馈')
        return
      }
      if (result.error.code === 'note-too-large') {
        setFailure('描述太长，请缩短后再提交')
        return
      }
      if (result.error.code === 'version-conflict') {
        setFailure('这条反馈已在别处改动，已显示最新状态')
        return
      }
      setFailure('反馈保存失败')
    })
  }

  return (
    <div
      className="fbModal"
      onClick={(event) => { if (event.target === event.currentTarget) props.onClose() }}
    >
      <div className="fbDialog" role="dialog" aria-label="提交反馈">
        <div className="fbCategories" role="group" aria-label="反馈分类">
          {FEEDBACK_CATEGORIES.map((id) => {
            const active = category === id
            return (
              <button
                key={id}
                type="button"
                className={active ? 'fbChip fbChipActive' : 'fbChip'}
                aria-pressed={active}
                disabled={submitting}
                onClick={() => { setCategory(active ? null : id) }}
              >
                {FEEDBACK_CATEGORY_LABELS[id]}
              </button>
            )
          })}
        </div>
        <textarea
          className="fbDetail"
          aria-label="反馈详情"
          placeholder="填写详情以帮助我们改进体验，提交内容会包括当前对话的日志"
          value={text}
          readOnly={submitting}
          onChange={(event) => { setText(event.target.value) }}
        />
        {failure === null ? null : <span className="fbFailure" role="status">{failure}</span>}
        <button type="button" className="fbSubmit" disabled={submitting} onClick={submit}>
          {submitting ? '提交中…' : '提交反馈'}
        </button>
      </div>
    </div>
  )
}

/** The surface that binds one session's controller to the message action row
 * and owns the one dialog: the caller passes `openDialog` into each
 * `MessageFeedbackActions` and renders `FeedbackDialog` at the end of the
 * session's tree. */
export function useFeedbackSurface(
  controller: MessageFeedbackController | undefined,
): {
    readonly openDialog: (messageId: string, rating: MessageFeedbackRating) => void
    readonly target: DraftTarget | undefined
    readonly close: () => void
  } {
  const [target, setTarget] = useState<DraftTarget | undefined>(undefined)
  const openDialog = useCallback((messageId: string, rating: MessageFeedbackRating) => {
    setTarget({ messageId, rating })
  }, [])
  const close = useCallback(() => { setTarget(undefined) }, [])
  // Retire the draft when the controller goes away.
  useEffect(() => {
    if (controller === undefined) setTarget(undefined)
  }, [controller])
  return { openDialog, target, close }
}
