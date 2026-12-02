//! Semantic, field-level secret redaction for Agent V3.
//!
//! Security invariants:
//! - Never destroys JSON syntax when redacting structured payloads (`redact_json_value`).
//! - Catches multiline PEM private key blocks, cloud/API tokens, JWTs,
//!   credential-bearing URIs, `/etc/shadow` hashes, `Authorization` headers,
//!   and explicit sensitive key/value assignments.
//! - Never false-positives on legitimate ops diagnostics such as `/etc/passwd`,
//!   `Failed password`, `PasswordAuthentication no`, or `kubectl get secrets`.

use serde_json::Value;

const REDACTED: &str = "[REDACTED]";
const REDACTED_PEM: &str = "[REDACTED PRIVATE KEY]";
const REDACTED_JWT: &str = "[REDACTED_JWT]";
const REDACTED_SHADOW: &str = "[REDACTED_SHADOW_HASH]";

/// Exact or suffix key names treated as sensitive when assigned a concrete value.
const SENSITIVE_KEY_EXACT: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "api_key",
    "apikey",
    "api-key",
    "x-api-key",
    "access_key",
    "access-key",
    "access_token",
    "refresh_token",
    "id_token",
    "client_secret",
    "private_key",
    "private-key",
    "signing_key",
    "master_key",
    "vault_key",
    "vault_master",
    "database_url",
    "db_password",
    "db_pass",
    "mysql_pwd",
    "pgpassword",
    "pgpass",
    "rediscli_auth",
    "aws_secret_access_key",
    "aws_session_token",
    "authorization",
    "cookie",
    "set-cookie",
    "x-auth-token",
];

const SENSITIVE_KEY_SUFFIXES: &[&str] = &[
    "_password",
    "-password",
    "_passwd",
    "_passphrase",
    "_secret",
    "-secret",
    "_token",
    "-token",
    "_api_key",
    "-api-key",
    "_apikey",
    "_access_key",
    "_private_key",
    "-private-key",
    "_credential",
    "_auth_token",
];

/// Non-secret config/diagnostic values that must not be redacted even when paired
/// with a key containing a sensitive word (e.g., `PasswordAuthentication no`).
const BENIGN_CONFIG_VALUES: &[&str] = &[
    "yes", "no", "true", "false", "on", "off", "none", "null", "0", "1", "enabled", "disabled",
    "optional", "required", "[redacted]",
];

const URI_SCHEMES: &[&str] = &[
    "postgres://",
    "postgresql://",
    "mysql://",
    "mariadb://",
    "redis://",
    "rediss://",
    "mongodb://",
    "mongodb+srv://",
    "amqp://",
    "amqps://",
    "http://",
    "https://",
];

/// Recursively redacts all string leaves in a JSON value without breaking JSON structure.
pub(crate) fn redact_json_value(value: &mut Value) -> bool {
    match value {
        Value::String(text) => {
            let (redacted, changed) = redact_text(text);
            if changed {
                *text = redacted;
            }
            changed
        }
        Value::Array(items) => {
            let mut changed = false;
            for item in items {
                if redact_json_value(item) {
                    changed = true;
                }
            }
            changed
        }
        Value::Object(map) => {
            let mut changed = false;
            for (key, val) in map.iter_mut() {
                if is_sensitive_key(key) {
                    if let Value::String(text) = val {
                        if !text.is_empty() && !is_benign_value(text) {
                            *text = REDACTED.to_owned();
                            changed = true;
                            continue;
                        }
                    }
                }
                if redact_json_value(val) {
                    changed = true;
                }
            }
            changed
        }
        _ => false,
    }
}

/// Redacts a serialized JSON string safely by parsing, redacting string fields, and re-serializing.
/// Falls back to `redact_text` only if the input is not valid JSON.
pub(crate) fn redact_json_str(json: &str) -> (String, bool) {
    match serde_json::from_str::<Value>(json) {
        Ok(mut value) => {
            let changed = redact_json_value(&mut value);
            if !changed {
                return (json.to_owned(), false);
            }
            match serde_json::to_string(&value) {
                Ok(serialized) => (serialized, true),
                Err(_) => redact_text(json),
            }
        }
        Err(_) => redact_text(json),
    }
}

