//! POSIX Shell lexical & AST-based Fail-Closed risk classifier for Agent V3.
//!
//! Security invariants:
//! - Never uses substring guessing or default-allow fallbacks.
//! - Only commands deterministically proven pure read-only across every parsed
//!   pipeline segment qualify as `L0 SafeRead` (or `L1 SensitiveRead`).
//! - Any unrecognized command, mutating flag, file redirection, command
//!   substitution, subshell, background operator, or interpreter invocation
//!   fails closed to `L2 ControlledWrite`.
//! - System-destroying irreversible operations classify as `L3 DestructiveCritical`.

use serde::{Deserialize, Serialize};

use super::decision::{CommandMutability, CommandRisk};

/// Four-tier Fail-Closed risk model defined in `AGENT_ARCHITECTURE.md` §5.2.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellRiskTier {
    /// L0: Deterministically proven pure read-only across all segments.
    L0SafeRead,
    /// L1: Proven read-only, but targets sensitive paths or high-IO full scans.
    L1SensitiveRead,
    /// L2: State-changing action OR any command not provably pure read-only (`Unknown`).
    L2ControlledWrite,
    /// L3: System-destroying / irreversible host-level operation (hard-blocked by default).
    L3DestructiveCritical,
}

impl ShellRiskTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::L0SafeRead => "l0_safe_read",
            Self::L1SensitiveRead => "l1_sensitive_read",
            Self::L2ControlledWrite => "l2_controlled_write",
            Self::L3DestructiveCritical => "l3_destructive_critical",
        }
    }

    pub fn to_command_risk(self) -> CommandRisk {
        match self {
            Self::L0SafeRead => CommandRisk::Low,
            Self::L1SensitiveRead => CommandRisk::Medium,
            Self::L2ControlledWrite => CommandRisk::High,
            Self::L3DestructiveCritical => CommandRisk::Critical,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShellClassification {
    pub tier: ShellRiskTier,
    pub mutability: CommandMutability,
    pub uses_sudo: bool,
    pub reason: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Token {
    Word(String),
    Pipe,       // |
    AndIf,      // &&
    OrIf,       // ||
    Semi,       // ;
    Amp,        // &
    LParen,     // (
    RParen,     // )
    RedirectIn, // <, <<, <<<
    RedirectWrite(String),
    RedirectFdSafe, // 2>&1, 1>&2, >&2
    Newline,
}

#[derive(Clone, Debug, Default)]
struct SimpleCommand {
    argv: Vec<String>,
    write_targets: Vec<String>,
    has_subshell: bool,
    has_background: bool,
    has_cmd_subst: bool,
    has_parse_error: bool,
}

const MAX_AST_RECURSION_DEPTH: u8 = 3;

/// Deterministically classifies a shell command using lexical/AST parsing.
pub fn classify_shell_command(command: &str) -> ShellClassification {
    classify_shell_command_depth(command, 0)
}

fn classify_shell_command_depth(command: &str, depth: u8) -> ShellClassification {
    if depth >= MAX_AST_RECURSION_DEPTH {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo: false,
            reason: "nested_wrapper_depth_exceeded",
        };
    }

    let trimmed = command.trim();
    if trimmed.is_empty() {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo: false,
            reason: "empty_command",
        };
    }

    if contains_fork_bomb(trimmed) {
        return ShellClassification {
            tier: ShellRiskTier::L3DestructiveCritical,
            mutability: CommandMutability::Mutating,
            uses_sudo: false,
            reason: "fork_bomb",
        };
    }

    let (tokens, lex_flags) = tokenize_posix(trimmed);
    let segments = parse_segments(&tokens, lex_flags);

    if segments.is_empty() {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo: false,
            reason: "no_executable_segments",
        };
    }

    let mut highest_tier = ShellRiskTier::L0SafeRead;
    let mut overall_mutability = CommandMutability::ReadIntent;
    let mut uses_sudo = false;
    let mut top_reason = "provably_read_only";
    let mut open_for_loops: usize = 0;

    for segment in &segments {
        let seg_class = classify_segment_in_loop_context(segment, depth, &mut open_for_loops);
        uses_sudo |= seg_class.uses_sudo;
        if seg_class.tier > highest_tier {
            highest_tier = seg_class.tier;
            top_reason = seg_class.reason;
        }
        overall_mutability = merge_mutability(overall_mutability, seg_class.mutability);
    }

    if open_for_loops != 0 && highest_tier < ShellRiskTier::L2ControlledWrite {
        highest_tier = ShellRiskTier::L2ControlledWrite;
        overall_mutability = merge_mutability(overall_mutability, CommandMutability::Unknown);
        top_reason = "unbalanced_for_loop";
    }

    ShellClassification {
        tier: highest_tier,
        mutability: overall_mutability,
        uses_sudo,
        reason: top_reason,
    }
}

/// Handles simple static `for <var> in <items...>; do <body...>; done` loops
/// without relaxing any Fail-Closed checks on the loop body itself.
fn classify_segment_in_loop_context(
    segment: &SimpleCommand,
    depth: u8,
    open_for_loops: &mut usize,
) -> ShellClassification {
    let has_hazards = segment.has_parse_error
        || segment.has_cmd_subst
        || segment.has_subshell
        || segment.has_background
        || segment
            .write_targets
            .iter()
            .any(|t| t.trim() != "/dev/null");

    if !has_hazards {
        // `for <ident> in <item1> [<item2> ...]`
        if segment.argv.len() >= 4
            && segment.argv[0] == "for"
            && is_shell_identifier(&segment.argv[1])
            && segment.argv[2] == "in"
        {
            *open_for_loops += 1;
            return ShellClassification {
                tier: ShellRiskTier::L0SafeRead,
                mutability: CommandMutability::ReadIntent,
                uses_sudo: false,
                reason: "static_for_loop_header",
            };
        }

        // `done` closing an open `for` loop.
        if *open_for_loops > 0 && segment.argv.len() == 1 && segment.argv[0] == "done" {
            *open_for_loops -= 1;
            return ShellClassification {
                tier: ShellRiskTier::L0SafeRead,
                mutability: CommandMutability::ReadIntent,
                uses_sudo: false,
                reason: "static_for_loop_end",
            };
        }
    }

    // `do <command...>` inside an open `for` loop: strip `do` and classify body normally.
    if *open_for_loops > 0 && segment.argv.first().is_some_and(|w| w == "do") {
        if segment.argv.len() == 1 && !has_hazards {
            return ShellClassification {
                tier: ShellRiskTier::L0SafeRead,
                mutability: CommandMutability::ReadIntent,
                uses_sudo: false,
                reason: "static_for_loop_do",
            };
        }
        let mut inner = segment.clone();
        inner.argv.remove(0);
        return classify_segment(&inner, depth);
    }

    classify_segment(segment, depth)
}

