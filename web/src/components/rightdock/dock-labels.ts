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
  'search.placeholder': '搜索文件',
  'search.settings': '搜索设置',
  'search.clear': '清空搜索',
  'search.showHidden': '显示隐藏项',
  'search.results': '{count} 个结果',
  'search.empty': '没有匹配项',
  'search.emptyHint.hidden': '隐藏项不会显示。',
  'search.emptyHint.excluded': '排除的文件和目录不会显示。',
  'search.emptyHint.both': '隐藏项以及排除的文件和目录不会显示。',
  'search.emptyHint.ignored': '被忽略文件（如 .gitignore）忽略的文件和目录不会显示。',
  'search.emptyHint.hiddenIgnored': '隐藏项，以及被忽略文件（如 .gitignore）忽略的文件和目录不会显示。',
  'search.emptyHint.excludedIgnored': '排除的文件和目录，以及被忽略文件（如 .gitignore）忽略的文件和目录不会显示。',
  'search.emptyHint.all': '隐藏项、排除的文件和目录，以及被忽略文件（如 .gitignore）忽略的文件和目录不会显示。',
  'search.emptyHint.label': '为什么没有匹配项',
  'search.truncated': '只显示前 {count} 个结果，请缩小搜索范围。',
  'search.incomplete': '文件数超过搜索上限，或部分目录未能读取，因此结果可能不完整。',
  'search.failed': '搜索失败：{message}',
  'search.retry': '重试',
  'settings.title': '排除的文件和目录',
  'settings.description': '只影响搜索结果，不影响文件树。',
  'settings.respectGitignore': '尊重忽略文件（.gitignore 等）',
  'settings.add': '添加文件或目录',
  'settings.close': '关闭',
  'settings.restore': '还原默认列表',
  'settings.remove': '删除 {path}',
  'settings.toggle': '排除 {path}',
  'settings.invalid.empty': '请输入名称或相对路径。',
  'settings.invalid.nul': '路径不能包含 NUL 字符。',
  'settings.invalid.absolute': '请使用相对于工作区的路径。',
  'settings.invalid.parent': '路径不能包含 . 或 .. 段。',
  'settings.invalid.glob': '路径不能包含通配符 * ? [ ] { } !。',
} as const

/** Fill `{name}` tokens in one right-dock files label. */
export function filesText(template: string, params?: Readonly<Record<string, string>>): string {
  if (params === undefined) return template
  return template.replace(/\{(\w+)\}/gu, (whole, name: string) => params[name] ?? whole)
}

/** The in-product page titles (the dsh guide entries' titles). */
export const pageTitles = {
  guide: '开始',
  files: '工作区文件',
  terminal: '终端',
  browser: '浏览器',
  document: '文档预览',
} as const
