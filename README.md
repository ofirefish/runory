# Runory

**Run your infrastructure from anywhere.**

Runory 是一款 Local-first、跨平台的 SSH 与服务器运维客户端。当前已在稳定 SSH Core（直连、单跳跳板机、堡垒机、本地 TCP 隧道）与共享传输底座上实现 Files / SFTP、Dashboard、Operations、Deployment、移动端产品外壳与可选 Cloud Foundation。

Agent 架构已正式演进为 **Agent V3（通用“只读自治 + 变更受控”服务器运维 Agent）**，详见唯一权威规范 [`AGENT_ARCHITECTURE.md`](./AGENT_ARCHITECTURE.md)：通过统一 `SessionTransport`、5 个通用原子原语（`exec.run` / `fs.*` / `artifact.inspect` / `privilege.elevate` / `verify.wait`）、真实 Shell AST Fail-Closed 风险分级、有序变更计划（Diff/快照/验证/回滚）、Skills 领域 Playbook、MCP 外部工具与 Fleet V3 多机协同，泛化承接入侵取证堵漏、挖矿清除、性能排障、配置加固与部署变更等全场景运维需求。交互式终端原始流与 Agent 会话正文/输出/Artifact 均采用易失生命周期，关闭/新建/退出即直接清理，本地仅持久化非秘密配置与 content-free 合规审计元数据。

## 目标平台

- Windows
- macOS
- Linux
- iOS
- Android

第一阶段是 **Desktop-first，而不是 Desktop-only**。桌面端先发布，但 Rust SSH Core 必须在 Android/iOS 上完成技术验证。

## 当前功能

- 主机新增、编辑、删除、搜索
- 用户自定义主机分组
- 分组创建、重命名、删除、折叠、排序
- 主机移动分组、组内排序
- Password SSH Authentication
- Private Key Authentication
- 加密私钥 Passphrase
- Test Connection
- SSH Host Key Verification
- Trust Once / Trust & Remember
- Host Key Changed 强制阻止
- Interactive PTY
- 多 SSH Session / Terminal Tab
- Resize / Copy / Paste / Search
- ANSI / UTF-8 / 中文终端
- zh-CN / en-US
- System / Light / Dark
- Secure Credential Vault
- Local-first metadata storage
- 同一 SSH Transport/Auth 上的独立 SFTP Channel
- Terminal / Files / Details 会话视图
- 远端目录浏览、面包屑导航、刷新与文件元数据
- SFTP 上传、下载、创建目录、重命名、删除与传输队列
- Agentless Dashboard、Docker / PM2 / Nginx 与日志运维
- Git 部署、环境变量、SSL、备份、Cron 与部署历史
- Android / iOS 自适应 UI、移动私钥导入、隐私遮罩与生物识别解锁
- Agent V3（通用“只读自治 + 变更受控”服务器运维 Agent，按 `ROADMAP.md` V3-M0–M5 分阶段落地）
- 可选 Supabase 邮箱登录、Organization/RLS、Rust 端到端加密同步、团队治理与审计（默认保持 Local-only）

Agent 架构演进状态：仓库中现存的旧版多轨 Agent 实现（历史 Phase 7/8 本地规则与固定计划、Phase 10 静态 Operations Pack、Runtime V2 单条 PTY 命令循环）已进入退役冻结期，新的统一实现按 [`ROADMAP.md`](./ROADMAP.md) 的 `V3-M0`–`V3-M5` 里程碑逐步落地（权威规范见 [`AGENT_ARCHITECTURE.md`](./AGENT_ARCHITECTURE.md)）。Cloud Sync 当前同步不含凭据的 Profile/Group 清单，支持加密 tombstone、预览式安全合并、逐项冲突决策、成员角色、Access Policy 和 Audit 分页。

Supabase 生产部署、SMTP 配置、远端发布门禁、schema v2 无秘密 JSON 证据与 Production 部署前/后两阶段门禁见 [`docs/CLOUD_DEPLOYMENT.md`](docs/CLOUD_DEPLOYMENT.md)。

## 技术栈

### UI

- Tauri 2
- React
- TypeScript
- Vite
- Tailwind CSS
- shadcn/ui
- Lucide
- Zustand
- Zod
- React Hook Form
- i18next / react-i18next
- xterm.js

### Core

- Rust
- Tokio
- russh
- serde / serde_json
- thiserror
- uuid
- tracing
- zeroize / secret wrapper
- Tauri Stronghold（通过 `CredentialVault` 抽象）

## 核心架构

