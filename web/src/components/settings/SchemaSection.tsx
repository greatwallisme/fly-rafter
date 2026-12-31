/** The schema-driven settings section (W6-d).
 *
 * One card per fr assembly row, its controls derived from the row's own
 * fr-schema JSON Schema projection rather than a hand-written field list. This
 * is the fr counterpart of dsh's per-package editors for rows whose dsh
 * counterpart edits a whole namespace by schema (the fr row ids have no dsh
 * entry ids, so the section set is built from fr's rows).
 */

import type { JSX } from 'react'
import { declaredFieldsOf, fieldNodeOf } from './schema-form.ts'
import {
  settingsBooleanField,
  settingsJsonField,
  settingsNumberField,
  settingsTextField,
  type SettingsFieldSpec,
  type SettingsFormModel,
  type SettingsFormShell,
} from './form-model.ts'
import { SettingsChoiceField, SettingsSwitchField, SettingsValueField } from './fields.tsx'

/** One rendered section snapshot. */
export interface SchemaSectionState extends SettingsFormShell {
  readonly fields: ReadonlyMap<string, { readonly text: string, readonly overridden: boolean, readonly invalid: boolean }>
}

/** Picked presentation copy (zh; the fr settings page language). */
const COPY = {
  overridden: '已覆盖',
  reset: '重置',
  invalid: '请输入合法值',
} as const

/** Builds the field specs a schema-driven section stages: one per declared
 * top-level field, typed by the projection. Fields the projection does not
 * declare are never fabricated. */
export function schemaFieldSpecs(schema: unknown): readonly SettingsFieldSpec[] {
  const specs: SettingsFieldSpec[] = []
  for (const name of declaredFieldsOf(schema)) {
    const node = fieldNodeOf(schema, name)
    if (node === null) continue
    if (node.type === 'boolean') specs.push(settingsBooleanField(name))
    else if (node.type === 'integer' || node.type === 'number') specs.push(settingsNumberField(name))
    else if (node.type === 'object') specs.push(settingsJsonField(name, 'object'))
    else if (node.type === 'array') specs.push(settingsJsonField(name, 'array'))
    else specs.push(settingsTextField(name))
  }
  return specs
}

/** One schema-driven section's rendered form. */
export function SchemaSection(props: {
  readonly title: string
  readonly description: string
  readonly schema: unknown
  readonly model: SettingsFormModel
  readonly state: SchemaSectionState
}): JSX.Element {
  const { schema, model, state } = props
  const declared = declaredFieldsOf(schema)
  return (
    <div className="settingsSection">
      <div className="settingsSectionHead">
        <h2 className="settingsSectionTitle">{props.title}</h2>
        <p className="settingsSectionDesc">{props.description}</p>
      </div>
      <div className="settingsFields">
        {declared.map((name) => {
          const node = fieldNodeOf(schema, name)
          if (node === null) return null
          const field = state.fields.get(name)
          if (field === undefined) return null
          const id = `settings-field-${name}`
          const common = {
            id,
            label: name,
            overridden: field.overridden,
            overriddenLabel: COPY.overridden,
            resetLabel: COPY.reset,
            disabled: !state.writable || state.saving,
            onReset: () => {
              model.resetField(name)
            },
          }
          if (node.type === 'boolean') {
            return (
              <SettingsSwitchField
                key={name}
                {...common}
                checked={field.text === 'true'}
                onToggle={next => {
                  model.edit(name, String(next))
                }}
              />
            )
          }
          if (node.choices !== null) {
            return (
              <SettingsChoiceField
                key={name}
                {...common}
                choices={node.choices}
                selected={field.text}
                onSelect={(choice) => {
                  model.edit(name, choice)
                }}
              />
            )
          }
          const bounds = node.minimum !== null && node.maximum !== null
            ? `${node.minimum} – ${node.maximum}`
            : null
          const multiline = node.type === 'object' || node.type === 'array'
          return (
            <SettingsValueField
              key={name}
              {...common}
              text={field.text}
              invalid={field.invalid}
              invalidLabel={COPY.invalid}
              numeric={node.type === 'integer' || node.type === 'number'}
              multiline={multiline}
              {...node.description !== null ? { hint: node.description } : {}}
              {...bounds !== null ? { placeholder: bounds } : {}}
              onEdit={(text) => {
                model.edit(name, text)
              }}
            />
          )
        })}
      </div>
    </div>
  )
}
