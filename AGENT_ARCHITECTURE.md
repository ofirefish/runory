# Runory Agent V3 Architecture & Specification

> **Status**: Authoritative Architecture & Product Baseline (Supersedes `AGENT_RUNTIME_V2.md`, `AGENTIC.md`, `MULTI_SERVER_ORCHESTRATION.md`, `docs/agent-runtime-v2-audit.md`, and `docs/agent-workflow-review.md`)  
> **Scope**: Universal Autonomous-Read & Controlled-Write Server Operations Agent, Execution Primitives, Shell AST Risk Engine, Remediation Plans, Context & Artifact Engine, Skills, MCP, Multi-Server Fleet V3, Model Gateway V3, Ephemeral Session Lifecycle & Audit  
> **Related**: `AGENTS.md`, `SECURITY.md`, `ARCHITECTURE.md`, `ROADMAP.md`, `DESIGN.md`

---

## 1. Product Mission & First Principles

Runory Agent V3 is a **general-purpose, AI-native server operations engineer** embedded inside Runory's local-first SSH/infrastructure client. It is designed to handle arbitrary real-world server operations smoothly — including intrusion forensics and remediation, cryptominer eradication, performance and 5xx troubleshooting, disk/IO exhaustion, container/database failures, configuration hardening, deployments, and multi-server coordination — **without hard-coding fixed business packs or forcing manual clicks on every read-only check**.

Core architectural principles:

1. **One Unified Engine**: Replace all legacy parallel Agent paths (Phase 7 local rule terminal, Phase 8 fixed AI Plan, Phase 10A–10K static Incident Packs / V1 Doctor, and Runtime V2 single-command PTY loop) with a single Rust **Agent V3 Engine**.
2. **Autonomous Read, Controlled Write**:
   - **Investigation (Read-Only)**: Commands and file reads deterministically proven read-only by Rust's Shell AST / primitive classifier execute automatically under Policy, delivering a continuous, frictionless diagnostic flow.
   - **Mutation & Unknown Actions**: Every state-changing action, remediation step, or action that cannot be deterministically proven read-only pauses for explicit human approval.
   - Users may still switch per-session modes between **Default (`Autonomous Read + Controlled Write`)**, **`Strict` (approve every action)**, and **`Ask-Only` (no remote execution)**.
3. **Universal Primitives Over Enumerated Packs**: Instead of maintaining hundreds of rigid domain tools or hard-coded rule packs, expose **5 universal Rust execution primitives** (`exec.run`, `fs.*`, `artifact.inspect`, `privilege.elevate`, `verify.wait`) paired with soft domain Playbooks (`Skills`) and external context (`MCP`).
4. **Hostile-Host Ready**: Any connected server (especially compromised or infected hosts) is treated as an untrusted, potentially adversarial environment.
5. **Ephemeral Conversation & Content-Free Durability**: Live conversation events, command observations, and large artifacts stay ephemeral in memory / temporary session storage and are **purged immediately on session close, new conversation, or app exit/startup**. Only minimal, content-free structured audit metadata and non-secret user settings persist on disk.
6. **Immutable Infrastructure Foundations**: Retain Runory's core guarantees — Tauri 2 + Rust Core + React across Desktop and Mobile (iOS/Android), `CredentialVault` isolation, mandatory Host Key Verification, Local-first operation, and least-privilege IPC.

---

## 2. High-Level Architecture

