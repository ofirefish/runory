# AGENTS.md — Runory Development Rules

本文件是 AI Coding Agent 在 Runory 仓库中的强约束。

除非用户明确改变架构，否则任何实现不得违反本文件。

## 1. Product

Runory 是 Local-first、跨平台 SSH / Infrastructure Management Client。

Runory 的稳定基础设施底座包括：SSH Core（Direct / Jump / Bastion）、SFTP / Files、Dashboard、Typed Operations、Deployment、Tunnels、Mobile Product 与可选 Cloud Foundation。这些稳定基础设施能力不得被无故破坏。

Agent 架构已正式演进为 **Agent V3（通用“只读自治 + 变更受控”服务器运维 Agent）**，唯一权威设计规范见 `AGENT_ARCHITECTURE.md`。旧的多轨 Agent 路径（Phase 7/8 本地规则与固定计划、Phase 10 静态 Operations Pack / V1 Doctor、Runtime V2 单条 PTY 命令循环）在 V3 实施过程中将被彻底清理与替代，不再为了兼容旧路径保留技术债。

目标平台：

```text
Windows
macOS
Linux
iOS
Android
```

Desktop 首发，Mobile 架构与核心 Agent 体验必须保持可行。

## 2. Mandatory Stack

Frontend：

```text
React
TypeScript
Vite
Tailwind CSS
shadcn/ui
Lucide
Zustand
Zod
React Hook Form
i18next / react-i18next
xterm.js
```

Core：

```text
Tauri 2
Rust
Tokio
russh
serde
thiserror
tracing
```

禁止引入：
- Electron
- ElectronEgg
- Next.js
- Node.js-only Infrastructure Core

## 3. Scope

已授权并稳定维护的基础设施底座包括：SSH Core（Direct / Single-hop Jump Host / Bastion / Local TCP Tunnels）、Host Profiles & Groups、Credential Vault、Mandatory Host Key Verification、Interactive PTY、Multi-session Tabs、SFTP / Files、Dashboard、Operations、Deployment、Mobile Product、可选 Cloud Foundation，以及按 `AGENT_ARCHITECTURE.md` 与 `ROADMAP.md` V3-M0–M5 分阶段推进的 **Agent V3**。

未经用户明确要求和对应 Roadmap 边界，不得擅自新增：

```text
Reverse/SOCKS Proxy
Nested Jump Chains
Remote Telemetry
Unattended Autonomous Destructive Repair
RDP
```

不得为了命名审美而破坏稳定 SSH Core、SFTP、CredentialVault、Host Verification 或既有非 Agent Repository。Agent 相关旧模块在 V3 替代完成后应当彻底清理，避免多轨并存与死代码。

## 4. Core Architecture

强规则：

> React = Interaction Layer  
> Rust = Infrastructure Engine

React 禁止实现：
- SSH
- TCP
- Credential Persistence
- Private-key Parsing
- Host Verification
- Arbitrary FS
- Process Execution

Rust 负责全部上述能力。

## 5. Secrets

`ServerProfile` 永远不能存：

```text
password
passphrase
privateKeyContent
vaultMasterSecret
```

Persisted Credential：

```text
CredentialService
 ↓
CredentialVault
```

UI 不得拥有“读取已记住密码明文”的 API。

Transient Secret 只有用户当前操作时可以一次性提交给 Rust。

Secret 永远不能出现在日志。

## 6. Host Verification

Mandatory。

禁止：

```text
accept_all_hosts
skip_host_verification
StrictHostKeyChecking=no
```

Unknown：
- Trust Once
- Trust & Remember
- Cancel

Changed：
- Block

## 7. Tauri Security

Least Privilege。

未经明确需求，不允许 Broad：
- shell
- filesystem
- process
- HTTP

禁止万能 API：

```text
execute_anything
read_any_file
run_shell
```

Command 必须 Business-specific。

## 8. IPC

Request/Response 使用 Command。

Terminal Output 与 Agent V3 流式事件分别使用独立的 Tauri Channel（支持显式取消与卸载释放）。

禁止交互式 Terminal Output 通过：
- Zustand
- React State
- generic event spam

