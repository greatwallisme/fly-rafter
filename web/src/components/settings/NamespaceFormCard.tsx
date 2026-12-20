/** The shared, schema-driven namespace settings card.
 *
 * Lifted out of the settings page so the same real form serves two surfaces:
 * the settings overlay's per-row cards (General / Built-in plugins rows) and
 * the Plugins main panel's drill-down (LEDGER B3: Subagent / Web search / Agent
 * loop / Shell each edit one fr assembly row). Both call sites feed the same
 * `SettingsDescribeMirror` and `MutateWrite`, so a save is the identical
 * `settings.mutate` write regardless of which surface opened it. Nothing here
 * fabricates a row the deployment does not serve — an unresolved namespace
 * renders its own unavailable/loading line.
 */

import { unavailableError } from '../../api/errors.ts'
import {
  useEffect,
  useMemo,
  useSyncExternalStore,
  useState,
  type JSX,
} from 'react'
import { settingsMutate, type SettingsNamespaceView } from '../../api/settings.ts'
import type { SettingsDescribeMirror } from '../../state/settings-mirror.ts'
import type { MutateWrite } from '../../state/config-form.ts'
import { useSettingsCard } from './use-settings-card.ts'
import {
  schemaFieldSpecs,
  SchemaSection,
  type SchemaSectionState,
} from './SchemaSection.tsx'
import { SettingsForm } from './SettingsForm.tsx'

/** A hosted `settings.describe` mirror (subscription face) or `undefined`
 * while the page has no rpc). */
export type MirrorSlot = SettingsDescribeMirror | undefined

/** The `settings.mutate` writer both surfaces use (one per page assembly). */
export function makeMutate(
  rpc: Parameters<typeof settingsMutate>[0] | undefined,
): MutateWrite {
  return async (ns, ops, expectedRevision) => {
    if (rpc === undefined) throw unavailableError('settings card has no rpc face')
    return settingsMutate(rpc, ns, ops, expectedRevision)
  }
}

/** Subscribe to a mirror's `describe` snapshot (force a repaint on change). */
export function useMirrorView(mirror: MirrorSlot): ReturnType<SettingsDescribeMirror['getSnapshot']>['view'] {
  const [, force] = useState(0)
  useEffect(() => {
    if (mirror === undefined) return
    return mirror.subscribe(() => {
      force(value => value + 1)
    })
  }, [mirror])
  return mirror?.getSnapshot().view
}

/** The section state a schema card renders from: one subscription that
 * rebuilds the shell plus every declared field's draft, so typing, resetting
 * and a landed save all repaint the card. */
export function useSectionState(
  model: NonNullable<ReturnType<typeof useSettingsCard>>['model'],
  specs: ReturnType<typeof schemaFieldSpecs>,
): SchemaSectionState {
  const store = useMemo(
    () => model.bind((): SchemaSectionState => {
      const fields = new Map<string, { readonly text: string, readonly overridden: boolean, readonly invalid: boolean }>()
      for (const spec of specs) fields.set(spec.field, model.field(spec.field))
      return { ...model.shell(), fields }
    }),
    [model, specs],
  )
  return useSyncExternalStore(store.subscribe, store.getSnapshot)
}

/** One schema-driven card bound to a namespace. */
export function SchemaCard(props: {
  readonly title: string
  readonly ns: string
  readonly mirror: SettingsDescribeMirror
  readonly mutate: MutateWrite
}): JSX.Element {
  const view = props.mirror.getSnapshot().view?.namespaces.find(row => row.ns === props.ns)
  const schema = useMemo(() => view?.schema ?? null, [view])
  const specs = useMemo(() => schemaFieldSpecs(schema), [schema])
  const card = useSettingsCard({ ns: props.ns, mirror: props.mirror, write: props.mutate, specs })
  // The pair is created in an effect (StrictMode-safe); the first frame renders
  // the same loading line the form shows while the namespace is unresolved.
  if (card === undefined) {
    return <p className="settingsUnavailable" role="status">正在读取设置…</p>
  }
  return <SchemaCardBody title={props.title} ns={props.ns} schema={schema} card={card} view={view} />
}

/** The schema card once its pair exists (a separate component so the hooks
 * below never run conditionally). */
function SchemaCardBody(props: {
  readonly title: string
  readonly ns: string
  readonly schema: unknown
  readonly card: NonNullable<ReturnType<typeof useSettingsCard>>
  readonly view: SettingsNamespaceView | undefined
}): JSX.Element {
  // The model's own spec set (not the render-current one): a namespace that
  // resolved after this card mounted rebuilds the model in an effect, and a
  // render between the two would otherwise read fields the live model does not
  // declare (`settings card has no field ...`).
  const state = useSectionState(props.card.model, props.card.specs)
  return (
    <SettingsForm
      state={state}
      onSave={() => {
        void props.card.model.save()
      }}
      onDiscard={() => {
        props.card.model.discard()
      }}
    >
      <SchemaSection
        title={props.title}
        description={props.view === undefined ? `装配行 ${props.ns} 不在本部署的 describe 结果中` : `装配行 ${props.ns}`}
        schema={props.schema}
        model={props.card.model}
        state={state}
      />
    </SettingsForm>
  )
}