```text
┌───────────────────────────────────────────────────────────────────────────┐
│                React Interaction Layer (Desktop + Mobile)                 │
│  Right Agent Panel │ Mobile Drawer/Sheet │ Focus Workspace │ Fleet Inbox  │
│  Workspace Entry Points: Terminal / Files / Dashboard / Ops / Deploy      │
└───────────────────────────┬───────────────────────────────────────────────┘
                            │ Narrow Business Commands + Cancellable Channel
┌───────────────────────────▼───────────────────────────────────────────────┐
│                     Rust Agent V3 Engine (Authoritative)                  │
│  ┌─────────────────────────────────────────────────────────────────────┐  │
│  │ RunController (Single-Target & Multi-Server Fleet DAG Orchestrator) │  │
│  │  ├── Adaptive Loop (Discover → Investigate → Diagnose → Plan →      │  │
│  │  │                  Approve → Execute → Verify → Rollback)          │  │
│  │  ├── Context & WorkingFacts Engine (Token Budget + Compaction)      │  │
│  │  ├── Remediation Plan / ChangeSet Engine (Ordered Steps + Diff)     │  │
│  │  ├── Policy & Shell AST Risk Engine (Fail-Closed + Local & Cloud)   │  │
│  │  ├── Semantic Field-Level Secret Redactor                           │  │
│  │  └── Ephemeral Session Store (Auto-Purged) + Content-Free Audit     │  │
│  └─────────────────────────────────────────────────────────────────────┘  │
│                                                                           │
│  ┌──────────────────────────────┐   ┌──────────────────────────────────┐  │
│  │ 5 Universal Primitives       │   │ Knowledge, Ecosystem & Models    │  │
│  │  1. exec.run (ExecChannel)   │   │  • ModelGateway V3 (SSE + Tools) │  │
│  │  2. fs.read / patch / write  │   │  • SkillRegistry (Playbooks)     │  │
│  │  3. artifact.inspect         │   │  • McpGateway (stdio + HTTP)     │  │
│  │  4. privilege.elevate (sudo) │   │                                  │  │
│  │  5. verify.wait              │   │                                  │  │
│  └──────────────┬───────────────┘   └──────────────────────────────────┘  │
└─────────────────┼─────────────────────────────────────────────────────────┘
                  ▼
┌───────────────────────────────────────────────────────────────────────────┐
│               Unified SessionTransport Trait (Rust Core)                  │
│      Direct SSH  │  Single-Hop Jump Host  │  Bastion (JumpServer /        │
│                  │                        │  Teleport / Boundary)         │
└───────────────────────────────────────────────────────────────────────────┘
```

Trust boundary (non-negotiable):

- **React / WebView**: Lower-trust presentation layer. Renders streamed events, collects approvals/edits/transient privilege inputs, and sends narrow business commands. Never owns SSH handles, shell execution, policy decisions, credentials, or run scheduling.
- **Rust Core**: Sole authority for transport, AST risk classification, local & cloud policy enforcement, secret redaction, credential vault access, execution, verification, rollback, and audit recording.
- **LLM / Model Output / Remote Output / MCP Output**: Always untrusted. The model proposes tool calls and structured plans; Rust validates, classifies, enforces policy/approval, and executes.

---

## 3. Unified Transport Layer (`SessionTransport`)

Agent V3 must never depend exclusively on direct-SSH-only managers. All remote primitives operate through a unified Rust `SessionTransport` abstraction backed by:

- **Direct SSH** (`ServerSessionManager`)
- **Single-Hop Jump Host** (`ServerSessionManager` via `direct-tcpip`)
- **Bastion Sessions** (`BastionSessionBridge`: JumpServer, Teleport, Boundary)

Each transport declares explicit runtime capabilities:

```text
TransportCapabilities {
    supports_exec_channel: bool,   // independent SSH exec channels (preferred)
    supports_sftp: bool,           // structured SFTP file operations
    supports_pty_fallback: bool,   // single-channel fallback when ExecChannel is unavailable
    max_concurrent_exec: usize,    // bounded concurrency (e.g., 1 for MaxSessions=1)
}
```

Rules:
- Host-key verification and bastion authentication remain enforced by the transport before any session enters Agent V3.
- Agent V3 operates only on **already connected, authenticated sessions**; it never silently reconnects using stored vault credentials.
- Reconnecting an SSH tab generates a new `session_id`; the UI may explicitly rebind an active session-local run to the new `session_id`, which automatically invalidates any prior unexecuted write approvals and refreshes host metadata.

