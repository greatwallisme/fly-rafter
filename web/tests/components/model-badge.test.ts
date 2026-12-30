import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { modelBadgeText, modelOptions, type ModelCatalogValue } from '../../src/api/model-directory.ts'
import { ModelChip, modelMenuRows } from '../../src/components/composer-base/ComposerBase.tsx'
import { ModelSelect } from '../../src/components/ModelSelect.tsx'
import { POPUP_CLOSED } from '../../src/components/slash/popup.ts'

const badge = { text: { en: 'New', zh: '新' }, tone: 'info' as const }
const catalog: ModelCatalogValue = {
  default: null,
  routableProviders: ['deepseek'],
  groups: [{
    id: 'deepseek',
    name: 'DeepSeek',
    models: [{ id: 'flash', name: 'DeepSeek Flash', badge }],
  }],
  failures: [],
}

describe('model catalog badges', () => {
  it('resolves the active locale, then English, then a literal string', () => {
    expect(modelBadgeText(badge)).toBe('新')
    expect(modelBadgeText(badge, 'en')).toBe('New')
    expect(modelBadgeText(badge, 'ja')).toBe('New')
    expect(modelBadgeText({ text: 'Beta', tone: 'neutral' })).toBe('Beta')
  })

  it('hands the badge text to the /model picker rows', () => {
    const options = modelOptions(catalog, null, message => message)
    expect(options[0]?.badge).toBe('新')
  })

  it('renders the badge before the trigger name and carries it on menu rows', () => {
    const options = [{
      provider: 'deepseek',
      model: 'flash',
      name: 'DeepSeek Flash',
      badge,
    }]
    const html = renderToStaticMarkup(createElement(ModelChip, {
      labelText: '当前模型',
      options,
      selectedId: 'deepseek/flash',
      onPick: () => {},
    }))
    expect(html).toContain('当前模型')
    expect(html).toContain('新')
    expect(html.indexOf('新')).toBeLessThan(html.indexOf('cbChipLabel'))
    expect(modelMenuRows(options, 'deepseek/flash')[0]?.badge).toBe('新')
  })

  it('renders the picker badge as a superscript beside the label', () => {
    const options = modelOptions(catalog, null, message => message)
    const html = renderToStaticMarkup(createElement(ModelSelect, {
      state: {
        ...POPUP_CLOSED,
        open: true,
        command: 'model',
        status: 'ready',
        options,
      },
      onSearch: () => {},
      onMove: () => {},
      onHighlight: () => {},
      onSelect: () => {},
      onDismiss: () => {},
      onRetry: () => {},
      labels: {
        searchPlaceholder: '搜索模型…',
        searchAria: '筛选选项',
        loading: '正在加载…',
        applying: '正在应用…',
        empty: '无选项',
        retry: '重试',
      },
    }))
    expect(html).toContain('<sup class="cmdBadge">新</sup>')
  })
})