```text
React UI
   │
   ├── Servers
   ├── Groups
   ├── Terminal
   └── Settings
   │
Tauri Commands / Channels
   │
Rust Application Core
   │
   ├── ProfileService
   ├── GroupService
   ├── CredentialService
   ├── KnownHostService
   ├── ServerSessionManager
   └── SSHService
   │
 russh
   │
SSH Server
```

高频 Terminal Output 必须使用 Tauri IPC **Channel**，不得经过 React State 或 Zustand。

## 当前高层目录

```text
runory/
├── src/
│   ├── app/
│   ├── components/
│   ├── features/
│   │   ├── profiles/
│   │   ├── groups/
│   │   ├── sessions/
│   │   ├── terminal/
│   │   ├── files/
│   │   ├── dashboard/
│   │   ├── operations/
│   │   ├── deployment/
│   │   ├── mobile/
│   │   ├── ai/
│   │   ├── ai-agent/
│   │   └── settings/
│   ├── hooks/
│   ├── i18n/
│   ├── lib/
│   ├── stores/
│   └── types/
│
├── src-tauri/
│   ├── capabilities/
│   └── src/
│       ├── commands/
│       ├── ai/
│       ├── cloud/
│       ├── credentials/
│       ├── dashboard/
│       ├── deployment/
│       ├── domain/
│       ├── groups/
│       ├── known_hosts/
│       ├── operations/
│       ├── profiles/
│       ├── settings/
│       ├── ssh/
│       ├── storage/
│       └── transfers/
│
├── tests/
│   └── ssh-server/
├── docs/
│   └── assets/brand/
├── supabase/
├── AGENT_ARCHITECTURE.md
├── AGENTS.md
├── ARCHITECTURE.md
├── BRAND.md
├── DESIGN.md
├── PRD.md
├── ROADMAP.md
├── SECURITY.md
└── README.md
```

## 开发原则

1. React 是交互层，Rust 是基础设施引擎。
2. Password、Passphrase、Private Key Content 不得进入 Profile JSON。
3. Host Key Verification 不得关闭。
4. Terminal Output 不得进入 Zustand。
5. Tauri Capability 遵循 Least Privilege。
6. Production 不加载 Remote JavaScript。
7. 所有可见 UI 文案走 i18n。
8. 用户自建主机名、分组名绝不自动翻译。
9. 按当前 Roadmap 严格控制范围；future 文档不等于开发授权。
10. Core 不依赖 Node.js。

## 文档

### 现行权威基线
- [AGENT_ARCHITECTURE.md](./AGENT_ARCHITECTURE.md)（Agent V3 唯一权威架构规范）
- [AGENTS.md](./AGENTS.md)（仓库开发强约束）
- [SECURITY.md](./SECURITY.md)（安全架构与边界）
- [ARCHITECTURE.md](./ARCHITECTURE.md)（总体系统架构）
- [ROADMAP.md](./ROADMAP.md)（研发阶段与 Agent V3 里程碑）
- [DESIGN.md](./DESIGN.md) / [BRAND.md](./BRAND.md)
- [PRD.md](./PRD.md)（v0.1 历史产品基线）

### 历史归档（已由 `AGENT_ARCHITECTURE.md` 取代）
- [AGENT_RUNTIME_V2.md](./AGENT_RUNTIME_V2.md)
- [AGENTIC.md](./AGENTIC.md)
- [MULTI_SERVER_ORCHESTRATION.md](./MULTI_SERVER_ORCHESTRATION.md)
- [CODEX_AGENT_RUNTIME_V2.md](./CODEX_AGENT_RUNTIME_V2.md)
- [CODEX_AGENTIC_MERGE.md](./CODEX_AGENTIC_MERGE.md)

## 品牌与 UI 基线

**Runory**

> Run your infrastructure from anywhere.

当前正式采用 Runory VI v2。核心标识为抽象字母 **R**，结合连接节点、网络基础设施与向前运行的控制感；不得使用传统 `>_` Terminal Prompt 作为主品牌标识。

核心品牌色：

```text
Runory Indigo    #4F46E5
Runory Blue      #6366F1
Runory Cyan      #06B6D4
Runory Teal      #14B8A6
```

产品 UI 以深色基础设施工作区为主，品牌色主要用于 Logo、Active Tab、Selected Host、Primary Action、Focus State 与 Brand Accent。Success、Warning、Error、Info 等语义状态色保持独立。

界面语言为 Modern、Calm、Technical、Precise、Secure、Cross-platform。移动端采用独立导航模型，不是简单缩小 Desktop Sidebar。正式 UI 参考为 `docs/assets/brand/runory-desktop-ui-reference-v3.png`；它只定义视觉方向与布局层级，不是逐像素实现稿。

## License

项目自身 License 在正式公开前决定。所有第三方依赖在发布前必须完成许可证检查。