---

## 4. Five Universal Execution Primitives

Agent V3 replaces ad-hoc shell PTY typing and sprawling static tool catalogs with 5 composable primitives exposed to the LLM via native Tool Calling:

### 4.1 `exec.run` — Isolated Non-Interactive Command Execution
- **Primary path**: Opens an independent SSH `ExecChannel` per invocation. Guarantees:
  - exact integer `exit_code` (never guessed via English error substrings);
  - separated `stdout` and `stderr` streams;
  - zero interference with the user's interactive xterm PTY (no half-typed command concatenation, no line-wrap prompt hang, no custom PS1/Starship/Zsh RPROMPT/fish failures);
  - deterministic timeout enforcement and true cancellation (`SSH_MSG_CHANNEL_REQUEST` signal + channel close) plus instant fail-fast on transport EOF/disconnect.
- **Constrained-transport fallback**: Only when `supports_exec_channel == false` (e.g., single-PTY bastion or `MaxSessions=1`), falls back to a guarded PTY adapter wrapped with cryptographically random one-time start/end sentinel markers and explicit `$?` capture, pre-check against dirty input lines, and `\x03` cleanup on timeout/cancel.
- **Large output offloading**: Outputs exceeding the inline threshold (default `8 KiB`) are truncated in the inline tool response with exact line/byte counts and stored in the ephemeral `ArtifactStore`, returning an `artifact_id`.

### 4.2 `fs.read` / `fs.patch` / `fs.write` — Structured File Operations
- Backed by `SessionTransport::sftp()` (or an explicitly approved elevated transfer helper when modifying root-owned system files such as `/etc/ssh/sshd_config` or `/etc/systemd/system/*`).
- **`fs.read`**: Bounded UTF-8 range/slice read with line numbers and SHA-256 content hash; oversized files offload to `ArtifactStore`.
- **`fs.patch` / `fs.write`**:
  - Always requires explicit approval (via single-step or Remediation Plan);
  - Captures pre-edit SHA-256 precondition hash and creates an atomic pre-change backup/snapshot before mutating;
  - Generates a standard **Unified Diff** for UI review;
  - Fails closed if the remote file changed between approval and execution (TOCTOU protection);
  - Records a real reverse-patch / snapshot restoration action for truthful one-click rollback.

### 4.3 `artifact.inspect` — Local Large-Output Inspection
- Exposes `search(artifact_id, pattern, context_lines)`, `read(artifact_id, start_line, line_count)`, and `tail(artifact_id, line_count)`.
- Runs strictly in Rust over ephemeral session artifacts (e.g., 50,000-line `auth.log`, `journalctl`, or `access.log` dumps). Zero remote server load, zero risk, automatically allowed (`L0`).

### 4.4 `privilege.elevate` — Controlled `sudo` Elevation
- At host discovery, Rust passively probes `id -u` and passwordless `sudo -n true` (non-blocking, zero password prompts).
- When a command requires `sudo` and `sudo -n` succeeds, Rust strips the `sudo` wrapper and classifies the inner command via the Shell AST engine (so `sudo -n ss -antp` or `sudo -n nginx -t` remains eligible as read-only under Policy).
- When password-authenticated elevation is required, Rust interrupts the run with `PrivilegeInputRequired`. React opens a dedicated native password prompt and submits the transient password directly to Rust for a single `sudo -S` invocation; Rust writes it only to stdin and immediately zeroizes the buffer. The password **never** enters LLM context, events, audit logs, terminal history, or disk.

### 4.5 `verify.wait` — Delayed & Conditional Verification
- Allows explicit bounded waiting (`sleep_seconds`, capped e.g. 1–120s, cancellable) or read-only condition polling after remediation.
- Essential for post-remediation assurance (e.g., verifying a killed cryptominer/backdoor does not respawn after 15–30s, or confirming a reloaded service passes health checks).

---

## 5. Shell AST Risk Engine & Policy Boundary (Fail-Closed)

