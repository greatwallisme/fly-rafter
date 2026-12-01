/** The lane's shell fixture: a page whose first-run gates are already cleared.
 *
 * The Phase 6 welcome notice (and the get-started dialog behind it) holds the
 * app root inert until acknowledged; every case that drives post-shell
 * surfaces seeds the persisted acknowledgement through an init script (before
 * any page script runs) instead of clicking through the modal, so a copy
 * change cannot silently break unrelated surfaces. Cases that exercise the
 * notice itself use plain `@playwright/test`'s `test`.
 */
import { test as base, expect } from '@playwright/test'
import { WELCOME_NOTICE_STORAGE_KEY } from '../../../src/components/firstrun/WelcomeNotice.tsx'
import { GET_STARTED_DISMISSED_KEY } from '../../../src/components/firstrun/GetStartedDialog.tsx'

export const test = base.extend<{ readonly seedWelcome: boolean }>({
  seedWelcome: [true, { option: true }],
  context: async ({ context, seedWelcome }, use) => {
    if (seedWelcome) {
      await context.addInitScript(
        ([welcomeKey, getStartedKey]) => {
          window.localStorage.setItem(welcomeKey, '1')
          window.localStorage.setItem(getStartedKey, '1')
        },
        [WELCOME_NOTICE_STORAGE_KEY, GET_STARTED_DISMISSED_KEY],
      )
    }
    await use(context)
  },
})

export { expect }
