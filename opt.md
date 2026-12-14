# fr-tui 待修复 / 待优化项清单

- 审计日期：2026-12-14
- 范围：`crates/fr-tui` 的 TUI 渲染、输入、键路由、鼠标/滚动、模态覆盖层、终端交互
- 方法：只读审计现有代码与测试，对照 `~/project/reference/agent/pi`（`packages/tui`、`packages/coding-agent/src/modes/interactive`）；本轮不修复、不改代码
- 证据路径均为仓库内相对路径；行号以当前工作树为准

---

## 0. 摘要

当前 TUI 的功能骨架完整，但大量细节仍停留在“能显示/能按键”的层级，和 pi 相比，主要差距集中在四类：

1. **输入编辑器的布局几何与真实渲染没有共用同一套折行算法**，直接导致多行/折行输入的光标错位；编辑器也缺少折行滚动、视觉行移动、grapheme 编辑、撤销、kill/yank、粘贴折叠等基础交互。
2. **鼠标、覆盖层和文本预览的交互不完整**：鼠标只有滚轮且不按指针位置命中目标；覆盖层不是统一的可滚动浮层；没有文本选择/复制、搜索、滚动条、点击定位、点击选项。
3. **渲染缺少统一的宽度/截断/折行/视觉层级治理**：多处按 `chars()` 而非显示宽度截断，多处直接裁剪无省略号，面板/页脚/头部在窄终端或 CJK 下容易溢出或被截断。
4. **与 pi 的终端体验能力有系统性差距**：无同步输出、无主题系统、无 OSC 133 / OSC 8、无内联图片、无外部编辑器、无可配置键位。

初步统计：**45 项**（输入与光标 13、键鼠/滚动/导航 9、模态/覆盖层/面板 10、渲染与视觉 13）。

| 优先级 | 含义 | 代表问题 |
| --- | --- | --- |
| P0 | 明显错误、直接影响可用性 | IN-01/02/03 光标错位与输入区滚动；IN-08 粘贴路由错误；OV-02 信息面板无法滚到底 |
| P1 | 高频交互缺口，明显拉低体验 | IN-04/05/06/07；IX-01/02；OV-01/03/04/05/06/07；UI-01/02/03/04/05 |
| P2 | 视觉、可发现性、终端能力补齐 | IN-09~13；IX-03~09；OV-08~10；UI-06~13 |

---

## 1. 输入与光标（P0 核心缺陷）

### IN-01【P0】多行/折行输入的光标显示位置不准（用户已报告）

**现象**：输入内容较长、占两行或以上时，光标显示位置偏移，但实际插入/删除仍落在正确字节位置。

**根因不是输入模型，而是渲染端的光标几何与绘制端不一致**：

- 输入区实际使用 ratatui `Paragraph::new(model.input).wrap(Wrap { trim: false })` 绘制（`src/ui.rs:248-252`）。
- ratatui 的 `Paragraph::wrap` 使用 `WordWrapper`（`ratatui-0.29.0/src/widgets/reflow.rs`），按**词边界/空白保留/grapheme 宽度**折行；行宽判断和折行点并非逐字符贪心。
- 光标位置由手写的 `caret_position` 计算（`src/ui.rs:386-406`），它：
  - 逐 `char` 遍历，不按 grapheme 簇；
  - 使用 `if column + cells >= width { row += 1; column = 0 }` 的逐字符贪心规则，与 `WordWrapper` 的词边界折行完全不是同一套算法；
  - 没有为行尾光标预留一列（pi 的做法是 `layoutWidth = contentWidth - 1`，`packages/tui/src/components/editor.ts:575-584`）。
- 即使没有空格，等宽 ASCII 在整宽处也会错。例如宽度 10、输入 `"0123456789"`、caret 在末尾：
  - `Paragraph` 实际把 10 个字符放在第 0 行；
  - `caret_position` 在第 10 个字符时触发 `9 + 1 >= 10`，行号 +1，随后 `column += 1`，返回 **`(row=1, column=1)`**；
  - `draw` 又把 `column` clamp 到 `width - 1`（`src/ui.rs:255-256`），最终光标显示在错误的行/列。
- 对含空格的自然语言文本，`WordWrapper` 会在单词边界提前换行，手写公式按显示列硬换行，误差从第 1 个折行处开始累积。
- 对中文/emoji/组合字符，`caret_position` 用 `UnicodeWidthChar::width(ch)` 逐字符累加，而 ratatui 以 grapheme 为单位排版；宽度和断点都可能不同。
- 同一套错误假设还出现在 `measure_input_rows`（`src/ui.rs:370-382`）：
  - `rows += 1 + cells / width` 在 `cells` 恰为 `width` 的整数倍时多算 1 行（如 10 列宽、10 个字符会算成 2 行）；
  - 按整行总宽度硬算与 `WordWrapper` 折行不一致，导致输入区高度与实际绘制行数不一致。
- 现有测试只覆盖了短单行 caret 移动和短行 `measure_input_rows`（`tests/scenarios.rs:746-796`、`tests/scenarios.rs:771-795`），没有覆盖“宽行/含空格折行/宽字符/光标在折行边界”的渲染几何断言。

**对照 pi**：
- `packages/tui/src/components/editor.ts` 有共享的 `VisualLayout`（`wordWrapLine`、`rows`、`firstRows`），**光标导航与渲染共用同一份折行结果**；
- 支持 `preferredVisualCol` 粘性列、滚动偏移、上下可视行移动；
- 硬件光标通过 `CURSOR_MARKER` + 假光标一起渲染，位置由同一套布局产生（`editor.ts:620-667`）；
- 超宽内容按可视行滚动（`scrollOffset`、`maxVisibleLines = max(5, floor(rows*0.3))`，`editor.ts:589-611`）。

**修复方向（后续实施时）**：抽出唯一的输入布局函数（逻辑行 → 可视行 + 每段字节范围/列范围），`measure_input_rows`、`caret_position`、绘制、鼠标命中、上下行移动全部消费同一结果；不要继续维护第二套折行公式。

---

### IN-02【P0】输入区最多 5 行且无滚动跟随，超出部分不可见、光标被 clamp

- `MAX_INPUT_ROWS = 5`（`src/ui.rs:27`），`draw` 用 `measure_input_rows(...).clamp(1, MAX_INPUT_ROWS)` 固定输入区高度（`src/ui.rs:80-84`）。
- `Paragraph` 永远从第 0 行开始绘制，没有输入区自己的 `scroll` 偏移，也没有“保持光标可见”的逻辑。
- 当输入超过 5 个可视行时：
  - 后续行根本不会绘制；
  - `caret_position` 算出的 row 会被 `row.min(input_area.height - 1)` 强行压到第 5 行（`src/ui.rs:254-257`），列仍可能来自不可见的那一行，光标显示位置进一步错乱。
- 没有 `↑ N more` / `↓ N more` 之类的滚动提示。

