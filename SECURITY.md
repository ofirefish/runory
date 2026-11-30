# Runory Security Architecture

> **Authoritative note**: 本文定义 Runory 的强制安全基线，覆盖 SSH Core、Credential Vault、Host Verification、SFTP、Operations/Deployment、Mobile、Tunnels、Jump Hosts、Cloud Foundation 以及 **Agent V3**（完整架构规范见 `AGENT_ARCHITECTURE.md`）。旧的 Phase 7/8/10 与 Runtime V2（2026-09-02 PTY 单命令补丁）规则已由本文 §24 取代。

## 1. Security Posture

Runory 是基础设施客户端，会保存/使用高价值 SSH Credential，并直接连接生产服务器，因此安全要求高于普通桌面 CRUD 产品。

安全默认值属于产品功能，而不是“高级设置”。

## 2. Threat Model

重点考虑：

- Credential Theft
- Private-key Leakage
- Compromised WebView Content
- Overpowered IPC
- MITM / Host Spoofing
- Host Key Changed
- Secret Logging
- Metadata Corruption
- Unsafe Vault Fallback
- Future Command Injection
- Remote Content Abusing Native Capability

## 3. Trust Model

### Lower Trust

- React/WebView
- User Input
- Remote SSH Output
- Terminal Escape Sequence
- Imported Paths
- Future AI Output

### Trusted

- Rust Core
- CredentialService
- KnownHostService
- Narrow Tauri Commands
- Secure Vault

## 4. Capabilities

遵循 Least Privilege。

不得随意暴露：

```text
shell
process
unrestricted filesystem
unrestricted HTTP
generic IPC execute
```

Production WebView 只加载 Bundled Local Content。

## 5. CSP

Production 禁止 Remote Script。

外部网页必须交给系统浏览器打开，不得给 External Web Content Runory Native Capability。

## 6. Secret Classification

Secrets：

```text
SSH Password
Private Key Passphrase
Private Key Content
Vault Master Secret
Future Tokens
```

Sensitive Infrastructure Metadata：

```text
Host/IP
Username
Group
Host Fingerprint
```

不要把 Infrastructure Metadata 当成“无敏感性 Telemetry”。

## 7. Credential Persistence

Profile 绝不能包含：

```text
password
passphrase
privateKeyContent
masterPassword
```

Remembered Credential：

```text
CredentialService
 ↓
CredentialVault
 ↓
Desktop: StrongholdCredentialVault + PlatformKeyStore
Mobile: PortableCredentialVault
```

Session-only 只存内存。

## 8. Vault UX

默认：

```text
Session Only
```

用户打开 Remember Securely 时：
- initialize / unlock vault
- 以 stable profile ID 存储
- 不提供“从前端读取记住密码”的通用 API
- SSH Connect 时由 Rust 内部获取

## 9. Secret Lifetime

尽可能：
- secret wrapper
- avoid Clone
- short scope
- zeroize after use
- no Debug formatting

## 10. Private Key

Desktop：
- React 选择文件路径
- Rust 读取文件内容
- Rust 解析
- Private Key Content 不返回 React

Mobile：
- Rust import to vault
- Profile 只保存不透明 keyId

## 11. Logging

使用 structured `tracing`。

允许：

```text
profile_id
session_id
host
port
auth_method
error_code
duration
```

禁止：

```text
password
passphrase
privateKeyContent
vault key
raw secret buffer
```

## 12. Host Verification

Mandatory。

Unknown：
- Trust Once
- Trust & Remember
- Cancel

Trusted Match：
- Continue

Changed：
- Block

绝不添加：

```text
AcceptAllHosts
SkipHostVerification
StrictHostKeyChecking=no
```

## 13. Fingerprint

使用标准 SHA256-style Fingerprint。

Known Host 至少绑定：
- Route Scope（direct 或 exact jump profile/endpoint）
- Host
- Port
- Key Type
- Fingerprint

## 14. Host Verification Decision

Unknown Host 决策必须：
- 绑定单次 Connection Attempt
- 可 Cancel / Timeout
- 不可复用到别的 Host
- Trust Once 不写入
- Trust & Remember Atomic Persist

## 15. IPC

Good：

```text
ssh_connect(profile_id)
ssh_disconnect(session_id)
profile_update(profile)
known_host_remove(id)
```

Bad：

```text
execute(anything)
read_file(any_path)
run_shell(any_command)
```

## 16. Input Validation

Frontend Zod 只是 UX。