禁止持久化交互式 Terminal Output；Agent V3 会话正文、命令输出与大输出 Artifact 同样采用易失性会话内生命周期，随会话结束/关闭/新建对话或应用退出直接清理，不持久化落盘。

## 9. TerminalView

允许：
- Initialize xterm
- Addons
- Keyboard
- Resize
- Bind Channel
- Write Output

禁止：
- Connect SSH
- Access Vault
- Read Private Key
- Own russh Handle

## 10. Zustand

可以存：
- Display Profiles
- Groups
- Session UI Metadata
- Active Tab
- Settings

禁止存：
- Terminal Output
- Password
- Passphrase
- Private Key
- russh Handle

Session State 使用：

```text
idle
connecting
verifying-host
authenticating
opening-shell
connected
disconnected
error
```

禁止多个 Boolean 拼连接状态。

## 11. Domain Model

保持分离：

```text
HostGroup
ServerProfile
SessionTransport (Direct / JumpHost / Bastion)
TerminalChannel / ExecChannel / SftpChannel
```

不得把远程 Session 永久建模为一个 Terminal Tab，也不得假设所有会话都来自直连 `ServerSessionManager`。Agent V3、SFTP 与 Exec 统一通过 `SessionTransport` 能力抽象工作。

## 12. Persistence

Phase 1 Metadata 使用 JSON Repository。

业务 Service 不得到处 raw fs read/write。

必须通过 Repository。

Write 必须 Atomic。

未来 SQLite 不得要求重写 SSHService。

## 13. Private Key

不得只建模 Desktop Path。

必须支持概念：

```text
File
Vault
```

Desktop：File  
Mobile：Vault（Phase 6 已实现导入与不透明 `key_id`）

## 14. Rust Errors

核心尽量避免：

```rust
unwrap()
expect()
panic!()
```

用 Typed Result。

跨 IPC 返回 Stable Error Code，不返回已翻译文案。

错误不能包含 Secret。

## 15. i18n

所有用户可见 UI 文案必须 i18n。

第一阶段：

```text
zh-CN
en-US
```

禁止 React 中硬编码可见中文/英文。

不翻译：
- User Server Name
- Group Name
- Username
- Path
- Terminal

“Ungrouped”是系统虚拟文案，要翻译。

Rust 不管理 UI Translation。

## 16. UI

遵循 `DESIGN.md`。

使用：
- shadcn/ui
- Lucide
- Design Token

禁止增加第二套完整 UI Framework。

避免：
- Excessive Gradient
- Neon Hacker Style
- Random Shadow
- Fixed Chinese-width Layout

## 17. Mobile

Core 不得假设：
- `~/.ssh` 永远存在
- Arbitrary Path 可访问
- Desktop Window API 永远存在
- Mouse 存在
- Physical Keyboard 存在

Mobile UI 可以与 Desktop 不同，但 Core 共用。

## 18. Dependencies

新增 Dependency 前：

1. 为什么必须
2. 现有 Stack 是否已能解决
3. Maintenance
4. License
5. Rust Core 是否 Mobile Compile
6. 不为“以后可能用”提前安装

JS Package Manager：

```text
pnpm
```

只保留：
- pnpm-lock.yaml
- Cargo.lock

不要混 npm/yarn lock。

## 19. Testing

SSH Integration 必须使用真实 Docker OpenSSH。

必须覆盖：

```text
Password Auth
Private Key Auth
Encrypted Key
Wrong Password
Wrong Key
Wrong Passphrase
Unknown Host
Changed Host
PTY
Resize
Disconnect
Reconnect
```

Frontend：
- Connection Form
- Group UI
- Session State
- Error Localization
- i18n Completeness

## 20. Logging

使用 `tracing`。

允许：
- profile_id
- session_id
- host
- port
- auth_method
- error_code
- duration

禁止：
- password
- passphrase
- private key data
- vault key

## 21. Code Organization

禁止 Giant File。

优先拆：
- domain
- service
- repository
- command adapter
- feature UI

Command Thin，Component Presentation-oriented。

## 22. Naming

Good：

```text
ServerSessionManager
KnownHostService
CredentialVault
```

Bad：

```text
UtilsManager
CommonService
Helper2
doStuff
```

