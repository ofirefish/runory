# Runory Architecture

> **Current-state note**: 本文定义 Runory 稳定基础设施底座（SSH / Jump / Bastion / SFTP / Operations / Deployment / Tunnels / Mobile / Optional Cloud）与下一代统一 **Agent V3** 架构（详见 `AGENT_ARCHITECTURE.md`）。历史 Phase 7/8 本地 AI、Phase 10 静态 Operations Pack / V1 Doctor 与 Runtime V2 PTY 单命令路径已废弃，将在 Agent V3 实施过程中统一退役清理。

## 1. 架构目标

Runory 的核心规则：

> **React 是跨平台交互层，Rust 是跨平台基础设施引擎。**

架构必须支持：

- Secure Credential Boundary
- High-throughput Terminal Streaming
- 明确的 SSH Session Lifecycle
- Desktop + Mobile Core 复用
- SFTP / Server Ops 后续扩展
- 可测试 Domain Layer
- 最少的 Platform-specific Business Logic

## 2. 总体结构

```text
┌──────────────────────────────────────────────┐
│                  React UI                    │
│ Profiles Groups Sessions Terminal Settings  │
│                       │                      │
│                    xterm.js                  │
└───────────────────────┬──────────────────────┘
                        │
                Commands / Channels
                        │
┌───────────────────────▼──────────────────────┐
│                  Rust Core                   │
│ ProfileService       GroupService            │
│ CredentialService    KnownHostService        │
│ ServerSessionManager SSHService              │
└───────────────────────┬──────────────────────┘
                        │
                       russh
                        │
                        ▼
                   SSH Server
```

## 3. Trust Boundary

### React/WebView

按 Lower-trust Presentation Boundary 对待。

允许知道：
- Sanitized Profile
- Group
- Session ID
- Session Status
- Error Code
- Terminal Output
- 用户正在输入的 Transient Credential

不得拥有：
- Persisted Password
- Private Key Content
- Vault Internals
- Master Secret
- russh Handle
- Arbitrary FS
- Native Process Execution

### Rust

Trusted Native Boundary。

负责：
- SSH Transport
- Credential
- Key Reading
- Host Verification
- Session Lifecycle
- Persistence
- Capability-sensitive Operations

当前 React 还包含 Files、Dashboard、Operations、Deployment、Mobile、AI Terminal、有限 AI Plan 与 Cloud Settings；它们仍然只是 Interaction Layer。

## 4. Frontend Modules

```text
src/
├── app/
├── components/
│   ├── layout/
│   ├── ui/
│   └── common/
├── features/
│   ├── profiles/
│   ├── groups/
│   ├── sessions/
│   ├── terminal/
│   ├── files/
│   ├── dashboard/
│   ├── operations/
│   ├── deployment/
│   ├── mobile/
│   ├── ai/
│   ├── ai-agent/
│   └── settings/
├── hooks/
├── i18n/
├── lib/
│   ├── tauri/
│   ├── terminal/
│   └── supabase/
├── stores/
└── types/
```

`profiles`：
- Form
- Host Item
- Host Menu

`groups`：
- Group Tree
- CRUD Dialog
- Drag/Drop

`sessions`：
- Tabs
- Status
- Reconnect / Disconnect

`terminal`：
- xterm lifecycle
- fit/search addons
- input bridge
- stream binding

## 5. Rust Modules

```text
src-tauri/src/
├── commands/
├── agentic/
├── ai/
├── cloud/
├── credentials/
├── dashboard/
├── deployment/
├── domain/
├── groups/
├── known_hosts/
├── mcp/
├── operations/
├── profiles/
├── settings/
├── skills/
├── ssh/
├── storage/
├── tools/
├── transfers/
└── lib.rs
```

### Domain
只定义数据结构、状态和 AppError。

### Commands
保持 Thin Adapter：
1. deserialize/validate
2. call service
3. typed response/error

### Services
放 Business Logic。

### Repositories
隔离 Storage。

## 6. Domain

```text
HostGroup
ServerProfile
ServerSession
TerminalChannel
```

必须保持概念独立。

## 7. ServerSession

ServerSession 表示已认证 SSH Transport，而不是一个 Tab。

```text
ServerSession
├── TerminalChannel
├── TerminalChannel (future multi shell)
├── SFTPChannel
├── ExecChannel
└── TunnelChannel
```

Phase 1 可以一个 Session 一个 Terminal，但代码模型不得写死。

## 8. ServerSessionManager

概念：