**对照 pi**：`Editor` 根据终端高度动态取 `max(5, floor(terminalRows * 0.3))` 作为可见行数，渲染时按 `scrollOffset` 切片，并保证当前光标行可见；上下边框还带隐藏行数提示（`editor.ts:589-611`、`renderTopBorder`/`renderBottomBorder`）。

---

### IN-03【P0】光标显示条件只排除 picker；覆盖层文本输入没有光标/焦点

- 输入区设置硬件光标的条件是 `if model.picker.is_none()`（`src/ui.rs:253-258`），没有排除：
  - `question` / `approval` / `secret_prompt`；
  - `plan_preview` / `info_panel` / `terminal`；
  - `subagent_prompt` / `subagent_preview` / `job_output` / `file_preview`。
  因此打开审批、提问、凭证、终端或只读预览时，只要 picker 未打开，光标仍会定位到底层输入区，出现“模态打开但输入光标还留在后面”的错乱。
- 所有覆盖层内嵌的文本输入都**没有绘制或定位光标**：
  - picker 的 filter 行（`draw_picker`，`src/ui.rs:1875-1998`）；
  - question 的 `Other` 输入（`draw_question`，`src/ui.rs:2053+`）；
  - `secret_prompt` 的掩码输入（`draw_secret_prompt`，`src/ui.rs:1602-1644`）；
  - `subagent_prompt` 的消息输入（`draw_subagent_prompt`，`src/ui.rs:1749-1776`）；
  - 这些地方用户只能盲打，看不到插入点。
- 没有统一的焦点模型：键盘归属靠 `handle_key` 的 if 链决定（`src/keys.rs:99-137`），粘贴等路径又单独判断（见 IN-08），导致焦点语义分散。

**对照 pi**：组件实现 `Focusable`，`Editor`/`Input` 在渲染中发出 `CURSOR_MARKER`，TUI 统一扫描标记定位硬件光标，并提供假光标（`packages/tui/README.md` 的 Focusable 章节、`editor.ts:620-667`）；弹窗容器还负责把 `focused` 传播给内嵌输入。

---

### IN-04【P1】多行编辑中 Up/Down 不移动光标，也不支持视觉行移动与粘性列

- `keys.rs:269-278`：
  - `KeyCode::Up if model.input[..model.caret].contains('\n') => KeyAction::None`
  - `KeyCode::Down if model.input[model.caret..].contains('\n') => KeyAction::None`
  也就是说，只要上方/下方还有换行，Up/Down 就完全不做任何事；既不能把光标移到上一/下一行，也不能像首行/末行那样切历史。
- `Home`/`End` 只处理逻辑行首尾（`keys.rs:257-268`），不处理**折行后的可视行**首尾。
- 没有任何“上下移动时保持目标列（preferred visual column）”的处理；折行后上下移动无法对齐。
- 测试 `history_flips_only_on_the_first_and_last_lines`（`tests/scenarios.rs:798-822`）反而把“多行中间按 Up/Down 无动作”固化成预期，掩盖了视觉行导航的缺失。

**对照 pi**：`Editor` 支持 `cursorUp/cursorDown`、可视行 `cursorLineStart/cursorLineEnd`、`preferredVisualCol` 粘性列、`findVisualLineAt`/`moveCursorVertical`（`editor.ts:408-415`、`editor.ts:1424-1468`、`editor.ts:1845`）。

---

### IN-05【P1】按 Unicode 标量而不是 grapheme 进行移动/删除

- `previous_boundary`/`next_boundary`（`src/keys.rs:360-374`）只找 char 边界，注释写着“a grapheme boundary is enough”但实现并不是 grapheme。
- 影响：
  - 组合音标（`e` + combining accent）会被拆开；
  - emoji 肤色修饰、ZWJ 家庭 emoji、国旗/regional indicator 等按一个 char 删除会留下残片；
  - CJK 与字符边界通常没问题，但混合 emoji 的输入很常见。
- `Left`/`Right`、`Backspace`/`Delete` 都受影响。

**对照 pi**：`Input`/`Editor` 使用 `Intl.Segmenter` 的 grapheme 分段（`packages/tui/src/components/editor.ts:43-45`、`input.ts:177-194`），并把 paste marker 也作为原子段处理。

---

### IN-06【P1】编辑键位远少于 pi：缺少词级编辑、行级删除、kill-ring、撤销重做、跳转字符