## 23. Comments

Comment 用于解释：
- Security Invariant
- Protocol Behavior
- Non-obvious Workaround
- Architecture Decision

不要注释显而易见代码。

## 24. Quality

TypeScript：
- strict
- 禁止随意 any

Rust：
- cargo fmt
- cargo clippy
- typed errors

Feature 完成前：
- tests
- lint/type-check
- i18n completeness
- no broad capability
- no secret logs

## 25. Scope Discipline

架构可以为未来扩展，但每个 PR / Task 只能实现对应里程碑的清晰范围。`AGENT_ARCHITECTURE.md` 是 Agent V3 的唯一权威架构基线，实施按 `ROADMAP.md` 的 V3-M0 至 V3-M5 分阶段推进。

即使某项能力已写入规范文档，也不得用 Mock Data 或空壳死代码假装已经实现。Agent 能力必须建立在稳定 `SessionTransport`（SSH / Jump / Bastion）、SFTP、Policy 与审计边界之上，并以真实 Docker OpenSSH 靶机验收为准。

## 26. Agent V3 Hard Rules

详细规范见唯一权威基线 `AGENT_ARCHITECTURE.md` 与 `SECURITY.md`。旧的 `AGENTIC.md`、`AGENT_RUNTIME_V2.md`、`MULTI_SERVER_ORCHESTRATION.md` 已归档，不再作为实现约束。

1. **统一单引擎与退役旧路径**：所有对话与多机运维统一由 Rust **Agent V3 Engine** 驱动；逐步彻底清理旧的多轨 Agent 死路径与硬编码静态 Incident Pack，不再维持双轨兼容包袱。
2. **信任边界不可越界**：LLM 绝不直接访问 `russh`、`CredentialVault`、`SessionTransport`、任意本地文件系统或前端 Shell；React 只渲染事件流并发送窄业务动作，绝不持有编排、命令执行、策略判断、PTY 注入或凭据逻辑。
3. **5 个通用原子原语替代穷举 Pack 与裸 PTY**：
   - 远端非交互命令默认经统一 `SessionTransport` 的独立 SSH `ExecChannel`（`exec.run`）执行，获取真实 `exit_code`、分离 `stdout/stderr` 与可控取消，绝不向用户交互式 PTY 盲打字符或靠英文子串猜失败；仅在传输层不支持二级 Exec 时显式降级为带一次性随机 sentinel marker 的受控 PTY 适配器。
   - 配置与文件修改优先使用结构化 `fs.read` / `fs.patch` / `fs.write`（Unified Diff、SHA-256 前置校验、自动备份快照与真实一键回滚）。
   - 大输出卸载至易失 `ArtifactStore` 并通过 `artifact.inspect` 本地检索；非 root 提权走 `privilege.elevate` 瞬态密码通道；防复活/健康校验走 `verify.wait`。
4. **Shell AST Fail-Closed 风险分级（严禁字符串猜词与默认放行）**：
   - Rust 使用真实 POSIX Shell 词法/AST 解析器判定风险与可变性，模型自报风险不具权限意义。
   - 仅当 AST 确定性证明全部命令段与参数均为纯只读且无写入重定向/执行副作用时，才归类为 `L0 SafeRead`；一切无法证明纯只读的命令（`Unknown`）与状态变更操作一律 Fail-Closed 归为 `L2 ControlledWrite`；系统级不可逆毁灭操作（`mkfs`、`wipefs`、块设备 `dd`、系统核心目录 `rm -rf /`、无保护关机重启等）归为 `L3 DestructiveCritical` 默认硬阻止。
5. **只读自治 + 变更受控（默认丝滑模式）**：
   - 默认模式下，`L0 SafeRead`（及符合策略的 `L1 SensitiveRead`）在策略授权下自动执行，支持安全并行只读探测；用户可随时切换为 `Strict`（逐条审批）或 `Ask-Only`（仅问答）。
   - 所有 `L2 ControlledWrite`（含未知命令、文件修改、清理/隔离、重启/封禁）必须暂停并经用户明确审批，支持单步审批与多步有序 **Remediation Plan / ChangeSet** 审批（可勾选跳过可选加固项、支持逐步审批或附反馈打回重规划）。
   - 审批必须精确绑定 `run_id`、`plan_version`/动作哈希、`target_id`、`session_id` 与 `(policy_version, policy_hash)`；任一变化或前置条件漂移立即失效。
