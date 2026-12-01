/** Product-wide, versioned preview notice (the dsh
 * `ui-settings-models/src/client/WelcomeNotice.tsx` port).
 *
 * fr acknowledges the notice through a persisted localStorage version key (the
 * dsh `welcome-store` equivalent; fr has no settings-namespace store for it),
 * so the exact copy version is acknowledged once and re-shown only when the
 * copy version changes. */

import { useCallback, useEffect, useRef, type ReactNode } from 'react'
import { Button } from '../ui-primitives/index.ts'
import { OnboardingModal } from './OnboardingModal.tsx'
import css from './WelcomeNotice.module.css'

/** The notice copy (the dsh welcome namespace zh arm). */
export const welcomeZh = {
  welcomeTitle: '预览版说明',
  welcomeBody: 'Fly Rafter 目前仍处于预览阶段，还有许多地方需要持续改进和打磨，希望听取广大开发者和用户的反馈建议。产品功能与插件接口都会继续快速迭代、持续演化，并逐渐趋于稳定。\n\n我们期待与全球用户和开发者一起，在开源、可复用、可组合的基础设施之上，共同探索智能上限。欢迎大家用 Fly Rafter 将想法变成现实，与社区一起丰富插件生态。',
  welcomeContinue: '继续',
} as const

/** The current notice copy version (bump to re-show after copy changes). */
export const WELCOME_NOTICE_VERSION = '1'

/** The persisted acknowledgement key (exported for the e2e lane's seeding). */
export const WELCOME_NOTICE_STORAGE_KEY = `fr.welcome-notice.acknowledged.${WELCOME_NOTICE_VERSION}`

/** Whether the current notice version was acknowledged. */
export function welcomeAcknowledged(): boolean {
  try {
    return localStorage.getItem(WELCOME_NOTICE_STORAGE_KEY) === '1'
  } catch {
    return false
  }
}

/** Persist the acknowledgement for the current version. */
export function acknowledgeWelcome(): void {
  try {
    localStorage.setItem(WELCOME_NOTICE_STORAGE_KEY, '1')
  } catch {
    // Storage failures only skip persistence; the notice stays shown next boot.
  }
}

/** Render the current notice until its exact copy version is acknowledged. */
export function WelcomeNotice(props: {
  /** Whether to show the notice at all (the caller decided it is unacknowledged). */
  readonly open: boolean
  /** Called once the user continues (the caller flips state + persists). */
  readonly onContinue: () => void
}): ReactNode {
  const finished = useRef(false)
  const finish = useCallback((): void => {
    if (finished.current) return
    finished.current = true
    acknowledgeWelcome()
    props.onContinue()
  }, [props])
  useEffect(() => { if (!props.open) finished.current = false }, [props.open])
  if (!props.open) return null
  return (
    <OnboardingModal title={welcomeZh.welcomeTitle} focusTitle>
      <div className={css.copy}>
        {welcomeZh.welcomeBody.split('\n\n').map((paragraph) => <p key={paragraph}>{paragraph}</p>)}
      </div>
      <div className={css.actions}>
        <Button variant="primary" className={css.primary} onClick={finish}>
          {welcomeZh.welcomeContinue}
        </Button>
      </div>
    </OnboardingModal>
  )
}