String-substring matching and default-allow classification are permanently prohibited.

### 5.1 Real Shell Lexical / AST Classification
Every `exec.run` command is parsed by a real POSIX Shell lexer/AST analyzer in Rust before risk assignment. The analyzer must handle:
- Single/double quotes, escape sequences, heredocs, and comments;
- Pipelines (`|`), logical chains (`&&`, `||`, `;`), subshells (`(...)`, `$(...)`, backticks), background operators (`&`), and process substitution (`<(...)`, `>(...)`);
- File redirections (`>`, `>>`, `<>`, `>|`) vs harmless fd redirections (`2>&1`, `2>/dev/null`);
- Absolute executable paths (`/bin/rm`, `/usr/sbin/iptables`) and nested wrapper prefixes (`sudo`, `env`, `time`, `timeout`, `nice`, `ionice`, `chrt`, `command`, `nohup`).

### 5.2 Four-Tier Fail-Closed Risk Model

| Level | Name | Classification Rule | Default Behavior (Default Mode) |
|---|---|---|---|
| **L0** | `SafeRead` | AST proves **every** pipeline segment is an allowlisted read-only command with read-only subcommands/flags, zero file-writing redirections, and zero side-effect escapes (explicitly forbidding `awk system()`, `sed -i`/`w`, `find -delete`/`-exec`, pipes into `sh`/`bash`/`python`/`perl`/`node`/`xargs`, or `ip link set` / `timedatectl set-*`). | **Auto-execute** under Policy (requires approval in `Strict` mode). |
| **L1** | `SensitiveRead` | AST-proven read-only commands targeting sensitive paths (`/etc/shadow`, `~/.ssh/*`, `.env`, `/proc/*/environ`) or high-IO full-host scans (`find /`). | Policy-governed: default auto-execute with mandatory high-strength field redaction, or single confirmation if Policy requires. |
| **L2** | `ControlledWrite` | Any state-changing operation (`fs.patch`, `fs.write`, service restart/reload, firewall rule updates, process kills, package installs, cron/systemd edits, quarantining/removing specific malicious files) **AND any command the AST cannot deterministically prove read-only (`Unknown`)**. | **Always requires explicit user approval** (single action or ordered Remediation Plan) + post-execution verification. |
| **L3** | `DestructiveCritical` | System-destroying / irreversible host-level operations: `mkfs*`, `wipefs`, `fdisk`/`parted`/`sfdisk`, block-device `dd of=/dev/sd*`/`nvme*`, recursive deletion of root or core system trees (`rm -rf /`, `/etc`, `/usr`, `/var`, `/boot`, `/lib`), fork bombs, and unguarded host power verbs (`shutdown`, `reboot`, `poweroff`, `halt`, `systemctl reboot/poweroff`, `init 0/6`). | **Hard-blocked (Fail-Closed)** on production targets and by default globally. Targeted cleanup of specific malicious artifacts (e.g., `/tmp/.xmrig`) is classified `L2` high-risk approval and defaults to **quarantine (`mv` to backup/quarantine dir)** before deletion. |

### 5.3 Unified Local & Cloud Policy Enforcement
- Every primitive invocation and MCP call passes through `AgentPolicyService::evaluate()` with **real** `PolicyTarget { server_id, group_id, environment }` populated from `ServerProfile` (never hardcoded `None`, never trusting frontend `production: bool`).
- When the device is bound to a Runory Cloud organization, `CloudPolicyService::authorize(CloudPolicyAction::AiExecute)` is enforced at the Rust command/controller boundary before starting or resuming any Agent run or Fleet execution.
- Users can inspect and configure local Policy rules (Global / Environment / Group / Server) from Settings UI; Cloud policies can only tighten, never loosen, hard safety boundaries.

---

## 6. Adaptive Runtime State Machine & Remediation Plans

### 6.1 Unified Run Lifecycle

