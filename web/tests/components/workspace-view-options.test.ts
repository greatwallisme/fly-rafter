/** A5 workspace header controls: the view-options copy and the directory
 * browser's honest render. The browser's open arm portals through the Modal
 * chrome (which the node test env cannot mount), so the closed arm asserts the
 * silent render and the exported copy carries the real dsh strings. */

import { describe, expect, it } from 'vitest'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { DirectoryBrowser, browserZh } from '../../src/components/DirectoryBrowser.tsx'
import { localBuildVersion, viewOptionsZh } from '../../src/components/Sidebar.tsx'

describe('Directory browser (A5, dsh ui-directory-picker-browse port)', () => {
  it('renders nothing while closed', () => {
    const html = renderToStaticMarkup(createElement(DirectoryBrowser, {
      open: false,
      busy: false,
      listDirectory: () => Promise.resolve({ path: '/', home: '/', crumbs: [], entries: [], truncated: false }),
      createDirectory: () => Promise.resolve('/'),
      onOpen: () => {},
      onClose: () => {},
    }))
    expect(html).toBe('')
  })

  it('carries the dsh browser copy', () => {
    expect(browserZh.title).toBe('选择工作区目录')
    expect(browserZh.home).toBe('主目录')
    expect(browserZh.open).toBe('打开')
    expect(browserZh.newFolder).toBe('新建文件夹')
    expect(browserZh.showHidden).toBe('显示隐藏文件')
  })
})

describe('Workspace view options (A5, dsh WorkspaceBrowser header)', () => {
  it('carries the dsh group/order/filter copy', () => {
    expect(viewOptionsZh.label).toBe('视图选项')
    expect(viewOptionsZh.groupByWorkspace).toBe('按工作区')
    expect(viewOptionsZh.groupByFlat).toBe('单列表')
    expect(viewOptionsZh.orderByUpdated).toBe('最近更新')
    expect(viewOptionsZh.onlyArchived).toBe('仅显示已归档')
    expect(viewOptionsZh.addWorkspace).toBe('新建工作区')
  })
})

describe('Local-build version chip (A1, dsh localBuildVersion)', () => {
  it('returns undefined for an unstamped build (shipped dist has no badge)', () => {
    // The vite define stubs the __FR_CLIENT_VERSION__ global; the default test
    // build leaves it empty, so no chip renders.
    expect(localBuildVersion()).toBeUndefined()
  })
})