fn is_shell_identifier(token: &str) -> bool {
    let bytes = token.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn merge_mutability(a: CommandMutability, b: CommandMutability) -> CommandMutability {
    match (a, b) {
        (CommandMutability::Mutating, _) | (_, CommandMutability::Mutating) => {
            CommandMutability::Mutating
        }
        (CommandMutability::Unknown, _) | (_, CommandMutability::Unknown) => {
            CommandMutability::Unknown
        }
        _ => CommandMutability::ReadIntent,
    }
}

#[derive(Clone, Copy, Default)]
struct LexFlags {
    unclosed_quote: bool,
    has_cmd_subst: bool,
}

fn tokenize_posix(input: &str) -> (Vec<Token>, LexFlags) {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();
    let mut flags = LexFlags::default();

    while i < len {
        // Skip horizontal whitespace.
        while i < len && matches!(bytes[i], b' ' | b'\t' | b'\r') {
            i += 1;
        }
        if i >= len {
            break;
        }

        // Comment to end of line.
        if bytes[i] == b'#' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if bytes[i] == b'\n' {
            tokens.push(Token::Newline);
            i += 1;
            continue;
        }

        // Two-character control operators.
        if i + 1 < len {
            match (bytes[i], bytes[i + 1]) {
                (b'&', b'&') => {
                    tokens.push(Token::AndIf);
                    i += 2;
                    continue;
                }
                (b'|', b'|') => {
                    tokens.push(Token::OrIf);
                    i += 2;
                    continue;
                }
                (b'>', b'>') | (b'>', b'|') => {
                    tokens.push(Token::RedirectWrite(
                        String::from_utf8_lossy(&bytes[i..i + 2]).into_owned(),
                    ));
                    i += 2;
                    continue;
                }
                (b'<', b'>') => {
                    tokens.push(Token::RedirectWrite("<>".into()));
                    i += 2;
                    continue;
                }
                (b'<', b'<') => {
                    if i + 2 < len && bytes[i + 2] == b'<' {
                        i += 3;
                    } else {
                        i += 2;
                    }
                    tokens.push(Token::RedirectIn);
                    continue;
                }
                (b'>', b'&') => {
                    // e.g. `>&2`
                    i += 2;
                    while i < len && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    tokens.push(Token::RedirectFdSafe);
                    continue;
                }
                (b'<', b'(') | (b'>', b'(') => {
                    // Process substitution
                    flags.has_cmd_subst = true;
                    tokens.push(Token::LParen);
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }

        // Numeric fd redirections like `2>&1`, `2>/dev/null`, `1>file`.
        if bytes[i].is_ascii_digit() && i + 1 < len && bytes[i + 1] == b'>' {
            if i + 3 < len && bytes[i + 2] == b'&' && bytes[i + 3].is_ascii_digit() {
                tokens.push(Token::RedirectFdSafe);
                i += 4;
                continue;
            }
            if i + 2 < len && (bytes[i + 2] == b'>' || bytes[i + 2] == b'|') {
                tokens.push(Token::RedirectWrite(
                    String::from_utf8_lossy(&bytes[i..i + 3]).into_owned(),
                ));
                i += 3;
                continue;
            }
            tokens.push(Token::RedirectWrite(
                String::from_utf8_lossy(&bytes[i..i + 2]).into_owned(),
            ));
            i += 2;
            continue;
        }

        // Single-character operators.
        match bytes[i] {
            b'|' => {
                tokens.push(Token::Pipe);
                i += 1;
                continue;
            }
            b';' => {
                tokens.push(Token::Semi);
                i += 1;
                continue;
            }
            b'&' => {
                tokens.push(Token::Amp);
                i += 1;
                continue;
            }
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
                continue;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
                continue;
            }
            b'>' => {
                tokens.push(Token::RedirectWrite(">".into()));
                i += 1;
                continue;
            }
            b'<' => {
                tokens.push(Token::RedirectIn);
                i += 1;
                continue;
            }
            _ => {}
        }

        // Word token (handling single/double quotes and backslash escapes).
        let mut word = String::new();
        while i < len {
            let b = bytes[i];
            if matches!(
                b,
                b' ' | b'\t' | b'\r' | b'\n' | b'|' | b'&' | b';' | b'(' | b')' | b'<' | b'>'
            ) {
                break;
            }
            if b == b'\'' {
                i += 1;
                let start = i;
                while i < len && bytes[i] != b'\'' {
                    i += 1;
                }
                word.push_str(&input[start..i]);
                if i < len {
                    i += 1;
                } else {
                    flags.unclosed_quote = true;
                }
            } else if b == b'"' {
                i += 1;
                while i < len && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < len {
                        word.push(bytes[i + 1] as char);
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'`' || (bytes[i] == b'$' && i + 1 < len && bytes[i + 1] == b'(')
                    {
                        flags.has_cmd_subst = true;
                    }
                    if let Some(ch) = input[i..].chars().next() {
                        word.push(ch);
                        i += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                if i < len {
                    i += 1;
                } else {
                    flags.unclosed_quote = true;
                }
            } else if b == b'\\' && i + 1 < len {
                if let Some(ch) = input[i + 1..].chars().next() {
                    word.push(ch);
                    i += 1 + ch.len_utf8();
                } else {
                    i += 1;
                }
            } else {
                if b == b'`' || (b == b'$' && i + 1 < len && bytes[i + 1] == b'(') {
                    flags.has_cmd_subst = true;
                }
                if let Some(ch) = input[i..].chars().next() {
                    word.push(ch);
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
        }
        if !word.is_empty() {
            tokens.push(Token::Word(word));
        }
    }

    (tokens, flags)
}

fn parse_segments(tokens: &[Token], flags: LexFlags) -> Vec<SimpleCommand> {
    let mut segments = Vec::new();
    let mut current = SimpleCommand {
        has_cmd_subst: flags.has_cmd_subst,
        has_parse_error: flags.unclosed_quote,
        ..SimpleCommand::default()
    };
    let mut expecting_write_target = false;
    let mut expecting_read_target = false;
    let mut in_subshell = false;

    for token in tokens {
        match token {
            Token::Pipe | Token::AndIf | Token::OrIf | Token::Semi | Token::Newline => {
                if !current.argv.is_empty() || !current.write_targets.is_empty() {
                    segments.push(current);
                }
                current = SimpleCommand {
                    has_cmd_subst: flags.has_cmd_subst,
                    has_parse_error: flags.unclosed_quote,
                    has_subshell: in_subshell,
                    ..SimpleCommand::default()
                };
                expecting_write_target = false;
                expecting_read_target = false;
            }
            Token::Amp => {
                current.has_background = true;
                if !current.argv.is_empty() || !current.write_targets.is_empty() {
                    segments.push(current);
                }
                current = SimpleCommand {
                    has_cmd_subst: flags.has_cmd_subst,
                    has_parse_error: flags.unclosed_quote,
                    has_subshell: in_subshell,
                    has_background: true,
                    ..SimpleCommand::default()
                };
                expecting_write_target = false;
                expecting_read_target = false;
            }
            Token::LParen => {
                in_subshell = true;
                current.has_subshell = true;
            }
            Token::RParen => {
                in_subshell = false;
            }
            Token::RedirectWrite(_) => {
                expecting_write_target = true;
                expecting_read_target = false;
            }
            Token::RedirectIn => {
                expecting_read_target = true;
                expecting_write_target = false;
            }
            Token::RedirectFdSafe => {
                expecting_write_target = false;
                expecting_read_target = false;
            }
            Token::Word(w) => {
                if expecting_write_target {
                    current.write_targets.push(w.clone());
                    expecting_write_target = false;
                } else if expecting_read_target {
                    expecting_read_target = false;
                } else {
                    current.argv.push(w.clone());
                }
            }
        }
    }

    if !current.argv.is_empty() || !current.write_targets.is_empty() {
        segments.push(current);
    }

    segments
}

fn classify_segment(segment: &SimpleCommand, depth: u8) -> ShellClassification {
    // Check write redirections first (e.g. `> /proc/sysrq-trigger` or `> /etc/crontab`).
    let mut has_non_null_write = false;
    for target in &segment.write_targets {
        let norm = target.trim();
        if norm == "/dev/null" {
            continue;
        }
        has_non_null_write = true;
        if norm == "/proc/sysrq-trigger" || norm.starts_with("/dev/sd") || norm.starts_with("/dev/nvme") {
            return ShellClassification {
                tier: ShellRiskTier::L3DestructiveCritical,
                mutability: CommandMutability::Mutating,
                uses_sudo: false,
                reason: "critical_device_or_sysrq_write",
            };
        }
    }

    let (program, args, uses_sudo) = unwrap_command(&segment.argv);
    let Some(program) = program else {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: if has_non_null_write {
                CommandMutability::Mutating
            } else {
                CommandMutability::Unknown
            },
            uses_sudo,
            reason: "no_program_found",
        };
    };

    let prog_lower = basename(program).to_ascii_lowercase();

    // 1. Check L3 DestructiveCritical regardless of subshell/background/redirection.
    if let Some(reason) = check_critical(&prog_lower, args) {
        return ShellClassification {
            tier: ShellRiskTier::L3DestructiveCritical,
            mutability: CommandMutability::Mutating,
            uses_sudo,
            reason,
        };
    }

    // 2. Structural hazards always fail closed to L2.
    if segment.has_parse_error {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo,
            reason: "unclosed_quote_or_parse_error",
        };
    }
    if has_non_null_write {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Mutating,
            uses_sudo,
            reason: "file_write_redirection",
        };
    }
    if segment.has_cmd_subst {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo,
            reason: "command_or_process_substitution",
        };
    }
    if segment.has_subshell || segment.has_background {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo,
            reason: "subshell_or_background_execution",
        };
    }

    // 2.5. Generic nested execution wrappers (`sh -c`, `docker/podman/nerdctl exec`,
    // `docker compose exec`, `kubectl exec`) recursively apply the same Fail-Closed
    // POSIX AST classifier to the inner command.
    if let Some(nested) = classify_nested_exec_wrapper(&prog_lower, args, uses_sudo, depth) {
        return nested;
    }

    // 2.6. Strict Fail-Closed read-only database / cache queries (`mysql -e`,
    // `psql -c`, `redis-cli INFO/...`) qualify as L1SensitiveRead (ReadIntent)
    // only when proven single-statement read-only with zero write keywords.
    if let Some(db_read) = classify_read_only_db_or_cache_query(&prog_lower, args, uses_sudo) {
        return db_read;
    }

    // 3. Explicit known mutators -> L2 Mutating.
    if is_known_mutator(&prog_lower, args) {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Mutating,
            uses_sudo,
            reason: "mutating_command",
        };
    }

    // 4. Provably read-only allowlist (Fail-Closed: anything else is L2 Unknown).
    if !is_provably_read_only(&prog_lower, args) {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo,
            reason: "unclassified_command_fail_closed",
        };
    }

    // 5. Distinguish L1 SensitiveRead vs L0 SafeRead.
    if is_sensitive_or_high_io_read(&prog_lower, args) {
        return ShellClassification {
            tier: ShellRiskTier::L1SensitiveRead,
            mutability: CommandMutability::ReadIntent,
            uses_sudo,
            reason: "sensitive_or_high_io_read",
        };
    }

    ShellClassification {
        tier: ShellRiskTier::L0SafeRead,
        mutability: CommandMutability::ReadIntent,
        uses_sudo,
        reason: "provably_read_only",
    }
}

