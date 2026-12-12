import { useEffect, useId, useRef, useState } from 'react'
import {
  IconCheckOutlineRegular, IconChevronDownOutlineRegular, IconChevronUpOutlineRegular, IconCloseOutlineRegular,
  FileTypeIcon, fileSizeText, IconEditOutlineRegular, InlineEditor, IconQueueOutlineRegular, IconSendOutlineRegular,
  IconTrashOutlineRegular, Tooltip,
} from '../ui-primitives/index.ts'
import type { FileAttachmentRef } from '../../api/upload.ts'
import type { ImageAttachment } from '../AssistantMarkdown.tsx'
import type { PendingSubmission } from '../../state/submissions.ts'
import { conversationT } from '../conversation-locale.ts'
import { UserText } from '../secret/UserText.tsx'
import css from './QueueDock.module.css'

type ImageAttachmentRef = ImageAttachment & { readonly attachmentId: string }
type Block = { readonly type: string, readonly text?: string, readonly attachment?: unknown }
interface QueueRow { readonly id: string, readonly content: readonly Block[], readonly source?: { rpcId?: unknown } }
export interface InboxState { readonly 'next-turn'?: readonly (QueueRow | null)[] }
export type QueueAction = { readonly kind: 'steer' } | { readonly kind: 'remove' }
  | { readonly kind: 'edit', readonly content: readonly { readonly type: 'text', readonly text: string }[] }

function textOf(content: readonly Block[]): string | null {
  return content.every((block) => block.type === 'text') ? content.map((block) => block.text ?? '').join('') : null
}

function attachmentsOf(content: readonly Block[]): readonly (
  | { readonly type: 'image', readonly attachment: ImageAttachmentRef }
  | { readonly type: 'file', readonly attachment: FileAttachmentRef }
)[] {
  return content.flatMap((block) => {
    if ((block.type !== 'image' && block.type !== 'file') || typeof block.attachment !== 'object' || block.attachment === null) return []
    return [{ type: block.type, attachment: block.attachment as ImageAttachmentRef & FileAttachmentRef }]
  })
}

function QueueFile({ attachment, label }: { attachment: FileAttachmentRef, label: string }) {
  return <span className={css.file} aria-label={label} title={attachment.name}>
    <span className={css.fileIcon} aria-hidden><FileTypeIcon path={attachment.name} size={16} /></span>
    <span className={css.fileName}>{attachment.name}</span>
    <span className={css.fileSize}>{fileSizeText(attachment.bytes)}</span>
  </span>
}

function Thumb({ attachment, loadImage, label }: { attachment: ImageAttachmentRef, loadImage: (item: ImageAttachmentRef) => Promise<string>, label: string }) {
  const [url, setUrl] = useState<string | undefined>(undefined)
  useEffect(() => {
    let live = true
    void loadImage(attachment).then((value) => { if (live) setUrl(value) }, () => {})
    return () => { live = false }
  }, [attachment, loadImage])
  return url === undefined ? <span className={css.thumb} aria-hidden /> : <img className={css.thumb} src={url} alt={label} />
}

