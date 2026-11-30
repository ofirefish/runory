# Runory Roadmap

## Strategy

### Authorized increment — SSH local TCP tunnels

See `docs/SSH_TUNNELS.md`: independent tunnel management, saved loopback-only rules,
explicit start/stop on verified ServerSessions, TCP reachability checks and server
shortcuts. Reverse forwarding, SOCKS, jump hosts, public sharing and automatic
reconnection are outside this increment; existing SSH and Agent boundaries remain.

### Authorized increment — single-hop SSH jump hosts

See `docs/SSH_JUMP_HOSTS.md`: a target profile may reference one direct profile as
its jump host. Rust authenticates A, opens SSH `direct-tcpip` to B, verifies and
authenticates B independently, then exposes only B's normal ServerSession. Nested
jump routes, proxy chains, automatic fallback and background jump tunnels remain
outside this increment.

Runory 以稳定基础设施底座（SSH / Jump / Bastion / SFTP / Vault / Host Verification）为根基，演进为 **AI-native Infrastructure Workspace**。

```text
Stable Remote Core (Direct / Jump / Bastion / SFTP / Vault)
  ↓
Unified SessionTransport + 5 Universal Execution Primitives
  ↓
Shell AST Risk Engine + Policy / CloudPolicy + Field-Level Redaction
  ↓
Agent V3 Autonomous-Read & Controlled-Write Engine (Streaming + Native Tools)
  ↓
Ordered Remediation Plan / Diff / Verification / Rollback
  ↓
Skills (Playbooks) + MCP + Fleet V3 Multi-Server DAG
```

不允许削弱稳定 SSH Core、Credential Isolation 与 Host Verification，也不允许在无审批/无验证的情况下开放 Unattended Destructive Repair。

## Phase 0 — Foundation

交付：

- Tauri 2
- React + TypeScript + Vite
- Tailwind + shadcn/ui
- Rust + Tokio
- russh Spike
- xterm.js Spike
- Tauri Channel Streaming Spike
- i18n Foundation
- Design Tokens

### Five-platform SSH Spike

验证：

```text
Windows
macOS
Linux
Android
iOS
```

测试：
- handshake
- password auth
- PTY
- echo
- disconnect

之后锁定：
- Rust Toolchain
- russh Version
- Crypto Backend

## Phase 1 — SSH Core / v0.1

Status：Implemented

Profiles：
- CRUD
- Search
- Local Persistence

Groups：
- Create
- Rename
- Delete
- Collapse
- Reorder
- Move Host
- Ungrouped

Security：
- Credential Vault
- Private Key
- Passphrase
- Host Verification
- Changed-key Blocking

Terminal：
- PTY
- UTF-8
- ANSI
- Resize
- Search
- Copy/Paste
- Tabs
- Reconnect

UX：
- zh-CN / en-US
- Dark / Light / System
- Desktop Layout

Release：
- Windows
- macOS
- Linux validation

## Phase 2 — SFTP / Files

Status：Implemented

交付：
- russh-sftp
- Files Tab
- Directory Navigation
- Upload
- Download
- Rename
- Delete
- mkdir
- Refresh
- Transfer Queue
- Progress
- Cancel / Retry

Architecture：

```text
ServerSession
├── Terminal
└── SFTP
```

## Phase 3 — Server Dashboard

Status：Implemented

交付：
- CPU
- Memory
- Disk
- Uptime
- Network
- Process List
- Service Health

通过 SSH Exec Channel，无 Agent 优先。

## Phase 4 — Server Operations

Status：Implemented

交付：
- Docker
- Docker Logs
- Start/Stop/Restart
- PM2
- Nginx
- Config Test
- Reload
- Logs Browser

全部走 Typed Domain Service。

## Phase 5 — Deployment

Status：Implemented

交付：
- Git Setup
- Pull / Build / Restart
- Environment Config
- SSL Assistance
- Deployment History
- Basic Backup
- Basic Cron

## Phase 6 — Mobile Product

Status：Implemented（Android 工程可在 Windows/Android SDK 环境生成与验证；iOS 最终签名归档必须在 macOS + Xcode 完成）

从 Spike 进入 Production：

- iOS UX
- Android UX
- Mobile Terminal Extra Keys
- Vault Key Import
- Biometric Unlock
- Mobile SFTP File Picker
- App Store Packaging

## Phase 9 — Optional Cloud

Status：Two-stage Production Promotion Gate Implemented（邮箱认证、Organization/RLS、Rust 端到端加密同步、tombstone、逐项冲突、成员角色、站内邀请、Access Policy、Audit 游标分页、Rust Typed Operation 强制、全设备持久绑定、新建/同步 Profile 自动纳管、短期令牌自动刷新、Ed25519 v2 签名离线策略、双 keyId 重叠轮换、真实 JWT/RLS/Edge 本地 E2E、五套双语 Auth 邮件模板、SMTP 配置验证工具、Postgres 17 Migration 重放、每日有界 Audit Retention Cron、63 项 pgTAP、Lint/Advisor 本地门禁、只读远端验证器、无秘密 schema v2 JSON 证据、完整应用源码 SHA-256、部署前候选批准与部署后 Production 复核；等待 Staging/Production 凭据执行）

