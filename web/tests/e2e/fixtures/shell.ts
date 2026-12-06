/** The lane's shell fixture: a page whose first-run gates are already cleared.
 *
 * The Phase 6 welcome notice (and the get-started dialog behind it) holds the
 * app root inert until acknowledged; every case that drives post-shell
 * surfaces seeds the persisted acknowledgement through an init script (before
 * any page script runs) instead of clicking through the modal, so a copy
 * change cannot silently break unrelated surfaces. Cases that exercise the
 * notice itself use plain `@playwright/test`'s `test`.
 *
 * Every case also runs under the failure floor (fixtures/observers.ts): the
 * `obs` fixture records console error/warn, uncaught exceptions, failed
 * requests, and 5xx `/api` answers for the page's whole life, and the floor
 * fails the case if any fired — a case cannot go green while the page itself
 * is breaking.
 */
import { test as base, expect } from '@playwright/test'
import { WELCOME_NOTICE_STORAGE_KEY } from '../../../src/components/firstrun/WelcomeNotice.tsx'
import { GET_STARTED_DISMISSED_KEY } from '../../../src/components/firstrun/GetStartedDialog.tsx'
import { expectNoFailures, observeFailures, type Observers } from './observers'

export const test = base.extend<{ readonly seedWelcome: boolean, readonly obs: Observers }>({
  seedWelcome: [true, { option: true }],
  // Auto so EVERY case runs the four-observer floor, whether or not it names
  // `obs`: the AGENTS.md invariant is "any new spec through the shell fixture
  // automatically gets the floor", and a non-auto fixture is never instantiated
  // for a case that does not request it (verified against Playwright's fixture
  // resolution). Without `auto`, the floor was dead for every spec that only
  // destructures `{ page }` — i.e. all of them.
  obs: [async ({ page }, use) => {
    const o = observeFailures(page)
    await use(o)
    expectNoFailures(o)
  }, { auto: true }],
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