当前输入区只实现：字符左右、Home/End、Ctrl+A/E/U、Backspace/Delete、Ctrl+J、Ctrl+Enter/Alt+Enter/`\`+Enter、Up/Down 历史（`src/keys.rs:168-284`）。

缺少的高频能力（对照 pi `packages/tui/src/keybindings.ts:83-142` 与 `editor.ts`）：

- `Ctrl/Alt+Left/Right`：词级左右移动；
- `Ctrl+W` / `Alt+Backspace`：向前删词；
- `Alt+D` / `Alt+Delete`：向后删词；
- `Ctrl+K`：删到行尾；
- `Ctrl+Y` / `Alt+Y`：yank / yank-pop（kill-ring）；
- 撤销/重做（pi 的 `tui.editor.undo`，以及 `undo-stack.ts`）；
- `Ctrl+]` / `Ctrl+Alt+]`：跳到指定字符（jumpForward/jumpBackward）；
- 行内选择/删除选择、复制选择等（pi 的支持面更完整）；
- `Ctrl+U` 目前只删到当前逻辑行首，不是“清空到行首”之外的更强语义（pi 有独立 `deleteToLineStart` 与 `deleteToLineEnd` 两个键位）。

**影响**：长 prompt 的编辑效率明显低，尤其是多段文本、代码片段、路径输入。

---

### IN-07【P1】Shift+Enter 新行不支持；续行反斜杠语义不完整；帮助文案与实际键位有偏差

- `is_newline_enter`（`src/keys.rs:307-310`）只检查 `CONTROL | ALT`，不包含 `SHIFT`。在启用了 kitty keyboard protocol 的终端上，`Shift+Enter` 会被当成普通 `Enter` 提交，而不是换行。
- 反斜杠续行只在 `KeyCode::Enter` 且 `caret == input.len()` 且 `input.ends_with('\\')` 时触发（`src/keys.rs:215-218`）；如果光标在行中间、后面还有字符，不会按 pi 的“光标前一个字符是反斜杠”语义处理。
- `Alt+Enter` 新行会吃掉前面反斜杠，`Ctrl+Enter` 新行却不会（`insert_newline` 的 `eat_backslash` 只传了 ALT），同一“新行”操作语义不一致（`src/keys.rs:211-213`、`src/keys.rs:313-319`）。
- 帮助行写着 `Ctrl+Enter / Alt+Enter / \+Enter newline`（`src/ui.rs:34`），没有 `Shift+Enter`，也未说明 Ctrl+J；但代码支持 Ctrl+J（`keys.rs:220-223`）。帮助与实现不同步。

**对照 pi**：`tui.input.newLine` 支持 `shift+enter` / `ctrl+j`，编辑器内还有 Alt+Enter / Ctrl+Enter 等终端适配；`custom-editor.ts` 对 follow-up 与换行有独立处理。

---

### IN-08【P0】大段粘贴无折叠/无规范化，且粘贴路由在多个面板下写错目标

**A. 粘贴内容直接塞进主 buffer**：

- `handle_paste` 直接把整段文本 `insert_str` 到 `model.input`（`src/keys.rs:287-304`）。
- 没有 pi 的 paste marker 机制：pi 对超过 10 行的粘贴生成 `[paste #1 +50 lines]` 之类原子占位符（`packages/tui/src/components/editor.ts:31-45`、README 的 Large paste handling），避免一次粘贴撑爆输入区和每帧重排。
- 没有对 `\r\n`/`\r` 做规范化；没有控制字符/长度上限保护；巨大粘贴会直接放大 `measure_input_rows`、输入区布局和每帧渲染成本。
- `secret_prompt` 的粘贴会直接 append 且无光标/无长度限制（`keys.rs:289-292`）。

**B. 粘贴目标判断遗漏大量覆盖层**：

`handle_paste` 当前只排除 `question / approval / picker / info_panel / terminal`（`keys.rs:293-300`），但没有排除：

- `plan_preview`
- `job_output`
- `file_preview`
- `subagent_preview`
- `subagent_panel`
- `job_panel`
- `subagent_prompt`

后果：

- 在 `subagent_prompt`（子代理消息输入）粘贴时，文本写进了**被遮住的主输入框**，而不是消息输入框；
- 在只读预览/面板打开时粘贴，也会修改底层主输入框，关闭覆盖层后突然出现一段意外文本；
- 在 `secret_prompt` 里虽然单独处理，但走的是无光标的追加。

**C. 问题 Other 输入不支持粘贴**：

- `question` 打开时 `handle_paste` 直接 return（`keys.rs:293-300`），question 的 `Other` 输入无法粘贴。

**对照 pi**：paste marker 是编辑器的一等公民，影响折行、光标移动、删除与提交时的展开；粘贴是原子段，不会每帧重排全文。

---

### IN-09【P2】历史导航只保存草稿文本，不保存完整编辑状态；无历史搜索

- `history_previous` 保存的 draft 只是 `model.input.clone()`（`keys.rs:383`），没有保存 `caret`/选区/历史浏览中的光标位置；切回历史项时 `caret = input.len()`（`keys.rs:389-392`），无法回到原编辑位置。
- `history_next` 恢复 draft 时同样把 `caret` 放到末尾（`keys.rs:407-409`）。
- 多行历史项切换时没有按逻辑行/可视行决定是否切历史；只在 `input[..caret]`/`input[caret..]` 不含 `\n` 时才切（`keys.rs:269-277`），和 pi 的“在首/末可视行才切历史，否则移动光标”不同。
- 没有历史搜索（pi 编辑器有 Ctrl+P/Ctrl+N 与历史导航键位；应用侧还会用 Ctrl+R 等，但这里指的是编辑器内历史检索/可配置绑定）。
- 历史切换不记录 undo snapshot，切回后难以撤销。

**对照 pi**：`navigateHistory` 保存完整编辑器状态（lines + cursor），恢复时保留原编辑状态与滚动偏移（`editor.ts:510-540`）。

---

### IN-10【P2】编辑器无撤销/重做、无 kill-ring、无外部编辑器

- 当前 `Model` 里没有 undo stack / kill ring / selection 状态；键路由也不包含撤销类按键。
- 没有 `Ctrl+G` 打开外部编辑器（pi `app.editor.external`，`packages/coding-agent/src/core/keybindings.ts:60-63`；`custom-editor.ts` 转发 app action）。
- 没有 `Ctrl+X` 复制最后一条 assistant 消息（pi `app.message.copy`，`keybindings.ts:64-68`）。
- 没有剪贴板图片/文件粘贴（pi `app.clipboard.pasteImage`，`keybindings.ts:76-79`）。

---

### IN-11【P2】Ctrl+C 空闲时不清空输入且不看草稿；与 pi 的“清空/退出”语义不同

- `keys.rs:169-177`：
  - running 时 Ctrl+C 中断；
  - idle 时第一次 Ctrl+C 直接 `ArmExit`，第二次退出；
  - 输入框非空时也走同一路径，不先清空草稿，也不提示“再按一次退出”。
- 没有 `Ctrl+D` 作为空输入退出的键位（pi `app.exit` `ctrl+d`，`keybindings.ts:29`）。
- 没有 `Ctrl+Z` 挂起进程（pi `app.suspend`）。
- 没有 Esc 空闲时清空/取消的行为（pi `app.interrupt` 的 Esc 语义更丰富）。

**影响**：误触双 Ctrl+C 可能直接丢失长草稿；对习惯 pi/readline 的用户来说行为不一致。

---

### IN-12【P2】补全菜单交互与覆盖范围不足

现状（`src/complete.rs`、`src/model.rs:1792-1815`、`src/plugin_shell.rs`、`src/keys.rs:138-167`）：

- 只对“输入开头为 `/`”和光标处 `@` mention 触发；普通路径的 Tab 补全（`./`、`../`、`~/`、无 `@` 的路径）没有。
- 补全菜单打开时只支持 `Up`/`Down`/`Tab`/`Esc`；没有 `PageUp`/`PageDown` 翻页，菜单项超过 8 行只能逐项循环。
- 菜单打开时继续输入会保留旧列表并标记 `completion_stale`，旧结果继续显示但 Tab 拒绝应用（`keys.rs:152-160`）；从交互上看是“菜单内容与当前输入不一致”的短暂欺骗窗口。
- 没有补全加载状态、无结果提示（空结果直接关菜单），没有 hover/点击选择，没有对 `description` 的宽度截断/折行，长条目会越界或被裁剪。
- 没有命令参数补全（如 `/attach <path>`、`/model <id>` 等），也没有代码块路径/引号路径的完整补全体验（部分 token 规则在 `complete.rs`，但交互键位只有 Tab）。
- 菜单高度固定取 `items.len().min(8)`，位置固定在输入区上方 `input_area.y - height`（`ui.rs:266-298`），小终端下会压到 header/body，缺少边界约束与滚动提示。

**对照 pi**：`Editor` + `CombinedAutocompleteProvider` 支持 `/` 命令、文件路径 Tab 补全、`~/`/`./`/`../`/`@` 模糊搜索、补全期间的上下选择、加载状态与逐项应用（`packages/tui/README.md` 的 Autocomplete 章节、`editor.ts`）。

---

### IN-13【P2】输入区视觉反馈贫乏

- 输入直接以 `Paragraph::new(model.input).style(fg(accent))` 绘制（`ui.rs:248-251`），所有字符同色，没有:
  - 假光标 / 当前字符反色；
  - 行首/续行缩进或前缀；
  - 输入区上下 padding；
  - placeholder（空输入时没有任何提示）；
  - `@` mention / `/command` 高亮；
  - 行号或当前行高亮；
  - 折行滚动指示。
- 没有光标闪烁/聚焦反馈；硬件光标只在 picker 关闭时设置。

---

## 2. 键鼠、滚动与导航

### IX-01【P1】鼠标只支持滚轮，且无应用级文本选择/复制；原生选择被鼠标捕获屏蔽

- `poll_keys` 只把 `ScrollUp`/`ScrollDown` 映射为 `UiEvent::Scroll`（`src/plugin_shell.rs:6034-6051`），忽略鼠标按下/释放/移动/拖拽。
- 终端开启了 mouse capture（`env/lifecycle.rs:151-157`、`plugin_shell.rs:1216` 附近），因此终端原生选择需要用户按 Shift，failing discoverability；而 TUI 自身没有实现选择、复制、剪贴板（OSC 52/系统剪贴板）能力。
- 没有点击输入框定位光标、点击 picker 行确认、点击 question 选项/审批按钮/补全项/链接。
- 没有拖拽选择 transcript、双击选词、右键粘贴、复制最后 assistant 消息（pi `Ctrl+X` / `app.message.copy`）、`copyOnSelect`。
- pi 的 alt-screen 支持应用内选择、拖拽复制、OSC 52、鼠标滚轮/滚动条拖拽/悬停、点击超链接、图片协议（`packages/tui/src/tui-alt-screen.ts`）。

---

### IX-02【P1】滚轮不按鼠标位置命中组件，且覆盖层打开时滚动错对象

- `UiEvent::Scroll` 的处理（`src/plugin_shell.rs:4860-4877`）：
  - 若 `picker` 打开：不管鼠标在屏幕何处，都移动 picker 选中行；
  - 否则：无论当前是否有 `plan_preview`/`file_preview`/`job_output`/`info_panel`/`terminal`/`subagent_preview`/`question`/`approval`，都调用 `model.scroll_by(delta)` 滚动底层 timeline。
- 结果：
  - 打开 plan/file/job/info/terminal/子代理预览时，滚轮滚的是被覆盖层遮住的 timeline，预览内容不动；
  - 终端 attach 覆盖层也不能用滚轮滚动；
  - picker 打开时，鼠标在 timeline 上滚动也会改 picker 选中项，不符合“指针命中目标”的直觉。
- pi 的 `TuiAltScreen` 按坐标命中组件与覆盖层，滚轮滚动指针下的 `ScrollView`，并支持链式滚动（`tui-alt-screen.ts`、README Mouse Input / Layout 章节）。

---

### IX-03【P1】覆盖层滚动步长与边界不一致，无“跟随底部”/滚动条/位置提示

- 全局 `PageUp`/`PageDown` 每次 ±5 行（`keys.rs:187-193`）；
- plan/file/job/info/subagent 预览每次 ±10 行（`keys.rs:458-524` 等）；
- picker 翻页 ±5 个选中行（`keys.rs:751-766`）；
- 没有半页翻页、全局 Home/End 跳顶底、`gg`/`G` 风格跳转、`Ctrl+Home/End`；
- 没有滚动条、当前滚动位置/总行数/“已离开底部”的指示；手动滚动会静默暂停 follow（`model.scroll_by`），但 UI 上没有“已暂停跟随，按 X 回到底部”的提示；
- 没有“回到底部”的点击/按键（pi `scrollToEnd` 指示、Ctrl+End）。

---

### IX-04【P1】无 transcript 搜索、无 prompt 跳转、无 OSC 133

- 没有文本搜索面板、匹配高亮、上一个/下一个匹配、结果计数（pi `Ctrl+Shift+F` 搜索、`alt-screen-search.ts`）。
- 没有 OSC 133 语义提示标记与 prompt 间跳转（pi `tui.altScreen.previousPrompt/nextPrompt` 及 OSC133 读取）。
- 对长对话回看效率影响很大；当前只能靠 PgUp/PgDn 或滚轮。

---

### IX-05【P1】终端 attach 覆盖层交互不完整

`handle_terminal_key`（`src/keys.rs:566-612`）和 `draw_terminal`（`src/ui.rs:1646-1699`）：

- `Esc` 固定 detach，无法发送 ESC 给 PTY；
- 方向键/PageUp/PageDown 被用于本地滚动，无法发送给 PTY 的方向键/翻页键，导致 vim/less/全屏 TUI 等程序基本不可交互；
- 只支持 Enter/Backspace/Tab/Ctrl+C/Ctrl+D/普通字符，缺少 Ctrl+U/W/L/A/E/Z/\\、Alt 组合、功能键、Home/End/Delete 等；
- 粘贴在 terminal 打开时被 `handle_paste` 忽略（`keys.rs:297`），无法向终端粘贴；
- 没有鼠标事件转发、没有终端 resize 传播、没有 true-screen 渲染（只按行拼接文本，忽略光标定位/颜色/宽字符覆盖等 ANSI 更新）；
- 打开时 `scroll = 0`，新输出到来时不会自动跟随到底部；`TerminalView` 只是 `lines()` 静态文本，长行不折行直接截断；
- 提示行写 `↑/↓ scroll`，但用户真正的方向键需求与之冲突，缺少“先进入/退出本地滚动模式”之类的模式区分。

---

### IX-06【P1】picker 过滤器不是完整输入框

- `handle_picker_key` 对 filter 只支持字符追加、Backspace、Ctrl+U（`keys.rs:719-795`）；`Picker` 只有 `push_char`/`pop_char`/`clear_filter`（`src/picker.rs:256-272`）。
- 没有 Left/Right/Home/End/Delete、选择文本、粘贴（且 `handle_paste` 直接忽略 picker，`keys.rs:295`）。
- filter 行不显示光标（见 IN-03），也没有横向滚动/截断；长 filter 会直接超出或截断。
- picker 的 `rows` 每行是 label + detail 两行，但 body 计算 `visible = body.height / 2`；选中行只高亮 label 行，detail 行仍是 dim，视觉焦点不完整；长 label/detail 直接以 `Paragraph::new(lines)` 绘制，不带 wrap/truncate，横向会被裁掉。

**对照 pi**：`SelectList` 支持过滤、`PageUp/PageDown`、鼠标悬停（不改变选中）/按下/点击、滚动信息 `(selected/total)`、按可见宽度截断（`select-list.ts`）。

---

### IX-07【P1】全局键位硬编码、不可配置，帮助与上下文脱节

- 所有键位硬编码在 `src/keys.rs` 的 match 分支里；没有键位注册表、用户配置、冲突检测、键位名称/描述。
- 帮助是固定 11 行英文数组（`src/ui.rs:32-44`），不随当前模式/覆盖层变化；不列出很多实际键位（如 Ctrl+J、q 关闭预览、Ctrl+V 预览、Ctrl+U 清 filter、Home/End、Tab 翻页等），也包含未实现或不一致的描述（见 IN-07）。
- `?` 只有输入为空时才切换（`keys.rs:207-210`），帮助打开时仍可编辑输入、且不拦截按键（不是真正 modal），与 opens overlay semantics 不一致。
- 帮助占 11 行，在 24 行终端上占掉近一半；没有折叠/搜索/滚动。
- pi 有全局 `KeybindingsManager`、用户配置 schema、冲突检查、应用动作与 TUI 键位分层（`packages/tui/src/keybindings.ts`、`packages/coding-agent/src/core/keybindings.ts`），帮助/提示从绑定派生；`custom-editor.ts` 里 app action 与 editor action 分层处理。

---

### IX-08【P2】审批/提问/选择器的键盘确认路径缺少鼠标与统一反馈

- 审批只有 y/a/n/Esc/Ctrl+C/Up/Down/Enter；没有鼠标点击按钮、没有可点击的选项高亮/pressed 状态。
- 提问页没有鼠标点击选项/Other/Submit/Cancel，也没有滚动；`Esc` 在 Other 编辑中退出编辑，在非编辑中直接取消整个提问（两种 Esc 语义有差别但 UI 上没有明确提示）。
- question review 页 `Cancel` 按钮字符串始终是 `"  Cancel"`，选中仅靠 dim/accent+bold，缺少 `>` 或背景高亮，选中态不明显（`ui.rs:2110-2125`）。
- picker/审批/提问的按键提示往往只有一行纯 dim 文本，无强调/上下文变化。

---

### IX-09【P2】消息提交/取消/退出反馈缺少状态提示

- double-Ctrl+C 退出窗口（3 秒，`plugin_shell.rs` `EXIT_WINDOW_MS`）没有可视倒计时/“再按一次退出”提示；用户不知道第一次 Ctrl+C 已生效。
- 正在运行/取消中/重试/compaction 等状态缺少细粒度反馈（见 UI-04）。
- 没有 toast/临时 notice 过期机制：notice 永久进入 timeline；错误/瞬时提示可能被后续流刷走，也没有“最近一次错误”浮层。

---

## 3. 模态、覆盖层与面板

### OV-01【P1】覆盖层样式/几何不统一：全屏 Clear vs 浮动卡片混用

- picker：居中，最大 `100 x 24`（`ui.rs:1885-1890`）；
- approval：居中，最大 `90 x 20`（`ui.rs:1790-1794`）；
- secret prompt：居中，宽度 `clamp(24, 72)`、高度 7（`ui.rs:1609-1615`）；
- question：**整个终端全屏** `Clear`（`ui.rs:2053+`）；
- plan / file / job / info / subagent preview / terminal：**整个终端全屏** `Clear`，覆盖所有背景内容（`draw_plan_preview` 等）；
- subagent prompt：底部 3 行贴底（`ui.rs:1749-1763`）。

问题：
- 全屏覆盖层清掉 header/timeline/输入区，用户失去上下文与位置感；
- 不同覆盖层宽度、边框、提示行位置不统一；
- 没有 pi overlay 的 `width/height/minWidth/maxWidth/maxHeight/anchor/margin/visible` 响应式尺寸与居中/锚点规则；
- 小终端下各覆盖层缺少统一的最小尺寸/退化策略。

---

### OV-02【P0】信息面板滚动范围按原始行算，但绘制时启用了 wrap，导致折行内容永远看不完整

`draw_info_panel`（`src/ui.rs:1554-1600`）：

- `max_scroll = panel.lines.len() - body.height`，这是按**未折行行数**算的；
- 绘制时把 `skip(scroll).take(body.height)` 原始行交给 `Paragraph::new(lines).wrap(Wrap { trim: false })`；
- 一条长行被折成多行后会占掉更多可视行，但 `body` 高度只按“原始行数 = body.height”切，导致：
  - 当前 `take` 内的折行内容被裁掉；
  - `scroll` 最大只能到 `raw_lines - body.height`，无法滚到真实折行后的底部；
  - 长行底部内容不可达。
- file/job/subagent 预览（`draw_file_preview`/`draw_job_output`/`draw_subagent_preview`）没有 `.wrap`，也没有水平滚动，长行直接被裁剪——对日志/JSON/长路径/宽代码完全不可读。
- 所有预览都没有行号、语法高亮、搜索、复制、折叠。
- plan preview 使用 markdown 渲染到 inner.width（折行已由 markdown 渲染器完成），但它同样没有滚动条/位置提示/搜索，且 scroll 处理只在 `keys.rs` 手写。

---

### OV-03【P1】question 全屏对话框无滚动，长问题/多选项/长 Other 会溢出

`draw_question`（`src/ui.rs:2053+`）：

- 所有 header/question/detail/options/other/hint 直接 `lines.push(...)`，最后一次性 `Paragraph::new(lines).wrap(...)` 绘制；没有 `scroll`、没有高度预算、没有分页/滚动条。
- 长问题文本、长 detail（`detail.lines().take(8)` 只截 detail）、很多选项、长 Other 文本都会把选项/操作提示挤出屏幕，用户看不到/无法操作。
- `Other` 输入模式没有光标、没有 Left/Right/Home/End/Delete/粘贴（见 IN-03/06/08），Backspace 和字符插入只 `push/pop`（`keys.rs:970-985`）。
- review 页没有滚动；长回答列表会溢出；`"  Cancel"` 无选中标记（见 IX-08）。
- question 页 `detail` 被截为前 8 行且没有“还有更多”的提示。

---

### OV-04【P1】approval 对话框小高度下内容会裁剪按钮/提示

`draw_approval`（`src/ui.rs:1779-1872`）：

- `height = area.height.saturating_sub(4).clamp(8, 20).min(area.height)`；在 12 行终端时 height=8，内部 `inner.height` = 6；
- `capacity = inner.height.saturating_sub(8)` → `6.saturating_sub(8) = 0`；
- 后面的 `if command_rows.len() > capacity && capacity > 1` 不成立（capacity=0），于是所有 command 行全部 push；
- 再 push options（3 行）和提示行（1 行），总行数远超 inner.height，底部选项/按钮与提示会被 ratatui 裁掉。
- 命令很长时没有滚动/翻页查看全部命令，只能看被截断的尾部（在容量 >1 时才保留尾部并加 `… +N more lines`）。
- 宽度 20-90 对长 command 换行后内容更多，仍缺少 scroll。

---

### OV-05【P1】secret prompt 在窄终端下矩形宽度可超出终端；无光标/无编辑/无长度显示

- `draw_secret_prompt` 第 1609 行：
  ```rust
  let width = area.width.saturating_sub(4).clamp(24, 72);
  ```
  这里没有 `.min(area.width)`；当终端宽度 < 24 时，`width` 仍是 24（只比 `area.width - 4` 大），overlay 会超出终端右边界（`Clear` 被 ratatui 裁剪，但布局语义错误，视觉上会被切掉右边框/内容）。
- 没有光标/插入位置显示；输入只能 append/pop、Ctrl+U（`keys.rs:527-563`），没有 Left/Right/Home/End/Delete；粘贴虽支持但无光标反馈。
- 掩码只显示 `•` 重复，不显示长度/上限/校验错误位置；没有 show/hide 切换。
- 输入值来自 `SecretPrompt`（`model.rs`），没有长度上限/内存保护。

---

### OV-06【P1】picker / 列表面板宽度裁剪与状态提示不足

- picker：
  - 行内容（label/detail）无截断/折行（`draw_picker` 的 `Paragraph::new(lines)` 没有 wrap/truncate），长标题、长 detail、长 id 直接被裁；
  - 两行一行的布局在 `body.height` 为奇数时浪费一行；
  - 没有 `(selected/total)` 滚动提示（只有 filter 非空时才显示 `rows.len() of total`，且不是当前位置）；
  - 选中行的 detail 不随选中高亮；
  - 没有 hover/click（见 IX-01）；
  - 空结果 "No matches." 是 dim 文本，没有 filter 语法提示/清空提示。
- `/jobs`、`/subagents` 等 docked 面板：
  - 行内容同样不截断/不折行，长 id/label/progress 被裁；
  - 任务面板 `todos.take(6)` 不随选中滚动（没有选中概念）；
  - 短终端（`height < 8`）下整个面板直接隐藏，没有任何“有任务/子代理但高度不足”的提示（`ui.rs:90-113`）；
  - 面板标题/边框/行间距与 pi 的紧凑布局相比偏原始。

---

### OV-07【P1】subagent prompt 固定 3 行单行输入，长文本被裁剪且粘贴错位

- `draw_subagent_prompt` 高度固定 `3.min(area.height)`，只渲染一行文本（`ui.rs:1749-1776`）；
- 没有光标（IN-03）、没有 Left/Right/Home/End/Delete（`handle_subagent_prompt_key` 只支持字符/Backspace/Enter/Esc，`keys.rs:656-690`）；
- 没有多行/换行、没有粘贴（paste 会写入主输入框，IN-08）；
- 长消息超过宽度后被裁剪，用户无法确认/编辑全文，也无法滚动；
- 关闭后没有草稿恢复（直接丢弃）。

---

### OV-08【P1】帮助覆盖层是静态 11 行文本，且不拦截输入

- `HELP_ROWS` 固定 11 行英文（`ui.rs:32-44`），每次 `?` 展开固定占 11 行；
- 不随焦点/当前模态变化，不显示未列出的快捷键/冲突/隐藏操作；
- `?` 打开后按键仍会命中全局编辑路径（除了 `?` 自身），帮助不是模态，容易误操作；
- 没有滚动/搜索/关闭按钮/点击关闭；
- 与 pi 的分层 keybinding + 上下文提示/帮助体系差距明显。

---

### OV-09【P2】只读预览浮层缺少标题/位置/滚动状态的统一结构

- plan/file/job/subagent preview/info panel 的标题、footer hint、滚动键各不相同（有的支持 `q` 关闭有的不支持，有的提示写 `↑/↓` 但实际是 ±10 行/±1 行，有的没有 `q`）；
- 没有“行 x/y”或滚动百分比/滚动条，超过一屏后用户不知道当前在文档何处；
- 不支持 markdown/diff/代码高亮渲染的预览面板（file/job/subagent preview 全部用 dim 纯文本）；
- 全屏 `Clear` 后底部提示行与内容之间没有分隔，长内容可能压住提示行（body 高度减 1，但 `draw_*` 对每个覆盖层单独计算，规则不统一）。

---

### OV-10【P2】模态优先级没有焦点/可点击语义，关闭后状态恢复不完整

- 模态优先级硬编码在 `handle_key`（plan preview → question → approval → secret → picker → info → terminal → file preview → subagent prompt/preview → panels → completion → 全局键/编辑器，`keys.rs:99-167`）。
- 覆盖层关闭后没有焦点恢复概念（如从 picker 返回输入框/picker 预览返回 picker）；`resume` Ctrl+V 预览会覆盖全屏并保留 picker 在背后，但关闭路径/焦点切换没有统一抽象。
- 某些模态（提交/审批/取消）会清理 `model.*`，但不同 overlay 的关闭清理分散在各自 handler，容易遗漏（例如 paste 目标判断已经漏了多个 overlay）。
- 没有类似 pi `showOverlay` 的 overlay handle（hide/show/focus/unfocus/bounds），也没有统一遮挡/焦点栈。

---

## 4. 渲染与视觉

### UI-01【P1】宽度/截断/折行规则不统一，CJK 下多处溢出或裁剪

- `first_line` 用 `chars().count() > 80` 截断（`ui.rs:1178-1184`）而不是显示宽度：80 个 CJK 字符实际宽 160 列，工具卡头部一行会撑爆/被裁。
- delegation card 的 task 也用 `chars().count() > 60`（`ui.rs:1299-1306`），同样问题。
- 头部（`ui.rs:161-182`）：`fly-rafter` + 标题 + session_id 没有宽度截断，长标题/长 id 会挤压或裁剪。
- footer：`footer_lines`（`ui.rs:1219-1274`）按整段拼接并在超宽时换行，但：
  - 单个 segment 本身超过 width 时无截断/省略号（只在 `!current.is_empty()` 时换行），该行会被裁掉；
  - 多个短段会无限制换行，可能占 3+ 行，挤压 content；
  - 没有按显示宽度处理 segment 内截断。
- 面板/picker/预览行多使用 `Paragraph::new(...)` 不加 wrap/truncate，长行直接裁剪（见 OV-02/06）。
- 没有统一的 `truncate_to_width`/`wrap_to_width` 工具函数，和 pi 的 `truncateToWidth`/`wrapTextWithAnsi`/`visibleWidth` 体系相比，各组件各写各的（有的按 chars，有的按 UnicodeWidthStr，有的交给 Paragraph）。

---

### UI-02【P1】footer 信息设计落后于 pi

现状 footer（`ui.rs:1219-1274`）把以下段落从左到右拼接并贪心换行：

`project · model·provider · mode ... · agent ... · plan on · goal ... · ↑in ↓out · tokens/s · ctx N% · hit N%`

问题：

- 没有任何**右对齐**（pi 是左侧 pwd/branch/会话名/token/context，右侧 model + thinking level + provider，按宽度自适应 padding，`footer.ts:159-295`）；
- 上下文只显示 `ctx N%`，不显示 `used/window` 总量、auto-compact 标记，也没有 >70% warning / >90% error 的颜色阈值（pi `footer.ts:198-212`）；
- 不显示 git 分支（pi `pwd (branch)`，`footer.ts:167-170`）、不显示 cost/subscription/session name 等信息；
- `hit N%`、`tokens/s` 等动态段堆积，长模型名时容易多行/裁剪；
- 所有 footer 文本使用同一 `footer` 颜色，信息层级平；pi 分段着色（dim/stats/context warning/error）。
- footer 行数直接参与 `chrome` 高度计算，行数变化会让 timeline 区域跳动；缺少对极窄终端的降级策略。

---

### UI-03【P2】header 与活动行信息密度低/不响应宽度

- header（`ui.rs:163-190`）永远显示 brand + `title` + 完整 `session_id`（UUID 很长），没有窄屏截断、没有折叠/复制 id 的交互；分隔线全宽。
- Activity row（`ui.rs:210-231`）始终占 1 行：
  - idle 时固定 `· idle`，纯占高度；
  - running 时只有 `● running`，不显示当前工具名/步数/耗时/token 速率/重试/compaction 细节；
  - compacting 只有 `● compacting…`；
  - 没有 pi `StatusIndicator` 的 `working/retry/compaction/branchSummary` 多状态、取消提示、spinner 动画嵌入 editor 上边框（`packages/coding-agent/src/modes/interactive/components/status-indicator.ts`、`custom-editor.ts`）。

---

### UI-04【P2】工具卡渲染过于通用，缺少 pi 的按工具渲染/折叠提示/视觉层级

`tool_lines`（`ui.rs:1048-1102`）现状：

- 头部仅 `marker + name + first_line(arguments) + tail`；参数提取是**原始 JSON 字符串的第一行**，不按工具格式化（bash command、read path、edit file 等都不区分）。
- `first_line(arguments)` 是原始 JSON 文本，可能显示 `{"command":"...`，可读性差；pi 有每个 tool 的 `renderCall`/`renderResult` 专用格式化与布局（`packages/coding-agent/src/modes/interactive/components/tool-execution.ts`）。
- 没有 pending/success/error 的背景色块/盒式区域（pi 用 `toolPendingBg`/`toolSuccessBg`/`toolErrorBg` 整块背景，`tool-execution.ts:289-304`）。
- 折叠状态错误时只多显示 3 行 result（`ui.rs:1095-1099`），没有 `... N more lines, ctrl+o to expand` 之类的键位提示；展开后 cap 200 行，超出仅 `… +N more lines`，没有按键/滚动查看（`result_body`，`ui.rs:1161-1176`）。
- 展开只通过 `Ctrl+O` 切换“最新一个 Tool/Context 卡”（`toggle_latest_tool`，`keys.rs:415-426`），不是全局展开/按卡点击/鼠标悬停展开；旧卡片无法单独展开。
- 运行中的工具没有已执行耗时（只有尾部已完成时 `format_elapsed`）；没有流式 args 更新的显示细节（模型正在调用工具时参数可能只显示第一行，且无“参数流式更新中”状态）。
- 工具结果没有图片渲染（只以文本形式/占位符出现，见 UI-12）。

---

### UI-05【P2】diff 渲染能力有限：只支持 edit 的 old/new，无行号/词级 diff/多文件 patch

- `edit_diff_lines`（`ui.rs:1131-1159`）只解析工具参数里的 `old_string`/`new_string`，其他工具（如 apply_patch、write、bash 变更）不会产出 diff 视图；
- `render/diff.rs` 只做最小行级 diff，输出 `+/-/ /@@` 及颜色，没有：
  - 行号/新旧文件路径/文件头；
  - 行内词级高亮（pi `components/diff.ts` 的 `renderIntraLineDiff` 用 `diffWords` 给改动词反色）；
  - 折叠上下文/跳转；
  - tab 替换（pi `replaceTabs` -> 3 空格）；
  - 语法高亮。
- 结果体一律 `fg(dim)`（`result_body`），代码/命令输出缺少语义色区分。
- 没有针对错误输出与成功输出的不同背景/标题样式（只有头部 ✗/✓ 颜色）。

---

### UI-06【P2】Markdown 渲染缺少代码高亮、链接打开、图片与表格可读性不足

`render/markdown.rs` 现状：

- 支持标题、粗斜体、inline code、列表、引用、表格 holdback、链接文字下划线等；
- 代码块全部 dim 统一色（`render/markdown.rs:334-360` 附近），没有 `highlightCode` / 语言识别 / 语法高亮（pi `Markdown` 支持 `highlightCode?: (code, lang) => string[]`，`packages/tui/src/components/markdown.ts:360-361,745-749`）；
- 链接只显示文字并加下划线，没有 OSC 8 超链接/点击打开/显示 URL；`Tag::Image` 基本被忽略（`markdown.rs:426,560`），不渲染图片或占位提示；
- 表格在窄宽度下依赖固定网格收缩，缺少横向滚动/单元格截断提示；
- 没有 OSC 133 语义区块标记（pi `AssistantMessageComponent` 输出 OSC133 zone start/end/final，`assistant-message.ts:16-21,135-140`）。

---

### UI-07【P2】Reasoning（思考块）呈现简化：隐藏时无提示，无每块切换/点击展开

- `block_lines` 对 `TimelineBlock::Reasoning` 仅在 `model.show_reasoning` 为真时渲染（`ui.rs:815-821`）；关闭后整块**完全消失**，用户不知道这里曾有 reasoning（pi 隐藏时显示 `Thinking...` 标签，并支持每块点击/覆盖切换，`assistant-message.ts:175-236`）。
- 显示时只有一行 `Reasoning` 标题 + dim-italic 文本（`reasoning_lines`，`ui.rs:1037-1046`），没有 markdown 渲染、没有块级折叠/展开、没有耗时/内容长度信息。
- 切换证据：仅 `/details reasoning on|off`（`details.rs`），而 `Ctrl+O` 只切 latest Tool/Context（`keys.rs:415-426`），不是 reasoning 的快捷开关，也没有卡片上的提示。
- 流式 reasoning 缓存实现较好（增量追加），但 UI 交互缺失。

---

### UI-08【P2】用户消息样式/折行处理粗糙

- `user_lines`（`ui.rs:902-918`）每行加 `› ` 前缀并应用 `user_bg` 背景，但：
  - 折行后的续行由 Paragraph 重新折行，续行没有缩进对齐（从第 0 列开始），视觉上不像引用块；
  - 背景只作用于 span 文本，没有整行 padding/margin；
  - 没有时间戳/附件内联卡片/复制操作；
  - `text.lines()` 处理会丢掉末尾空行（多行末尾换行不显示）。
- 对比 pi `UserMessageComponent` 使用 Box/背景/自定义渲染，支持图片/附件区块与时间戳（可在 components/user-message.ts 查看具体实现）。

---

### UI-09【P2】主题固定为暗色硬编码 RGB，无亮色/自定义主题

- `theme.rs` 固定 `Palette`：
  - `user_bg = rgb(0x2b,0x2f,0x38)` 固定深色背景；
  - `dim = rgb(0x9a,0xa3,0xb0)`、`footer = rgb(0xc0,0xc8,0xd4)` 固定灰色；
  - 语义色为 ANSI `Cyan/Yellow/Red/Green`，工具族颜色为固定 RGB。
- 在浅色终端/自定义配色下：
  - 深色 `user_bg`、浅灰文字与背景对比度不可控；
  - `ColorMode` 只决定是否给 fg 上色（`ColorMode::None` 时 `fg` 返回默认样式），但 RGB 颜色没有按终端能力/亮暗主题适配。
- 没有主题选择器、没有亮/暗主题自动探测、没有配置覆盖；pi 有完整主题系统、`theme.ts` 语义色角色、OKLCH/混色/真彩/256 降级、`/settings` 风格选择等（`packages/tui/src/colors.ts`、`oklab.ts`、interactive theme）。

---

### UI-10【P2】无 synchronized output（CSI 2026），帧更新可能闪烁

- 整个 `fr-tui` 代码中没有 `?2026h`/`?2026l` 同步输出包装；ratatui 0.29 的 `CrosstermBackend` 自身也不自动包同步输出（检索无相关实现）。
- pi 的 `TuiMainScreen`/`TuiAltScreen` 明确用 synchronized output 原子刷新（`packages/tui/README.md` 的 Rendering modes / Synchronized Output 章节）。
- 对慢终端/SSH/大段重绘（宽度变化、resize、流式 markdown 重排）会有可见闪烁/撕裂风险。

---

### UI-11【P2】仅 alt-screen，退出不保留最终 transcript；无 main-screen 模式

- `TermContext::use_alternate_screen` 对所有交互式场景都返回 true（`env/mod.rs:154-158`）。
- TUI 退出后 alternate screen 恢复，用户看不到本次会话最终内容（只能 `/export` 或重新 resume）。
- pi 同时提供 `TuiMainScreen`（保留 scrollback）与 `TuiAltScreen`（停止时把完整最终文档打印到主屏幕），可由应用/配置选择；这里固定 alt-screen，缺少终端 scrollback 兼容性与退出回放。

---

### UI-12【P2】无内联图片渲染

- `model.rs:1830-1839` 对 `image`/`file` block 仅生成 `[image: name WxH]`/`[file: name]` 文本占位符；`@image` 虽能提交 attachment，但 TUI 不显示图片。
- pi 有 `Image` 组件支持 Kitty / iTerm2 图形协议、尺寸解析、fallback 文本占位，alt-screen 还处理裁剪/清除（`packages/tui/README.md` Image 章节、`terminal-image.ts`、`components/image.ts`）。
- 即使当前不要求图形协议，至少应有附件卡片/图片元数据/可点击预览之类的 UX；现在是纯文本占位。

---

### UI-13【P2】缺少一些关键提示与视觉状态

- 没有进程/会话标题栏之外的路径/分支/模型/模式视觉分组（footer 全堆一行）。
- 没有“工具执行中”的进度/待确认数量/队列深度可视化（只有 `N queued` 一行预览；没有编辑/删除排队项的交互入口，只有 `/queue` 命令）。
- 没有“session 已离线/重连中/重试中”状态（模型事件里可能有 retry notice，见 `model.rs:1155`，但只有 timeline 文本，没有状态栏/活动行提示）。
- 没有命令补全/选择器的分组标题、图标/缩进层级、禁用原因的一致展示。
- 没有 key hint 标签（如 pi `keyHint()`）与帮助/操作提示的统一风格。
- `header`/`footer`/`activity`/`input` 的视觉层级：规则线、背景色、粗体/ dim 使用较随意，缺少统一的 spacing/padding 规范。

---

## 5. 与 pi 的对照索引（后续设计参考）

| 主题 | pi 参考文件 | 可直接借鉴的要点 |
| --- | --- | --- |
| 多行编辑器布局/光标 | `packages/tui/src/components/editor.ts` | `wordWrapLine`、`VisualLayout`、`preferredVisualCol`、`scrollOffset`、假光标 + `CURSOR_MARKER`、鼠标点击定位 |
| 单行输入 | `packages/tui/src/components/input.ts` | 横向滚动、grapheme 移动/删除、词导航、Ctrl+W/K/U |
| 自动补全 | `packages/tui/src/autocomplete.ts`、`editor.ts` | slash/文件/`@` 补全、页面导航、加载状态 |
| 键位体系 | `packages/tui/src/keybindings.ts`、`packages/coding-agent/src/core/keybindings.ts` | 键位注册表、用户覆盖、冲突检查、应用层/编辑器层分层 |
| alt-screen 视口 | `packages/tui/src/tui-alt-screen.ts`、`scroll-view.ts`、`wheel-scroll.ts` | 布局根、独立 ScrollView、滚轮命中、滚动条、拖拽/悬停、复制选择、OSC 52、搜索、OSC 133 |
| 选择列表 | `packages/tui/src/components/select-list.ts` | 两列宽度约束、截断、滚动信息、鼠标 press/click、PageUp/PageDown |
| 覆盖层 | `packages/tui/README.md` Overlays、`tui.ts` | 尺寸/锚点/边距/可见性、focus 栈、hide/show/keep |
| markdown/代码/diff | `packages/tui/src/components/markdown.ts`、`coding-agent/.../components/diff.ts`、`tool-execution.ts` | 代码高亮钩子、词级 diff、行号、工具专用 renderCall/renderResult、背景状态 |
| 状态/页脚 | `coding-agent/.../components/footer.ts`、`status-indicator.ts` | 左右对齐 footer、context 阈值色、git branch、working/retry/compaction 状态嵌入上边框 |
| 助手消息/思考块 | `coding-agent/.../components/assistant-message.ts` | 隐藏 thinking 标签、逐块展开、Spacer 节奏、OSC 133 语义区块 |
| 图片/终端能力 | `packages/tui/src/components/image.ts`、`terminal-image.ts`、`tui.ts` | Kitty/iTerm2 图片、fallback、同步输出、焦点/IME 标记 |
| 编辑器 app 键位 | `coding-agent/.../components/custom-editor.ts` | 外部编辑器、follow-up、剪贴板粘贴图片、app action 与 editor 分离 |

---

## 6. 建议的后续实施优先级（本轮不执行）

1. **P0-1 输入布局统一**：实现唯一的输入折行/布局函数，修复 `caret_position`、`measure_input_rows`（IN-01），并加入多行折行滚动跟随（IN-02）与覆盖层光标/焦点治理（IN-03）。
2. **P0-2 粘贴与覆盖层路由**：统一模态判断/粘贴目标，修复 IN-08；同时消除 OV-02 信息面板 wrap/scroll 不一致。
3. **P1-1 编辑器基础能力**：视觉行 Up/Down、grapheme 移动/删除、词编辑、Shift+Enter、撤销/重做、Ctrl+G 外部编辑器（IN-04/05/06/07/10）。
4. **P1-2 鼠标/滚动/覆盖层统一**：指针命中目标、覆盖层可滚动、滚轮目标、点击选择/复制、统一 overlay 容器与尺寸（IX-01/02/03、OV-01/03/04/05/06/07/08）。
5. **P1-3 宽度/截断/视觉规范**：统一 truncate/wrap 工具、CJK 安全截断、footer 左右布局与阈值色、帮助/状态行改造（UI-01/02/03/04、IX-07）。
6. **P2 能力补齐**：搜索/OSC133、滚动条、主题系统、synchronized output、内联图片、main-screen 选项、工具专用渲染与词级 diff、Markdown 代码高亮、终端 attach 完整键鼠转发。

---

## 7. 备注

- 本轮仅记录问题，未修改 `crates/fr-tui` 代码或测试。
- 部分条目属于“与 pi 的能力差距”而非功能缺陷（如主题、图片、外部编辑器、main-screen），后续应结合 PRD 19.1 范围红线决定是否纳入，不可直接照搬。
- 光标错位（IN-01）与信息面板 wrap/scroll（OV-02）、粘贴路由（IN-08）属于可直接复现的确定性缺陷，建议最先处理。