/// Semantic, value-level secret redaction for arbitrary multi-line text.
pub(crate) fn redact_text(input: &str) -> (String, bool) {
    if input.is_empty() {
        return (String::new(), false);
    }
    let mut changed = false;
    let mut out_lines: Vec<String> = Vec::new();
    let mut in_pem_block = false;

    for raw_line in input.split('\n') {
        let has_cr = raw_line.ends_with('\r');
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);

        if in_pem_block {
            changed = true;
            if is_pem_end(line) {
                in_pem_block = false;
            }
            continue;
        }
        if is_pem_begin(line) {
            changed = true;
            in_pem_block = !is_pem_end(line);
            out_lines.push(if has_cr {
                format!("{REDACTED_PEM}\r")
            } else {
                REDACTED_PEM.to_owned()
            });
            continue;
        }

        let (redacted_line, line_changed) = redact_single_line(line);
        if line_changed {
            changed = true;
        }
        if has_cr {
            out_lines.push(format!("{redacted_line}\r"));
        } else {
            out_lines.push(redacted_line);
        }
    }

    if !changed {
        (input.to_owned(), false)
    } else {
        (out_lines.join("\n"), true)
    }
}

fn is_pem_begin(line: &str) -> bool {
    let upper = line.to_ascii_uppercase();
    upper.contains("-----BEGIN ")
        && (upper.contains("PRIVATE KEY-----") || upper.contains("PGP PRIVATE KEY BLOCK-----"))
}

fn is_pem_end(line: &str) -> bool {
    let upper = line.to_ascii_uppercase();
    upper.contains("-----END ")
        && (upper.contains("PRIVATE KEY-----") || upper.contains("PGP PRIVATE KEY BLOCK-----"))
}

fn redact_single_line(line: &str) -> (String, bool) {
    if let Some(shadow) = redact_shadow_line(line) {
        return (shadow, true);
    }

    let mut current = line.to_owned();
    let mut changed = false;

    if let Some(updated) = redact_authorization_header(&current) {
        current = updated;
        changed = true;
    }
    if let Some(updated) = redact_credential_uris(&current) {
        current = updated;
        changed = true;
    }
    if let Some(updated) = redact_known_tokens(&current) {
        current = updated;
        changed = true;
    }
    if let Some(updated) = redact_jwts(&current) {
        current = updated;
        changed = true;
    }
    if let Some(updated) = redact_key_value_assignments(&current) {
        current = updated;
        changed = true;
    }

    (current, changed)
}

/// Matches `/etc/shadow` entries: `username:$6$salt$hash:19000:0:99999:7:::`
fn redact_shadow_line(line: &str) -> Option<String> {
    let mut parts = line.splitn(3, ':');
    let user = parts.next()?;
    let hash = parts.next()?;
    let rest = parts.next()?;
    if user.is_empty() || user.contains(char::is_whitespace) {
        return None;
    }
    let is_crypt_hash = hash.starts_with("$1$")
        || hash.starts_with("$2a$")
        || hash.starts_with("$2b$")
        || hash.starts_with("$2y$")
        || hash.starts_with("$5$")
        || hash.starts_with("$6$")
        || hash.starts_with("$y$");
    if is_crypt_hash && hash.len() >= 16 {
        Some(format!("{user}:{REDACTED_SHADOW}:{rest}"))
    } else {
        None
    }
}

fn redact_authorization_header(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    for needle in ["bearer ", "basic "] {
        if let Some(pos) = lower.find(needle) {
            let val_start = pos + needle.len();
            let rest = &line[val_start..];
            let trimmed_start = rest.len() - rest.trim_start().len();
            let token_start = val_start + trimmed_start;
            let token_len = line[token_start..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';'))
                .unwrap_or(line.len() - token_start);
            if token_len >= 1 && &line[token_start..token_start + token_len] != REDACTED {
                let mut out = String::with_capacity(line.len());
                out.push_str(&line[..token_start]);
                out.push_str(REDACTED);
                out.push_str(&line[token_start + token_len..]);
                return Some(out);
            }
        }
    }
    None
}