Rust 必须再次 Validate：
- UUID
- Host
- Port
- Username
- Key Path
- Group Ref
- Enum
- Sort Order
- Session Existence

## 17. Terminal Output

Remote Output 是不可信数据。

不得把 Terminal Output 当：
- HTML
- Markdown
- App Command
- Native Instruction

Web Link 应走安全 External Browser。

## 18. Storage

Metadata：
- App Data
- Atomic Write
- no secret

Credential：
- Vault only

## 19. Errors

Rust 返回稳定 Error Code。

Error Context 不得含 Secret。

Technical Details 必须 Sanitized。

## 20. Panic Policy

SSH / Credential / Storage Core Path 避免：

```rust
unwrap()
expect()
panic!()
```

使用：

```rust
Result<T, AppError>
```

Malformed Remote Data 不得导致 App Crash。

## 21. Dependency Security

新增安全相关依赖前：
- maintenance
- license
- advisory
- mobile compile
- lockfile

及时跟进 Tauri、SSH、Crypto 安全版本。

## 22. Mobile Security

移动端额外考虑：
- App Sandbox
- OS Backup
- App Switcher Snapshot
- Clipboard Leakage
- Biometric Unlock

未来应考虑：
- App Switcher 隐私遮罩
- Face ID / Touch ID / Android Biometrics
- 不将 Secret 长时间放剪贴板

Phase 6 已建立以下基线：

- 进入后台后立即设置 App Switcher 隐私遮罩；返回时使用 iOS/Android 原生生物识别或设备凭据
- 生物识别只恢复当前存活会话，不保存、不推导、不向 React 返回 Vault Master Secret
- Desktop 使用 Stronghold；Android/iOS 使用 Argon2id + AES-256-GCM 的纯 Rust 加密仓库，两者实现相同 `CredentialVault` 接口
- Desktop 的 Vault 解锁 Secret 只写入 OS 原生安全存储（Windows Credential Manager、Apple Keychain、Linux Secret Service/keyutils），不写入 Runory Repository、日志或 React 状态
- 既有 Desktop Vault 只在用户成功输入一次原密码后迁移；运行时只读探测确认系统安全存储不可用时允许本次会话密码解锁，探测成功后若实际写入失败则立即重新锁定，不把“本次已解锁”误报为迁移成功
- 私钥导入由 Rust 读取，限制为普通文件、非空且最多 1 MiB；React 仅持有不透明 `key_id`
- 移动 SFTP 继续使用原生文件选择器与一次性、类型限定的 `LocalFileGrant`
- Desktop 进程重启后可从同一 OS 用户的系统安全存储自动解锁；免密码 UI 以运行时可用性而不是编译平台为准。Android/iOS 在移动 PlatformKeyStore 完成前仍必须重新输入 Vault 主密码

## 23. SFTP

Remote Path 是不可信输入。

下载必须防：
- Local Path Traversal
- 自动执行下载文件

Upload/Download 必须来自明确用户意图。

## 23.1 Remote Operations / Deployment

Phase 3–5 禁止暴露 raw SSH exec IPC。

必须：
- 每个 IPC command 对应明确业务动作
- 远端程序和脚本模板由 Rust Core 固定
- 动态参数经过 Rust 验证并作为安全 quoting 的位置参数传递
- Exec timeout、stdin 和 stdout/stderr 有硬上限
- Docker / PM2 / Nginx / Deployment 变更要求 UI 明确确认
- `.env` 内容仅经 stdin 传输，不记录、不进入 Zustand、不写入 Deployment History
- Cron 只允许预定义任务模板，不接受任意命令文本
- Remote output 按不可信纯文本展示

Deployment History 只允许记录：profile ID、operation、target path/domain、时间、结果和 stable error code，不记录环境值、Git Credential 或命令输出。

## 24. Agent V3 Security Architecture

Agent V3（详见 `AGENT_ARCHITECTURE.md`）取代所有旧版多轨 Agent 路径（Phase 7/8、V1 Doctor、静态 Incident Pack、Runtime V2 PTY 循环），建立统一的**只读自治 + 变更受控**安全模型。

### 24.1 Trust Boundary & Hostile-Host Posture

任意远端主机（尤其是疑似被入侵或被植入挖矿的主机）均视为**不可信敌对环境**：

```text
Model Output / Tool Arguments   Untrusted
Remote Files / Logs / Exec Out  Untrusted (Adversarial)
Terminal Output                 Untrusted
HTTP Body / MCP Output          Untrusted
Skill Playbook Instructions     Constrained Guidance (Zero Privilege Grant)
User-Approved Policy & Rules    Trusted Policy
Rust Agent V3 Core & AST Engine Authoritative Security Boundary
```

