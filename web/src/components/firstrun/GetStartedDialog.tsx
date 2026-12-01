/** First-run "Get started" dialog (the dsh `ui-settings-account`
 * `SignInDialog` login arm's presentation over fr's local model).
 *
 * The dsh dialog offers Sign in (hosted account) + Add API Key. fr keeps every
 * project and file local and has no hosted sign-in surface, so it renders only
 * the arm it can perform honestly: Add API Key opens Settings → Models, where
 * the provider credential is entered. Offering a Sign in that leads nowhere
 * would be fabricated UI, so it is omitted. */

import type { ReactNode } from 'react'
import { Button, IconCloseOutlineRegular } from '../ui-primitives/index.ts'
import { OnboardingModal } from './OnboardingModal.tsx'
import css from './GetStartedDialog.module.css'

/** The dialog copy (the dsh account namespace login arm, localized to fr). */
export const getStartedZh = {
  loginTitle: '开始使用',
  loginDescription: '添加 API Key 以开始使用。你的项目与文件都存储在本机。',
  addApiKey: '添加 API Key',
  close: '关闭',
} as const

/** Render the first-run start dialog when a session has no configured provider. */
export function GetStartedDialog(props: {
  readonly open: boolean
  /** Open Settings → Models (the provider credential editor). */
  readonly onAddApiKey: () => void
  readonly onClose: () => void
}): ReactNode {
  if (!props.open) return null
  return (
    <OnboardingModal title={getStartedZh.loginTitle} focusTitle>
      <div className={css.body}>
        <p className={css.description}>{getStartedZh.loginDescription}</p>
        <div className={css.actions}>
          <Button variant="outline" onClick={props.onClose} icon={<IconCloseOutlineRegular size={14} />}>
            {getStartedZh.close}
          </Button>
          <Button variant="primary" onClick={props.onAddApiKey}>
            {getStartedZh.addApiKey}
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

/** Persist a dismissal (both arms: Add API Key and close). */
export function dismissGetStarted(): void {
  try {
    localStorage.setItem(GET_STARTED_DISMISSED_KEY, '1')
  } catch {
    // Storage failures only skip persistence; the dialog stays shown next boot.
  }
}