```rust
ServerSessionManager {
    sessions: Arc<RwLock<HashMap<SessionId, SessionHandle>>>
}
```

SessionHandle：
- profile_id
- status
- russh handle
- terminal task/channel
- cancellation
- last_activity

任何 russh Object 不跨 IPC。

## 9. Session State Machine

```text
Idle
 ↓
Connecting
 ↓
VerifyingHost
 ↓
Authenticating
 ↓
OpeningShell
 ↓
Connected
 ├──→ Disconnected
 └──→ Error
```

所有 Transition 明确。

## 10. Connection Flow

```text
React
 ↓ ssh_connect(profileId)
Command
 ↓
ProfileService
 ↓
CredentialService
 ↓
SSHService
 ↓
russh handshake
 ↓
KnownHostService
 ↓
authentication
 ↓
PTY
 ↓
shell
 ↓
ServerSessionManager
 ↓
Tauri Channel
 ↓
xterm.js
```

## 11. IPC

### Command

用于 Request/Response：

```text
profile_list
profile_get
profile_create
profile_update
profile_delete

group_list
group_create
group_update
group_delete
group_reorder

ssh_test
ssh_connect
ssh_disconnect
ssh_reconnect
ssh_resize

known_host_remove
settings_get
settings_update
vault_unlock
vault_lock
```

### Channel

Terminal Output 必须用 Channel。

### Status

低频 Session State 可以用 Event 或单独的 Status Channel。

## 12. Terminal Output

```text
Remote Server
 ↓
russh Channel
 ↓
Rust Async Read
 ↓
Tauri Channel
 ↓
xterm.write()
```

Terminal Output 不得经过 React Global State。

## 13. Terminal Input

```text
Keyboard
 ↓
xterm.onData()
 ↓
small buffer
 ↓
ssh_write
 ↓
Rust
 ↓
russh channel
```

## 14. Resize

```text
ResizeObserver
 ↓
FitAddon.fit()
 ↓
cols/rows
 ↓
ssh_resize
 ↓
SSH window-change
```

## 15. Credential Architecture

```text
SSHService
   │
CredentialService
   ├── PlatformKeyStore (system-owned Vault unlock secret)
   └── CredentialVault trait
       ├── Desktop: StrongholdCredentialVault
       └── Mobile: PortableCredentialVault
```

SSHService 不知道 Secret 实际存储方式。

## 16. Key Source

```rust
enum KeySource {
    File { path: String },
    Vault { key_id: Uuid },
}
```

Desktop Phase 1：File  
Mobile Phase 6：Vault

## 17. Host Verification

KnownHostService：
- Fingerprint
- Lookup
- Persist Trust
- Detect Changed Key

禁止 Global Accept All。

## 18. Storage

Phase 1：

```text
JSON Repository
+
Atomic Write
```

文件：

```text
profiles.json
groups.json
known-hosts.json
settings.json
```

未来切 SQLite，只替换 Repository。

## 19. Atomic Write

```text
serialize
 ↓
write .tmp
 ↓
flush
 ↓
fsync
 ↓
rename
```

## 20. Capabilities

Frontend 不授予 Broad：
- shell
- process
- FS
- HTTP

Private Key File Picker 使用窄权限 Native Dialog；内容由 Rust 读取。

## 21. Cross-platform

Shared：
- React feature logic
- Rust domain
- SSH core
- repository contracts
- host verification
- error model
- i18n
- design token

Platform-aware：
- key import
- biometric unlock
- native picker
- mobile terminal toolbar
- window/package behavior

## 22. Mobile

```text
iOS / Android WebView
 ↓
React
 ↓
Tauri Bridge
 ↓
Rust Core
 ↓
russh
```

核心产品路径不允许依赖 Node.js。

## 23. Dependency Policy

新增 Rust dependency 前：
- maintenance
- license
- Rust version
- desktop compile
- mobile compile
- native dependency footprint

新增 frontend dependency：
- WebView compatibility
- no Node-only API
- avoid redundant framework

## 24. SFTP / Files（Implemented）

Phase 2 已在共享 `ServerSession` 上实现：

```text
ServerSession
├── Terminal
└── SFTP
```

尽量复用同一 SSH Transport/Auth。

## 25. Operations / Deployment（Implemented）

Phase 3–5 实际实现保持：

```text
ServerSession (authenticated SSH transport)
├── TerminalChannel
├── SftpChannel
└── ExecChannel (one isolated channel per typed operation)
    ├── DashboardService
    ├── OperationsService
    └── DeploymentService
```