强制调用边界：

```text
LLM (Native Tool Calling)
 ↓
Rust Agent V3 Controller
 ↓
Shell AST Risk Engine + Local AgentPolicyService + CloudPolicyService(AiExecute)
 ├── L0 SafeRead / Allowed L1 SensitiveRead ──▶ 5 Universal Primitives ──▶ SessionTransport
 ├── L2 ControlledWrite / Unknown ────────────▶ Exact Approval / Remediation Plan ──▶ Execute ──▶ Verify / Rollback
 └── L3 DestructiveCritical ──────────────────▶ Hard Block (Fail-Closed)
 ↓
Semantic Field-Level Redactor + Ephemeral ArtifactStore + Content-Free Audit Log
```

严禁：
- `LLM → russh`、`LLM → CredentialVault`、`LLM → arbitrary local FS`；
- `React → arbitrary shell`、`React → PTY command injection`、`React → policy/risk authority`；
- 未经 `SessionTransport` 认证与主机指纹校验的静默重连或隐式扩展目标主机。

### 24.2 Shell AST Risk Classification (Fail-Closed)

1. 禁止使用脆弱子串匹配，禁止任何默认放行（`default-allow`）逻辑。
2. 所有 `exec.run` 命令必须由 Rust 真实 POSIX Shell 词法/AST 解析器分析：覆盖引号、转义、管道 `|`、逻辑链 `&&`/`||`/`;`、子壳 `(...)`/`$(...)`/反引号、后台 `&`、文件重定向 `>`/`>>`、绝对路径与多层包装器（`sudo`/`env`/`time`/`timeout`/`nice` 等）。
3. **四级风险语义**：
   - **`L0 SafeRead`**：AST 确定性证明全部管道段均为只读白名单命令且参数无写入/命令执行副作用（显式拒绝 `awk system()`、`sed -i`/`w`、`find -delete/-exec`、管道输入至 `sh`/`bash`/`python`/`xargs` 等），策略允许且非 `Strict` 模式时自动执行。
   - **`L1 SensitiveRead`**：读敏感路径或高 IO 全盘探测；受策略管控（默认自动执行并强制高强度字段脱敏，或按策略单次确认）。
   - **`L2 ControlledWrite`**：所有状态变更原语（`fs.patch`/`fs.write`、重启服务、封禁 IP、清理/隔离特定恶意文件、修改配置/cron/systemd）及 **AST 无法确定性证明纯只读的一切 `Unknown` 命令**，一律强制人工审批。
   - **`L3 DestructiveCritical`**：系统不可逆毁灭操作（`mkfs*`、`wipefs`、`fdisk`/`parted`、写块设备 `dd of=/dev/sd*`、删除系统根/核心系统树 `rm -rf /` `/etc` `/usr` `/var` `/boot`、fork bomb、无保护关机重启），生产环境及默认全局硬拒绝（Fail-Closed）。对具体恶意文件的定向清除归入 `L2` 高危显式审批，默认优先移入隔离目录（quarantine）而非直接删除。

### 24.3 Execution Isolation, Privilege Elevation & Approval Binding

1. **隔离执行通道**：`exec.run` 默认走独立 SSH `ExecChannel` 获取精确 `exit_code` 与分离 `stdout/stderr`，不污染交互式 PTY；仅当 `SessionTransport` 不支持多路 Exec 时降级为带一次性随机 sentinel marker 与 `$?` 捕获的受控 PTY 适配器。取消或超时必须主动发送远端中断信号/关闭通道（降级 PTY 发 `\x03`）。
2. **受控 `sudo` 提权（零留痕）**：
   - 仅被动探测 `sudo -n true`；免密 `sudo` 剥离前缀后由 AST 复判内部命令风险。
   - 需密码提权时由 Rust 触发 `PrivilegeInputRequired`，React 原生密码框将瞬态密码直接送入 Rust，由 Rust 写入单次 `sudo -S` stdin 后立即 `zeroize`。密码绝不进入 LLM、事件流、日志、审计、Zustand 或磁盘。
