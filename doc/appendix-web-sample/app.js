/* Fly Rafter Web 样本页 — 交互层。
 * 全部为静态样本逻辑：内置演示数据、无网络。数值与行为对齐 dsh 源码：
 * - AppFrame 列解算（columns.ts computeColumns 逐值）
 * - 侧栏折叠（slide + crossfade + rail-in，150/200ms 曲线与 dsh 相同）
 * - quietBars（指针 2s linger 后隐藏滚动条）
 * - 会话行水印（SHOW_MORE 基线 5、自动上限 50）
 * - 回到底部按钮的 followingTail 判定
 * - 审批卡：允许一次 = 'allowed-once'，拒绝/缺席 = 'unavailable'（fail-closed）
 */
(() => {
  'use strict'

  /* ============ columns.ts 逐值移植 ============ */
  const CENTER_MIN = 400
  const SIDEBAR_MIN = 264
  const SIDEBAR_MAX = 420
  const SIDEBAR_DEFAULT = 280
  const SIDEBAR_COLLAPSED = 56
  const SIDEBAR_AUTO_COLLAPSE = 1024
  const RIGHTBAR_MIN = 300
  const RIGHTBAR_MAX_RATIO = 0.7
  const RIGHTBAR_DEFAULT_RATIO = 0.45

  const clampWidth = (px, min, max) => Math.min(max, Math.max(min, Math.round(px)))

  /** computeColumns：右栏先收缩再失去轨道；center 在轨道移除前不跌破最小值。 */
  function computeColumns(viewport, sidebar, rightbar, collapsedWidth = SIDEBAR_COLLAPSED) {
    const s = sidebar === 0 ? collapsedWidth : clampWidth(sidebar, SIDEBAR_MIN, SIDEBAR_MAX)
    const available = viewport - s - CENTER_MIN
    const r = rightbar === 0 || available < RIGHTBAR_MIN
      ? 0
      : Math.min(available, clampWidth(rightbar, RIGHTBAR_MIN, viewport * RIGHTBAR_MAX_RATIO))
    return { sidebar: s, center: Math.max(0, viewport - s - r), rightbar: r }
  }

  const $ = (id) => document.getElementById(id)
  const frame = $('frame')
  const sidebarRoot = $('sidebarRoot')
  const list = $('sessionList')

  /* ============ 演示数据 ============ */
  const sessions = [
    { id: 's1', title: '重做 Web 样本页', ws: 'fly-rafter', time: '刚刚', state: 'running' },
    { id: 's2', title: 'fr-web 插件骨架与 WIT 面梳理', ws: 'fly-rafter', time: '12分钟', state: 'completed' },
    { id: 's3', title: '审批链 fail-closed 行为核对', ws: 'fly-rafter', time: '1小时', state: 'waiting' },
    { id: 's4', title: '会话 v4 JSONL 投影差异抽查', ws: 'fly-rafter', time: '3小时', state: 'idle' },
    { id: 's5', title: 'PRD 18.5 能力清单比对', ws: 'fly-rafter', time: '2天', state: 'idle' },
    { id: 's6', title: '样本页复刻：侧栏与 composer', ws: 'fly-rafter', time: '5天', state: 'idle' },
    { id: 's7', title: 'fr-session 世代命名回归', ws: 'dougong', time: '6天', state: 'idle' },
    { id: 's8', title: 'fuel/epoch 上限标定', ws: 'dougong', time: '2周', state: 'idle' },
    { id: 's9', title: 'loader JSON 文档整份校验', ws: 'dougong', time: '3周', state: 'idle' },
    { id: 's10', title: 'M1 验收基准复算', ws: 'fly-rafter', time: '1个月', state: 'idle' },
    { id: 's11', title: 'tool-catalog 快照抽查', ws: 'fly-rafter', time: '1个月', state: 'idle' },
  ]
  const dotClass = (s) => s === 'running' ? 'dotRunning' : s === 'completed' ? 'dotCompleted' : s === 'waiting' ? 'dotWaiting' : 'dotIdle'

  /* ============ 会话列表渲染（水印：非空白行 SHOW_MORE 基线 5） ============ */
  const WATERMARK_BASE = 5
  let watermark = WATERMARK_BASE
  let query = ''
  let currentId = 's1'

  function rowHtml(s) {
    const dot = s.state === 'idle'
      ? '<span class="slot"></span>'
      : `<span class="slot"><span class="dot ${dotClass(s.state)}"></span></span>`
    return `<button type="button" class="sessionRow${s.id === currentId ? ' selected' : ''}" data-id="${s.id}">` +
      `${dot}<span class="rowTitle">${s.title}</span>` +
      `<span class="rowActions">` +
      `<span class="rowActionButton" aria-hidden="true"><svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M2 4h10M2 7h10M2 10h10" stroke-linecap="round"/></svg></span>` +
      `</span>` +
      `<span class="time">${s.time}</span></button>`
  }

  function renderList() {
    const q = query.trim().toLowerCase()
    const rows = q === '' ? sessions : sessions.filter((s) => s.title.toLowerCase().includes(q))
    const visible = rows.slice(0, Math.max(watermark, 0))
    const hidden = rows.length - visible.length
    let html = '<div class="groupSection"><button type="button" class="projectRow"><span class="slot">' +
      '<svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M2.5 4.5A1.5 1.5 0 0 1 4 3h2.6l1.2 1.5H12A1.5 1.5 0 0 1 13.5 6v5A1.5 1.5 0 0 1 12 12.5H4A1.5 1.5 0 0 1 2.5 11v-6.5Z" stroke-linejoin="round"/></svg>' +
      '</span><span class="rowTitle">fly-rafter</span></button>'
    html += visible.map(rowHtml).join('')
    if (hidden > 0) {
      html += `<button type="button" class="sessionOverflowButton" id="showMore">展开其余 ${hidden} 个会话</button>`
    }
    html += '</div>'
    if (q !== '' && rows.length === 0) html += '<div class="searchStatus">无匹配会话</div>'
    list.innerHTML = html
    list.querySelectorAll('.sessionRow').forEach((btn) => {
      btn.addEventListener('click', () => {
        currentId = btn.dataset.id
        const s = sessions.find((row) => row.id === currentId)
        $('crumbTitle').textContent = s ? s.title : currentId
        renderList()
        showToast(`已打开会话：${s ? s.title : currentId}`)
      })
    })
    const more = $('showMore')
    if (more) more.addEventListener('click', () => { watermark = rows.length; renderList() })
  }

  /* ============ 侧栏折叠（slide + crossfade + rail-in） ============ */
  const COLLAPSE_SETTLE_MS = 150
  const SCROLLBAR_LINGER_MS = 2000
  let collapsed = false
  let everWide = true
  let sidebarWidth = SIDEBAR_DEFAULT
  let rightbarWidth = null

  function applyColumns(opts = {}) {
    const viewport = frame.getBoundingClientRect().width
    const narrow = viewport < SIDEBAR_AUTO_COLLAPSE
    const pref = collapsed ? 0 : sidebarWidth
    const normal = computeColumns(viewport, !rightOpen && narrow ? 0 : pref, rightbarWidth ?? viewport * RIGHTBAR_DEFAULT_RATIO, collapsed ? 0 : SIDEBAR_COLLAPSED)
    const cols = computeColumns(viewport, pref, rightOpen ? (rightbarWidth ?? viewport * RIGHTBAR_DEFAULT_RATIO) : 0, collapsed ? 0 : SIDEBAR_COLLAPSED)
    frame.style.gridTemplateColumns =
      `${cols.sidebar}px minmax(${cols.rightbar === 0 ? 0 : CENTER_MIN}px, 1fr) minmax(0px, ${cols.rightbar === 0 ? 0 : clampWidth(normal.rightbar, RIGHTBAR_MIN, viewport * RIGHTBAR_MAX_RATIO)}px)`
    $('handleSidebar').style.left = `${cols.sidebar}px`
    const rightHandle = $('handleRightbar')
    if (rightOpen && normal.rightbar > 0 && !rightFullscreen) {
      rightHandle.hidden = false
      rightHandle.style.left = `${viewport - normal.rightbar}px`
    } else {
      rightHandle.hidden = true
    }
    document.documentElement.style.setProperty('--dsh-conversation-column-width', `${cols.center}px`)
  }

  function setCollapsed(next) {
    if (next === collapsed) return
    collapsed = next
    const btn = $('sidebarToggle')
    btn.setAttribute('aria-label', collapsed ? '打开侧边栏' : '收起侧边栏')
    if (collapsed) {
      sidebarRoot.classList.add('fading')
      window.setTimeout(() => {
        sidebarRoot.classList.remove('fading')
        sidebarRoot.classList.add('collapsed')
        if (everWide) sidebarRoot.classList.add('railIn')
        window.setTimeout(() => sidebarRoot.classList.remove('railIn'), 150)
      }, COLLAPSE_SETTLE_MS)
    } else {
      sidebarRoot.classList.remove('collapsed')
      sidebarRoot.classList.add('wideIn')
      everWide = true
      window.setTimeout(() => sidebarRoot.classList.remove('wideIn'), 200)
    }
    applyColumns()
  }

  $('sidebarToggle').addEventListener('click', () => setCollapsed(!collapsed))
  $('newSessionBtn').addEventListener('click', () => showToast('新会话（样本：不创建真实会话）'))
  $('brandNewSession').addEventListener('click', () => showToast('新会话（样本：不创建真实会话）'))

  /* quietBars：指针离开侧栏 2s 后隐藏滚动条。 */
  let lingerTimer = 0
  sidebarRoot.addEventListener('pointerenter', () => {
    window.clearTimeout(lingerTimer)
    sidebarRoot.classList.remove('quietBars')
  })
  sidebarRoot.addEventListener('pointerleave', () => {
    window.clearTimeout(lingerTimer)
    lingerTimer = window.setTimeout(() => sidebarRoot.classList.add('quietBars'), SCROLLBAR_LINGER_MS)
  })
  sidebarRoot.addEventListener('pointermove', (e) => {
    if (sidebarRoot.classList.contains('quietBars')) return
    const rect = sidebarRoot.getBoundingClientRect()
    const inside = e.clientX >= rect.left && e.clientX < rect.right && e.clientY >= rect.top && e.clientY < rect.bottom
    if (!inside) {
      window.clearTimeout(lingerTimer)
      lingerTimer = window.setTimeout(() => sidebarRoot.classList.add('quietBars'), SCROLLBAR_LINGER_MS)
    }
  })

  /* ============ 全局面板（样本内映射到中心列视图） ============ */
  document.querySelectorAll('.panelList .panelRow').forEach((btn) => {
    btn.addEventListener('click', () => selectPanel(btn.dataset.panel))
  })

  function selectPanel(id) {
    document.querySelectorAll('.panelList .panelRow').forEach((b) => {
      b.classList.toggle('panelActive', b.dataset.panel === id)
      b.setAttribute('aria-current', b.dataset.panel === id ? 'page' : 'false')
    })
    const views = { chat: 'viewChat', trajectory: 'viewTrajectory', log: 'viewLog', settings: 'viewSettings', schedule: 'viewSchedule' }
    for (const [panel, viewId] of Object.entries(views)) {
      $(viewId).hidden = panel !== id
    }
    /* composer seat 只在对话/轨迹出现 */
    $('composerStack').style.visibility = (id === 'chat' || id === 'trajectory') ? 'visible' : 'hidden'
    if (id === 'log') renderLog()
  }

  /* ============ 对话视图 tab（对话 / 轨迹） ============ */
  document.querySelectorAll('.tabs .tab').forEach((tab) => {
    tab.addEventListener('click', () => {
      document.querySelectorAll('.tabs .tab').forEach((t) => {
        const active = t === tab
        t.classList.toggle('tabActive', active)
        t.setAttribute('aria-selected', active ? 'true' : 'false')
      })
      $('viewChat').hidden = tab.dataset.view !== 'chat'
      $('viewTrajectory').hidden = tab.dataset.view !== 'trajectory'
      if (tab.dataset.view === 'trajectory') renderTrajectory()
    })
  })

  /* ============ 搜索会话（展开胶囊） ============ */
  const searchInput = $('sessionSearch')
  const searchClear = $('searchClear')
  searchInput.addEventListener('input', () => {
    query = searchInput.value
    searchClear.classList.toggle('hidden', query === '')
    renderList()
  })
  searchClear.addEventListener('click', () => {
    searchInput.value = ''
    query = ''
    searchClear.classList.add('hidden')
    renderList()
    searchInput.focus()
  })

  /* ============ 对话流（内置演示轮次） ============ */
  const chatColumn = $('chatColumn')

  function disclosure(iconSvg, title, summaryHtml, bodyHtml, opts = {}) {
    return `<div class="disclosureRoot${opts.rootClass ? ' ' + opts.rootClass : ''}"${opts.attrs || ''}>` +
      `<div class="disclosureHeader">` +
      `<button type="button" class="disclosureRow" data-expandable="${opts.expandable !== false}"${opts.expandable === false ? ' disabled' : ''}>` +
      `<span class="disclosureLeading" aria-hidden="true"><span class="disclosureIconIdle">${iconSvg}</span>` +
      `<span class="disclosureChevronHover"><svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.4"><path d="m4 6 3-3 3 3M4 8l3 3 3-3" stroke-linecap="round" stroke-linejoin="round"/></svg></span></span>` +
      `<span class="${opts.titleClass || 'disclosureTitle'}">${title}</span>` +
      (summaryHtml || '') +
      `</button></div>` +
      (bodyHtml ? `<div class="disclosureBody"${opts.bodyStyle ? ` style="${opts.bodyStyle}"` : ''} hidden>${bodyHtml}</div>` : '') +
      `</div>`
  }

  const chevronSvg = '<svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.4"><path d="M3.5 5.5 7 9l3.5-3.5" stroke-linecap="round" stroke-linejoin="round"/></svg>'

  function bindDisclosures(root) {
    root.querySelectorAll('.disclosureRow[data-expandable="true"]').forEach((row) => {
      row.addEventListener('click', () => {
        const body = row.closest('.disclosureRoot').querySelector('.disclosureBody')
        if (!body) return
        const open = !body.hidden
        body.hidden = open
        row.setAttribute('aria-expanded', open ? 'false' : 'true')
        const rootEl = row.closest('.disclosureRoot')
        if (rootEl) rootEl.toggleAttribute('data-expanded', !open)
      })
    })
  }

  const thinkSvg = '<svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M7 1.8a3.6 3.6 0 0 1 3.6 3.6c0 1.3-.7 2.2-1.4 2.9-.5.5-.7 1-.7 1.7v.4H5.5v-.4c0-.7-.2-1.2-.7-1.7C4.1 7.6 3.4 6.7 3.4 5.4A3.6 3.6 0 0 1 7 1.8ZM5.5 12h3" stroke-linecap="round" stroke-linejoin="round"/></svg>'
  const toolSvgs = {
    read: '<svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M3 2h8v10H3z" stroke-linejoin="round"/><path d="M5 5h4M5 7h4M5 9h2.5" stroke-linecap="round"/></svg>',
    edit: '<svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.3"><path d="m8.5 2.5 3 3L5 12H2v-3l6.5-6.5Z" stroke-linejoin="round"/></svg>',
    bash: '<svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.3"><rect x="1.8" y="2.5" width="10.4" height="9" rx="1.5"/><path d="m4 6.5 2 1.5-2 1.5M7.5 9.5h2.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    search: '<svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.3"><circle cx="6.2" cy="6.2" r="3.6"/><path d="m9 9 2.6 2.6" stroke-linecap="round"/></svg>',
    ptc: '<svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.3"><circle cx="7" cy="7" r="4.8"/><path d="M7 4.5V7l1.8 1.2" stroke-linecap="round"/></svg>',
  }

  function escapeHtml(s) {
    return s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]))
  }

  function userRow(text, time) {
    return `<div class="flowItem flowUserRow"><div class="flowUserStack">` +
      `<div class="userBubble">${escapeHtml(text)}</div>` +
      `<span class="userMeta">${time}</span></div></div>`
  }

  function thinkRow(summary, body) {
    return `<div class="flowItem">${disclosure(thinkSvg, '思考',
      `<span class="toolSep" data-shimmer-decoration aria-hidden="true"></span>` +
      `<span class="reasoningSummary" data-streaming="false"><span class="reasoningSummaryText">${escapeHtml(summary)}</span></span>`,
      `<div class="thinkBody">${body}</div>`,
      { rootClass: 'reasoningRoot', titleClass: 'disclosureTitle reasoningTitle' })}</div>`
  }

  function toolRow(icon, title, summary, bodyHtml, extra = '') {
    return `<div class="flowItem toolRoot" data-state="ok">` +
      disclosure(icon, title,
        `<span class="toolSep" data-shimmer-decoration aria-hidden="true"></span>` +
        `<span class="toolSummary">${summary}</span>${extra}`,
        bodyHtml, { titleClass: 'disclosureTitle toolTitle' }) +
      `</div>`
  }

  function terminalCard(cmd, cwd, output, state) {
    const lines = output.split('\n').map((l) => `<div class="terminalLine">${escapeHtml(l)}</div>`).join('')
    return `<div class="terminalBlock terminalBody" data-body="true">` +
      `<div class="terminalHeader"><div class="terminalPrompt"><div class="terminalPromptLine">` +
      `<span class="terminalRunState" data-state="${state}" aria-hidden="true"></span>` +
      `<span class="terminalCwd">${escapeHtml(cwd)}</span>` +
      `<span class="terminalCommand">${escapeHtml(cmd)}</span>` +
      `</div></div>` +
      (state === 'error' ? '<span class="terminalStatus">exit 1</span>' : '') +
      `<button type="button" class="terminalCopy">复制</button></div>` +
      `<div class="terminalOutput">${lines}</div></div>`
  }

  function diffCard() {
    return `<div class="diffBlock diffBody">` +
      `<div class="diffLine path">doc/appendix-web.md</div>` +
      `<div class="diffLine ctx">@@ 样本页来源说明 @@</div>` +
      `<div class="diffLine del">- 令牌表手工重写；数值目测对齐。</div>` +
      `<div class="diffLine add">+ 令牌表与组件几何逐值复制自 dsh 源码。</div>` +
      `</div>`
  }

  function assistantRow(html) {
    return `<div class="flowItem flowItemResponse" data-chat-group-part="response"><div class="assistantRoot"><div class="assistantBody">${html}</div></div></div>`
  }

  function renderChat() {
    chatColumn.innerHTML = [
      userRow('把样本页重做成 dsh 的 web 形状：令牌表、三栏框架、工具行、composer 全部逐值对齐，品牌换成 Fly Rafter。', '14:02'),
      thinkRow('需要先确认 dsh 的主题层结构，然后把列解算与折叠行为原样搬过来。', '<p>先复制 ui-theme 的四张样式表作为令牌层；再把 AppFrame 的列常量搬进 JS 解算；组件层按已读源码逐值转写。品牌与文案按用户裁定替换为 Fly Rafter 自有措辞。</p>'),
      toolRow(toolSvgs.read, '读取文件', 'packages/client/ui-theme/src/styles/design-platform.css · 612 行', `<div class="readBlock"><div class="readLine"><span class="readGutter">1</span><span class="readContent">/* Figma font-weight 510 ... */</span></div><div class="readLine"><span class="readGutter">2</span><span class="readContent">body {</span></div><button type="button" class="readExpand">展开其余 610 行</button></div>`),
      toolRow(toolSvgs.edit, '编辑文件', 'doc/appendix-web-sample/tokens.css',
        `<div class="diffBlock diffBody">` +
        `<div class="diffLine add">+ --dsw-static-deepseek-500: rgb(65, 118, 230);</div>` +
        `<div class="diffLine del">- --dsw-static-deepseek-500: 手写近似值;</div>` +
        `</div>`, `<span class="toolSummarySuffix toolDiffStat"><span class="toolDiffAdded">+18</span> <span class="toolDiffRemoved">-4</span></span>`),
      toolRow(toolSvgs.bash, '运行命令', 'cargo fmt --check && cargo clippy -- -D warnings',
        terminalCard('cargo fmt --check && cargo clippy -- -D warnings', '~/project/fly-rafter', '    Checking fr-web v0.1.0\n    Finished dev [unoptimized] target(s) in 4.32s', 'ok')),
      assistantRow([
        '<p>完成。令牌层是 dsh 四张表的逐字副本（<code class="mdCode">tokens.css</code> / <code class="mdCode">dsh-*.css</code>），三栏框架、侧栏折叠、composer、工具行的全部几何数值与动效曲线按源码移植；品牌与文案按裁定换为 Fly Rafter。</p>',
      ].join('')),
      `<div class="flowItem"><button type="button" class="turnProcess" data-open="true" disabled><span class="turnProcessLabel">已完成，用时 <span class="durationNumber">1</span>分<span class="durationNumber">24</span>秒 · 5 步 · 5 次工具调用</span></button></div>`,
      `<div class="flowItem chatRunning"><span class="runningDivider" aria-hidden="true"></span><span class="runningContent"><span class="runningIcon" aria-hidden="true"><svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor"><path d="M22.4 0.57c-0.26-.09-.33.15-.46.28-.05.05-.09.1-.12.15-.31.42-.7.72-1.24.77-.76.1-1.37.48-1.88 1.19-.18-.73-.6-1.12-1.2-1.33-.31-.12-.63-.25-.85-.56-.16-.23-.2-.48-.28-.74-.05-.15-.1-.31-.26-.33-.18-.03-.25.13-.32.27-.28.55-.4 1.16-.39 1.78.03 1.38.61 2.48 1.78 3.23.14.08.17.17.13.3-.07.28-.16.56-.25.83-.05.18-.13.22-.32.15-.65-.26-1.2-.65-1.69-1.12-.83-.8-1.57-1.68-2.51-2.37-.22-.16-.44-.31-.66-.46-.95-.92.12-1.68.37-1.77.26-.09.09-.42-.75-.41-.84 0-1.61.29-2.59.66-.15.06-.3.1-.45.13-.89-.17-1.82-.2-2.78-.1-1.82.21-3.27 1.06-4.34 2.53C-.22 5.41-.52 7.42-.15 9.51c.39 2.2 1.51 4.03 3.24 5.45 1.79 1.48 3.86 2.21 6.21 2.07 1.43-.08 3.02-.27 4.82-1.79.45.23.93.31 1.72.38.61.06 1.19-.03 1.65-.12.7-.15.66-.81.4-.93-2.08-.97-1.62-.58-2.03-.9 1.05-1.25 2.67-3.47 3.21-6.58.06-.39.12-.92.11-1.23-.01-.19.03-.26.22-.31.52-.14 1.01-.38 1.45-.75 1.24-.98 1.63-2.25 1.58-3.71-.01-.22-.06-.44-.31-.53Z"/></svg></span><span class="runningText shimmer" data-shimmer="true"><span class="shimmerContent">深度求索中，用时 12秒 ···</span><span class="shimmerDecoration" aria-hidden="true" inert=""><span class="shimmerSweep"><span class="shimmerContent shimmerHighlight">深度求索中，用时 12秒 ···</span></span></span></span></span></div>`,
      `<div class="flowItem">${disclosure(toolSvgs.search, '日志', '<span class="toolSep" data-shimmer-decoration aria-hidden="true"></span><span class="toolSummary toolErrorSummary">会话日志写入失败：磁盘已满（ENOSPC）</span>', `<div class="ioCard"><div class="ioSection"><span class="ioLabel">输入</span><span class="ioText">log append · 2026-11-22-session.jsonl</span></div><span class="ioDivider" aria-hidden="true"></span><div class="ioSection"><span class="ioLabel">输出</span><span class="ioText" data-error="true">Error: ENOSPC: no space left on device, write</span></div></div>`, { titleClass: 'disclosureTitle toolTitle' })}</div>`,
      // plan 产物卡（ui-plan PlanCard）
      `<div class="flowItem"><div class="planCards" data-plan-artifacts>` +
        `<button type="button" class="planCard" aria-label="打开计划文档">` +
        `<span class="planCardIcon" aria-hidden="true"><svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M5 2.5h7l3 3v12H5z" stroke-linejoin="round"/><path d="M12 2.5v3h3M7.5 8h5M7.5 10.5h5M7.5 13h3" stroke-linecap="round"/></svg></span>` +
        `<span class="planCardDetails"><span class="planCardTitle">M5 Web 入口实施计划</span><span class="planCardDesc">计划 · Markdown</span></span>` +
        `<span class="planCardOpen">打开</span></button></div></div>`,
      // 定时卡（ui-schedule ScheduleCreateCard）
      `<div class="flowItem"><div class="schedTurnList"><div class="schedCreateCard">` +
        `<div class="schedCreateRow"><span class="schedCreateLeading" aria-hidden="true"><svg width="18" height="18" viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.3"><circle cx="9" cy="9" r="6.4"/><path d="M9 5.6v3.6l2.5 1.6" stroke-linecap="round" stroke-linejoin="round"/></svg></span>` +
        `<span class="schedCreateBody"><span class="schedCreateTitle">每天早上 9:00 检查 M5 切片进度</span><span class="schedCreateFrequency">每天 09:00 · 原会话投递</span></span>` +
        `<button type="button" class="planCardOpen">打开</button></div></div></div></div>`,
      // 交付物卡（ui-deliverables PresentedFileCard + ChangedFiles）
      `<div class="flowItem"><div class="planCards">` +
        `<div class="presentedCard"><span class="presentedCardIcon" aria-hidden="true"><svg width="18" height="18" viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M4.5 2.5h6l3 3v10h-9z" stroke-linejoin="round"/><path d="M10.5 2.5v3h3" stroke-linejoin="round"/></svg></span>` +
        `<span class="presentedFileBody"><span class="presentedFileName">附录 A · M5 Web 入口 v3</span><span class="presentedFileDesc">交付物 · Markdown</span></span>` +
        `<span class="presentedCardActions"><button type="button" class="planCardOpen">打开</button></span></div>` +
        `<div class="changedFilesCard"><div class="changedFilesHeader"><span class="changedFilesTile" aria-hidden="true"><svg width="18" height="18" viewBox="0 0 18 18" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M4.5 2.5h6l3 3v10h-9z" stroke-linejoin="round"/><path d="M10.5 2.5v3h3" stroke-linejoin="round"/></svg></span>` +
        `<span class="changedFilesTitles"><span class="changedFilesTitle">3 个文件已变更</span><span class="changedFilesStat"><span class="added">+112</span> <span class="deleted">-6</span></span></span></div>` +
        `<div class="changedFilesList"><div class="changedFileRow"><span class="changedFilePath">doc/appendix-web-v3.md</span><span class="changedFileCounts"><span class="added">+98</span><span class="deleted">-2</span></span></div>` +
        `<div class="changedFileRow"><span class="changedFilePath">crates/fr-web/src/httpd.rs</span><span class="changedFileCounts"><span class="added">+12</span><span class="deleted">-3</span></span></div></div>` +
        `<button type="button" class="changedFilesToggle">展开其余 7 个 <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.4"><path d="m3.5 5.5 3.5 3.5 3.5-3.5" stroke-linecap="round" stroke-linejoin="round"/></svg></button></div>` +
        `</div></div>`,
      // turn 尾图标动作行（ui-chat MessageIconActions：复制 + 在新对话中分支）
      `<div class="flowItem turnTail"><div class="turnTailActions"><div class="iconActions">` +
        `<button type="button" class="iconAction" aria-label="复制" title="复制"><svg width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" stroke-width="1.3"><rect x="5" y="5" width="7.5" height="7.5" rx="1.5"/><path d="M9.5 5V3.5A1.5 1.5 0 0 0 8 2H3.5A1.5 1.5 0 0 0 2 3.5V8a1.5 1.5 0 0 0 1.5 1.5H5" stroke-linejoin="round"/></svg></button>` +
        `<button type="button" class="iconAction" aria-label="在新对话中分支" title="在新对话中分支"><svg width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" stroke-width="1.3"><circle cx="4" cy="3.5" r="1.6"/><circle cx="4" cy="11.5" r="1.6"/><circle cx="11" cy="7.5" r="1.6"/><path d="M4 5.1v4.8M5.6 3.6c3 .3 4 1.3 4 3.9" stroke-linecap="round"/></svg></button>` +
        `<span class="iconActionTime">14:04</span>` +
        `</div></div>` +
        `<!-- 子代理只读 composer（ui-subagent SubagentReadOnlyComposer） -->` +
        `<div class="subagentComposer"><span class="subagentBadge">子代理</span>由父会话只读接管 · 输入 <strong>Esc</strong> 返回父会话</div>` +
        `</div>`,
    ].join('')
    bindDisclosures(chatColumn)
  }

  /* ============ 回到底部（followingTail 判定） ============ */
  const convScroll = $('convScroll')
  const toBottomSlot = $('toBottomSlot')
  function updateFollow() {
    const gap = convScroll.scrollHeight - convScroll.scrollTop - convScroll.clientHeight
    const following = gap < 48
    toBottomSlot.hidden = following
    convScroll.toggleAttribute('data-chat-following-tail', following)
  }
  $('toBottomBtn').addEventListener('click', () => {
    convScroll.scrollTo({ top: convScroll.scrollHeight, behavior: 'smooth' })
  })

  /* ============ composer 输入 ============ */
  const composerInput = $('composerInput')
  const composerPlaceholder = $('composerPlaceholder')
  const sendBtn = $('sendBtn')
  function syncComposer() {
    const empty = composerInput.textContent.trim() === ''
    composerPlaceholder.style.display = empty ? '' : 'none'
    sendBtn.disabled = empty
  }
  composerInput.addEventListener('input', syncComposer)
  composerInput.addEventListener('keydown', (e) => {
    const slashOpen = document.getElementById('slashMenu')
    if (slashOpen && !slashOpen.hidden) return /* 斜杠菜单打开时 Enter/Tab/方向键归菜单处理 */
    if (e.key === 'Enter' && !e.shiftKey && !composerInput.getAttribute('data-composer-composing')) {
      e.preventDefault()
      const text = composerInput.textContent.trim()
      if (text === '') return
      chatColumn.insertAdjacentHTML('beforeend', userRow(text, '刚刚'))
      composerInput.textContent = ''
      syncComposer()
      convScroll.scrollTo({ top: convScroll.scrollHeight, behavior: 'smooth' })
      showToast('已发送（样本：不调用模型）')
    }
  })
  sendBtn.addEventListener('click', () => {
    const text = composerInput.textContent.trim()
    if (text === '') return
    chatColumn.insertAdjacentHTML('beforeend', userRow(text, '刚刚'))
    composerInput.textContent = ''
    syncComposer()
  })

  /* ============ 审批卡（takeover） ============ */
  const approvalCard = $('approvalCard')
  document.querySelectorAll('#approvalCard .qcOption').forEach((opt) => {
    opt.addEventListener('click', () => {
      document.querySelectorAll('#approvalCard .qcOption').forEach((o) => o.classList.remove('qcOptionActive'))
      opt.classList.add('qcOptionActive')
    })
  })
  document.querySelectorAll('#approvalCard [data-approval]').forEach((btn) => {
    btn.addEventListener('click', (e) => {
      e.stopPropagation()
      const verdict = btn.dataset.approval === 'allow' ? "'allowed-once'" : "'unavailable'"
      approvalCard.hidden = true
      showToast(`审批应答：${verdict}（fail-closed 契约演示）`)
    })
  })
  $('approvalDismiss').addEventListener('click', () => { approvalCard.hidden = true })
  /* 演示入口：双击对话空白处以弹出审批卡 */
  $('viewChat').addEventListener('dblclick', (e) => {
    if (e.target.closest('.flowItem, .toBottom')) return
    approvalCard.hidden = false
  })

  /* ============ 任务 dock 折叠 ============ */
  $('todoHeader').addEventListener('click', () => {
    const body = $('todoList')
    body.hidden = !body.hidden
    $('todoDock').toggleAttribute('data-open', !body.hidden)
  })

  /* ============ 右栏面板 ============ */
  let rightOpen = true
  let rightFullscreen = false
  const rightPanel = $('rightPanel')
  function setRight(next) {
    rightOpen = next
    rightPanel.hidden = !next
    applyColumns()
  }
  $('rightClose').addEventListener('click', () => setRight(false))
  $('rightFullscreen').addEventListener('click', () => {
    rightFullscreen = !rightFullscreen
    rightPanel.toggleAttribute('data-fullscreen', rightFullscreen)
    if (rightFullscreen) {
      rightPanel.style.width = '100vw'
    } else {
      rightPanel.style.width = ''
    }
    applyColumns()
  })

  /* 右栏页签：文件 / 终端 / 变更（三页各自完整 DOM，页签只切可见性） */
  const SR_PANES = { files: null, terminal: 'rightTerminal', changes: 'rightChanges' }
  function showRightPane(name) {
    for (const [pane, id] of Object.entries(SR_PANES)) {
      if (id) $(id).hidden = pane !== name
    }
    /* 文件页 = srPanel 的 filesHeader/filesBody 两块 */
    const filesHeader = rightPanel.querySelector('.filesHeader')
    const filesBody = rightPanel.querySelector('.filesBody')
    if (filesHeader) filesHeader.hidden = name !== 'files'
    if (filesBody) filesBody.hidden = name !== 'files'
  }
  document.querySelectorAll('.tabStrip .srt').forEach((tab) => {
    tab.addEventListener('click', () => {
      document.querySelectorAll('.tabStrip .srt').forEach((t) => t.classList.toggle('srtActive', t === tab))
      showRightPane(tab.dataset.srt || 'files')
    })
  })

  /* ============ 拖拽手柄（pointer capture + rAF 节流） ============ */
  function bindHandle(handle, onDrag) {
    let origin = 0
    let latest = 0
    let raf = null
    let dragging = false
    const endDrag = () => {
      if (!dragging) return
      dragging = false
      if (raf !== null) { cancelAnimationFrame(raf); raf = null }
      frame.removeAttribute('data-dragging')
      applyColumns()
    }
    handle.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return
      e.preventDefault()
      handle.setPointerCapture(e.pointerId)
      origin = e.clientX
      latest = e.clientX
      dragging = true
      frame.setAttribute('data-dragging', '')
    })
    handle.addEventListener('pointermove', (e) => {
      if (!dragging) return
      latest = e.clientX
      if (raf === null) {
        raf = requestAnimationFrame(() => {
          raf = null
          onDrag(latest - origin)
          origin = latest
        })
      }
    })
    handle.addEventListener('pointerup', () => endDrag())
    handle.addEventListener('pointercancel', () => endDrag())
    handle.addEventListener('lostpointercapture', () => endDrag())
  }

  bindHandle($('handleSidebar'), (dx) => {
    sidebarWidth = clampWidth(sidebarWidth + dx, SIDEBAR_MIN, SIDEBAR_MAX)
    applyColumns()
  })
  bindHandle($('handleRightbar'), (dx) => {
    const viewport = frame.getBoundingClientRect().width
    rightbarWidth = clampWidth(rightbarWidth ?? viewport * RIGHTBAR_DEFAULT_RATIO - dx, RIGHTBAR_MIN, viewport * RIGHTBAR_MAX_RATIO)
    applyColumns()
  })

  /* 消息列宽手柄（宽度轴 --dsh-chat-user-width） */
  document.querySelectorAll('.widthHandle').forEach((h) => {
    let startWidth = 0
    let originX = 0
    let active = false
    h.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return
      e.preventDefault()
      h.setPointerCapture(e.pointerId)
      active = true
      h.setAttribute('data-dragging', '')
      originX = e.clientX
      startWidth = parseInt(getComputedStyle(document.querySelector('.body')).getPropertyValue('--dsh-chat-user-width')) || 760
    })
    h.addEventListener('pointermove', (e) => {
      if (!active) return
      const delta = h.dataset.side === 'left' ? originX - e.clientX : e.clientX - originX
      const next = Math.max(560, Math.min(1200, startWidth + delta * 2))
      document.querySelector('.body').style.setProperty('--dsh-chat-user-width', `${next}px`)
      h.style.setProperty('--dsh-width-handle-pointer-y', `${e.offsetY}px`)
    })
    const stop = () => { active = false; h.removeAttribute('data-dragging') }
    h.addEventListener('pointerup', stop)
    h.addEventListener('pointercancel', stop)
  })

  /* ============ 轨迹面 ============ */
  const trajData = [
    { turn: 1, cells: [
      { tag: 'system', text: '系统提示词 · fr-web 合约卡', time: '14:02:11' },
      { tag: 'user', text: '把样本页重做成 dsh 的 web 形状……', time: '14:02:12' },
      { tag: 'assistant', text: '响应 3 个块 · 412 tok', time: '14:02:15' },
      { tag: 'tool', text: 'read design-platform.css（612 行）', time: '14:02:16' },
    ] },
    { turn: 2, cells: [
      { tag: 'assistant', text: '响应 2 个块 · 268 tok', time: '14:03:01' },
      { tag: 'tool', text: 'edit tokens.css（+18 / -4）', time: '14:03:02' },
      { tag: 'tool', text: 'bash cargo clippy -- -D warnings', time: '14:03:05' },
    ] },
  ]

  function renderTrajectory() {
    const body = $('trajBody')
    body.innerHTML = trajData.map((turn) =>
      `<section class="trajTurn"><div class="trajTurnHeader"><div class="trajTurnHeaderInner">` +
      `<span class="trajTurnTitle">第 ${turn.turn} 轮</span>` +
      `<span class="trajColumns"><span class="trajColumn">开始</span><span class="trajColumn">耗时</span><span class="trajColumn">用量</span><span class="trajColumn">时间</span></span>` +
      `</div></div><div class="trajTurnBody">` +
      turn.cells.map((c, i) =>
        `<div class="trajCell" tabindex="0"><span class="trajIndex">${i + 1}</span>` +
        `<span class="trajTagSlot"><span class="trajTag ${c.tag === 'user' ? 'tagUser' : c.tag === 'assistant' ? 'tagAssistant' : c.tag === 'system' ? 'tagSystem' : 'tagTool'}">${c.tag}</span></span>` +
        `<span class="trajText">${escapeHtml(c.text)}</span>` +
        `<span class="trajTime">${c.time}</span></div>`).join('') +
      `</div></section>`).join('')
  }

  /* ============ 日志浏览面（log/read + log/download 候选交互） ============ */
  const LOG_TYPES = ['user/message', 'assistant/message', 'tool/call', 'tool/result', 'system/notice', 'model/request']
  const logLines = [
    { t: 'system/notice', j: { v: 4, event: 'session-open', cwd: '~/project/fly-rafter' } },
    { t: 'user/message', j: { role: 'user', content: [{ type: 'text', text: '把样本页重做成 dsh 的 web 形状' }] } },
    { t: 'model/request', j: { model: 'demo', messages: 4, temperature: 0.7 } },
    { t: 'assistant/message', j: { role: 'assistant', content: [{ type: 'text', text: '完成。令牌层是 dsh 四张表的逐字副本。' }] } },
    { t: 'tool/call', j: { tool: 'read', args: { path: 'packages/client/ui-theme/src/styles/design-platform.css' } } },
    { t: 'tool/result', j: { tool: 'read', lines: 612, truncated: false } },
    { t: 'tool/call', j: { tool: 'bash', args: { command: 'cargo clippy -- -D warnings' } } },
    { t: 'tool/result', j: { tool: 'bash', exit: 0, stderr: '' } },
    { t: 'system/notice', j: { event: 'approval-request', kind: 'bash', verdict: null } },
    { t: 'model/request', j: { model: 'demo', messages: 9, temperature: 0.7 } },
    { t: 'assistant/message', j: { role: 'assistant', content: [{ type: 'text', text: 'diff 卡与终端卡已按 dsh 几何落位。' }] } },
  ]
  let logTypeFilter = new Set(LOG_TYPES)
  let logQuery = ''
  let logPretty = false

  function renderLogTypeBar() {
    $('logTypeBar').innerHTML = LOG_TYPES.map((t) =>
      `<button type="button" class="logTypeChip" data-type="${t}" aria-pressed="${logTypeFilter.has(t)}">${t} ${logLines.filter((l) => l.t === t).length}</button>`).join('')
    $('logTypeBar').querySelectorAll('.logTypeChip').forEach((chip) => {
      chip.addEventListener('click', () => {
        const t = chip.dataset.type
        if (logTypeFilter.has(t)) logTypeFilter.delete(t); else logTypeFilter.add(t)
        renderLogTypeBar()
        renderLog()
      })
    })
  }

  function highlight(text) {
    if (logQuery === '') return escapeHtml(text)
    const idx = text.toLowerCase().indexOf(logQuery.toLowerCase())
    if (idx === -1) return escapeHtml(text)
    return escapeHtml(text.slice(0, idx)) + '<span class="hl">' + escapeHtml(text.slice(idx, idx + logQuery.length)) + '</span>' + escapeHtml(text.slice(idx + logQuery.length))
  }

  function renderLog() {
    const wrap = $('logList')
    const rows = logLines.map((line, i) => ({ ...line, n: i + 1 }))
      .filter((l) => logTypeFilter.has(l.t))
    const q = logQuery.trim().toLowerCase()
    const matched = q === '' ? rows : rows.filter((l) => JSON.stringify(l.j).toLowerCase().includes(q))
    if (matched.length === 0) {
      wrap.innerHTML = '<div class="logEmpty">无匹配行</div>'
      return
    }
    wrap.innerHTML = matched.map((l) => {
      const text = logPretty ? JSON.stringify(l.j, null, 2) : JSON.stringify(l.j)
      const isMatch = q !== '' && JSON.stringify(l.j).toLowerCase().includes(q)
      return `<div class="logLine${logPretty ? ' logLinePretty' : ''}" data-match="${isMatch}">` +
        `<span class="logLineGutter">${l.n}</span>` +
        `<span class="logLineType">${l.t}</span>` +
        `<span class="logLineText">${highlight(text)}</span></div>`
    }).join('')
  }

  $('logSearch').addEventListener('input', (e) => { logQuery = e.target.value; renderLog() })
  $('logPrettyToggle').addEventListener('click', (e) => {
    logPretty = !logPretty
    e.currentTarget.setAttribute('aria-pressed', logPretty ? 'true' : 'false')
    renderLog()
  })
  $('logDownload').addEventListener('click', () => {
    const payload = logLines.map((l) => JSON.stringify(l.j)).join('\n') + '\n'
    const blob = new Blob([payload], { type: 'application/x-ndjson' })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = '2026-11-22-sample.jsonl'
    a.click()
    URL.revokeObjectURL(url)
    showToast('已下载会话日志样本')
  })

  /* ============ 设置页深色开关 ============ */
  $('darkSwitch').addEventListener('change', (e) => {
    document.body.toggleAttribute('data-ds-dark-theme', e.target.checked)
  })

  /* ============ Toast ============ */
  function showToast(text) {
    const wrap = $('toastWrap')
    const el = document.createElement('div')
    el.className = 'toast'
    el.textContent = text
    wrap.appendChild(el)
    window.setTimeout(() => { el.remove(); }, 2600)
  }

  /* ============ roster 面交互（W0 样本：静态语义演示） ============ */

  /* 任务菜单（JobListAction：header trigger → popover） */
  const jobTrigger = $('jobTrigger')
  const jobMenu = $('jobMenu')
  jobTrigger.addEventListener('click', () => {
    const open = jobMenu.hidden
    jobMenu.hidden = !open
    jobTrigger.setAttribute('aria-expanded', open ? 'true' : 'false')
    jobTrigger.classList.toggle('jobTriggerOpen', open)
    if (open) positionPopover(jobMenu, jobTrigger)
  })
  document.querySelectorAll('#jobMenu .jobStop').forEach((btn) => {
    btn.addEventListener('click', (e) => {
      e.stopPropagation()
      if (!btn.classList.contains('jobStopArmed')) {
        btn.classList.add('jobStopArmed')
        btn.innerHTML = '<span class="jobStopLabel">确认停止</span>'
        window.setTimeout(() => {
          if (btn.classList.contains('jobStopArmed')) {
            btn.classList.remove('jobStopArmed')
            btn.innerHTML = '<svg width="10" height="10" viewBox="0 0 10 10" fill="currentColor" aria-hidden="true"><rect x="2" y="2" width="6" height="6" rx="1"/></svg>'
          }
        }, 3000) /* KILL_ARM_MS=3000 */
      } else {
        showToast('停止任务（样本：不调用 job.kill）')
      }
    })
  })

  /* 定时任务目录（ScheduleCatalogAction） */
  const scheduleTrigger = $('scheduleTrigger')
  const scheduleMenu = $('scheduleMenu')
  scheduleTrigger.addEventListener('click', () => {
    const open = scheduleMenu.hidden
    scheduleMenu.hidden = !open
    scheduleTrigger.setAttribute('aria-expanded', open ? 'true' : 'false')
    if (open) positionPopover(scheduleMenu, scheduleTrigger)
  })

  /* popover 定位：锚下方 gap 5/16 + 视口安全距 12（VIEWPORT_MARGIN/MENU_GAP） */
  function positionPopover(menu, anchor) {
    const rect = anchor.getBoundingClientRect()
    const VIEWPORT_MARGIN = 12
    const MENU_GAP = 5
    menu.style.top = `${Math.round(rect.bottom + MENU_GAP)}px`
    const maxRight = window.innerWidth - VIEWPORT_MARGIN
    const left = Math.min(Math.round(rect.right - menu.offsetWidth), maxRight - menu.offsetWidth)
    menu.style.left = `${Math.max(VIEWPORT_MARGIN, left)}px`
  }

  document.addEventListener('click', (e) => {
    if (!jobMenu.hidden && !jobMenu.contains(e.target) && !jobTrigger.contains(e.target)) {
      jobMenu.hidden = true
      jobTrigger.setAttribute('aria-expanded', 'false')
      jobTrigger.classList.remove('jobTriggerOpen')
    }
    if (!scheduleMenu.hidden && !scheduleMenu.contains(e.target) && !scheduleTrigger.contains(e.target)) {
      scheduleMenu.hidden = true
      scheduleTrigger.setAttribute('aria-expanded', 'false')
    }
  })

  /* 斜杠命令菜单：combobox 语义（焦点留输入区；行 mouse 拾取） */
  const slashMenu = $('slashMenu')
  function filterSlashMenu(queryText) {
    const q = queryText.toLowerCase()
    let any = false
    slashMenu.querySelectorAll('.slashItem').forEach((item) => {
      const name = item.querySelector('.slashItemName').textContent.toLowerCase()
      const alias = item.querySelector('.slashItemAlias').textContent.toLowerCase()
      const show = q === '' || name.includes(q) || alias.includes(q)
      item.hidden = !show
      if (show) any = true
    })
    return any
  }
  function setSlashActive(item) {
    slashMenu.querySelectorAll('.slashItem').forEach((i) => {
      i.classList.toggle('slashItemActive', i === item)
      i.setAttribute('aria-selected', i === item ? 'true' : 'false')
    })
  }
  composerInput.addEventListener('input', () => {
    const text = composerInput.textContent
    const active = text.trimStart().startsWith('/') && !text.includes('\n')
    if (active) {
      const queryText = text.trimStart().slice(1)
      const any = filterSlashMenu(queryText)
      slashMenu.hidden = !any
      const first = slashMenu.querySelector('.slashItem:not([hidden])')
      setSlashActive(first)
    } else {
      slashMenu.hidden = true
    }
  })
  composerInput.addEventListener('keydown', (e) => {
    if (slashMenu.hidden) return
    const items = [...slashMenu.querySelectorAll('.slashItem:not([hidden])')]
    if (items.length === 0) return
    const idx = items.findIndex((i) => i.classList.contains('slashItemActive'))
    if (e.key === 'ArrowDown') {
      e.preventDefault()
      setSlashActive(items[(idx + 1) % items.length])
    } else if (e.key === 'ArrowUp') {
      e.preventDefault()
      setSlashActive(items[(idx - 1 + items.length) % items.length])
    } else if (e.key === 'Tab' || (e.key === 'Enter' && !e.shiftKey)) {
      e.preventDefault()
      const picked = items[Math.max(idx, 0)]
      composerInput.textContent = picked.querySelector('.slashItemAlias').textContent + ' '
      slashMenu.hidden = true
      syncComposer()
    } else if (e.key === 'Escape') {
      e.preventDefault()
      slashMenu.hidden = true
    }
  })
  slashMenu.querySelectorAll('.slashItem').forEach((item) => {
    item.addEventListener('mousedown', (e) => {
      e.preventDefault() /* combobox：不抢输入区焦点 */
      composerInput.textContent = item.querySelector('.slashItemAlias').textContent + ' '
      slashMenu.hidden = true
      syncComposer()
    })
  })

  /* 计划 chip：hover 显退出图标（CSS 已实现），点击示意 */
  document.querySelector('.planChip').addEventListener('click', () => {
    showToast('计划模式切换（样本：不调用 session 方法）')
  })

  /* 附件移除 */
  document.querySelectorAll('.attRail .attRemove, .attRail .fileCardRemove').forEach((btn) => {
    btn.addEventListener('click', () => {
      btn.closest('.attItem').remove()
      showToast('已移除附件（样本：不调用上传接口）')
    })
  })

  /* 拖拽遮罩（DropOverlay：拖入窗口时显示） */
  const dropMask = document.createElement('div')
  dropMask.className = 'dropMask'
  dropMask.hidden = true
  dropMask.innerHTML =
    '<div class="dropWrap"><svg class="dropIllustration" viewBox="0 0 115 84" fill="none" aria-hidden="true">' +
    '<rect x="22" y="16" width="71" height="52" rx="8" stroke="var(--dsw-alias-label-tertiary)" stroke-width="1.5" stroke-dasharray="5 4"/>' +
    '<path d="M57.5 30v20M50 40l7.5-7.5L65 40" stroke="var(--dsw-alias-label-tertiary)" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>' +
    '</svg><div class="dropTitle">松开以添加附件</div>' +
    '<div class="dropDesc">图片与文件会先上传并生成草稿预览，发送时再由 prompt 认领 receipt</div></div>'
  document.body.appendChild(dropMask)
  let dragDepth = 0
  window.addEventListener('dragenter', (e) => {
    if (![...(e.dataTransfer?.types ?? [])].includes('Files')) return
    dragDepth += 1
    dropMask.hidden = false
  })
  window.addEventListener('dragleave', () => {
    dragDepth = Math.max(0, dragDepth - 1)
    if (dragDepth === 0) dropMask.hidden = true
  })
  window.addEventListener('dragover', (e) => {
    if (e.dataTransfer?.types?.includes('Files')) e.preventDefault()
  })
  window.addEventListener('drop', (e) => {
    e.preventDefault()
    dragDepth = 0
    dropMask.hidden = true
    if (e.dataTransfer?.files?.length) showToast(`已接收 ${e.dataTransfer.files.length} 个文件（样本：不实际上传）`)
  })

  /* 复制 / 在新对话中分支 图标动作 */
  chatColumn.addEventListener('click', (e) => {
    const action = e.target.closest('.iconAction')
    if (!action) return
    const label = action.getAttribute('aria-label') || ''
    if (label === '复制') {
      showToast('复制成功')
    } else if (label.startsWith('在新对话中分支')) {
      showToast('在新对话中分支（样本：不调用 session.fork）')
    }
  })

  /* 消息反馈（MessageFeedbackActions + FeedbackDialog）——在 renderChat() 之后绑定 */
  function bindMessageFeedback() {
  document.querySelectorAll('.flowItemResponse').forEach((row) => {
    const actions = document.createElement('div')
    actions.className = 'iconActions'
    actions.innerHTML =
      '<button type="button" class="fbAction" data-fb="up" aria-label="有帮助" title="有帮助" aria-pressed="false">' +
      '<svg width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M4.5 6.5 7 2.5c1.2 0 1.8.8 1.6 2l-.3 1.5h2.6c.9 0 1.5.7 1.3 1.6l-.7 4.2c-.1.7-.7 1.2-1.4 1.2H4.5M4.5 6.5v6.5H2.5V6.5h2Z" stroke-linejoin="round"/></svg></button>' +
      '<button type="button" class="fbAction" data-fb="down" aria-label="需要改进" title="需要改进" aria-pressed="false">' +
      '<svg width="15" height="15" viewBox="0 0 15 15" fill="none" stroke="currentColor" stroke-width="1.3"><path d="M10.5 8.5 8 12.5c-1.2 0-1.8-.8-1.6-2l.3-1.5H4.1c-.9 0-1.5-.7-1.3-1.6l.7-4.2c.1-.7.7-1.2 1.4-1.2h5v6.5M10.5 8.5V2h2v6.5h-2Z" stroke-linejoin="round"/></svg></button>'
    row.appendChild(actions)
  })
  const fbModal = document.createElement('div')
  fbModal.className = 'fbModal'
  fbModal.hidden = true
  fbModal.innerHTML =
    '<div class="fbDialog" role="dialog" aria-label="会话反馈">' +
    '<div class="fbCategories">' +
    ['回答不准确', '遗漏上下文', '工具使用不当', '过度冗长', '风格不符', '其它'].map((label) =>
      `<button type="button" class="fbChip">${label}</button>`).join('') +
    '</div>' +
    '<textarea class="fbDetail" placeholder="补充说明（可选）"></textarea>' +
    '<button type="button" class="fbSubmit">提交反馈</button></div>'
  document.body.appendChild(fbModal)
  fbModal.addEventListener('click', (e) => {
    if (e.target === fbModal) fbModal.hidden = true
    const chip = e.target.closest('.fbChip')
    if (chip) {
      fbModal.querySelectorAll('.fbChip').forEach((c) => c.classList.toggle('fbChipActive', c === chip))
    }
    const submit = e.target.closest('.fbSubmit')
    if (submit) {
      fbModal.hidden = true
      showToast('反馈已提交（样本：不调用 messageFeedback.put）')
    }
  })
  chatColumn.addEventListener('click', (e) => {
    const fb = e.target.closest('.fbAction')
    if (!fb) return
    const pressed = fb.getAttribute('aria-pressed') === 'true'
    fb.setAttribute('aria-pressed', pressed ? 'false' : 'true')
    fbModal.hidden = false
  })
  }

  /* ============ 视口 ============ */
  const resizeObserver = new ResizeObserver(() => {
    const viewport = frame.getBoundingClientRect().width
    if (viewport < SIDEBAR_AUTO_COLLAPSE && !collapsed) setCollapsed(true)
    applyColumns()
    updateFollow()
  })
  resizeObserver.observe(frame)
  convScroll.addEventListener('scroll', updateFollow, { passive: true })

  /* ============ 启动 ============ */
  renderList()
  renderChat()
  bindMessageFeedback()
  renderLogTypeBar()
  syncComposer()
  applyColumns()
  updateFollow()
  document.body.setAttribute('data-ds-dark-theme', '')
})()