fn redact_credential_uris(line: &str) -> Option<String> {
    let mut result = line.to_owned();
    let mut changed = false;
    let mut search_from = 0usize;

    while search_from < result.len() {
        let lower_tail = result[search_from..].to_ascii_lowercase();
        let next = URI_SCHEMES
            .iter()
            .filter_map(|scheme| lower_tail.find(scheme).map(|idx| (idx, scheme.len())))
            .min_by_key(|(idx, _)| *idx);
        let Some((rel_idx, scheme_len)) = next else {
            break;
        };
        let auth_start = search_from + rel_idx + scheme_len;
        let tail = &result[auth_start..];
        let uri_end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')' | '>'))
            .unwrap_or(tail.len());
        let uri_body = &tail[..uri_end];
        let authority_end = uri_body.find('/').unwrap_or(uri_body.len());
        let authority = &uri_body[..authority_end];
        if let Some(at_pos) = authority.rfind('@') {
            let userinfo = &authority[..at_pos];
            if let Some(colon_pos) = userinfo.find(':') {
                let pass_start = auth_start + colon_pos + 1;
                let pass_end = auth_start + at_pos;
                if pass_end > pass_start && &result[pass_start..pass_end] != REDACTED {
                    result.replace_range(pass_start..pass_end, REDACTED);
                    changed = true;
                    search_from = pass_start + REDACTED.len();
                    continue;
                }
            }
        }
        let step = if uri_end > 0 {
            uri_end
        } else {
            tail.chars().next().map_or(0, char::len_utf8)
        };
        if step == 0 {
            break;
        }
        search_from = auth_start + step;
    }

    changed.then_some(result)
}

fn redact_known_tokens(line: &str) -> Option<String> {
    let prefixes: &[(&str, usize)] = &[
        ("AKIA", 20),
        ("ASIA", 20),
        ("ghp_", 24),
        ("gho_", 24),
        ("ghu_", 24),
        ("ghs_", 24),
        ("github_pat_", 30),
        ("sk-ant-", 24),
        ("sk-proj-", 24),
        ("sk_live_", 20),
        ("sk_test_", 20),
        ("sb_secret_", 20),
        ("xoxb-", 18),
        ("xoxp-", 18),
        ("xoxa-", 18),
        ("xoxr-", 18),
        ("AIza", 35),
        ("sk-", 24),
    ];

    let mut result = line.to_owned();
    let mut changed = false;

    for &(prefix, min_len) in prefixes {
        let mut cursor = 0usize;
        while cursor < result.len() {
            let Some(rel) = result[cursor..].find(prefix) else {
                break;
            };
            let start = cursor + rel;
            // Ensure token starts on a non-alphanumeric boundary so we don't match inside words.
            let boundary_ok = start == 0
                || !result[..start]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            let token_len = result[start..]
                .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'))
                .unwrap_or(result.len() - start);
            if boundary_ok && token_len >= min_len {
                let candidate = &result[start..start + token_len];
                // Avoid false positives on uppercase English words or pure dashes.
                let has_digit_or_lower = candidate
                    .bytes()
                    .skip(prefix.len())
                    .any(|b| b.is_ascii_digit() || b.is_ascii_lowercase());
                let aws_ok = (prefix == "AKIA" || prefix == "ASIA")
                    && token_len == 20
                    && candidate
                        .bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
                if aws_ok || has_digit_or_lower {
                    result.replace_range(start..start + token_len, REDACTED);
                    changed = true;
                    cursor = start + REDACTED.len();
                    continue;
                }
            }
            cursor = start + prefix.len();
        }
    }

    changed.then_some(result)
}

