// Rust guideline compliant 2026-12-31
/** Hand-back of a taken-over Agent terminal: the floating action, its
 * foreground confirmation and its failure notice (dsh
 * `ui-sidebar-terminal/TerminalHandBack.tsx`). */
import { useCallback, useRef, useState } from 'react'
import { terminalHandBack } from '../api/terminal.ts'
import { Button } from './ui-primitives/Button.tsx'
import { Modal } from './ui-primitives/Modal.tsx'
import type { RpcCaller } from '../transport/rpc.ts'

const zh = {
  action: '交还给 Agent',
  hint: '交还后 Agent 可以继续向这个终端输入；你再次输入会重新接管。',
  title: '把终端交还给 Agent？',
  body: '终端里可能有程序正在运行。交还后，Agent 的输入会直接发给它。',
  cancel: '取消',
  close: '关闭',
  failed: (message: string): string => `交还失败：${message}`,
} as const

/** Props of the hand-back action. */
export interface TerminalHandBackProps {
  readonly rpc: RpcCaller
  readonly sessionId: string
  readonly terminalId: string
  readonly onOutcome?: (outcome: 'returned' | 'needs-confirmation' | 'unavailable') => void
}

/**
 * Offer to return a taken-over Agent terminal to its Agent. The Host asks
 * for confirmation when the shell does not own the foreground.
 */
export function TerminalHandBack({
  rpc,
  sessionId,
  terminalId,
  onOutcome,
}: TerminalHandBackProps): React.ReactNode {
  const [confirming, setConfirming] = useState(false)
  const [failure, setFailure] = useState<string | undefined>(undefined)
  const requesting = useRef(false)
  const handBack = useCallback(async (confirmed: boolean): Promise<void> => {
    if (requesting.current) return
    requesting.current = true
    setFailure(undefined)
    try {
      const outcome = await terminalHandBack(rpc, sessionId, terminalId, confirmed)
      setConfirming(outcome === 'needs-confirmation')
      onOutcome?.(outcome)
    } catch (error: unknown) {
      setConfirming(false)
      setFailure(error instanceof Error ? error.message : String(error))
    } finally {
      requesting.current = false
    }
  }, [rpc, sessionId, terminalId, onOutcome])
  const request = useCallback(() => { void handBack(false) }, [handBack])
  const confirm = useCallback(() => { void handBack(true) }, [handBack])
  const cancel = useCallback(() => { setConfirming(false) }, [])
  return (
    <>
      {failure !== undefined ? <p className="termError" role="alert">{zh.failed(failure)}</p> : null}
      <div className="termHandBack">
        <Button variant="outline" size="sm" title={zh.hint} onClick={request}>{zh.action}</Button>
      </div>
      <Modal
        open={confirming}
        onClose={cancel}
        title={zh.title}
        description={zh.body}
        closeLabel={zh.close}
        footer={(
          <>
            <Button variant="outline" data-modal-autofocus onClick={cancel}>{zh.cancel}</Button>
            <Button variant="primary" onClick={confirm}>{zh.action}</Button>
          </>
        )}
      />
    </>
  )
}