`ExecChannel` 只接受 Rust Core 构造的 `RemoteCommand`。IPC 不接受 raw command、shell fragment 或任意路径读写请求。固定脚本通过 `sh -c` 执行，动态值只作为经过 POSIX quoting 的位置参数传递。

Phase 5 的部署历史继续通过 Repository + Atomic JSON Write 持久化；环境变量值只作为 transient stdin 发送，不进入历史记录。

## 25.1 Mobile Product

Phase 6 继续复用同一 Rust Core，不建立 JavaScript SSH 或移动端旁路：

```text
iOS / Android React Interaction Layer
 ├── Adaptive Navigation / Safe Area
 ├── Terminal Extra Keys
 ├── Privacy Overlay + Native Biometric Prompt
 └── Native File Picker Intent
              ↓ typed IPC
Rust Core
 ├── CredentialService
 │    ├── Desktop PlatformKeyStore: Credential Manager / Keychain / Secret Service
 │    └── CredentialVault
 │         ├── Desktop: StrongholdCredentialVault
 │         ├── Mobile: PortableCredentialVault (Argon2id + AES-256-GCM)
 │         └── private-key:{key_id}
 ├── LocalFileGrantService (single-use upload/download grants)
 └── ServerSessionManager
      ├── TerminalChannel
      ├── SftpChannel
      └── ExecChannel
```

移动私钥导入由 Rust 打开系统文件选择器、读取和校验最多 1 MiB 的私钥，再直接写入移动端加密 CredentialVault。React 只接收不透明 `key_id` 和显示名称。移动端仓库使用 Argon2id 派生密钥和 AES-256-GCM 认证加密，避免 Android/iOS 交叉构建依赖原生 libsodium；Desktop 继续使用 Stronghold。Desktop 的不透明 Vault 解锁 Secret 由 Rust 写入当前 OS 用户的 Credential Manager、Keychain 或 Secret Service；旧 Vault 首次成功解锁后迁移，以后可在启动时自动解锁。Rust 会先执行只读运行时探测，因为编译进应用的系统存储后端在某些登录会话中仍可能不可用；此时 UI 回退到本次会话密码解锁。Android/iOS 仍保留主密码回退，直到移动 PlatformKeyStore 门禁完成；生物识别不向 React 返回 Vault Master Secret。

## 26. Unified Session Transport & Agent V3

Agent V3（唯一权威规范见 `AGENT_ARCHITECTURE.md`）取代历史多轨 AI 实现（旧 Phase 7/8 AI、Phase 10 静态 Pack / V1 Doctor、Runtime V2 PTY 循环），以单一 Rust 编排内核承接全部单机与多机服务器运维需求。

### 26.1 Unified `SessionTransport`

为消除直连 SSH、跳板机与堡垒机（JumpServer / Teleport / Boundary）的能力割裂，所有 Agent 原语与远程操作统一通过 `SessionTransport` 抽象工作：

```text
SessionTransport (Direct SSH | Single-Hop Jump Host | Bastion)
├── TerminalChannel (interactive xterm PTY — raw bytes never persisted)
├── ExecChannel     (isolated non-interactive command execution with real exit_code)
├── SftpChannel     (structured file read/patch/write with snapshots)
└── TransportCapabilities (supports_exec_channel / supports_sftp / pty_fallback / max_concurrent_exec)
```

### 26.2 Optional Cloud Foundation

Phase 9 使用 Supabase Auth 邮箱登录与 Postgres RLS，但 Local-only 始终是默认可用路径：

跨设备 Credential / Private Key 同步与设备密钥信封仍不是当前基线；其兼容演进提案见 `docs/CLOUD_SYNC_SECURITY_ARCHITECTURE.md`。在该文档的迁移与安全门禁完成前，本节下述“凭据永不上传”规则继续强制生效。

```text
React Auth UI → supabase-js (publishable key only)
                         ↓ JWT
Supabase Data API → GRANT + RLS → Organization-scoped opaque sync objects
```

生产 Auth 邮件由部署工具通过固定 Supabase Management API Auth Configuration endpoint 配置。五套双语 HTML 模板在仓库内接受静态校验，本地 Supabase 使用同一模板与 Inbucket；Hosted Project 的 SMTP Host/User/Password 和 Management Access Token 只从部署环境读取，不进入 Vite、React、Rust Core 或版本库。配置写入后必须重新读取并核对所有非秘密字段与模板。