3. **精确审批绑定**：
   - 单步审批与多步有序 Remediation Plan / ChangeSet 审批必须绑定 `run_id`、`plan_version`、已勾选的 `step_ids`、动作/补丁 SHA-256、`target_id`、`session_id` 与 `(policy_version, policy_hash)`。
   - 文件修改执行前强制重查远端 SHA-256 前置条件（TOCTOU 防护）并创建备份快照；任何变更或漂移均使旧审批失效。
   - 写操作后强制执行基于真实退出码与读回/延迟状态检查的 Verification（`verify.wait`）；仅真实实现快照/反向补丁/隔离恢复的步骤才允许声明可回滚。

### 24.4 Prompt Injection Isolation & Semantic Field-Level Redaction

1. **结构化防注入**：LLM 统一使用原生 Tool Calling 角色隔离，远端输出与 MCP 数据严格置于 `tool` role，不与 `system` 规则或 `user` 指令同通道拼接。诊断结论必须关联可展开核验的原始取证引用（`tool_call_id` / `artifact_id`）。
2. **语义字段级脱敏**：
   - 脱敏仅作用于单个字符串字段值，**严禁对已序列化的整行 JSON 执行整行替换**。
   - 必须通过多行状态机与精确模式识别覆盖 PEM 私钥块（含空格头 `BEGIN ... PRIVATE KEY`）、AWS/GitHub/OpenAI/Anthropic/Stripe/Slack/Google/Supabase Key、JWT、`Authorization: Bearer/Basic`、带密数据库 URI、`X-API-Key`、`/etc/shadow` 哈希及明确敏感键值对。
   - 不得误杀 `/etc/passwd`、`Failed password`、`PasswordAuthentication` 等正当排障文本。

### 24.5 Policy Enforcement, Skills, MCP & Fleet V3

1. **本地与云策略真强制**：`AgentPolicyService` 必须基于 `ServerProfile` 真实 `server_id` / `group_id` / `environment` 对每次原语和 MCP 调用进行评估；已绑定云组织时，`CloudPolicyService::authorize(CloudPolicyAction::AiExecute)` 必须对 Agent V3 与 Fleet 生效。禁止信任前端传入的 `production` 布尔值。
2. **Skills**：`SKILL.md` Playbook 仅作为受限指导信息注入 Prompt，绝不能提升权限、放宽 AST 分级或绕过审批。
3. **MCP**：`stdio` 与 Streamable HTTP 工具必须保留完整 Schema 并经统一 Policy 路由；未声明 `readOnlyHint` 或具写语义的工具必须经 `L2` 显式审批，MCP 凭据只存 `CredentialVault`。
4. **Fleet V3**：目标必须由用户显式指定并经 Rust 校验精确 `(profile_id, session_id, role)`，模型不得自行扩展目标；跨机共享仅限结构化 `WorkingFacts`（禁止跨机传递原始终端输出）；生产目标强制拒绝 `Parallel All` 并默认 `Sequential + Pause for Review`。

### 24.6 Ephemeral Runtime Storage & Content-Free Audit

1. **易失会话，直接清理**：交互式终端原始字节流永不落盘；Agent V3 的会话记录、观测正文、WorkingFacts、检查点与 `ToolArtifact` 仅在活跃会话周期内易失存在，**随关闭标签页、新建对话、用户点击清空或应用退出/启动直接彻底清理，不做持久化保留**。重启后绝不恢复旧审批或自动续跑。
2. **唯一持久化的合规审计（Content-Free）**：
   - 本地审计仓库仅保存无内容结构化元数据：`audit_id`、`timestamp`、`run_id`、`target_profile_id`、`environment`、`primitive`、动作摘要/SHA-256、`risk_level`、`policy_version`、`policy_decision`、`approval_outcome`、`exit_code`、`duration_ms`、`verification_outcome`、`rollback_outcome`、`error_code`。
   - 严禁写入命令原始敏感参数、远端输出正文、文件内容/Diff、对话正文、凭据或模型隐藏推理。
   - 强制数量与保留期上限，提供 UI 查看、脱敏导出与一键清空。

## 25. Supabase Cloud Foundation

跨设备 Credential / Private Key 同步的 future proposal 见 `docs/CLOUD_SYNC_SECURITY_ARCHITECTURE.md`。在其 device trust、recovery、migration 与 production gate 完整落地前，当前 Phase 9 的凭据不上传边界不得放宽。

