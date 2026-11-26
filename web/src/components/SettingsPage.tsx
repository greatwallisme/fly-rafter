/** The settings page shell (W5-e-0c; the sample `pmPage`/`pageHead`/`pmCards`
 * DOM transcribed value-for-value from `doc/appendix-web-sample/index.html`
 * and `modals.css`).
 *
 * The three leading cards are the sample's static rows (appearance, model,
 * approval policy); they describe the surfaces the settings namespace owns
 * and carry no fabricated values. The `children` seat is where the plugin
 * inventory card mounts (the sample renders it as the fourth `pmCardRow`).
 */

import type { JSX, ReactNode } from 'react'

/** One static heading row of the settings page. */
interface SettingsCard {
  readonly title: string
  readonly description: string
  readonly glyph: ReactNode
}

/** The sample's three leading cards (title/description verbatim). */
const CARDS: readonly SettingsCard[] = [
  {
    title: '外观',
    description: '主题（浅色 / 深色）、正文字号、代码字号、字体族',
    glyph: (
      <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><circle cx="10" cy="10" r="3" /><path d="M10 2v2.4M10 15.6V18M2 10h2.4M15.6 10H18M4.3 4.3l1.7 1.7M14 14l1.7 1.7M15.7 4.3 14 6M6 14l-1.7 1.7" strokeLinecap="round" /></svg>
    ),
  },
  {
    title: '模型',
    description: '提供方与模型的默认选择、超时与重试策略',
    glyph: (
      <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><rect x="2.5" y="4" width="15" height="12" rx="2.5" /><path d="M6 8.5h8M6 11.5h5" strokeLinecap="round" /></svg>
    ),
  },
  {
    title: '审批',
    description: '会话内审批预设（只读 / 接受编辑 / 全部）；拒绝即不可用，绝不静默放行',
    glyph: (
      <svg width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.3" aria-hidden="true"><path d="M10 2.5 3.5 6v8L10 17.5 16.5 14V6L10 2.5Z" strokeLinejoin="round" /><path d="M10 8v4M8 10h4" strokeLinecap="round" /></svg>
    ),
  },
]

/** The settings page's presentation inputs. */
export interface SettingsPageProps {
  /** The plugin inventory card (the sample's fourth row). */
  readonly children?: ReactNode
}

/** The settings page shell. */
export function SettingsPage(props: SettingsPageProps): JSX.Element {
  return (
    <div className="pmPage" id="viewSettings">
      <div className="pageHead">
        <div className="pageHeading">
          <h1 className="pageTitle">设置</h1>
          <p className="pageIntro">外观、模型与审批行为在此配置</p>
        </div>
      </div>
      <div className="pmCards">
        {CARDS.map((card) => (
          <div className="card pmCardRow" key={card.title}>
            <div className="cardIcon">{card.glyph}</div>
            <div className="cardMain">
              <div className="titleRow"><span className="cardTitle">{card.title}</span></div>
              <div className="cardDesc">{card.description}</div>
            </div>
          </div>
        ))}
        {props.children}
      </div>
    </div>
  )
}