fn redact_jwts(line: &str) -> Option<String> {
    let mut result = line.to_owned();
    let mut changed = false;
    let mut cursor = 0usize;

    while cursor < result.len() {
        let Some(rel) = result[cursor..].find("eyJ") else {
            break;
        };
        let start = cursor + rel;
        let token_len = result[start..]
            .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.'))
            .unwrap_or(result.len() - start);
        let candidate = &result[start..start + token_len];
        let segments: Vec<&str> = candidate.split('.').collect();
        if segments.len() == 3
            && segments[0].len() >= 10
            && segments[1].starts_with("eyJ")
            && segments[1].len() >= 10
            && segments[2].len() >= 10
        {
            result.replace_range(start..start + token_len, REDACTED_JWT);
            changed = true;
            cursor = start + REDACTED_JWT.len();
            continue;
        }
        cursor = start + 3;
    }

    changed.then_some(result)
}

fn redact_key_value_assignments(line: &str) -> Option<String> {
    let mut result = line.to_owned();
    let mut changed = false;
    let mut scan = 0usize;

    while scan < result.len() {
        let tail = &result[scan..];
        let Some(sep_rel) = tail.find(['=', ':']) else {
            break;
        };
        let sep_idx = scan + sep_rel;
        let sep_char = result.as_bytes()[sep_idx] as char;

        // Skip `://` URI schemes and `::` scopes.
        if sep_char == ':'
            && (result[sep_idx..].starts_with("://") || result[sep_idx..].starts_with("::"))
        {
            scan = sep_idx + 2;
            continue;
        }

        // Extract identifier immediately left of separator (allowing optional quotes & whitespace).
        let left = result[..sep_idx].trim_end();
        let left_unquoted = left.strip_suffix('"').or_else(|| left.strip_suffix('\'')).unwrap_or(left);
        let key_start = left_unquoted
            .char_indices()
            .rev()
            .find(|&(_, c)| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'))
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);
        let key = &left_unquoted[key_start..];

        if !is_sensitive_key(key) {
            scan = sep_idx + 1;
            continue;
        }

        // Locate value immediately right of separator.
        let after_sep = &result[sep_idx + 1..];
        let ws_len = after_sep.len() - after_sep.trim_start().len();
        let val_start = sep_idx + 1 + ws_len;
        if val_start >= result.len() {
            break;
        }

        let first_byte = result.as_bytes()[val_start];
        let (inner_start, inner_end) = if first_byte == b'"' || first_byte == b'\'' {
            let quote = first_byte as char;
            let content_start = val_start + 1;
            let end_rel = find_unescaped_quote(&result[content_start..], quote)
                .unwrap_or(result.len() - content_start);
            (content_start, content_start + end_rel)
        } else {
            let end_rel = result[val_start..]
                .find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '}' | ']'))
                .unwrap_or(result.len() - val_start);
            (val_start, val_start + end_rel)
        };

        if inner_end > inner_start {
            let raw_val = &result[inner_start..inner_end];
            if !is_benign_value(raw_val) && !looks_like_placeholder(raw_val) {
                result.replace_range(inner_start..inner_end, REDACTED);
                changed = true;
                scan = inner_start + REDACTED.len();
                continue;
            }
        }

        scan = sep_idx + 1;
    }

    changed.then_some(result)
}