WebView 不持久化 Supabase Session，`persistSession=false`，避免 Refresh Token 写入 localStorage。Desktop 的 Supabase Session 只通过业务专用 Rust Command 写入当前 OS 用户的系统凭据存储，启动时短暂恢复到 Supabase 内存客户端；退出登录同时清除系统记录。移动端在 Platform Keystore 门禁完成前保持进程内会话。Profile/Group 清单在 Rust 使用 Argon2id 派生的 AES-256-GCM 密钥加密，并将 Organization ID 绑定为 AAD；Supabase 只接收不透明密文。同步格式主动移除 Credential、Private Key、Vault Secret、Terminal Output、`key_source` 与 `last_connected_at`。

每个 Organization 在本机维护只含 UUID 与删除时间的 `cloud-sync-state.json`。只有已同步记录随后在本机消失时才生成 tombstone，因此首次同步和不完整快照不会被误判为删除。v2 加密快照携带 tombstone，同时继续兼容读取 v1。拉取先生成 Rust 内存 Preview；新增与远端较新项自动应用，本地较新、同版本差异、远端删除冲突由用户逐项选择。选择绑定预览时的对象类型、UUID 与本地时间戳，Apply 时在同一写锁内重新校验，避免 TOCTOU 覆盖。数据库写入通过 revision RPC 原子比较，防止多设备静默覆盖。

Team UI 通过受限 RPC 创建、接受和撤销站内邀请。邀请邮箱统一规范化，七天过期；只有 Owner/Admin 可创建和查看成员邮箱，接受者必须使用 Supabase Auth 中已经验证且完全匹配的邮箱。邀请变更写入 Cloud Audit。

Governance UI 允许 Owner/Admin 调整非 Owner 成员角色、移除成员、维护 Access Policy，并使用 `(occurred_at, id)` keyset cursor 分页读取 Audit。成员和策略表对 `authenticated` 撤销直接写权限，所有变化由带业务不变量和 Audit 写入的 RPC 完成。

用户可把本设备持久绑定到所选组织；该绑定覆盖设备上的全部 Profile，新建或云同步进入的 Profile 会立即继承组织治理。Rust 将 Organization ID、全设备作用域标记和用于状态展示/清理的 Profile UUID 快照原子写入 `cloud-policy-bindings.json`；Publishable Key、Access Token 与过期时间只存在内存。Profile 创建、删除和同步 Apply 后会刷新 UUID 快照，但安全判断以全设备作用域为准，不存在异步刷新空窗。应用重启后绑定仍有效但没有凭据：只有剩余有效期内的已验证签名决策可以继续使用，其他动作 fail-closed，直到邮箱用户重新登录。React 监听 Supabase `SIGNED_IN`、`TOKEN_REFRESHED` 和 `SIGNED_OUT`，只负责把新的短期令牌送入 Rust 或锁定内存凭据，不参与策略判断。

Rust 在 Connect、SFTP Read/Write、Operate、Deploy、AI Execute 命令边界取权威决策。未配置签名公钥的开发构建继续调用固定 `evaluate_access_policy` RPC，并在网络不可用时 fail-closed。生产构建固定 Ed25519 验证公钥后改用 `evaluate-access-policy` Edge Function：Function 只转发调用者 JWT，以用户 RLS 身份调用同一 RPC，再用仅存在 Supabase Secret 的私钥签署包含 Organization、Profile、Action、Decision、签发时间和过期时间的决策包。

Rust 在接受在线结果和每次离线复用时都重新验证完整签名、keyId、上下文绑定、最多 300 秒 TTL 与 30 秒未来时钟偏差。生产构建最多固定四个 Ed25519 公钥，v2 决策把 keyId 纳入签名以支持重叠轮换。只把签名决策包原子写入 `cloud-policy-bindings.json`，不缓存裸布尔值、Token 或私钥。网络失败、令牌缺失或重启后仅可在签名包未过期时复用精确的 Organization/Profile/Action 决策；未知 keyId、过期、篡改、错误上下文、超长 TTL、未知版本或没有编译期公钥一律 fail-closed。SSH Transport、TerminalChannel 与 SftpChannel 的结构不变。

`private.prune_audit_records(retention_days)` 提供 30–3650 天的特权保留函数，不向客户端开放。Migration 启用 Supabase Cron 并创建 `runory-audit-retention-daily`：每天 03:17 UTC 清理最多 10,000 条超过 180 天的 Audit，使用 `(occurred_at, id)` 索引与 `FOR UPDATE SKIP LOCKED` 避免无界删除和并发等待。`cron` schema 不授予 Data API 客户端 USAGE。