- 客户端只允许 `sb_publishable_*` Key；禁止 service-role/secret key 进入 Vite 环境
- Email Password Session 只驻留当前进程，关闭 `localStorage` 持久化
- `anon` 对业务表无权限；`authenticated` 只有显式最小 GRANT
- 所有 public 业务表强制启用 RLS，Organization membership 是租户隔离依据
- 授权不读取 `user_metadata`；Owner/Admin/Operator/Viewer 来自数据库成员表
- RLS 中的 `auth.uid()` 使用标量子查询并为成员、外键和时间分页列建立索引
- Supabase 只允许保存未来由 Rust 生成的不透明密文；Credential、Key、Vault、Terminal Output 永不上传
- Local-only 模式不需要账号，Supabase 未配置或不可用时不影响 SSH Core
- 同步口令只通过一次性 Tauri Command 进入 Rust，不写入 React State、Zustand、日志或 Supabase
- Cloud Snapshot 使用 Argon2id + AES-256-GCM；Organization ID 进入 AAD，密文不能跨 Organization 重放
- `authenticated` 无权直接 INSERT/UPDATE 同步对象；唯一写入 RPC 重新校验 Organization Role，并通过 `expected_revision` 原子更新，revision 不匹配返回冲突
- 拉取 Preview 只在 Rust 内存短暂保存，显式应用/取消或离开页面后清除；本地较新与冲突项不自动覆盖
- 邀请接受的 `security definer` RPC 已撤销 PUBLIC/anon 执行权，只接受与 Auth 已验证邮箱匹配的未过期邀请
- tombstone 仅记录已知 UUID 和删除时间，不包含服务器名称、地址或凭据；首次同步不会凭“远端缺失”推断删除
- 冲突决策绑定 `kind + id + expected_local_updated_at`，Apply 在 Rust 写锁内重新比较，默认始终保留本地
- `authenticated` 无权直接创建、更新或删除邀请；创建、接受、撤销均通过重新校验角色/邮箱并写 Audit 的受限 RPC
- 成员邮箱列表只向对应 Organization 的 Owner/Admin 返回；所有 `security definer` RPC 均固定空 `search_path` 并撤销 PUBLIC/anon EXECUTE
- 成员表与 Access Policy 表对客户端撤销 INSERT/UPDATE/DELETE；Owner/Admin 能力由 RPC 重新判断，Admin 不能修改或移除 Owner/Admin
- Audit 使用 Organization + `(occurred_at, id)` 游标分页，单页强制限制在 1–100 条，不接受无界客户端读取
- Audit 清理由 private 特权函数完成，客户端没有 EXECUTE；保留天数被限制为 30–3650 天，单批最多 10,000 条并使用 `SKIP LOCKED`
- Access Policy 由 Rust 在类型化操作命令边界调用固定 Supabase RPC；浏览器层不做允许/拒绝判断
- 持久策略文件只包含 Organization/Profile UUID 与全设备作用域标记；Publishable Key、access token 与过期时间仅存 Rust 内存，不落盘、不记录日志
- 退出登录只清除短期凭据，不会悄悄移除持久绑定；再次登录或 `TOKEN_REFRESHED` 时恢复内存凭据
- 组织绑定覆盖本设备全部 Profile；新建和云同步 Profile 自动纳管，安全判断不依赖 UUID 快照刷新，因此没有授权空窗
- 未绑定设备保持 Local-only；已绑定设备上的 Profile 只允许权威在线结果或未过期的 Ed25519 签名决策，其他未登录、拒绝、令牌过期、网络失败或无效响应均 fail-closed
- 离线策略包绑定版本、keyId、Organization、Profile、Action、Decision、签发时间和过期时间，最大 TTL 为 300 秒；Rust 每次使用都验证签名与上下文，缓存中不保存裸允许值
- 策略签名私钥只存在 Supabase Edge Function Secret；Rust 二进制最多固定四个带 keyId 的 Ed25519 公钥，React 无权替换信任根或参与验签
- 密钥轮换必须先发布同时信任新旧 keyId 的客户端，再切换 Edge Function active key；未知 keyId 始终 fail-closed
- 当前决策采用 deny-overrides；某动作没有 allow 策略时默认允许，一旦定义 allow 则只有匹配 allow 的 Profile 可执行；空 selector 作用于全部 Profile，`profileIds` selector 可限定 Profile
- Supabase Auth 邮件部署只访问固定 Management API endpoint；Access Token 与 SMTP 密码只从被忽略的 `.env` 或 CI Secret 读取，不打印、不进入 Vite Bundle
- 邮件模板禁止 Script 与远端资源，必须包含 Supabase `ConfirmationURL`，单个模板限制为 64 KiB；生产部署后重新读取并验证非秘密 Auth 配置
- Runory Organization 邀请仍为数据库内站内邀请；客户端不会为了发送邮件而持有 Service Role Key
- Supabase pgTAP 门禁覆盖最终 GRANT、RLS 跨组织隔离、直接 DML 拒绝、Security Definer ACL/search path、deny-overrides、审计、Cron schema 隔离、有界保留批次与关键索引
- 远端发布门禁只执行固定只读 SQL 和 Management API List/GET；Project Link、Migration Push、Function Deploy、Secret Set 与 Auth Apply 永远是分离的显式发布动作
- 远端验证只比较 Edge Secret 名称，不读取或输出 Secret 值；数据库探针不把密码或动态 SQL 放入命令参数
- 机器可读发布证据只包含公开 Project Ref、版本、布尔结果、Cron 状态与源码 SHA-256；禁止包含 CLI 原始响应、Token、JWT、连接串、SMTP 密码或签名私钥
- Production 部署前必须用新鲜 Staging `release_ready` 对比本地 `tooling_ready` 候选；部署后再与 Production `release_ready` 复核。同一 Project、额外字段、过期证据、Migration 或应用源码摘要漂移全部 fail-closed

