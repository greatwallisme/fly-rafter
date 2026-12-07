/** First-run "Get started" dialog (the dsh
 * `ui-settings-models/src/client/DeepSeekOnboardingDialog` port).
 *
 * The dsh dialog offers Sign in (hosted account) + Add API Key, then an inline
 * credential editor. fr has no hosted sign-in surface (ruling: every provider
 * is api-key, no managed account), so the hosted arm is omitted — only the arm
 * fr can perform honestly is rendered: an inline editor that stores the
 * official DeepSeek api-key through the credentials service, the same write the
 * Models page performs. Readiness derives from the shared Models join: any
 * provider already usable ends the step, so the user is only prompted when no
 * provider can serve requests. */

import { useEffect, useState, type ReactNode } from 'react'
import { Button, IconCloseOutlineRegular } from '../ui-primitives/index.ts'
import { credentialsSet, settingsDescribe } from '../../api/settings.ts'
import { loadOnboardingRows, onboardingReadiness } from './models-onboarding.ts'
import { OnboardingModal } from './OnboardingModal.tsx'
import type { RpcCaller } from '../../transport/rpc.ts'
import css from './GetStartedDialog.module.css'

/** The dialog copy (the dsh onboarding namespace, localized to fr). */
export const getStartedZh = {
  loginTitle: '开始使用',
  loginDescription: '添加 API Key 以开始使用。你的项目与文件都存储在本机。',
  keyLabel: 'DeepSeek API Key',
  keyPlaceholder: 'sk-…',
  keyHelp: '密钥只写不回显；保存后立即用于所有新会话。',
  addApiKey: '保存并继续',
  saving: '保存中…',
  close: '稍后配置',
} as const

/** Render the first-run start dialog when no provider can serve requests. */
export function GetStartedDialog(props: {
  readonly open: boolean
  readonly rpc: RpcCaller | undefined
  /** Open Settings → Models (the "later" escape hatch). */
  readonly onOpenSettings: () => void
  readonly onClose: () => void
}): ReactNode {
  const [draft, setDraft] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | undefined>(undefined)
  const [ref, setRef] = useState<string | undefined>(undefined)

  // The readiness join: any usable provider ends the step without a prompt.
  useEffect(() => {
    if (!props.open || props.rpc === undefined) return
    let live = true
    void (async () => {
      try {
        const describe = await settingsDescribe(props.rpc as RpcCaller)
        const rows = await loadOnboardingRows(props.rpc as RpcCaller, describe.namespaces)
        const readiness = onboardingReadiness(rows)
        if (!live) return
        // A provider already serves, or no official route to offer: the step
        // has nothing honest to ask; dismiss.
        if (readiness.kind !== 'credential-missing') {
          props.onClose()
          return
        }
        setRef(readiness.ref === '' ? undefined : readiness.ref)
      } catch (reason) {
        if (live) setError(reason instanceof Error ? reason.message : String(reason))
      }
    })()
    return () => { live = false }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [props.open, props.rpc])

  if (!props.open) return null

  const save = (): void => {
    if (props.rpc === undefined || ref === undefined || draft.trim() === '') return
    setBusy(true)
    setError(undefined)
    void (async () => {
      try {
        await credentialsSet(props.rpc as RpcCaller, ref, draft)
        props.onClose()
      } catch (reason) {
        setBusy(false)
        setError(reason instanceof Error ? reason.message : String(reason))
      }
    })()
  }

  return (
    <OnboardingModal title={getStartedZh.loginTitle} focusTitle>
      <div className={css.body}>
        <p className={css.description}>{getStartedZh.loginDescription}</p>
        <label className={css.field} htmlFor="onboarding-api-key">
          <span className={css.fieldLabel}>{getStartedZh.keyLabel}</span>
          <input
            id="onboarding-api-key"
            className={css.input}
            type="password"
            autoComplete="off"
            placeholder={getStartedZh.keyPlaceholder}
            value={draft}
            disabled={busy || ref === undefined}
            onChange={(event) => { setDraft(event.target.value) }}
            onKeyDown={(event) => { if (event.key === 'Enter') save() }}
          />
          <span className={css.fieldHelp}>{getStartedZh.keyHelp}</span>
        </label>
        {error === undefined ? null : <p className={css.error} role="alert">{error}</p>}
        <div className={css.actions}>
          <Button variant="outline" onClick={() => { props.onOpenSettings(); props.onClose() }} icon={<IconCloseOutlineRegular size={14} />}>
            {getStartedZh.close}
          </Button>
          <Button variant="primary" onClick={save} disabled={busy || ref === undefined || draft.trim() === ''}>
            {busy ? getStartedZh.saving : getStartedZh.addApiKey}
          </Button>
        </div>
      </div>
    </OnboardingModal>
  )
}

/** The persisted dismissal key (the dsh onboarding-state equivalent). */
export const GET_STARTED_DISMISSED_KEY = 'fr.get-started.dismissed'

/** Whether the reader already dismissed the dialog in any earlier session. */
export function getStartedDismissedPersisted(): boolean {
  try {
    return localStorage.getItem(GET_STARTED_DISMISSED_KEY) === '1'
  } catch {
    return false
  }
}

/** Persist a dismissal (both arms: save and later). */
export function dismissGetStarted(): void {
  try {
    localStorage.setItem(GET_STARTED_DISMISSED_KEY, '1')
  } catch {
    // Storage failures only skip persistence; the dialog stays shown next boot.
  }
}
