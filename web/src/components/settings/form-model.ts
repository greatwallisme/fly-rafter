/** The staged form model behind a settings page (W6-d; the dsh
 * `ui-primitives/src/settings-form/form-model.ts` transcribed).
 *
 * A card stages what the user types and writes it only when they save. Each
 * settings write is a durable, revision-fenced document mutation, so a control
 * that committed as it settled turned one edit into a write the user never
 * asked for and could not preview; staged text makes what is on screen exactly
 * what a save would store.
 *
 * A field shows its effective value — the user layer over the composition
 * layer — and whether the user layer carries it. That presence, not a value
 * comparison, is what marks a field overridden: an override equal to the
 * composition default is still an override.
 */

import { validationError } from '../../api/errors.ts'
import type { SettingsPathOp } from '../../api/settings.ts'
import type { ConfigFormController, ConfigFormSnapshot } from '../../state/config-form.ts'

/** One path edit a save sends. */
export type SettingsFormPathOp = SettingsPathOp

/** The write one field's staged text performs when the card is saved. */
type SettingsFieldWrite = { readonly kind: 'set', readonly value: unknown } | { readonly kind: 'clear' }

/** How one section field converts between its stored value and draft text. */
export interface SettingsFieldSpec {
  /** Field name inside the namespace section. */
  readonly field: string
  /** Render a stored value as draft text; empty string when the section
   * carries none. */
  readonly format: (value: unknown) => string
  /** The write this draft text stages, or undefined when the text is not a
   * value this field accepts — which blocks the save rather than discarding
   * it. */
  readonly parse: (text: string) => SettingsFieldWrite | undefined
}

/** A control whose value is written outside the settings section (a
 * credential literal never rides a response, so its draft seeds blank). */
export interface SettingsSecretSpec {
  /** Field name addressing this control inside the card's form. */
  readonly field: string
  /** Write the staged text; resolves to whether the host accepted it. */
  readonly write: (text: string) => Promise<boolean>
}

/** One field as a card's control renders it. */
export interface SettingsFieldState {
  /** Draft text the control renders. */
  readonly text: string
  /** Whether saving would leave a user-layer entry for this field. */
  readonly overridden: boolean
  /** Whether the draft is not a value this field accepts. */
  readonly invalid: boolean
}

/** Form state every card shares. */
export interface SettingsFormShell {
  /** False while the namespace is not served; the card renders nothing. */
  readonly available: boolean
  readonly writable: boolean
  readonly dirty: boolean
  readonly invalid: boolean
  readonly saving: boolean
  /** Whether the last save did not land as staged. */
  readonly failed: boolean
  /** The host's refusal message for the last failed save, when one exists. */
  readonly failureMessage?: string
  /** Whether the last save landed (drives the restart-to-apply notice). */
  readonly saved: boolean
}

/** One field's staged edit. */
interface StagedEdit {
  readonly text: string
  /** True when this edit clears the field whatever text it shows. */
  readonly clear: boolean
}

/** One staged edit resolved into the write a save performs. */
interface PlannedWrite {
  readonly field: string
  readonly run?: () => Promise<boolean>
  readonly op?: SettingsFormPathOp
}

/** A reader the component binds (`useSyncExternalStore`-shaped). */
export interface FormStore<S> {
  readonly getSnapshot: () => S
  readonly subscribe: (listener: () => void) => () => void
}

/** A whole-number field: an empty draft clears; any other non-finite draft
 * blocks the save. */
export function settingsNumberField(field: string): SettingsFieldSpec {
  return {
    field,
    format: value => (typeof value === 'number' ? String(value) : ''),
    parse: text => {
      const trimmed = text.trim()
      if (trimmed === '') return { kind: 'clear' }
      const parsed = Number(trimmed)
      return Number.isFinite(parsed) ? { kind: 'set', value: parsed } : undefined
    },
  }
}

/** A free-text field: an empty draft clears. */
export function settingsTextField(field: string): SettingsFieldSpec {
  return {
    field,
    format: value => (typeof value === 'string' ? value : ''),
    parse: text => {
      const trimmed = text.trim()
      return trimmed === '' ? { kind: 'clear' } : { kind: 'set', value: trimmed }
    },
  }
}