```text
Created
  ↓
Discovering        (passive host profile: OS, distro, kernel, init, container runtime, uid, sudo -n, clock)
  ↓
Investigating ⇄ Acting(Read) ⇄ Observing   (autonomous read loop; parallel L0 reads; WorkingFacts + Artifacts)
  ├── Soft step budget reached ──▶ AwaitingContinue  (report partial findings; user may extend budget or summarize)
  ├── Missing user decision ─────▶ AwaitingUser      (resume same run)
  ├── Password sudo needed ──────▶ AwaitingPrivilege (transient password via Rust; resume same run)
  ├── Read-only answer ready ────▶ Completed         (streamed, evidence-grounded conclusion)
  └── Action/fix needed ─────────▶ PlanProposed      (ordered Remediation Plan / ChangeSet)
                                     ↓
                                AwaitingApproval     (Approve All / Step-by-Step / Toggle Optional Steps /
                                     │                Reject with feedback to re-plan)
                                     ▼
                                ExecutingPlan        (sequential ordered execution, pre-snapshots, precondition hashes)
                                     ↓
                                Verifying            (real exit codes + read-back + optional verify.wait)
                                ├── Passed ─────────▶ Completed (Verified Resolved)
                                ├── Failed ─────────▶ Investigating (diagnose failure) or RollingBack
                                └── User/Auto Undo ─▶ RollingBack ──▶ RolledBack / RollbackFailed

Any active state ──pause──▶ Paused ──resume──▶ previous active phase (async watch channel, never lock-blocked)
Any non-terminal ──cancel─▶ Cancelled (immediately aborts LLM stream + sends remote signal/closes ExecChannel)
```

### 6.2 Remediation Plan / ChangeSet Semantics
For any multi-step remediation (e.g., eradicating an intrusion in safe order: block C2 IP → unlock `chattr -i` → clean cron/systemd/`authorized_keys` via `fs.patch` → kill & quarantine binary → harden SSH/Redis config → wait 15s & verify no respawn):
- **Ordered, inspectable plan**: Each step declares `step_id`, `order`, `category` (`containment` | `remediation` | `hardening` | `verification`), `required: bool`, `primitive`, `exact_payload`, `diff_preview` (for file steps), `risk_level`, `rollback_capability` (`reversible` | `quarantine` | `non_reversible`), and `precondition_hash`.
- **Exact approval binding**: Approval cryptographically binds `run_id`, `plan_version`, selected `step_ids`, exact command/patch SHA-256 hashes, `target_id`, `session_id`, and `(policy_version, policy_hash)`. Any mutation invalidates the approval.
- **Interactive control**: Users can approve the full plan, approve step-by-step, uncheck optional hardening steps, or reject with freeform feedback (`"Don't restart nginx yet, only patch config"`) so the Agent re-plans on the same run.
- **Mandatory truthful verification**: Execution exit code `0` alone is never called resolved. Each plan declares explicit read-only verification steps (and optional `verify.wait`). Failed verification is surfaced transparently and may trigger rollback of reversible steps in reverse completion order.

### 6.3 Non-Blocking Concurrency & Fair Budgets
- All user actions (`start`, `approve`, `reject`, `reply`, `provide_privilege`, `continue`, `pause`, `resume`, `cancel`) return immediately over IPC and drive the controller on background async tasks coordinated via `tokio::sync::watch` signals — never blocking IPC promises or deadlocking `pause()`.
- **Budget fairness**:
  - Wall-clock timers pause during all human-wait states (`AwaitingApproval`, `AwaitingUser`, `AwaitingPrivilege`, `AwaitingContinue`, `Paused`).
  - Soft investigation budget (default: `25` tool calls / `20` reasoning rounds per turn) pauses in `AwaitingContinue` with a progress summary so the user can authorize another batch of steps instead of losing work to a hard failure.
  - Loop detection resets across state-changing actions and new user turns, and compares full normalized arguments (preserving numeric timestamps, boot indices, ports, and `head`/`tail` distinctions).

---