## SSH local TCP tunnel increment

- Forwarding is a native Rust domain service, not a terminal command, Agent tool,
  proxy, or generic TCP IPC. Only saved rule IDs may be started/probed.
- The bind address is fixed to IPv4 loopback in Rust and cannot be supplied by UI.
  Destinations are explicit host/port metadata; shell fragments, URLs and credentials
  are not accepted. SSH resolves destination DNS; application TLS remains separate.
- Start/probe require an exact saved profile match and existing Connect plus Operate
  cloud authorization. Stop never requires authorization or reconnect.
- Explicit start may establish a dedicated background SSH transport, without a
  session channel, Shell, PTY or terminal output. Credential preparation, vault
  access and one-use verified fingerprints share the terminal connection path.
  Unknown hosts require trust; changed keys block. No automatic reconnect/start.
- Pool reuse is bound to profile ID, host, port, username, authentication method
  and key source. Only live forwarding tasks own connections; the pool is weak.
  Last-rule stop or runtime failure releases its transport independently of UI polling.
  Terminal closure cannot stop a dedicated forwarding connection.
- Pending starts count toward the listener limit, have a 30-second deadline, and
  can be cancelled by stop. Editing/deleting a pending rule is rejected, and an
  obsolete start cannot replace a newer attempt. Newly supplied credentials are
  remembered only after actual successful authentication, never merely on reuse.
- Rules use the atomic JSON Repository and schema validation; corruption fails
  closed without overwriting the file. Runtime-only disconnect impact does not
  depend on reading a damaged catalog. Restart restores no listener or approval.
- Limit listeners, concurrent connections, probe concurrency and channel-open time;
  cancel all accepted streams when stopping. Never record payloads or SSH error text.
  Only bounded lifecycle events, stable error codes and byte/connection counts enter UI.

## SSH single-hop jump-host increment

- Jumping is native SSH-over-SSH in Rust. Runory never opens a shell on A to execute
  `ssh B`, never exposes a generic proxy IPC, and never routes credentials through React.
- A and B have distinct profiles, credentials, host-key decisions and cloud authorization.
  B's known-host entry is route-scoped so a direct observation cannot silently authorize
  the same endpoint reached through a different A.
- Only a direct profile can be A. Self-reference, missing references and nested routes
  fail closed; a referenced A cannot be deleted or converted into a jump target.
- Preparing B creates a one-use, endpoint-bound ticket retaining A's authenticated
  transport for at most 120 seconds. Tickets are bounded, cancellable and not persisted.
- B uses A's `direct-tcpip` channel as its SSH byte stream. B still performs its own key
  exchange, exact fingerprint verification and authentication before opening PTY/Shell.
- Closing B releases its ownership of A. No automatic retry, fallback route or reconnect
  is performed, and neither terminal output nor forwarding payload is persisted.

## 26. v0.1 Security Checklist

- [ ] Profile JSON 无 plaintext credential
- [ ] Logs 无 secret
- [ ] 无 unrestricted FS
- [ ] 无 unrestricted shell
- [ ] Host Verification mandatory
- [ ] Changed Key blocks
- [ ] Production CSP reviewed
- [ ] Remote URL 无 privileged capability
- [ ] Vault lock/unlock tested
- [ ] Wrong key/passphrase tested
- [ ] Network failure tested
- [x] JSON corruption recovery tested（Incident metadata fail-closed and source preserved）
- [ ] Dependency audit reviewed