## 27. Agent V3 Engine

详细规范见 `AGENT_ARCHITECTURE.md`。

```text
React Agent UI (Desktop Panel / Focus Workspace / Mobile Drawer / Workspace Hooks)
  ↕ Narrow Business Commands + Cancellable Event/SSE Channel
Rust Agent V3 Controller (Single-Target & Multi-Server Fleet DAG)
  ├── ModelGateway V3 (Native Tool Calling / SSE Streaming / Reasoning & Local Models)
  ├── Context & WorkingFacts Engine (Real Token Budget / Compaction / Artifact Refs)
  ├── SkillRegistry (Domain Playbooks — Soft Prompt Guidance Only)
  ├── McpGateway (stdio + Streamable HTTP — Full Schema + Unified Policy)
  ├── Shell AST Risk Engine + Local AgentPolicyService + CloudPolicyService(AiExecute)
  ├── Remediation Plan / ChangeSet Engine (Ordered Steps / Diff / Precondition / Rollback)
  ├── Semantic Field-Level Secret Redactor + Ephemeral Session Store (Auto-Purged)
  ├── Content-Free Audit Recorder (Durable)
  └── 5 Universal Execution Primitives
        ├── exec.run (ExecChannel + exact exit_code; guarded sentinel fallback if needed)
        ├── fs.read / fs.patch / fs.write (SFTP Diff / SHA-256 / Backup / Rollback)
        ├── artifact.inspect (search / read / tail over ephemeral large outputs)
        ├── privilege.elevate (sudo -n detection / transient zeroized sudo -S prompt)
        └── verify.wait (delayed anti-respawn & health verification)
               ↓
        SessionTransport (Direct / JumpHost / Bastion)
```

关键架构语义：

- **只读自治 + 变更受控**：经 Shell AST 证明纯只读且策略允许的探测（`L0`/`L1`）自动并行或迭代执行；所有状态变更与无法证明只读的 `Unknown` 动作（`L2`）必须经精确绑定审批；系统级毁灭操作（`L3`）硬拒绝。支持切换 `Strict` 与 `Ask-Only` 模式。
- **异步非阻塞生命周期**：所有用户动作均异步驱动，独立 `pause`/`cancel` 信号即时响应；人类等待期间暂停预算计时；SSH 重连支持安全 rebind 并失效旧写审批。
- **多机协同（Fleet V3）**：建立在同一套控制器与原语之上，支持动态多阶段 DAG、跨机结构化 `WorkingFacts` 共享、统一审批收件箱与生产串行保护（依据 `ServerProfile.environment`）。
- **易失会话直接清理**：Agent 对话记录、观测输出与大输出 Artifact 仅驻留会话期，关闭标签页、新建对话或应用退出/启动时直接清理；磁盘仅保留非秘密配置与无内容结构化合规审计日志。

## 28. Architecture Invariants

1. Secret 永不进入 Profile JSON、模型上下文、事件流、日志或持久审计。
2. 交互式 Terminal Output 不进入 React Global State，且永不持久化。
3. React 不拥有 SSH Transport、Shell 执行、PTY 注入或策略判定权。
4. Host Verification 不得全局关闭。
5. Rust 返回 Stable Error Code，UI 负责翻译。
6. 业务 Service 通过 Repository 抽象持久化，不直接散落读写本地文件。
7. SessionTransport 独立于 Terminal Tab，并统一覆盖 Direct / JumpHost / Bastion。
8. Core 不依赖 Node.js，保持 Desktop 与 Mobile 共同可编译与可用。
9. Capability Least Privilege；不暴露通用任意执行 IPC。
10. Agent V3 命令必须经过真实 Shell AST Fail-Closed 分类、Local + Cloud Policy 评估与统一审计；`L2` 写入与 `Unknown` 命令必须精确绑定审批并经真实验证。
11. Agent V3 远端输出、文件、日志与 MCP 数据均作为敌对不可信数据经原生 Tool Calling 角色隔离与字段级语义脱敏处理。
12. Skill 不授予权限；MCP 工具统一走策略与审批门禁。
13. Agent 会话正文、输出与 Artifact 采用易失生命周期，关闭/新建/退出即清理；持久层仅保留配置元数据与 content-free 合规审计。
14. 任何 Rollback 声明必须对应真实快照/反向补丁/隔离恢复实现。