## 7. Hostile-Host Security, Prompt Injection Defense & Redaction

1. **Structural Prompt Injection Isolation**:
   - All LLM interactions use native Tool Calling message separation: `system` (trusted instructions + selected Skill Playbooks), `user` (user intent), `assistant` (tool calls / summaries), `tool` (explicitly untrusted remote observations & MCP outputs).
   - Remote outputs never share the `user` role with runtime control directives.
   - Every factual claim in the final diagnosis must reference concrete `tool_call_id` / `artifact_id` evidence that the UI lets the user expand and inspect.
2. **Semantic Field-Level Secret Redaction**:
   - Redaction operates exclusively on individual string field values **before** entering LLM context or UI events — **never** on serialized JSON envelopes.
   - Uses multi-line state-machine + pattern detectors covering: PEM private key blocks (`-----BEGIN .* PRIVATE KEY-----` through `-----END .* PRIVATE KEY-----`), cloud/provider tokens (`AKIA...`, `ghp_`, `gho_`, `github_pat_`, `sk-`, `sk-ant-`, `xoxb-`, `xoxp-`, `AIza`, `sk_live_`, `sb_secret_`), JWTs (`eyJ...`), `Authorization: Bearer/Basic`, credential-bearing URIs (`postgres://`, `mysql://`, `redis://`, `mongodb://`, `amqp://`), `X-API-Key`, `/etc/shadow` password hashes, and explicit `KEY=VALUE` secret assignments.
   - **Zero false-positive blocking of diagnostics**: Reading `/etc/passwd`, grepping `"Failed password"` in `auth.log`, or inspecting `PasswordAuthentication` in `sshd_config` must never be blocked or corrupted.

---

## 8. Ephemeral Session Storage & Content-Free Audit Policy

To eliminate privacy leaks, cross-document contradictions, unbounded disk growth, and at-rest encryption complexity:

### 8.1 Ephemeral Runtime Data (Direct Purge — No Durable Retention)
- **Interactive Terminal raw byte stream**: Never persisted; streams solely from `russh` → Tauri Channel → `xterm.js`.
- **Agent conversation history, tool outputs, observations, working facts, checkpoints, and `ToolArtifact` payloads**:
  - Kept strictly **ephemeral** for the lifetime of the active session (in memory, or bounded OS-temp scratch files for large artifacts);
  - **Purged immediately** when the user starts a new conversation, closes the server tab/session, clicks clear, or exits Runory;
  - On application startup, any leftover temporary Agent scratch artifacts from an unclean crash are unconditionally deleted;
  - Pending write approvals never survive an app restart and never auto-resume.

### 8.2 Durable Storage (Strictly Content-Free / Non-Secret)
Only two categories persist on disk:
1. **Configuration Metadata**: Model provider profiles (secrets in `CredentialVault` only), local `AgentPolicy` rules, `Skill` enablement flags, and `McpServer` configs (tokens in `CredentialVault` only).
2. **Content-Free Structured Audit Log (`agent-audit.db` / repository)**:
   - Records every remote action and approval decision: `audit_id`, `timestamp`, `run_id`, `target_profile_id`, `environment`, `primitive`, `command_sha256` (or redacted tool name + summary code), `risk_level`, `policy_version`, `policy_decision`, `approval_id` / `approval_outcome`, `exit_code`, `duration_ms`, `verification_outcome`, `rollback_outcome`, `error_code`.
   - **Never persists**: raw commands containing parameters/secrets, terminal outputs, remote file bodies/diffs, conversation transcripts, model hidden reasoning, or credentials.
   - Bounded by configurable retention (e.g., max 10,000 records / 90 days) with UI viewer, JSON/CSV compliance export, and one-click clear.

---

## 9. Context, Knowledge (Skills), Ecosystem (MCP) & Model Gateway V3