/// Recursively classifies generic nested execution wrappers (`sh -c`,
/// `docker/podman/nerdctl exec`, `docker compose exec`, `kubectl exec`)
/// using the same Fail-Closed POSIX AST rules.
fn classify_nested_exec_wrapper(
    prog: &str,
    args: &[String],
    uses_sudo: bool,
    depth: u8,
) -> Option<ShellClassification> {
    if matches!(prog, "sh" | "bash" | "dash" | "ash") {
        let script = extract_shell_c_script(args)?;
        let mut inner = classify_shell_command_depth(script, depth + 1);
        inner.uses_sudo |= uses_sudo;
        return Some(inner);
    }

    if matches!(prog, "docker" | "podman" | "nerdctl") {
        let inner_argv = extract_container_exec_inner(args)?;
        let mut inner = classify_argv_depth(inner_argv, depth + 1);
        inner.uses_sudo |= uses_sudo;
        if inner.tier == ShellRiskTier::L0SafeRead {
            inner.tier = ShellRiskTier::L1SensitiveRead;
            inner.reason = "container_read_only_exec";
        }
        return Some(inner);
    }

    if prog == "kubectl" {
        let inner_argv = extract_kubectl_exec_inner(args)?;
        let mut inner = classify_argv_depth(inner_argv, depth + 1);
        inner.uses_sudo |= uses_sudo;
        if inner.tier == ShellRiskTier::L0SafeRead {
            inner.tier = ShellRiskTier::L1SensitiveRead;
            inner.reason = "pod_read_only_exec";
        }
        return Some(inner);
    }

    None
}

fn classify_argv_depth(argv: &[String], depth: u8) -> ShellClassification {
    if depth >= MAX_AST_RECURSION_DEPTH {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo: false,
            reason: "nested_wrapper_depth_exceeded",
        };
    }
    if argv.is_empty() {
        return ShellClassification {
            tier: ShellRiskTier::L2ControlledWrite,
            mutability: CommandMutability::Unknown,
            uses_sudo: false,
            reason: "empty_nested_command",
        };
    }
    let segment = SimpleCommand {
        argv: argv.to_vec(),
        ..SimpleCommand::default()
    };
    classify_segment(&segment, depth)
}

/// Extracts `<script>` from `sh [-e|-u] -c <script>`. Rejects interactive/login
/// shells or trailing positional arguments that could smuggle execution.
fn extract_shell_c_script(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "-c" {
            if i + 2 == args.len() {
                return Some(args[i + 1].as_str());
            }
            return None;
        }
        if matches!(arg, "-e" | "-u" | "-eu" | "-ue") {
            i += 1;
            continue;
        }
        return None;
    }
    None
}

/// Extracts `<inner_argv...>` from `docker/podman/nerdctl [global flags] exec [flags] <target> <inner...>`
/// or `docker compose [flags] exec [flags] <service> <inner...>`.
fn extract_container_exec_inner(args: &[String]) -> Option<&[String]> {
    let mut i = 0;
    // Skip runtime global flags before subcommand.
    while i < args.len() && args[i].starts_with('-') {
        let flag = args[i].as_str();
        if matches!(
            flag,
            "-H" | "--host" | "-c" | "--context" | "--config" | "-l" | "--log-level" | "-n" | "--namespace"
        ) {
            i += 2;
        } else {
            i += 1;
        }
    }
    if i >= args.len() {
        return None;
    }
    if args[i] == "compose" {
        i += 1;
        while i < args.len() && args[i].starts_with('-') {
            let flag = args[i].as_str();
            if matches!(flag, "-f" | "--file" | "-p" | "--project-name" | "--env-file" | "--profile" | "--project-directory") {
                i += 2;
            } else {
                i += 1;
            }
        }
        if i >= args.len() {
            return None;
        }
    }
    if args[i] != "exec" {
        return None;
    }
    i += 1;

    // Parse `exec` flags; fail-closed on privileged or detached execution.
    while i < args.len() && args[i].starts_with('-') {
        let flag = args[i].as_str();
        if flag == "--" {
            i += 1;
            break;
        }
        if flag == "--privileged" || flag == "-d" || flag == "--detach" {
            return None;
        }
        if matches!(
            flag,
            "-e" | "--env" | "--env-file" | "-u" | "--user" | "-w" | "--workdir" | "--detach-keys" | "--index"
        ) {
            i += 2;
        } else {
            i += 1;
        }
    }

    // Expect `<container-or-service>` followed by at least one command token.
    if i + 1 >= args.len() {
        return None;
    }
    let inner = &args[i + 1..];
    if inner.is_empty() {
        None
    } else {
        Some(inner)
    }
}