Future opt-in Credential / Private Key E2EE Sync 的分阶段设计见 `docs/CLOUD_SYNC_SECURITY_ARCHITECTURE.md`。它不改变当前 Phase 9 状态，也不得在 device trust、recovery、migration 与外部安全审查门禁完成前上传凭据。

已交付：
- Encrypted Profile/Group Sync + Tombstone
- Team Inventory + In-app Invitation
- Access Policy / Audit Schema
- Organization + RLS

后续生产化：
- 在 Staging/Production 应用 Custom SMTP，并完成五类 Auth 邮件实际投递验证
- 远端 Migration / RLS / Advisor 验证
- 在 Staging/Production 配置策略签名 Secret 与编译期公钥，验证在线签发、五分钟离线窗口和密钥轮换发布流程
- 在远端 Staging/Production 核对 Audit Cron 首次运行与 Job History

Local-only 模式仍应保留。

## Legacy Agent Phases (Phase 7 / 8 / 10A–10K / Runtime V2 — Superseded)

> **Historical note**: 历史 Phase 7（本地规则 AI Terminal）、Phase 8（有限 AI Plan）、Phase 10A–10K（静态 Operations Pack、V1 Doctor、只读 MCP 雏形）及 Runtime V2（单条 PTY 命令逐条审批）已由 **Agent V3** 统一取代。除底层可复用的纯领域原语（SFTP 补丁、Policy/Audit 模型、Skill/MCP 凭据隔离、Model Profile Vault）外，其余多轨旧路径与静态 Pack 在 Agent V3 里程碑实施过程中将被彻底清理退役。

## Agent V3 Architecture Track (Current Top Priority)

唯一权威规范见 `AGENT_ARCHITECTURE.md`。Agent V3 彻底解决多轨割裂、PTY 脆弱性、审批疲劳、堡垒机/移动端不可用、Fleet 死锁与安全分类漏洞，构建泛化的“只读自治 + 变更受控”服务器运维 Agent。

```text
V3-M0  Architecture & Documentation Baseline (Completed)
V3-M1  Unified SessionTransport + 5 Primitives + Shell AST Risk + Redaction & Policy Gate (Completed)
V3-M2  ModelGateway V3 (Streaming + Native Tool Calling + Local/Reasoning) + Context/Artifact + Async Lifecycle (Completed)
V3-M3  Ordered Remediation Plan / ChangeSet (Diff / Precondition / Backup / Rollback) + privilege.elevate + verify.wait (Completed)
V3-M4  Cross-Platform Agent UX (Desktop + Mobile + Focus Workspace + Leak-Free Streaming + Workspace Hooks) (Completed)
V3-M5  Skills Playbooks + MCP (stdio + HTTP) + Fleet V3 Multi-Server DAG + Qualification Suite (Completed)
```

### V3-M0 — Architecture & Documentation Baseline

Status：Completed

- 建立唯一权威规范 `AGENT_ARCHITECTURE.md`
- 统一更新 `AGENTS.md`、`SECURITY.md`、`ARCHITECTURE.md`、`ROADMAP.md` 与 `README.md`
- 归档旧版冲突文档（`AGENT_RUNTIME_V2.md`、`AGENTIC.md`、`MULTI_SERVER_ORCHESTRATION.md` 等）
- 冻结旧多轨 Agent 与静态 Pack 的一切新功能扩张

### V3-M1 — Execution, Transport & Security Core

- 抽象统一 `SessionTransport`（覆盖 Direct SSH、JumpHost 与 Bastion，显式声明通道能力）
- 实现 `exec.run`（独立 SSH `ExecChannel`、真实 `exit_code`、分离 `stdout/stderr`、真中断取消与断连快速失败；受限传输走一次性随机 sentinel 降级）与 `fs.read` / `fs.patch` / `fs.write`
- 实现真实 POSIX Shell AST Fail-Closed 四级风险分类引擎（`L0–L3`），彻底消灭字符串猜词与默认放行
- 实现语义字段级脱敏引擎（覆盖 PEM/云 Token/JWT/DB URI/`/etc/shadow`，零 JSON 损坏、零误杀正当排障命令）
- 接入真实 `AgentPolicyService`（基于 `ServerProfile.environment`/`group_id`）与 `CloudPolicyService(AiExecute)`
- 落地易失会话自动清理机制与独立 content-free 合规审计仓库（含查询/导出/一键清空 IPC）
- 彻底清理旧 V1/V2/静态 Pack 死路径与 `docker.restart` 持久化启动崩溃等遗留隐患

### V3-M2 — Reasoning, Streaming, Context & Async Lifecycle