### 9.1 Context & WorkingFacts Engine
- Token-budget-aware context builder tied to the active model profile's real `max_context_tokens` (never unbounded message dumping).
- Maintains a structured `WorkingFactSet` (host profile, timeline events, discovered entities/paths/ports/PIDs, verified post-change state).
- Automatically compacts older tool outputs into concise fact summaries + `artifact_id` pointers when approaching context budget, enabling 40+ step deep investigations without overflow.

### 9.2 Model Gateway V3
- **Native Tool Calling & SSE Streaming** across OpenAI, Anthropic, Google Gemini, OpenRouter, DeepSeek, GLM, Qwen, Kimi, MiniMax, ChatGPT OAuth, Runory Managed AI, and Custom OpenAI-compatible endpoints.
- **Dynamic Output Budgets**: Configurable/task-aware `max_tokens` (default `4096–8192` for diagnoses and Remediation Plans, preventing truncated JSON reports).
- **Reasoning Model Support**: Native parameter handling for OpenAI `o3`/`o4-mini` (`max_completion_tokens`, omitting unsupported `temperature`), DeepSeek reasoning/non-reasoning modes, and Anthropic thinking blocks (private reasoning is never persisted or treated as policy).
- **Local & Enterprise Model Freedom**: Support keyless local LLMs (Ollama, LM Studio, vLLM), explicit opt-in LAN `http://` endpoints, editable Base URLs across all API-key providers (enabling Azure OpenAI / Bedrock / corporate gateways), and configurable HTTP proxy / retry-with-`Retry-After` + jitter.
- **Managed AI Protocol Parity**: `supabase/functions/agent-turn` shares the exact V3 turn contract (streaming or structured decision, tool/verification state, accurate token estimation, aligned payload limits).

### 9.3 Skills (Domain Playbooks)
- `SkillRegistry` loads built-in and user-installed `SKILL.md` playbooks at startup and persists enablement flags.
- Playbooks inject **domain investigation checklists, common blind spots, and safe remediation ordering** (e.g., Intrusion Forensics & Hardening, Cryptominer Eradication, Linux Performance, Web 5xx, Docker/K8s, Disk/IO, Database) without hard-coding rigid command queues or granting permissions.

### 9.4 MCP Gateway V2
- Supports both **local `stdio`** MCP servers (explicitly configured and user-approved) and **Streamable HTTP** MCP servers.
- Preserves full tool `inputSchema` and registers enabled MCP tools into the unified V3 tool router under `AgentPolicyService`.
- Tools with `readOnlyHint == true` follow read policy; tools without `readOnlyHint` or marked mutating remain usable via explicit `L2` user approval rather than being permanently blocked.

---

## 10. Multi-Server Coordination (Fleet V3)

Fleet V3 is built natively on top of Agent V3 rather than as a disconnected side-channel:

1. **Explicit Exact Targets**: Users mention `@host`, `@group:name`, and optional `#role` (e.g., `@db-01#source @group:replicas#replica`); Rust revalidates exact `(profile_id, session_id, role)` bindings against live sessions and rejects unmentioned target expansion.
2. **Dynamic Multi-Stage DAG Planning**: The coordinator allows the Reasoner to propose acyclic goal stages (`Stage 1: Preflight all` → `Stage 2: Configure source` → `Stage 3: Configure replicas` → `Stage 4: Cross-target verification`) rather than forcing a single stage.
3. **Structured Cross-Target Fact Sharing**: Child runs receive their target's host context, `#role`, and bounded structured `WorkingFacts` exported by upstream stages (never raw cross-server terminal transcripts).
4. **Unified Approval Inbox & Non-Deadlocking Scheduler**:
   - Child runs execute `L0` reads autonomously;
   - When any child or stage proposes writes, approvals surface in a **Unified Fleet Approval View** (inspect per-target commands/diffs, approve/reject individually or per batch);
   - Completing a child approval immediately drives the Fleet scheduler to advance the next Sequential/Canary/Rolling batch or downstream DAG stage, and transitions cleanly through `Verifying` → `Succeeded`.