/** Preview seated in the conversation.user.text factory: whitespace folds, credentials mask. */
function Preview({ text }: { readonly text: string }) {
  return <span style={{ display: 'block', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
    <UserText text={text.replace(/\s+/gu, ' ').trim()} interactive={false} />
  </span>
}

export interface QueueDockProps {
  readonly inbox: InboxState | undefined
  readonly pending: readonly PendingSubmission[]
  readonly running: boolean
  readonly queueMutable: boolean
  readonly loadImage: (attachment: ImageAttachmentRef) => Promise<string>
  readonly updateQueue: (itemId: string, action: QueueAction) => Promise<void>
  readonly notify: (level: 'error' | 'info', text: string) => void
}

/** dsh QueueDock: durable rows and pre-admission echo; no empty shell. */
export function QueueDock({ inbox, pending, running, queueMutable, loadImage, updateQueue, notify }: QueueDockProps) {
  const t = conversationT
  const durable = (inbox?.['next-turn'] ?? []).filter((row): row is QueueRow =>
    row !== null && typeof row === 'object' && typeof row.id === 'string' && Array.isArray(row.content))
  const transcript = new Set(pending.filter((item) => item.placement === 'transcript').map((item) => item.requestId))
  const queue = durable.filter((row) => typeof row.source?.rpcId !== 'string' || !transcript.has(row.source.rpcId))
  const admitted = new Set(queue.flatMap((row) => typeof row.source?.rpcId === 'string' ? [row.source.rpcId] : []))
  const pendingQueue = pending.filter((item) => item.placement === 'queued' && !admitted.has(item.requestId))
  const rowCount = queue.length + pendingQueue.length
  const [editing, setEditing] = useState<{ id: string, text: string } | null>(null)
  const busyRef = useRef<string | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [collapsed, setCollapsed] = useState(true)
  const listId = useId()
  useEffect(() => {
    if (rowCount === 0) setCollapsed(true)
    if (editing !== null && !queue.some((row) => row.id === editing.id)) setEditing(null)
  }, [rowCount, editing, queue])
  useEffect(() => { if (!queueMutable) setEditing(null) }, [queueMutable])
  if (rowCount === 0) return null

  const interactionActive = queueMutable && (busy !== null || editing !== null)
  const expanded = !collapsed || interactionActive
  const visible = rowCount === 1 || expanded
  const applyAction = async (itemId: string, action: QueueAction, failure: string): Promise<boolean> => {
    if (busyRef.current !== null) return false
    busyRef.current = itemId
    setBusy(itemId)
    try {
      await updateQueue(itemId, action)
      return true
    } catch {
      notify('error', failure)
      return false
    } finally {
      busyRef.current = null
      setBusy((current) => current === itemId ? null : current)
    }
  }
  const saveEdit = async (): Promise<void> => {
    if (editing === null || editing.text.trim() === '' || busyRef.current !== null) return
    if (await applyAction(editing.id, { kind: 'edit', content: [{ type: 'text', text: editing.text }] }, t('queue.editFailed'))) {
      setEditing(null)
    }
  }
  return <div className={css.dock} data-queue-dock="">
    <div className={css.panel}>
      {rowCount > 1 && <button type="button" className={css.header} aria-controls={listId} aria-expanded={expanded}
        disabled={interactionActive} onClick={() => { setCollapsed((value) => !value) }}>
        <span className={css.lead} aria-hidden><IconQueueOutlineRegular /></span>
        <span className={css.count}>{t('queue.count', { n: rowCount })}</span>
        {!visible && pendingQueue.length > 0 && <span className={css.status} role="status">{t('queue.sending')}</span>}
        <span className={css.chevron} aria-hidden>{expanded ? <IconChevronDownOutlineRegular /> : <IconChevronUpOutlineRegular />}</span>
      </button>}
      <ul id={listId} className={css.list} hidden={!visible}>
        {visible && queue.map((row) => {
          const attachments = attachmentsOf(row.content)
          const text = textOf(row.content)
          const isEditing = editing?.id === row.id
          return <li key={row.id} className={css.row}>
            {rowCount === 1 && <span className={css.lead} aria-hidden><IconQueueOutlineRegular /></span>}
            {isEditing
              ? <InlineEditor value={editing.text} label={t('queue.edit')}
                onChange={(value) => { setEditing({ id: row.id, text: value }) }}
                onSave={() => { void saveEdit() }} onCancel={() => { setEditing(null) }} />
              : <>
                {attachments.length > 0 && <span className={css.attachments}>{attachments.map((item, index) => item.type === 'image'
                  ? <Thumb key={`${item.attachment.attachmentId}:${index}`} attachment={item.attachment} loadImage={loadImage} label={t('queue.image')} />
                  : <QueueFile key={`${item.attachment.attachmentId}:${index}`} attachment={item.attachment} label={t('queue.file', { name: item.attachment.name })} />
                )}</span>}
                <span className={css.preview}><Preview text={row.content.filter((block) => block.type === 'text').map((block) => block.text ?? '').join('')} /></span>
              </>}
            {queueMutable && <div className={css.actions}>
              {isEditing ? <>
                <Tooltip portal label={t('queue.save')} side="bottom" delayMs={500}><button type="button" className={css.action} aria-label={t('queue.save')} disabled={busy !== null || editing.text.trim() === ''} onClick={() => { void saveEdit() }}><IconCheckOutlineRegular size={14} /></button></Tooltip>
                <Tooltip portal label={t('queue.cancelEdit')} side="bottom" delayMs={500}><button type="button" className={css.action} aria-label={t('queue.cancelEdit')} disabled={busy !== null} onClick={() => { setEditing(null) }}><IconCloseOutlineRegular size={14} /></button></Tooltip>
              </> : <>
                <Tooltip portal label={t('queue.edit')} side="bottom" delayMs={500} disabled={text === null}><button type="button" className={css.action} aria-label={t('queue.edit')} title={text === null ? t('queue.edit.unsupported') : undefined} disabled={busy !== null || text === null} onClick={() => { if (text !== null) setEditing({ id: row.id, text }) }}><IconEditOutlineRegular size={14} /></button></Tooltip>
                <Tooltip portal label={t('queue.remove')} side="bottom" delayMs={500}><button type="button" className={css.action} aria-label={t('queue.remove')} disabled={busy !== null} onClick={() => { void applyAction(row.id, { kind: 'remove' }, t('queue.removeFailed')) }}><IconTrashOutlineRegular size={14} /></button></Tooltip>
                <Tooltip portal label={t('queue.steer')} side="bottom" delayMs={500} disabled={!running}><button type="button" className={css.action} aria-label={t('queue.steer')} title={running ? undefined : t('queue.steer.unavailable')} disabled={busy !== null || !running} onClick={() => { void applyAction(row.id, { kind: 'steer' }, t('queue.steerFailed')) }}><IconSendOutlineRegular /></button></Tooltip>
              </>}
            </div>}
          </li>
        })}
        {visible && pendingQueue.map((submission) => <li key={submission.requestId} className={`${css.row} ${css.pendingRow}`} data-submission-echo="">
          {rowCount === 1 && <span className={css.lead} aria-hidden><IconQueueOutlineRegular /></span>}
          {submission.attachments.length > 0 && <span className={css.attachments}>{submission.attachments.map((item, index) => item.type === 'image'
            ? <img key={index} className={css.thumb} src={item.value.previewUrl} alt={t('queue.image')} />
            : <QueueFile key={index} attachment={item.value} label={t('queue.file', { name: item.value.name })} />
          )}</span>}
          <span className={css.preview}><Preview text={submission.text} /></span>
          <span className={css.status} role="status">{t('queue.sending')}</span>
          {queueMutable && <div className={css.actions}>
            <button type="button" className={css.action} aria-label={t('queue.edit')} title={t('queue.sending')} disabled><IconEditOutlineRegular size={14} /></button>
            <button type="button" className={css.action} aria-label={t('queue.remove')} title={t('queue.sending')} disabled><IconTrashOutlineRegular size={14} /></button>
            <button type="button" className={css.action} aria-label={t('queue.steer')} title={t('queue.sending')} disabled><IconSendOutlineRegular /></button>
          </div>}
        </li>)}
      </ul>
    </div>
  </div>
}
