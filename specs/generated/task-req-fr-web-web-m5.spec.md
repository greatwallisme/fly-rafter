spec: task
name: "Web 入口（M5）"
tags: [requirements, generated-draft, web, entry]
satisfies: [REQ-FR-WEB]
---

## Intent

Web 是最后一个入口（M5，能力清单级）。PRD 明确：动工前另出详案附录并评审；详案附录 v3（doc/appendix-web-v3.md）已于 2026-11-22 经用户评审通过并定稿为 M5 实现真源（B 案分层装配、dsh web roster 全量移植、前端组件真源=静态样本页、`fr --profile web` 命令形态）。

## Decisions

- Generated draft from KLL requirement artifact; human review must confirm boundaries and test selectors before implementation.
- MUST 提供本地 HTTP 服务器，默认监听 `127.0.0.1:3080`。
- 能力清单 MUST 覆盖（对齐 dsh web profile 用户可见面，实现细节以附录 v3 为准）：会话列表与续用；对话时间线（流式 markdown、工具卡、reasoning）；附件上传/拖拽/粘贴（图片草稿预览）；审批与 ask_user_question 界面；斜杠命令；plan mode 与 goal 面板；会话 fork；设置；web roster 全量（terminal/job/workspace/files/schedule/subagents/directory-picker/message-feedback/session-feedback/session-reference/office-to-pdf/plugin-manager）。
- M5 动工前 MUST 另出详案附录（技术栈与实现细节）并经评审，本需求不约束实现细节。

## Boundaries

### Allowed Changes
- src/**
- tests/**

### Forbidden
- Do not weaken or remove the source requirement clauses.
- Do not mark this generated draft complete until each `Test:` selector names a real test.
- 任何领域 crate 不得依赖入口 crate（fr-headless/fr-tui/fr-acp/fr-sdk）
- 不得修改本合约 satisfies 指向的 knowledge/requirements 条款来让验证通过
- 不得引入 PRD 19.1 排除清单条目

## Completion Criteria

Scenario: 服务器监听默认地址
  Test: pending_req_fr_web_requirement
  假设 以默认配置启动 web 入口
  当 服务就绪时
  那么 监听 127.0.0.1:3080 且会话列表可访问

## Questions

- Source trace: doc/prd.md#18.5: Web 能力清单级规格；详案附录先行评审后再动工, doc/appendix-web-v3.md: 详案附录 v3（2026-11-22 用户评审通过定稿；六项裁决 + 两项补充裁决全 roster 样本面/docs 先提）, confidence: high（附录 v3 已定稿，端点/事件/装配/验收全部源码锚定）
- Replace pending test selectors with real test names before lifecycle verification.