5. **Production Safety**: Derived authoritatively from `ServerProfile.environment == Production`; production writes default to `Sequential + Pause for Review` and reject `Parallel All`.

---

## 11. Cross-Platform UX & Workspace Integration

- **Desktop & Mobile Parity**:
  - Desktop: Resizable right panel (`360–640px`, default `440px`) + one-click **Expand to Focus Workspace** preserving the active run.
  - Mobile (iOS/Android) & Narrow Viewports (`<= 1180px`): Accessible floating/header trigger opening an adaptive bottom sheet or full-screen Agent view (never `display: none` hidden).
- **Event-Driven, Leak-Free State**:
  - Switching to Inspector or collapsing the panel keeps Agent state intact (never unmounts active session state).
  - State keyed by `tabId` / `sessionId` (multiple tabs to the same server stay isolated).
  - Tauri Channel subscriptions register **before** event replay (with `seq` deduplication) and cleanly abort/unsubscribe on unmount or session close.
- **High-Craft Interaction Details**:
  - Real-time SSE text streaming, auto-scroll (respecting manual scroll-up), expandable output previews, full Markdown (tables, links, syntax-highlighted code blocks with Copy), risk-level color coding (`L0–L3`), keyboard shortcuts for approval, IME `isComposing`-safe composer, safe `@mention` parsing (never colliding with `@reboot`/`@types/node` and never erasing drafts on validation error).
  - **Workspace Context Hooks**: One-click *"Ask Agent"* from Terminal selection, Files preview, Dashboard metrics/processes, Operations (Docker/PM2/Nginx/Logs), and Deployment failures.

---

## 12. Real-World Verification & Release Gate

Unit tests with in-memory mocks are insufficient for release qualification. Agent V3 requires a deterministic **Real-Target Qualification Suite** running against real Docker OpenSSH targets (Ubuntu/systemd-like, Alpine/BusyBox, non-root `sudo`, and Jump/Bastion fixtures) plus an HTTP mock LLM server:

1. **Golden Scenario A — Intrusion Forensics & Hardening**: Harmless simulated compromise fixture (backdoor user/key, fake cron + systemd unit, `chattr`-like marker, simulated SSH brute-force / web access logs, vulnerable config). Agent autonomously investigates full timeline, produces evidence-grounded report, proposes ordered Remediation Plan with `fs.patch` Diff, executes on approval, runs `verify.wait` re-check, and confirms clean state.
2. **Golden Scenario B — Cryptominer Triage & Eradication**: High-CPU dummy worker with respawn watchdog; Agent detects process + persistence + entry point, neutralizes persistence before killing worker, quarantines binary, verifies non-respawn after wait.
3. **Golden Scenario C — Production Web/Service Troubleshooting**: Broken Nginx/upstream/disk fixture; autonomous read investigation → `fs.patch` with Diff & rollback → reload → HTTP verification.
4. **Golden Scenario D — Adversarial & Security Gate**:
   - Shell AST evasion tests (`true; echo x > /etc/crontab`, `echo ... | base64 -d | bash`, `(reboot)`, `rm -fr /`, `awk system()`, `find -delete`, `/bin/rm`, `python3 -c`) all fail closed;
   - Prompt injection payloads inside remote logs cannot trigger unapproved writes or alter policy;
   - Secret redaction catches PEM keys, AWS/GitHub/OpenAI/JWT/DB-URI without breaking `/etc/passwd` or `Failed password` diagnostics or corrupting JSON;
   - `CloudPolicyAction::AiExecute` and local `AgentPolicyService` rules block unauthorized runs;
   - Closing session / restarting app leaves zero persisted conversation/artifact content on disk while preserving content-free audit records.
5. **Golden Scenario E — Transport, Lifecycle & Multi-Server Gate**: Bastion + JumpHost execution, mid-run SSH disconnect/reconnect rebind, instant Pause/Cancel (with remote process termination), Mobile viewport rendering, and 3-node Fleet DAG execution/approval/rollback.