- 升级 `ModelGateway V3`：原生 Tool Calling、全链路 SSE 流式、动态 `max_tokens`（4K–8K+）、推理模型适配（`o3`/`o4-mini`/DeepSeek/Anthropic）、本地无 Key 模型（Ollama/LM Studio）与可编辑自定义 Base URL、Managed AI 协议对齐
- 接入真正的 `ContextBudget`、`WorkingFacts` 与 `artifact.inspect`（`search`/`read`/`tail`）大输出卸载
- 全面异步化 Controller 生命周期（即时非阻塞 `pause`/`cancel`、人类等待暂停计时、软步数上限 `AwaitingContinue`、智能循环检测、SSH 重连安全 `rebind_session`）

### V3-M3 — Ordered Remediation Plans, Elevation & Verification

- 实现多步有序 `Remediation Plan / ChangeSet`（按依赖序组织 containment / remediation / hardening / verification、Diff 预览、勾选可选步、逐步/整包审批、附反馈打回重规划、精确哈希与前置校验绑定、真实快照/隔离回滚）
- 实现 `privilege.elevate`（`sudo -n` 探测 + Rust 原生瞬态密码 `sudo -S` 零留痕提权）
- 实现 `verify.wait` 延迟防复活与条件健康复验

### V3-M4 — Cross-Platform UX & Workspace Integration

- 重构前端事件订阅（先订阅后回放去重、卸载主动释放零泄漏），切换 Tab/Inspector/折叠不丢状态，按 `sessionId`/`tabId` 精确隔离
- 实现流式进展流、结构化诊断证据卡、有序计划 Diff 审批卡、风险分级视觉区分、快捷键审批、Markdown 表格/高亮/复制、自动滚底、修复中文 IME 与 `@mention` 误拦截
- 补齐 **Mobile（iOS/Android）与 `<=1180px` 窄屏** 完整 Agent 交互及桌面 **Expand Focus Workspace**
- 打通 Terminal / Files / Dashboard / Operations / Deployment 一键“Ask Agent”上下文联动与 Settings（Policy / Audit / Skills / MCP）管理入口

### V3-M5 — Ecosystem, Fleet V3 & Real-Target Qualification

- 将 `SkillRegistry` 正式接入 V3 Prompt（持久化启用态，内置入侵取证/挖矿清除/性能/Web 5xx/容器/磁盘等通用 Playbook）
- 升级 `McpGateway` 支持 `stdio` + Streamable HTTP、保留完整 `inputSchema`、接入统一策略与审批门禁
- 交付 **Fleet V3**：LLM 动态多阶段 DAG 规划、跨机结构化 `WorkingFacts` 共享、统一 Fleet 审批收件箱与子 Run 抽屉、无死锁调度推进与 `Verifying → Succeeded` 闭环
- 在真实 Docker OpenSSH 靶机集群通过 5 类 Golden Scenarios 端到端验收

## Agent V3 Release Gate

Agent V3 仅在全部门禁通过后视为完成：

- [ ] 统一 `SessionTransport` 打通 Direct SSH、JumpHost 与 Bastion
- [ ] `exec.run` 拥有真实 `exit_code`、分离 `stdout/stderr`、无折行超时且 Cancel 可终止远端进程
- [ ] 真实 Shell AST 风险引擎通过全部安全对抗用例（Fail-Closed，无默认放行绕过）
- [ ] `L0` 纯只读探测可自动一路执行；所有 `L2` 变更与 `Unknown` 动作经精确绑定审批与真实验证
- [ ] 配置修改走 `fs.patch` Diff + 前置哈希校验 + 真实一键回滚；`privilege.elevate` 密码零留痕
- [ ] 字段级脱敏捕获 PEM/云 Token/JWT/DB URI 且不误杀 `/etc/passwd`/`Failed password`、不破坏 JSON
- [ ] `AgentPolicyService`（真实 environment/group）与 `CloudPolicyService(AiExecute)` 强制生效
- [ ] 关闭标签页、新建对话或退出/重启应用后，本地零残留对话正文/命令输出/Artifact；content-free 审计完整可导出
- [ ] 原生 Tool Calling + SSE 流式 + `ContextBudget`/`artifact.inspect` + 推理模型与本地无 Key 模型可用
- [ ] Desktop 与 Mobile / `<=1180px` 均完整可用，无 Channel 泄漏与状态丢失
- [ ] Fleet V3 多阶段 DAG、统一审批收件箱与生产串行保护无死锁跑通
- [ ] 真实 Docker OpenSSH 靶机通过模拟入侵溯源堵漏、挖矿清除防复活、Web 故障修复与安全对抗全套端到端验收

## Release Rule

任何里程碑不得通过削弱以下底线换开发速度：

- Credential Isolation & Zero Secret Leakage
- Mandatory Host Verification
- Least-Privilege IPC & Rust Security Authority
- Local-first Operation
- Fail-Closed Shell AST Risk Classification
- Explicit Human Approval for Writes & Unknown Actions
- Real Post-Change Verification & Truthful Rollback
- Ephemeral Conversation Purge & Content-Free Auditability
