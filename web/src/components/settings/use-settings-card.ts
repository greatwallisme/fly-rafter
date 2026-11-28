/** The React binding for one settings card (W6-d).
 *
 * Binds a `ConfigFormController` (the mirror-derived namespace form) to a
 * `SettingsFormModel` (the staged edits). Both are created inside an effect —
 * the App.tsx precedent for anything holding subscriptions — because
 * `main.tsx` mounts under `StrictMode`, whose development double-invoke runs
 * setup, cleanup and setup again: creating them during render and disposing
 * them in the cleanup would leave the second setup holding a disposed pair
 * with no re-render to rebuild it. Creating in the effect makes each setup own
 * a live pair.
 */

import { useEffect, useMemo, useState } from 'react'
import { ConfigFormController, type MutateWrite } from '../../state/config-form.ts'
import type { SettingsDescribeMirror } from '../../state/settings-mirror.ts'
import {
  SettingsFormModel,
  type SettingsFieldSpec,
  type SettingsSecretSpec,
} from './form-model.ts'

/** One card's live pair. */
export interface SettingsCard {
  readonly controller: ConfigFormController
  readonly model: SettingsFormModel
  /** The specs the model was built with. A later render's `specs` may differ
   * (a namespace that resolved after this card mounted); the model only knows
   * the set it was constructed over, so consumers read fields through THIS
   * set, never a render-current one. */
  readonly specs: readonly SettingsFieldSpec[]
}

/** The hook inputs a card supplies. */
export interface SettingsCardOptions {
  readonly ns: string
  readonly mirror: SettingsDescribeMirror
  readonly write: MutateWrite
  readonly specs: readonly SettingsFieldSpec[]
  readonly secrets?: readonly SettingsSecretSpec[]
}

/** Bind one namespace's form for the life of the card component; undefined
 * during the first render and while a rebuild is settling. */
export function useSettingsCard(options: SettingsCardOptions): SettingsCard | undefined {
  // The option objects are rebuilt each render by callers; the identity that
  // matters is the namespace plus the spec field sets.
  const key = useMemo(
    () => `${options.ns}::${options.specs.map(spec => spec.field).join(',')}::${(options.secrets ?? []).map(spec => spec.field).join(',')}`,
    [options.ns, options.specs, options.secrets],
  )
  const [card, setCard] = useState<SettingsCard | undefined>(undefined)

  useEffect(() => {
    const specs = options.specs
    const controller = new ConfigFormController(options.ns, options.mirror, options.write)
    const model = new SettingsFormModel(controller, specs, options.secrets ?? [])
    setCard({ controller, model, specs })
    return () => {
      // Dispose the model then the controller: a queued write settles against a
      // live controller before its own teardown waits for the tail.
      setCard(undefined)
      model.dispose()
      void controller.dispose()
    }
    // `mirror` and `write` are stable per page assembly; the spec identity is
    // folded into `key`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, options.ns, options.mirror, options.write])

  return card
}