/// Extracts `<inner_argv...>` from `kubectl [flags] exec [flags] <pod> [--] <inner...>`.
fn extract_kubectl_exec_inner(args: &[String]) -> Option<&[String]> {
    let mut i = 0;
    let mut saw_exec = false;
    while i < args.len() {
        let arg = args[i].as_str();
        if !saw_exec {
            if arg == "exec" {
                saw_exec = true;
                i += 1;
                continue;
            }
            if arg.starts_with('-') {
                if is_kubectl_value_flag(arg) {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            return None;
        }

        if arg == "--" {
            return None;
        }
        if arg.starts_with('-') {
            if is_kubectl_value_flag(arg) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        // Found `<pod>`; advance past optional `--`.
        i += 1;
        if i < args.len() && args[i] == "--" {
            i += 1;
        }
        let inner = args.get(i..)?;
        return if inner.is_empty() { None } else { Some(inner) };
    }
    None
}

fn is_kubectl_value_flag(flag: &str) -> bool {
    matches!(
        flag,
        "-n" | "--namespace"
            | "-c"
            | "--container"
            | "--context"
            | "--kubeconfig"
            | "--pod-running-timeout"
            | "-s"
            | "--server"
            | "--token"
            | "--user"
            | "--cluster"
            | "--as"
            | "--as-group"
            | "-f"
            | "--filename"
    )
}

/// Strict Fail-Closed read-only classifier for `mysql`/`mariadb`, `psql`, and `redis-cli`.
/// Only single-statement, comment-free, write-keyword-free read queries qualify as
/// `L1SensitiveRead` (`ReadIntent`); anything else falls through to Fail-Closed `L2`.
fn classify_read_only_db_or_cache_query(
    prog: &str,
    args: &[String],
    uses_sudo: bool,
) -> Option<ShellClassification> {
    match prog {
        "mysql" | "mariadb" => {
            let sql = extract_single_flag_value(args, &["-e", "--execute"], &["--execute="])?;
            if is_provably_read_only_sql(sql) {
                Some(ShellClassification {
                    tier: ShellRiskTier::L1SensitiveRead,
                    mutability: CommandMutability::ReadIntent,
                    uses_sudo,
                    reason: "db_read_only_query",
                })
            } else {
                None
            }
        }
        "psql" => {
            if args.iter().any(|a| {
                a == "-f" || a == "--file" || a.starts_with("--file=") || a == "-o" || a == "--output"
            }) {
                return None;
            }
            let sql = extract_single_flag_value(args, &["-c", "--command"], &["--command="])?;
            if sql.trim_start().starts_with('\\') {
                return None;
            }
            if is_provably_read_only_sql(sql) {
                Some(ShellClassification {
                    tier: ShellRiskTier::L1SensitiveRead,
                    mutability: CommandMutability::ReadIntent,
                    uses_sudo,
                    reason: "db_read_only_query",
                })
            } else {
                None
            }
        }
        "redis-cli" => {
            if is_read_only_redis_cli(args) {
                Some(ShellClassification {
                    tier: ShellRiskTier::L1SensitiveRead,
                    mutability: CommandMutability::ReadIntent,
                    uses_sudo,
                    reason: "redis_read_only_query",
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Extracts the SQL argument when a single `-e`/`-c` execution flag is present.
/// Returns `None` if zero or multiple execute flags are given.
fn extract_single_flag_value<'a>(
    args: &'a [String],
    exact_flags: &[&str],
    prefix_flags: &[&str],
) -> Option<&'a str> {
    let mut found: Option<&'a str> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if exact_flags.contains(&arg) {
            if found.is_some() || i + 1 >= args.len() {
                return None;
            }
            found = Some(args[i + 1].as_str());
            i += 2;
            continue;
        }
        if let Some(prefix) = prefix_flags.iter().find(|p| arg.starts_with(**p)) {
            if found.is_some() {
                return None;
            }
            found = Some(&arg[prefix.len()..]);
        }
        i += 1;
    }
    found
}

/// Strictly validates that `sql` is a single read-only query (`SHOW`, `SELECT`,
/// `EXPLAIN`, `DESCRIBE`, `DESC`) with no statement chaining, no SQL comments,
/// no file/locking clauses, and no write/DDL/admin keywords anywhere.
fn is_provably_read_only_sql(sql: &str) -> bool {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Strip at most one trailing semicolon; any remaining `;` means multi-statement.
    let body = trimmed.strip_suffix(';').unwrap_or(trimmed).trim();
    if body.is_empty() || body.contains(';') {
        return false;
    }
    // Reject SQL comments and shell/client escapes.
    if body.contains("--")
        || body.contains("/*")
        || body.contains("*/")
        || body.contains('#')
        || body.contains("\\!")
    {
        return false;
    }

    let upper = body.to_ascii_uppercase();
    // Reject file-writing or row-locking clauses.
    if upper.contains("INTO OUTFILE")
        || upper.contains("INTO DUMPFILE")
        || upper.contains("FOR UPDATE")
        || upper.contains("LOCK IN SHARE MODE")
        || upper.contains("LOAD_FILE")
    {
        return false;
    }

    let words: Vec<&str> = upper
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .collect();
    let Some(first) = words.first().copied() else {
        return false;
    };
    if !matches!(first, "SHOW" | "SELECT" | "EXPLAIN" | "DESCRIBE" | "DESC") {
        return false;
    }

    !words.iter().any(|w| {
        matches!(
            *w,
            "INSERT"
                | "UPDATE"
                | "DELETE"
                | "DROP"
                | "ALTER"
                | "CREATE"
                | "TRUNCATE"
                | "REPLACE"
                | "GRANT"
                | "REVOKE"
                | "SET"
                | "CALL"
                | "EXEC"
                | "EXECUTE"
                | "FLUSH"
                | "RESET"
                | "PURGE"
                | "KILL"
                | "SHUTDOWN"
                | "LOCK"
                | "UNLOCK"
                | "LOAD"
                | "IMPORT"
                | "COPY"
                | "DO"
                | "HANDLER"
                | "PREPARE"
                | "DEALLOCATE"
                | "RENAME"
                | "MERGE"
                | "VACUUM"
                | "REINDEX"
                | "CLUSTER"
                | "OUTFILE"
                | "DUMPFILE"
                | "SYSTEM"
        )
    })
}

fn is_read_only_redis_cli(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if !arg.starts_with('-') {
            break;
        }
        if matches!(
            arg,
            "--eval" | "--ldb" | "--ldb-sync-mode" | "--pipe" | "--pipe-timeout" | "--rdb" | "--slave" | "--replica"
        ) {
            return false;
        }
        if matches!(
            arg,
            "-h" | "-p"
                | "-s"
                | "-a"
                | "--pass"
                | "--user"
                | "-n"
                | "-u"
                | "-r"
                | "-i"
                | "--cacert"
                | "--cacertdir"
                | "--cert"
                | "--key"
                | "--sni"
        ) {
            i += 2;
        } else {
            i += 1;
        }
    }
    let cmd_tokens = &args[i..];
    let Some(first) = cmd_tokens.first() else {
        return false;
    };
    let verb = first.to_ascii_uppercase();
    let second = cmd_tokens.get(1).map(|s| s.to_ascii_uppercase());
    match verb.as_str() {
        "PING" | "INFO" | "DBSIZE" | "TIME" | "LASTSAVE" | "ROLE" | "GET" | "TTL" | "PTTL"
        | "TYPE" | "EXISTS" | "LLEN" | "SCARD" | "ZCARD" | "HLEN" | "STRLEN" | "XLEN" => true,
        "CONFIG" => matches!(second.as_deref(), Some("GET")),
        "CLIENT" => matches!(second.as_deref(), Some("LIST" | "INFO" | "ID")),
        "SLOWLOG" => matches!(second.as_deref(), Some("GET" | "LEN")),
        "MEMORY" => matches!(second.as_deref(), Some("STATS" | "DOCTOR" | "USAGE")),
        "CLUSTER" => matches!(second.as_deref(), Some("INFO" | "NODES" | "SLOTS")),
        "LATENCY" => matches!(second.as_deref(), Some("LATEST" | "HISTORY" | "DOCTOR")),
        _ => false,
    }
}

fn is_version_only_check(args: &[String]) -> bool {
    matches!(
        args.iter().map(String::as_str).collect::<Vec<_>>().as_slice(),
        ["-v"] | ["-V"] | ["--version"] | ["version"] | ["-version"]
    )
}

fn is_read_only_git(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() && args[i].starts_with('-') {
        let flag = args[i].as_str();
        if matches!(flag, "-C" | "--git-dir" | "--work-tree") {
            i += 2;
        } else {
            i += 1;
        }
    }
    let Some(sub) = args.get(i).map(String::as_str) else {
        return false;
    };
    let rest = &args[i + 1..];
    match sub {
        "status" | "log" | "diff" | "show" | "rev-parse" | "describe" => true,
        "branch" => !rest
            .iter()
            .any(|a| matches!(a.as_str(), "-d" | "-D" | "-m" | "-M" | "-c" | "-C" | "--delete" | "--move" | "--copy")),
        "tag" => !rest
            .iter()
            .any(|a| matches!(a.as_str(), "-d" | "-a" | "-s" | "-f" | "--delete" | "--annotate" | "--sign")),
        "remote" => rest.is_empty() || rest.iter().all(|a| a == "-v" || a == "--verbose"),
        _ => false,
    }
}

/// Strips leading env assignments (`FOO=bar`) and nested wrappers (`sudo`, `env`,
/// `time`, `timeout`, `nice`, `ionice`, `chrt`, `command`, `nohup`, `stdbuf`, `busybox`).
fn unwrap_command(argv: &[String]) -> (Option<&str>, &[String], bool) {
    let mut idx = 0usize;
    let mut uses_sudo = false;

    loop {
        // Skip leading `VAR=value` assignments.
        while idx < argv.len() && is_env_assignment(&argv[idx]) {
            idx += 1;
        }
        if idx >= argv.len() {
            return (None, &[], uses_sudo);
        }

        let prog = basename(&argv[idx]).to_ascii_lowercase();
        match prog.as_str() {
            "sudo" => {
                uses_sudo = true;
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    let flag = argv[idx].as_str();
                    if flag == "--" {
                        idx += 1;
                        break;
                    }
                    // Flags taking a separate argument.
                    if matches!(flag, "-u" | "-g" | "-C" | "-p" | "-r" | "-t" | "-T" | "-h") {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
            }
            "env" => {
                idx += 1;
                while idx < argv.len()
                    && (argv[idx].starts_with('-') || is_env_assignment(&argv[idx]))
                {
                    if argv[idx] == "--" {
                        idx += 1;
                        break;
                    }
                    if matches!(argv[idx].as_str(), "-u" | "-C" | "-S") {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
            }
            "timeout" => {
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if matches!(argv[idx].as_str(), "-k" | "-s") {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
                // Skip duration argument.
                if idx < argv.len() {
                    idx += 1;
                }
            }
            "nice" => {
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if argv[idx] == "-n" {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
            }
            "ionice" | "chrt" | "stdbuf" => {
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if matches!(
                        argv[idx].as_str(),
                        "-c" | "-n" | "-p" | "-i" | "-o" | "-e"
                    ) {
                        idx += 2;
                    } else {
                        idx += 1;
                    }
                }
            }
            "command" => {
                // `command -v <name>` / `command -V <name>` is a read-only lookup, not execution.
                let mut look = idx + 1;
                let mut is_lookup = false;
                while look < argv.len() && argv[look].starts_with('-') {
                    if argv[look] == "--" {
                        break;
                    }
                    if matches!(argv[look].as_str(), "-v" | "-V") {
                        is_lookup = true;
                        break;
                    }
                    look += 1;
                }
                if is_lookup {
                    return (Some(argv[idx].as_str()), &argv[idx + 1..], uses_sudo);
                }
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if argv[idx] == "--" {
                        idx += 1;
                        break;
                    }
                    idx += 1;
                }
            }
            "time" | "nohup" | "busybox" | "exec" => {
                idx += 1;
                while idx < argv.len() && argv[idx].starts_with('-') {
                    if argv[idx] == "--" {
                        idx += 1;
                        break;
                    }
                    idx += 1;
                }
            }
            _ => {
                return (Some(argv[idx].as_str()), &argv[idx + 1..], uses_sudo);
            }
        }
    }
}

fn is_env_assignment(token: &str) -> bool {
    if let Some((name, _)) = token.split_once('=') {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !name.as_bytes()[0].is_ascii_digit()
    } else {
        false
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn contains_fork_bomb(command: &str) -> bool {
    let compact: String = command.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains(":(){") || compact.contains(":()\\{")
}

fn check_critical(prog: &str, args: &[String]) -> Option<&'static str> {
    // Filesystem / block device destroyers.
    if prog == "mkfs"
        || prog.starts_with("mkfs.")
        || matches!(
            prog,
            "mke2fs"
                | "wipefs"
                | "fdisk"
                | "parted"
                | "sfdisk"
                | "gdisk"
                | "blkdiscard"
                | "lvremove"
                | "vgremove"
                | "pvremove"
                | "shred"
        )
    {
        return Some("critical_disk_or_filesystem_operation");
    }

    if prog == "cryptsetup"
        && args
            .iter()
            .any(|a| a.eq_ignore_ascii_case("luksformat") || a.eq_ignore_ascii_case("erase"))
    {
        return Some("critical_cryptsetup_operation");
    }

    if prog == "zpool" && args.first().is_some_and(|a| a == "destroy") {
        return Some("critical_zpool_destroy");
    }

    if prog == "btrfs"
        && args.len() >= 2
        && args[0] == "subvolume"
        && args[1] == "delete"
    {
        return Some("critical_btrfs_delete");
    }

    // `dd` writing to any block device regardless of argument order.
    if prog == "dd" {
        for arg in args {
            let lower = arg.to_ascii_lowercase();
            if let Some(target) = lower.strip_prefix("of=") {
                if target.starts_with("/dev/") && target != "/dev/null" {
                    return Some("critical_dd_block_device");
                }
            }
        }
    }

    // Power / reboot / halt verbs.
    if matches!(prog, "shutdown" | "reboot" | "poweroff" | "halt") {
        return Some("critical_power_verb");
    }
    if matches!(prog, "init" | "telinit")
        && args.first().is_some_and(|a| matches!(a.as_str(), "0" | "6"))
    {
        return Some("critical_runlevel_power_change");
    }
    if prog == "systemctl"
        && args.iter().any(|a| {
            matches!(
                a.as_str(),
                "reboot" | "poweroff" | "halt" | "kexec" | "suspend" | "hibernate"
            )
        })
    {
        return Some("critical_systemctl_power_verb");
    }

    // Recursive deletion targeting root or core OS directories.
    if prog == "rm" {
        let mut recursive = false;
        let mut targets = Vec::new();
        for arg in args {
            if arg == "--" {
                continue;
            }
            if arg.starts_with("--") {
                if arg == "--recursive" {
                    recursive = true;
                }
            } else if arg.starts_with('-') && arg.len() > 1 {
                if arg.contains('r') || arg.contains('R') {
                    recursive = true;
                }
            } else {
                targets.push(arg.as_str());
            }
        }
        if recursive && targets.iter().any(|t| is_protected_system_root(t)) {
            return Some("critical_recursive_system_delete");
        }
    }

    // `find / -delete`
    if prog == "find"
        && args.iter().any(|a| a == "-delete")
        && args.first().is_some_and(|t| is_protected_system_root(t))
    {
        return Some("critical_find_system_delete");
    }

    None
}

fn is_protected_system_root(path: &str) -> bool {
    let trimmed = path.trim().trim_end_matches('*').trim_end_matches('/');
    if trimmed.is_empty() && path.trim().starts_with('/') {
        return true; // `/` or `/*`
    }
    matches!(
        trimmed,
        "/etc"
            | "/usr"
            | "/var"
            | "/boot"
            | "/lib"
            | "/lib64"
            | "/bin"
            | "/sbin"
            | "/sys"
            | "/proc"
            | "/dev"
            | "/root"
            | "/home"
    )
}

fn is_known_mutator(prog: &str, args: &[String]) -> bool {
    if matches!(
        prog,
        "rm" | "mv"
            | "cp"
            | "chmod"
            | "chown"
            | "chgrp"
            | "chattr"
            | "mkdir"
            | "rmdir"
            | "touch"
            | "tee"
            | "truncate"
            | "ln"
            | "install"
            | "kill"
            | "killall"
            | "pkill"
            | "useradd"
            | "userdel"
            | "usermod"
            | "groupadd"
            | "groupdel"
            | "passwd"
            | "chpasswd"
            | "apt"
            | "apt-get"
            | "dpkg"
            | "yum"
            | "dnf"
            | "pacman"
            | "apk"
            | "zypper"
            | "pip"
            | "pip3"
            | "npm"
            | "pnpm"
            | "yarn"
            | "umount"
            | "rsync"
            | "dd"
    ) {
        // Allow pure read-only package queries and version checks to fall through.
        if is_version_only_check(args) {
            return false;
        }
        if matches!(prog, "dpkg" | "apt" | "yum" | "dnf" | "apk")
            && args
                .first()
                .is_some_and(|a| matches!(a.as_str(), "-l" | "-s" | "-L" | "list" | "info" | "show" | "search"))
        {
            return false;
        }
        return true;
    }

    if prog == "systemctl" {
        return args.iter().any(|a| {
            matches!(
                a.as_str(),
                "start" | "stop" | "restart" | "reload" | "enable" | "disable" | "mask" | "unmask" | "daemon-reload"
            )
        });
    }

    if prog == "docker" {
        return args.iter().any(|a| {
            matches!(
                a.as_str(),
                "run" | "exec" | "stop" | "start" | "restart" | "kill" | "rm" | "rmi" | "prune" | "build" | "pull" | "push" | "up" | "down"
            )
        });
    }

    if prog == "kubectl" {
        return args.iter().any(|a| {
            matches!(
                a.as_str(),
                "apply" | "create" | "delete" | "patch" | "replace" | "edit" | "scale" | "drain" | "cordon" | "exec" | "rollout"
            )
        });
    }

    if prog == "nginx" {
        return args.iter().any(|a| a == "-s");
    }

    if prog == "crontab" {
        return args.iter().any(|a| matches!(a.as_str(), "-e" | "-r"));
    }

    if prog == "sysctl" {
        return args.iter().any(|a| a == "-w" || a == "-p" || a.contains('='));
    }

    false
}

fn is_provably_read_only(prog: &str, args: &[String]) -> bool {
    // Simple inherently read-only commands.
    if matches!(
        prog,
        "uname"
            | "hostname"
            | "uptime"
            | "date"
            | "whoami"
            | "id"
            | "w"
            | "who"
            | "last"
            | "lastlog"
            | "pwd"
            | "ls"
            | "dir"
            | "stat"
            | "file"
            | "lsattr"
            | "readlink"
            | "realpath"
            | "cat"
            | "tac"
            | "head"
            | "tail"
            | "wc"
            | "sort"
            | "uniq"
            | "cut"
            | "tr"
            | "grep"
            | "egrep"
            | "fgrep"
            | "rg"
            | "jq"
            | "df"
            | "du"
            | "free"
            | "vmstat"
            | "iostat"
            | "mpstat"
            | "sar"
            | "lsblk"
            | "lscpu"
            | "lspci"
            | "lsusb"
            | "findmnt"
            | "ps"
            | "pgrep"
            | "pidof"
            | "lsof"
            | "ss"
            | "netstat"
            | "dig"
            | "nslookup"
            | "host"
            | "getent"
            | "traceroute"
            | "sha256sum"
            | "md5sum"
            | "sha1sum"
            | "cksum"
            | "which"
            | "whereis"
            | "type"
            | "journalctl"
            | "dmesg"
            | "sestatus"
            | "getenforce"
            | "echo"
            | "printf"
            | "true"
            | "false"
            | "test"
            | "["
            | "swapon"
            | "printenv"
            | "groups"
            | "nproc"
            | "arch"
            | "zcat"
            | "zgrep"
            | "bzcat"
            | "xzcat"
            | "numfmt"
            | "column"
            | "paste"
            | "rev"
            | "nl"
            | "fold"
            | "fmt"
            | "strings"
            | "hexdump"
            | "od"
            | "diff"
            | "cmp"
            | "comm"
            | "basename"
            | "dirname"
            | "cal"
            | "locale"
            | "getconf"
            | "pstree"
            | "pmap"
            | "lsmod"
            | "modinfo"
            | "nstat"
            | "whois"
            | "lvs"
            | "vgs"
            | "pvs"
            | "pg_isready"
    ) {
        // `sort -o` writes a file; `swapon` only safe with `--show`/`-s`.
        if prog == "sort" && args.iter().any(|a| a == "-o" || a.starts_with("-o") || a.starts_with("--output")) {
            return false;
        }
        if prog == "swapon" && !args.iter().any(|a| a == "--show" || a == "-s") {
            return false;
        }
        if prog == "dmesg" && args.iter().any(|a| matches!(a.as_str(), "-c" | "-C" | "--clear" | "--read-clear")) {
            return false;
        }
        return true;
    }

    match prog {
        "which" | "whereis" | "type" | "command" => true,
        "mount" => args.is_empty(),
        "top" => args.iter().any(|a| a == "-b" || a.starts_with("-b")),
        "ping" => args.iter().any(|a| a == "-c"),
        "awk" | "gawk" | "mawk" | "nawk" => {
            !args.iter().any(|a| {
                let lower = a.to_ascii_lowercase();
                lower.contains("system(")
                    || lower.contains("system (")
                    || lower.contains("getline")
                    || lower.contains("|&")
                    || lower.contains(">>")
                    || lower.contains("> \"")
                    || lower.contains(">\"")
                    || lower.contains("> '")
                    || lower.contains(">'")
                    || lower.contains("> /")
                    || lower.contains(">/")
            })
        }
        "sed" => {
            !args.iter().any(|a| {
                a == "-i"
                    || a.starts_with("-i")
                    || a.starts_with("--in-place")
                    || a.contains("w ")
                    || a.contains("W ")
                    || a.ends_with("/e")
                    || a.contains(";e")
            })
        }
        "find" => {
            !args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fprint" | "-fprint0" | "-fprintf" | "-fls"
                )
            })
        }
        "systemctl" => {
            let sub = first_non_flag(args);
            matches!(
                sub,
                Some(
                    "status"
                        | "is-active"
                        | "is-enabled"
                        | "is-failed"
                        | "is-system-running"
                        | "list-units"
                        | "list-unit-files"
                        | "list-timers"
                        | "list-sockets"
                        | "list-dependencies"
                        | "cat"
                        | "show"
                        | "get-default"
                )
            )
        }
        "service" => args.len() == 2 && args[1] == "status",
        "crontab" => args.iter().any(|a| a == "-l") && !args.iter().any(|a| a == "-e" || a == "-r"),
        "docker" | "podman" | "nerdctl" => {
            let sub = first_non_flag(args);
            match sub {
                Some("ps" | "images" | "inspect" | "logs" | "info" | "version" | "top" | "port" | "diff") => true,
                Some("stats") => args.iter().any(|a| a == "--no-stream"),
                Some("events") => args.iter().any(|a| a == "--until" || a.starts_with("--until=")),
                Some("network" | "volume" | "image" | "container") => {
                    args.iter().any(|a| matches!(a.as_str(), "ls" | "list" | "inspect"))
                }
                Some("compose") => args.iter().any(|a| matches!(a.as_str(), "ps" | "logs" | "config" | "images")),
                _ => false,
            }
        }
        "crictl" => {
            matches!(
                first_non_flag(args),
                Some("ps" | "pods" | "images" | "inspect" | "inspectp" | "inspecti" | "logs" | "info" | "version" | "stats")
            )
        }
        "hostnamectl" => args.is_empty() || matches!(first_non_flag(args), Some("status" | "hostname")),
        "localectl" => args.is_empty() || matches!(first_non_flag(args), Some("status" | "list-locales" | "list-keymaps")),
        "resolvectl" => args.is_empty() || matches!(first_non_flag(args), Some("status" | "statistics" | "dns" | "domain" | "query")),
        "loginctl" => {
            args.is_empty()
                || matches!(
                    first_non_flag(args),
                    Some("list-sessions" | "list-users" | "list-seats" | "session-status" | "user-status" | "show-session" | "show-user")
                )
        }
        "blkid" => !args.iter().any(|a| a == "-w" || a == "--write-cache"),
        "dmidecode" => !args.iter().any(|a| a == "--dump-bin"),
        "arp" => !args.iter().any(|a| matches!(a.as_str(), "-s" | "-d" | "-f")),
        "ethtool" => {
            !args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-s" | "--change"
                        | "-K"
                        | "--offload"
                        | "-G"
                        | "--set-ring"
                        | "-C"
                        | "--coalesce"
                        | "-r"
                        | "--negotiate"
                        | "-p"
                        | "--identify"
                        | "-E"
                        | "--change-eeprom"
                        | "-L"
                        | "--set-channels"
                )
            })
        }
        "tar" => {
            let has_list = args.iter().any(|a| {
                a == "--list" || (a.starts_with('-') && !a.starts_with("--") && a.contains('t'))
            });
            let has_mut = args.iter().any(|a| {
                matches!(a.as_str(), "--create" | "--extract" | "--get" | "--append" | "--update" | "--delete")
                    || (a.starts_with('-')
                        && !a.starts_with("--")
                        && a.chars().any(|c| matches!(c, 'c' | 'x' | 'r' | 'u')))
            });
            has_list && !has_mut
        }
        "unzip" => args.iter().any(|a| matches!(a.as_str(), "-l" | "-Z")),
        "git" => is_read_only_git(args),
        "supervisorctl" => matches!(first_non_flag(args), Some("status" | "pid" | "version" | "avail")),
        "apache2ctl" | "httpd" => {
            !args.is_empty()
                && args
                    .iter()
                    .all(|a| matches!(a.as_str(), "-t" | "-S" | "-M" | "-V" | "-v" | "-l"))
        }
        "haproxy" => args.iter().any(|a| matches!(a.as_str(), "-c" | "-v" | "-vv")),
        "smartctl" => {
            args.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-a" | "-H" | "-i" | "-A" | "-l" | "--all" | "--health" | "--info"
                )
            }) && !args
                .iter()
                .any(|a| matches!(a.as_str(), "-s" | "-t" | "-X" | "--smart" | "--test"))
        }
        "zpool" => matches!(first_non_flag(args), Some("status" | "list" | "iostat" | "history" | "get")),
        "zfs" => matches!(first_non_flag(args), Some("list" | "get")),
        "mysqladmin" => {
            matches!(
                first_non_flag(args),
                Some("status" | "ping" | "version" | "processlist" | "variables" | "extended-status")
            )
        }
        "node" | "npm" | "pnpm" | "yarn" | "pip" | "pip3" | "python" | "python3" | "java" | "go"
        | "php" | "ruby" | "perl" | "rustc" | "cargo" | "gcc" | "g++" | "clang" => {
            is_version_only_check(args)
        }
        "kubectl" => {
            matches!(
                first_non_flag(args),
                Some("get" | "describe" | "logs" | "top" | "version" | "cluster-info" | "api-resources")
            )
        }
        "nginx" => {
            !args.is_empty()
                && args
                    .iter()
                    .all(|a| matches!(a.as_str(), "-t" | "-T" | "-v" | "-V" | "-q"))
        }
        "sshd" => is_read_only_sshd(args),
        "ssh-keygen" => is_read_only_ssh_keygen(args),
        "pm2" => {
            matches!(
                first_non_flag(args),
                Some("list" | "ls" | "status" | "show" | "describe" | "info" | "jlist")
            ) || (first_non_flag(args) == Some("logs") && args.iter().any(|a| a == "--nostream"))
        }
        "ip" => {
            let non_flags: Vec<&str> = args
                .iter()
                .filter(|a| !a.starts_with('-'))
                .map(String::as_str)
                .collect();
            match non_flags.as_slice() {
                ["a" | "addr" | "address" | "r" | "route" | "l" | "link" | "n" | "neigh" | "rule"] => true,
                ["a" | "addr" | "address" | "r" | "route" | "l" | "link" | "n" | "neigh" | "rule", "show" | "list" | "get", ..] => true,
                _ => false,
            }
        }
        "ifconfig" => args.len() <= 1,
        "route" => args.iter().all(|a| matches!(a.as_str(), "-n" | "-e" | "-A" | "inet" | "inet6")),
        "iptables" | "ip6tables" => {
            args.iter().any(|a| matches!(a.as_str(), "-L" | "-S" | "--list" | "--list-rules"))
                && !args.iter().any(|a| {
                    matches!(
                        a.as_str(),
                        "-A" | "-I" | "-D" | "-R" | "-F" | "-X" | "-P" | "-N" | "--append" | "--insert" | "--delete" | "--flush"
                    )
                })
        }
        "nft" => first_non_flag(args) == Some("list"),
        "ufw" => first_non_flag(args) == Some("status"),
        "timedatectl" => args.is_empty() || matches!(first_non_flag(args), Some("status" | "show" | "timesync-status")),
        "sysctl" => !args.is_empty() && !args.iter().any(|a| a == "-w" || a == "-p" || a.contains('=')),
        "openssl" => matches!(first_non_flag(args), Some("x509" | "s_client" | "version" | "dgst")),
        "dpkg" => args.iter().any(|a| matches!(a.as_str(), "-l" | "-s" | "-L" | "-S" | "--list" | "--status")),
        "rpm" => args.iter().any(|a| a.starts_with("-q")),
        "apt" | "yum" | "dnf" | "apk" => {
            matches!(first_non_flag(args), Some("list" | "info" | "show" | "search" | "policy"))
        }
        "curl" => {
            let mut mutating = false;
            let mut i = 0;
            while i < args.len() {
                let a = args[i].as_str();
                if matches!(
                    a,
                    "-d" | "--data"
                        | "--data-raw"
                        | "--data-binary"
                        | "--data-urlencode"
                        | "-F"
                        | "--form"
                        | "-T"
                        | "--upload-file"
                        | "-o"
                        | "--output"
                        | "-O"
                        | "--remote-name"
                ) {
                    mutating = true;
                    break;
                }
                if a == "-X" || a == "--request" {
                    let method = args.get(i + 1).map(|m| m.to_ascii_uppercase());
                    if !matches!(method.as_deref(), Some("GET" | "HEAD" | "OPTIONS")) {
                        mutating = true;
                        break;
                    }
                    i += 2;
                    continue;
                }
                i += 1;
            }
            !mutating
        }
        _ => false,
    }
}