fn find_unescaped_quote(value: &str, quote: char) -> Option<usize> {
    let bytes = value.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote as u8 {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn is_sensitive_key(key: &str) -> bool {
    if key.len() < 4 || key.len() > 64 {
        return false;
    }
    let lower = key.to_ascii_lowercase();
    if SENSITIVE_KEY_EXACT.contains(&lower.as_str()) {
        return true;
    }
    SENSITIVE_KEY_SUFFIXES
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

fn is_benign_value(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.is_empty()
        || BENIGN_CONFIG_VALUES.contains(&lower.as_str())
        || lower.starts_with("/etc/")
        || lower.starts_with("/var/")
        || lower.starts_with("/usr/")
}

fn looks_like_placeholder(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed == REDACTED
        || trimmed == REDACTED_JWT
        || trimmed == REDACTED_PEM
        || trimmed == REDACTED_SHADOW
        || (trimmed.starts_with('<') && trimmed.ends_with('>'))
        || (trimmed.starts_with("${") && trimmed.ends_with('}'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_multiline_pem_private_key_blocks() {
        let input = "before\n-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmU=\nline2secret\n-----END OPENSSH PRIVATE KEY-----\nafter";
        let (out, changed) = redact_text(input);
        assert!(changed);
        assert!(out.contains(REDACTED_PEM));
        assert!(!out.contains("b3BlbnNzaC1rZXktdjE"));
        assert!(!out.contains("line2secret"));
        assert!(out.contains("before"));
        assert!(out.contains("after"));
    }

    #[test]
    fn redacts_cloud_tokens_jwts_uris_and_shadow_hashes() {
        let input = concat!(
            "AWS_KEY=AKIAIOSFODNN7EXAMPLE\n",
            "ghp_1234567890abcdefghijklmnop\n",
            "sk-ant-api03-abcdef1234567890abcdef\n",
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U\n",
            "PG_URI=postgres://admin:SuperSecret99@10.0.0.5:5432/prod\n",
            "root:$6$saltsalt$hashedpasswordvalue1234567890:19000:0:99999:7:::\n",
            "X-API-Key: my-super-secret-api-key\n",
            "Authorization: Bearer abcdef1234567890\n",
        );
        let (out, changed) = redact_text(input);
        assert!(changed);
        assert!(!out.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(!out.contains("ghp_1234567890"));
        assert!(!out.contains("sk-ant-api03"));
        assert!(!out.contains("dozjgNryP4J3jVmNHl0w5N"));
        assert!(!out.contains("SuperSecret99"));
        assert!(out.contains("postgres://admin:[REDACTED]@10.0.0.5:5432/prod"));
        assert!(!out.contains("hashedpasswordvalue1234567890"));
        assert!(out.contains("root:[REDACTED_SHADOW_HASH]:19000"));
        assert!(!out.contains("my-super-secret-api-key"));
        assert!(!out.contains("abcdef1234567890"));
    }

    #[test]
    fn preserves_legitimate_ops_commands_and_logs() {
        let cases = [
            "cat /etc/passwd",
            "getent passwd root",
            "grep -i PasswordAuthentication /etc/ssh/sshd_config",
            "PasswordAuthentication no",
            "Sep 18 12:01:02 host sshd[1422]: Failed password for root from 1.2.3.4 port 22 ssh2",
            "kubectl get secrets -A",
            "OAuth token expired for user session",
        ];
        for sample in cases {
            let (out, changed) = redact_text(sample);
            assert!(!changed, "unexpected redaction of `{sample}` -> `{out}`");
            assert_eq!(out, sample);
        }
    }

    #[test]
    fn redact_json_str_never_corrupts_json_syntax() {
        let raw = r#"{"type":"command_completed","output_preview":"Failed password\nDATABASE_URL=postgres://u:topsecret@db/app\nAuthorization: Bearer secret_tok_999"}"#;
        let (safe, changed) = redact_json_str(raw);
        assert!(changed);
        let parsed: Value = serde_json::from_str(&safe).expect("must remain valid JSON");
        assert_eq!(parsed["type"], "command_completed");
        let preview = parsed["output_preview"].as_str().expect("string");
        assert!(preview.contains("Failed password"));
        assert!(!preview.contains("topsecret"));
        assert!(!preview.contains("secret_tok_999"));
    }

    #[test]
    fn handles_multibyte_utf8_and_cjk_before_colons_equals_and_uris() {
        let samples = [
            "错误:1 https://mirrors.tuna.tsinghua.edu.cn/ubuntu xenial InRelease",
            "16:27:24 up 10 days, 3:45, 1 user, 平均负载: 0.00, 0.01, 0.05",
            "总用量: 32K\n系统引导: 2026-12-01 08:00",
            "中文=值\nhttp://\"中文\"\nhttps://",
            "配置: password=supersecretvalue123",
        ];
        for sample in samples {
            let (out, _) = redact_text(sample);
            if sample.contains("supersecretvalue123") {
                assert!(!out.contains("supersecretvalue123"));
            } else {
                assert_eq!(out, sample);
            }
        }
    }
}