/** A JSON object or array field: the draft is JSON text, an empty draft
 * clears, and invalid JSON or a wrong root shape blocks the save. */
export function settingsJsonField(field: string, root: 'object' | 'array'): SettingsFieldSpec {
  return {
    field,
    format: value => (value !== null && typeof value === 'object' ? JSON.stringify(value, null, 2) : ''),
    parse: text => {
      const trimmed = text.trim()
      if (trimmed === '') return { kind: 'clear' }
      let parsed: unknown
      try {
        parsed = JSON.parse(trimmed)
      } catch {
        return undefined
      }
      if (root === 'array') {
        return Array.isArray(parsed) ? { kind: 'set', value: parsed } : undefined
      }
      return parsed !== null && typeof parsed === 'object' && !Array.isArray(parsed)
        ? { kind: 'set', value: parsed }
        : undefined
    },
  }
}

/** A boolean field: a toggle always writes the opposite of the shown value. */
export function settingsBooleanField(field: string): SettingsFieldSpec {
  return {
    field,
    format: value => (typeof value === 'boolean' ? String(value) : ''),
    parse: text => {
      const trimmed = text.trim()
      if (trimmed === '') return { kind: 'clear' }
      if (trimmed === 'true') return { kind: 'set', value: true }
      if (trimmed === 'false') return { kind: 'set', value: false }
      return undefined
    },
  }
}

/** Stages one card's edits over one namespace and writes them on save. */
export class SettingsFormModel {
  private readonly specs: Map<string, SettingsFieldSpec>
  private readonly secretSpecs: Map<string, SettingsSecretSpec>
  private readonly staged = new Map<string, StagedEdit>()
  private readonly listeners = new Set<() => void>()
  private readonly unsubscribe: () => void
  private baseline: ConfigFormSnapshot | undefined
  private saving = false
  private failed = false
  private failureMessage: string | undefined
  private saved = false

  constructor(
    private readonly scope: ConfigFormController,
    specs: readonly SettingsFieldSpec[],
    secrets: readonly SettingsSecretSpec[] = [],
  ) {
    this.specs = new Map(specs.map(spec => [spec.field, spec]))
    this.secretSpecs = new Map(secrets.map(spec => [spec.field, spec]))
    this.unsubscribe = scope.subscribe(() => {
      this.publish()
    })
  }

  /** Publish a projection of this form, rebuilt whenever the scope or a
   * draft changes. */
  bind<S>(project: () => S): FormStore<S> {
    let current = project()
    const subscribers = new Set<() => void>()
    this.listeners.add(() => {
      current = project()
      for (const listener of subscribers) listener()
    })
    return {
      getSnapshot: () => current,
      subscribe: listener => {
        subscribers.add(listener)
        return () => {
          subscribers.delete(listener)
        }
      },
    }
  }

  /** Read the card-level state: what the host serves, and what a save would do. */
  shell(): SettingsFormShell {
    const snapshot = this.scope.getSnapshot()
    const plan = this.plan()
    return {
      available: snapshot.status === 'ready',
      writable: snapshot.writable,
      dirty: plan.length > 0,
      invalid: plan.some(item => item.run === undefined && item.op === undefined),
      saving: this.saving,
      failed: this.failed,
      ...(this.failureMessage === undefined ? {} : { failureMessage: this.failureMessage }),
      saved: this.saved,
    }
  }

  /** Read one control's state. */
  field(field: string): SettingsFieldState {
    const staged = this.staged.get(field)
    if (this.secretSpecs.has(field)) {
      return { text: staged?.text ?? '', overridden: false, invalid: false }
    }
    const spec = this.spec(field)
    if (staged === undefined) {
      return { text: spec.format(this.sectionValue(field)), overridden: this.stored(field), invalid: false }
    }
    const write = staged.clear ? { kind: 'clear' as const } : spec.parse(staged.text)
    return {
      text: staged.text,
      overridden: write?.kind === 'set',
      invalid: write === undefined,
    }
  }

  /** Stage draft text for one field. */
  edit(field: string, text: string): void {
    this.stage(field, { text, clear: false })
  }

  /** Stage a clear, so saving lets the field re-inherit the composition layer. */
  resetField(field: string): void {
    this.stage(field, { text: this.spec(field).format(this.baseValue(field)), clear: true })
  }