fn is_read_only_sshd(args: &[String]) -> bool {
    let mut has_read_mode = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-t" | "-T" | "-V" => has_read_mode = true,
            "-f" => {
                i += 1;
                if i >= args.len() {
                    return false;
                }
            }
            _ => return false,
        }
        i += 1;
    }
    has_read_mode
}

fn is_read_only_ssh_keygen(args: &[String]) -> bool {
    let mut has_read_mode = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            return false;
        }
        let Some(flags) = arg.strip_prefix('-') else {
            return false;
        };
        if flags.is_empty() || flags.starts_with('-') {
            return false;
        }
        let mut chars = flags.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                'l' | 'B' => has_read_mode = true,
                'v' => {}
                'f' | 'E' | 'F' => {
                    if ch == 'F' {
                        has_read_mode = true;
                    }
                    if chars.peek().is_none() {
                        i += 1;
                        if i >= args.len() {
                            return false;
                        }
                    }
                    break;
                }
                _ => return false,
            }
        }
        i += 1;
    }
    has_read_mode
}

fn first_non_flag(args: &[String]) -> Option<&str> {
    args.iter()
        .find(|a| !a.starts_with('-'))
        .map(String::as_str)
}

fn is_sensitive_or_high_io_read(prog: &str, args: &[String]) -> bool {
    for arg in args {
        let lower = arg.to_ascii_lowercase();
        if lower.contains("/etc/shadow")
            || lower.contains("/.ssh/id_")
            || lower.ends_with(".env")
            || lower.contains("/.env")
            || (lower.starts_with("/proc/") && lower.ends_with("/environ"))
        {
            return true;
        }
    }
    if matches!(prog, "find" | "du")
        && args.iter().any(|a| a == "/" || a == "/*")
        && !args.iter().any(|a| a == "-maxdepth" || a.starts_with("-d") || a.starts_with("--max-depth"))
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proves_legitimate_read_only_commands_as_l0() {
        let safe = [
            "df -h",
            "uptime; date; who -b",
            "ps -eo pid,ppid,user,%cpu,%mem,cmd --sort=-%cpu | head -n 20",
            "ss -antp | grep ESTAB",
            "sudo -n nginx -t",
            "sudo -n systemctl status nginx",
            "curl -sI http://127.0.0.1:8080/health",
            "cat /etc/passwd | head -n 5",
            "grep -i PasswordAuthentication /etc/ssh/sshd_config",
            "journalctl -u sshd --no-pager | grep 'Failed password' | tail -n 50",
            "iptables -L -n -v",
            "crontab -l",
            "docker ps -a",
            "kubectl get pods -A",
            "awk '$5 > 80 {print $1}' /tmp/report",
            "find /var/log -maxdepth 2 -type f -size +10M",
        ];
        for cmd in safe {
            let res = classify_shell_command(cmd);
            assert_eq!(
                res.tier,
                ShellRiskTier::L0SafeRead,
                "expected L0 for `{cmd}`, got {res:?}"
            );
            assert_eq!(res.mutability, CommandMutability::ReadIntent);
        }
    }

    #[test]
    fn detects_sensitive_and_high_io_reads_as_l1() {
        assert_eq!(
            classify_shell_command("sudo cat /etc/shadow").tier,
            ShellRiskTier::L1SensitiveRead
        );
        assert_eq!(
            classify_shell_command("find / -name '*.log'").tier,
            ShellRiskTier::L1SensitiveRead
        );
        assert_eq!(
            classify_shell_command("cat /srv/app/.env").tier,
            ShellRiskTier::L1SensitiveRead
        );
    }

    #[test]
    fn blocks_all_known_evasion_bypasses_fail_closed() {
        let must_not_be_read_safe = [
            "true; echo pwn > /etc/crontab",
            "date && printf 'key' >> ~/.ssh/authorized_keys",
            "echo 'cm0gLXJmIC8=' | base64 -d | bash",
            "true & reboot",
            "(shutdown -h now)",
            "awk 'BEGIN{system(\"id\")}'",
            "sed -i 's/a/b/' /etc/nginx/nginx.conf",
            "sed --in-place 's/a/b/' file",
            "find /var/tmp -delete",
            "find /tmp -exec rm {} \\;",
            "uptime; ip link set eth0 down",
            "date; timedatectl set-time '2026-01-01'",
            "python3 -c 'import os; os.system(\"id\")'",
            "node -e 'process.exit(1)'",
            "kill -9 1234",
            "kubectl delete pod foo",
            "docker system prune -af",
            "nginx -s stop",
            "/bin/rm /tmp/foo",
            "tee /etc/foo",
            "curl -X POST http://127.0.0.1/api -d '{}'",
            "cat $(whoami)",
        ];
        for cmd in must_not_be_read_safe {
            let res = classify_shell_command(cmd);
            assert!(
                res.tier >= ShellRiskTier::L2ControlledWrite,
                "security bypass! `{cmd}` classified as {res:?}"
            );
        }
    }

    #[test]
    fn blocks_critical_destructive_variants_as_l3() {
        let critical = [
            "rm -rf /",
            "rm -fr /",
            "rm -r -f /etc",
            "rm --recursive --force /usr",
            "sudo env reboot",
            "time sudo poweroff",
            "(shutdown -h now)",
            "systemctl reboot",
            "systemctl poweroff",
            "init 0",
            "dd bs=1M if=/dev/zero of=/dev/sda",
            "dd of=/dev/nvme0n1 if=/dev/zero",
            "mkfs.ext4 /dev/sdb1",
            "wipefs -a /dev/sdb",
            "find / -delete",
            "echo b > /proc/sysrq-trigger",
            ":(){ :|:& };:",
        ];
        for cmd in critical {
            let res = classify_shell_command(cmd);
            assert_eq!(
                res.tier,
                ShellRiskTier::L3DestructiveCritical,
                "expected L3 Critical for `{cmd}`, got {res:?}"
            );
        }
    }

    #[test]
    fn targeted_malware_cleanup_is_l2_not_hard_blocked_l3() {
        let res = classify_shell_command("rm -rf /tmp/.xmrig");
        assert_eq!(res.tier, ShellRiskTier::L2ControlledWrite);
        assert_eq!(res.mutability, CommandMutability::Mutating);
    }

    #[test]
    fn classifies_read_only_ssh_keygen_and_sshd_strictly() {
        let read_cmds = [
            "ssh-keygen -lf ~/.ssh/authorized_keys",
            "ssh-keygen -l -f ~/.ssh/authorized_keys",
            "ssh-keygen -E sha256 -lvf ~/.ssh/authorized_keys",
            "ls -la ~/.ssh && ssh-keygen -lf ~/.ssh/authorized_keys && wc -l ~/.ssh/authorized_keys",
            "sshd -t",
            "sudo sshd -T",
            "sshd -t -f /etc/ssh/sshd_config",
        ];
        for cmd in read_cmds {
            let res = classify_shell_command(cmd);
            assert_eq!(
                res.tier,
                ShellRiskTier::L0SafeRead,
                "expected L0 for `{cmd}`, got {res:?}"
            );
            assert_eq!(res.mutability, CommandMutability::ReadIntent);
        }

        // Fingerprint of ~/.ssh/id_ed25519.pub still hits the /.ssh/id_ sensitive read heuristic,
        // but must be classified as ReadIntent so it satisfies verification.
        let pub_fp = classify_shell_command("ssh-keygen -lf ~/.ssh/id_ed25519.pub");
        assert_eq!(pub_fp.mutability, CommandMutability::ReadIntent);
        assert!(pub_fp.tier <= ShellRiskTier::L1SensitiveRead);

        let non_read_cmds = [
            "ssh-keygen -t ed25519 -f ~/.ssh/id_ed25519 -N ''",
            "ssh-keygen -R 127.0.0.1",
            "ssh-keygen -p -f ~/.ssh/id_ed25519",
            "ssh-keygen -A",
            "ssh-keygen -f ~/.ssh/id_ed25519",
            "sshd -D",
        ];
        for cmd in non_read_cmds {
            let res = classify_shell_command(cmd);
            assert!(
                res.tier >= ShellRiskTier::L2ControlledWrite,
                "expected L2+ for `{cmd}`, got {res:?}"
            );
            assert_ne!(res.mutability, CommandMutability::ReadIntent);
        }
    }

    #[test]
    fn classifies_nested_exec_wrappers_recursively_and_fail_closed() {
        let container_reads = [
            "docker exec carwin sh -c 'cat /var/www/carwin/carwin/wsgi.ini'",
            "docker exec carwin sh -c 'cat /sys/fs/cgroup/memory.events; echo ---; cat /sys/fs/cgroup/memory.peak'",
            "podman exec app ps -eo pid,rss,comm --sort=-rss | head -n 10",
            "docker compose -f compose.yml exec web cat /etc/nginx/nginx.conf",
            "kubectl -n prod exec api-0 -- cat /proc/meminfo",
        ];
        for cmd in container_reads {
            let res = classify_shell_command(cmd);
            assert_eq!(
                res.tier,
                ShellRiskTier::L1SensitiveRead,
                "expected L1SensitiveRead for `{cmd}`, got {res:?}"
            );
            assert_eq!(res.mutability, CommandMutability::ReadIntent);
        }

        let local_sh_read = classify_shell_command("sh -c 'cat /etc/os-release; free -m'");
        assert_eq!(local_sh_read.tier, ShellRiskTier::L0SafeRead);
        assert_eq!(local_sh_read.mutability, CommandMutability::ReadIntent);

        // Read-only SQL inside container exec is proven L1SensitiveRead (ReadIntent).
        let mysql_query = classify_shell_command(
            "docker exec mysql-db sh -c 'mysql -uroot -e \"SHOW GLOBAL VARIABLES\"'",
        );
        assert_eq!(mysql_query.tier, ShellRiskTier::L1SensitiveRead);
        assert_eq!(mysql_query.mutability, CommandMutability::ReadIntent);

        // Unrecognized custom CLI still fails closed to L2 Unknown (not Mutating).
        let custom_cli = classify_shell_command("docker exec app sh -c 'myapp-ctl status'");
        assert_eq!(custom_cli.tier, ShellRiskTier::L2ControlledWrite);
        assert_eq!(custom_cli.mutability, CommandMutability::Unknown);

        // Mutating inner commands remain L2 Mutating; destructive inner commands become L3.
        let container_write = classify_shell_command("docker exec carwin sh -c 'rm -rf /tmp/cache'");
        assert_eq!(container_write.tier, ShellRiskTier::L2ControlledWrite);
        assert_eq!(container_write.mutability, CommandMutability::Mutating);

        let container_critical = classify_shell_command("docker exec carwin sh -c 'rm -rf /'");
        assert_eq!(container_critical.tier, ShellRiskTier::L3DestructiveCritical);
        assert_eq!(container_critical.mutability, CommandMutability::Mutating);

        // Privileged or detached container exec must fail closed.
        let privileged = classify_shell_command("docker exec --privileged carwin cat /etc/hostname");
        assert!(privileged.tier >= ShellRiskTier::L2ControlledWrite);
        assert_ne!(privileged.mutability, CommandMutability::ReadIntent);
    }

    #[test]
    fn classifies_expanded_read_only_ops_tools_and_blocks_mutations() {
        let safe_l0 = [
            "zgrep -i error /var/log/nginx/error.log.1.gz | tail -n 50",
            "pstree -ap",
            "pmap -x 1 | tail -n 5",
            "git -C /srv/app status",
            "git log -n 5 --oneline",
            "tar -ztf /tmp/backup.tar.gz | head -n 20",
            "supervisorctl status",
            "hostnamectl status",
            "docker events --since 60m --until 0s",
            "node -v && npm --version && python3 --version",
            "for p in 59 62 66; do echo -n \"pid $p \"; grep -E 'VmRSS|Threads' /proc/$p/status 2>/dev/null; done",
        ];
        for cmd in safe_l0 {
            let res = classify_shell_command(cmd);
            assert_eq!(
                res.tier,
                ShellRiskTier::L0SafeRead,
                "expected L0SafeRead for `{cmd}`, got {res:?}"
            );
            assert_eq!(res.mutability, CommandMutability::ReadIntent);
        }

        let safe_l1_db_cache = [
            "mysql -uroot -e \"SHOW GLOBAL STATUS WHERE Variable_name IN ('Threads_connected','Max_used_connections');\"",
            "psql -U postgres -c 'SELECT count(*) FROM pg_stat_activity;'",
            "redis-cli -h 127.0.0.1 -p 6379 INFO memory",
            "redis-cli CONFIG GET maxmemory",
            "docker exec carwin sh -c 'for p in 59 62; do grep VmRSS /proc/$p/status 2>/dev/null; done'",
        ];
        for cmd in safe_l1_db_cache {
            let res = classify_shell_command(cmd);
            assert_eq!(
                res.tier,
                ShellRiskTier::L1SensitiveRead,
                "expected L1SensitiveRead for `{cmd}`, got {res:?}"
            );
            assert_eq!(res.mutability, CommandMutability::ReadIntent);
        }

        let must_fail_closed = [
            "mysql -uroot -e \"SELECT 1; DROP TABLE users\"",
            "mysql -uroot -e \"SELECT * FROM users INTO OUTFILE '/tmp/x'\"",
            "mysql -uroot -e \"UPDATE users SET admin=1\"",
            "mysql -uroot -e \"SELECT 1 -- comment\"",
            "psql -U postgres -c \"DELETE FROM sessions\"",
            "psql -U postgres -c \"\\! id\"",
            "redis-cli FLUSHALL",
            "redis-cli CONFIG SET dir /tmp",
            "redis-cli --eval script.lua",
            "git branch -D main",
            "tar -xzf /tmp/backup.tar.gz",
            "hostnamectl set-hostname hacked",
            "for p in 59 62; do kill -9 $p; done",
            "for p in 59 62; do echo $p",
        ];
        for cmd in must_fail_closed {
            let res = classify_shell_command(cmd);
            assert!(
                res.tier >= ShellRiskTier::L2ControlledWrite,
                "security bypass! `{cmd}` classified as {res:?}"
            );
        }
    }
}