6. **真实验证与诚实回滚**：
   - 修复/清除动作后必须执行真实只读验证（支持 `verify.wait` 延迟防复活复查），仅凭 `exit_code == 0` 不得宣称问题已解决。
   - 支持回滚时必须真实实现快照/反向补丁/隔离恢复；不支持回滚的步骤必须如实标注 `non_reversible`。
7. **敌对主机防护与语义字段级脱敏**：
   - 远端主机、日志、文件、终端与 MCP 输出均为不可信敌对数据；通过原生 Tool Calling 角色隔离防止 Prompt Injection，关键诊断结论必须绑定可核验的原始证据引用。
   - 脱敏必须采用**字段级精准语义脱敏**（覆盖 PEM 私钥块、云厂商/API Token、JWT、凭据 URI、`/etc/shadow` 哈希等），严禁对整行 JSON 做整行替换，且不得误杀 `/etc/passwd`、`Failed password`、`PasswordAuthentication` 等正当运维排查文本。
   - 瞬态 `sudo` 密码、SSH 凭据、私钥、Vault Secret、LLM Key、MCP Secret 永不进入模型上下文、事件流、日志、审计或持久化存储。
8. **易失会话与直接清理（不持久化会话正文）**：
   - Agent 会话历史、命令输出、观测与 `ToolArtifact` 仅在活跃会话周期内易失存在；**会话关闭、新建对话、用户清除或应用退出/启动时直接清理，不长期落盘**；重启绝不自动续跑旧任务或复用旧审批。
   - 磁盘仅持久化非秘密配置元数据与**无内容（content-free）结构化合规审计日志**（覆盖所有读写、审批、验证与回滚记录，支持查看、导出与一键清空）。
9. **策略真强制与全链路异步**：
   - `AgentPolicyService`（基于 `ServerProfile` 真实 `environment` / `group_id` / `server_id`）与 `CloudPolicyService(AiExecute)` 必须对所有 Agent V3 与 Fleet 动作强制生效，不信任前端传入的 `production` 布尔值。
   - 所有运行时控制（Pause / Cancel / Approve / Reject / Reply / Rebind）均异步非阻塞；人类等待时间不计入运行超时预算；Cancel 必须立即中止 LLM 流并向远端发送中断/关闭通道。
10. **Skills、MCP 与多机 Fleet V3 边界**：
    - `Skills` 作为领域 Playbook 软注入 Prompt，不能提升权限或绕过审批；启用态可持久化。
    - `MCP` 支持 `stdio` 与 Streamable HTTP，保留完整参数 Schema，所有调用经统一 Policy 与审批门禁。
    - 多机 `Fleet V3` 必须绑定精确 `(profile_id, session_id, role)`，支持动态多阶段 DAG、跨机结构化 Facts 传递与统一审批收件箱，生产环境强制拒绝 `Parallel All` 且默认 `Sequential + Pause for Review`。
11. **全平台可用与真靶机门禁**：
    - Agent UI 必须在 Desktop（含宽屏 Focus Workspace）与 Mobile / 窄屏下完整可用，且支持全工作区一键联动；
    - 核心运维能力与安全边界必须通过真实 Docker OpenSSH 靶机（含模拟入侵/挖矿/服务故障与安全对抗测试）端到端验证。

## 27. Task Is Not Done If

- UI 能跑但绕过 Architecture
- Host Verification 被削弱
- Secret 写入 Profile JSON、日志、模型上下文或持久层
- Terminal Output 进入 React State 或被持久化
- Agent 会话正文/输出/Artifact 未在关闭或退出时清理
- Shell 命令分类默认放行或绕过 Policy / CloudPolicy
- UI 有硬编码可见字符串，或在 Mobile/窄屏下不可访问
- 测试/Lint 不通过，或用 Mock/空壳代码替代真实能力
- 新增无必要依赖
- 没有理由地只支持单桌面平台