  /** Drop every staged edit. */
  discard(): void {
    if (this.staged.size === 0 && !this.failed) return
    this.staged.clear()
    this.baseline = undefined
    this.failed = false
    this.saved = false
    this.publish()
  }

  /** Write every staged edit, then re-seed from what the host accepted.
   *
   * The host is the only authority on whether a value was accepted, so the
   * outcome is read back from the section rather than predicted here. A save
   * that did not land keeps its drafts, so the user can correct them instead
   * of retyping. */
  async save(): Promise<void> {
    const plan = this.plan()
    if (
      plan.length === 0
      || this.saving
      || !this.scope.getSnapshot().writable
      || plan.some(item => item.run === undefined && item.op === undefined)
    ) {
      return
    }
    this.saving = true
    this.failed = false
    this.failureMessage = undefined
    this.saved = false
    this.publish()
    try {
      const ops = plan.flatMap(item => (item.op === undefined ? [] : [item.op]))
      let landed = ops.length === 0 || (await this.scope.mutate(ops, this.baseline?.revision))
      if (!landed) {
        this.failed = true
        this.failureMessage = this.scope.lastError()
        return
      }
      for (const item of plan) {
        if (item.run !== undefined) landed = (await item.run()) && landed
      }
      if (landed) {
        this.staged.clear()
        this.baseline = undefined
        this.saved = true
      }
      this.failed = !landed
    } catch (error) {
      this.failed = true
      this.failureMessage = error instanceof Error ? error.message : String(error)
    } finally {
      this.saving = false
      this.publish()
    }
  }

  /** Release the accepted-value subscription. */
  dispose(): void {
    this.unsubscribe()
    this.listeners.clear()
  }

  /** Every staged edit a save would write. An entry whose draft is not a value
   * its field accepts carries no write: the form is still dirty, and the save
   * refuses rather than dropping the edit. */
  private plan(): PlannedWrite[] {
    const plan: PlannedWrite[] = []
    for (const [field, staged] of this.staged) {
      const secret = this.secretSpecs.get(field)
      if (secret !== undefined) {
        const value = staged.text.trim()
        if (value !== '') plan.push({ field, run: () => secret.write(value) })
        continue
      }
      const spec = this.spec(field)
      if (staged.clear) {
        if (this.stored(field)) plan.push({ field, op: { op: 'unset', path: [field] } })
        continue
      }
      if (staged.text === spec.format(this.sectionValue(field))) continue
      const write = spec.parse(staged.text)
      if (write === undefined) plan.push({ field })
      else if (write.kind === 'clear') plan.push({ field, op: { op: 'unset', path: [field] } })
      else plan.push({ field, op: { op: 'set', path: [field], value: write.value } })
    }
    return plan
  }

  private stage(field: string, edit: StagedEdit): void {
    this.baseline ??= this.scope.getSnapshot()
    this.staged.set(field, edit)
    this.failed = false
    this.saved = false
    this.publish()
  }

  private spec(field: string): SettingsFieldSpec {
    const spec = this.specs.get(field)
    // Every call site names a field this card declared; a missing one is a
    // wiring mistake that must not degrade into a silently inert control.
    if (spec === undefined) throw validationError(`settings card has no field ${field}`)
    return spec
  }

  private sectionValue(field: string): unknown {
    return (this.scope.getSnapshot().value as Record<string, unknown> | undefined)?.[field]
  }

  private baseValue(field: string): unknown {
    return (this.scope.getSnapshot().base as Record<string, unknown> | undefined)?.[field]
  }

  private userLayer(): Record<string, unknown> | undefined {
    const user = this.scope.getSnapshot().user
    // The host answers `user: null` when no user layer exists (the common
    // fresh-install shape), so a non-object user layer means "no overrides" —
    // never a container to probe.
    return typeof user === 'object' && user !== null && !Array.isArray(user)
      ? (user as Record<string, unknown>)
      : undefined
  }

  private stored(field: string): boolean {
    const user = this.userLayer()
    return user !== undefined && Object.hasOwn(user, field)
  }

  private publish(): void {
    for (const listener of this.listeners) listener()
  }
}
