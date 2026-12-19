---
kind: requirement
id: REQ-FR-WEB-ASSEMBLY
title: "Web 入口装配与 CLI（M5 W0 切片模型）"
status: proposed
liveness: auto
tags: [web, entry, assembly]
---

## Problem

Web 入口的装配骨架与 CLI 形状（附录 v3 §9 与 §12 W0）：12 crate 分层、`fr-web` ↔ `fr-web-connection` 的惰性挂接（无 descriptor 静态 inject 环）、每 crate 独立 kebab-case 配置面、`web` profile bundle 恒在层 1，以及 `fr --profile web` 的旗标面与 URL 广告语义。本需求是 M5 能力需求 `REQ-FR-WEB` 的装配切片——拆出为独立需求，使每个任务合同恰好对应一个就绪工作单元（agent-spec 的 `requirement-multiple-specs` 规则），装配切片合同为 `task-req-fr-web-w0-assembly.spec.md`。

## Requirements

- [REQ-FR-WEB-ASSEMBLY-1] 装配与 CLI MUST（附录 §9，B 案）：12 crate 分层（`fr-web` 入口 cdylib provide webServer/webApp；`fr-web-connection` provide connection、descriptor 静态 inject 为 credentials 与 builtin-tools 两条边（后者注册 FR_WEB_URL shell-env contributor）；`fr-web-gateway` provide typertGateway inject webServer/connection/remoteAccess；`fr-web-api` provide webApi marker inject connection/typertGateway+领域服务；`fr-remote-access`/`fr-settings`/`fr-workspace`/`fr-schedule`/`fr-agent-preset`/`fr-feedback`/`fr-office-to-pdf`/`fr-plugin-inventory` 为领域服务 cdylib）；`fr-web` 与 `fr-web-connection` 互消费用激活期 `ctx.inject` 惰性挂接（descriptor 无静态 inject 环，W0 装配探点钉死）；配置面按 crate 分开 kebab-case（fr-web：host/port/tls/compression/compression-level/compression-threshold-bytes/open-browser/print-url/public-url/surface-context；fr-web-connection：trusted-hosts/cookie-max-age-days/max-request-body-bytes/recovery 四键；fr-web-gateway：websocket-heartbeat-interval-ms/stream-inbox-bytes；fr-web-api：export-compression-level/upload-max-bytes）；web profile bundle 层 1 恒在、用户 patch 照常叠加；CLI 旗标 `--host <具体 IPv4/IPv6>`/`--port <0=OS 分配>`/`--tls-cert <file>`+`--tls-key <file>`（成对、只给一个=用法错误）/`--public-url <url>`/`--trusted-host <authority...>`（变参可重复）/`--no-open`；**没有 `fr web` 子命令、没有 `--no-print-url`**；`--public-url` 只管广告不给信任（ASCII 空白/控制字符拒、绝对 http(s)、query/fragment 拒、userinfo 拒、空 authority 拒、pathname 尾斜杠归一）；非 loopback 暴露警告只按 listener 协议判（明文 HTTP 非 loopback 即警告）；URL 行=Loader settle 后打印 `fr web: <authenticatedUrl>`；`FR_WEB_URL` bash 运行时变量；SSH 启动打印 URL 但抑制开浏览器。

## Scenarios

Rule: REQ-FR-WEB-ASSEMBLY-1 — 装配与 CLI

场景: W0 装配探点（无静态环）
  假设 web profile 真实装载（12 crate 工件 + 既有域行）
  当 装配完成时
  那么 webAssembly 探点 `require` webServer 与 connection 两面均返回 Ok；fr-web descriptor 的静态 inject 集合为空、fr-web-connection 恰为 `[credentials, builtin-tools]`；依赖方向测试 exit=0

场景: CLI 形状
  假设 `fr --profile web --help`、`fr web --help`、`--tls-cert` 单给、`--host 0.0.0.0`、`--public-url` 带 query、无 `--no-print-url`
  当 解析时
  那么 `--help` 打印旗标面不绑端口；`fr web` 不存在（profile 简写同样不展开 web 入口语义）；单给 tls 一件=用法错误；通配 host 两层拒；public-url query 拒；`--no-print-url` 不存在（print-url 只走配置）

场景: URL 行与广告面
  假设 默认启动、`--public-url https://app.example/ --trusted-host app.example`、明文 HTTP 绑非 loopback、SSH 会话启动
  当 Loader settle 后
  那么 stderr 首行命中 `fr web: <url>?token=`；`--public-url` 未同时 `--trusted-host` 时 trust fence 对非 loopback Host 返回 403；明文绑非 loopback 时 stderr 出现暴露警告一行；SSH 会话下打开浏览器的系统调用未发生；`FR_WEB_URL` 环境变量在子 shell 中等于该 URL

## Dependencies

- REQ-FR-CONFIG
- REQ-FR-CREDENTIALS

## Source Trace

- doc/appendix-web-v3.md §9（装配与 CLI）、§12 W0、§15 剩余问题 1（crate 命名/边界）
- doc/prd.md#18.5（Web 能力清单级规格）、PRD 4.4（web 缝入合同真源）
- 拆出于 REQ-FR-WEB（2026-11-23 用户裁定：逐切片需求模型）
- confidence: high（附录 v3 定稿；W0 切片已在 commit aaeba15 交付）
