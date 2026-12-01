/** The right dock's vocabulary (dsh `ui-sidebar-right/locales.ts` zh, verbatim;
 * AGENTS: user-visible copy is the dsh string). The docking kit renders no
 * string of its own, so every word inside it is handed over from here.
 */

export const dockZh = {
  'dock.emptyPane': '空面板',
  'dock.splitPane': '分栏',
  'dock.splitPaneDisabled': '已达两格上限',
  'dock.splitPaneNarrow': '栏宽不足，拖宽侧边栏后再分栏',
  'dock.closeTab': '关闭',
  'dock.addTab': '新标签页',
  'dock.dockFloat': '收回到侧边栏',
  'dock.closeFloat': '关闭',
  'dock.drop.center': '移到这里',
  'dock.drop.left': '左分栏',
  'dock.drop.right': '右分栏',
  'dock.drop.top': '上分栏',
  'dock.drop.bottom': '下分栏',
  'chrome.expand': '打开侧边栏',
  'chrome.expandAria': '打开右侧边栏',
  'chrome.collapse': '收起侧边栏',
  'chrome.collapseAria': '收起右侧边栏',
  'chrome.toFullscreen': '全屏',
  'chrome.exitFullscreen': '退出全屏',
  'tab.guide.title': '开始',
  'tab.unavailable': '这类内容还没有可用的查看方式。',
} as const

/** The files tab's vocabulary (dsh `ui-sidebar-files/locales.ts` zh). */
export const filesZh = {
  title: '工作区文件',
  reload: '重新加载',
  empty: '这个目录是空的。',
  truncated: '条目过多，只显示前一部分。',
  'error.notFound': '目录不存在。',
  'error.outsideWorkspace': '目录不在工作区内。',
  'error.notDirectory': '这不是目录。',
  'error.unavailable': '无法读取目录：{message}',
} as const

/** The in-product page titles (the dsh guide entries' titles). */
export const pageTitles = {
  guide: '开始',
  files: '工作区文件',
  terminal: '终端',
  browser: '浏览器',
  document: '文档预览',
} as const
