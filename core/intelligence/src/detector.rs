//! Input type classification and protected technical entity detection.
//! Ensures URLs, IP addresses, emails, file paths, CLI commands, source code
//! identifiers, product models, and version strings are preserved verbatim.

/// Category of protected non-Chinese technical entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityKind {
    Url,
    IpAddress,
    Email,
    FilePath,
    CliCommand,
    CodeIdentifier,
    Version,
    ProductModel,
    EnglishWord,
}

/// High-level classification of the current input string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Empty,
    Protected(EntityKind),
    MixedEnZh,
    Pinyin,
}

/// Unambiguous (>= 4 char) Linux / developer CLI commands that should never be
/// rewritten by pinyin typo correction (short 2-3 char names like `zsh`/`sh`/`cd`
/// are excluded so they don't collide with Chinese jianpin).
static CLI_COMMANDS: &[&str] = &[
    "bash",
    "cargo",
    "chmod",
    "chown",
    "cmake",
    "colab",
    "curl",
    "diff",
    "docker",
    "echo",
    "ffmpeg",
    "find",
    "grep",
    "gzip",
    "head",
    "htop",
    "ifconfig",
    "iptables",
    "java",
    "journalctl",
    "kill",
    "kubectl",
    "less",
    "lsof",
    "make",
    "mkdir",
    "msbuild",
    "nano",
    "netstat",
    "nginx",
    "nmap",
    "node",
    "nvim",
    "openssl",
    "pacman",
    "ping",
    "pnpm",
    "powershell",
    "pytest",
    "python",
    "python3",
    "redis",
    "rsync",
    "rustc",
    "rustup",
    "sudo",
    "systemctl",
    "tail",
    "tmux",
    "touch",
    "uname",
    "unzip",
    "wget",
    "which",
    "xargs",
];

/// Returns `Some(EntityKind)` if `raw` should be protected verbatim rather than
/// converted to Chinese or modified by pinyin error correction.
pub fn detect_protected_entity(raw: &str) -> Option<EntityKind> {
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();

    // 1. URLs
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ftp://")
        || lower.starts_with("ssh://")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
        || lower.starts_with("www.")
    {
        return Some(EntityKind::Url);
    }

    // 2. Email addresses: local@domain.tld
    if let Some((local, domain)) = raw.split_once('@') {
        if !local.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && raw.bytes().all(|b| !b.is_ascii_whitespace())
        {
            return Some(EntityKind::Email);
        }
    }

    // 3. IPv4 or IPv6 addresses
    if is_ipv4(raw) || is_ipv6(raw) {
        return Some(EntityKind::IpAddress);
    }

    // 4. File paths (POSIX / Windows)
    if raw.starts_with('/')
        || raw.starts_with("./")
        || raw.starts_with("../")
        || raw.starts_with("~/")
        || raw.contains('\\')
        || (raw.len() >= 3
            && raw.as_bytes()[0].is_ascii_alphabetic()
            && raw.as_bytes()[1] == b':'
            && (raw.as_bytes()[2] == b'\\' || raw.as_bytes()[2] == b'/'))
    {
        return Some(EntityKind::FilePath);
    }

    // 5. Semantic versions (e.g. v0.1.0, v0.1.0-alpha.2, 3.13.0)
    if is_version_string(raw) {
        return Some(EntityKind::Version);
    }

    // 6. Code identifiers (snake_case, :: paths, camelCase with uppercase inside)
    if raw.contains("::")
        || (raw.contains('_') && raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        || is_camel_case(raw)
    {
        return Some(EntityKind::CodeIdentifier);
    }

    // 7. Product models / protocol codes mixing uppercase/letters + digits (RTX4090, IPv6, HTTP403)
    if is_product_or_protocol_code(raw) {
        return Some(EntityKind::ProductModel);
    }

    // 8. CLI commands (exact match or command followed by explicit `-` / `--` flags)
    if CLI_COMMANDS.binary_search(&lower.as_str()).is_ok() {
        return Some(EntityKind::CliCommand);
    }
    if let Some((cmd, args)) = lower.split_once(' ') {
        let trimmed_args = args.trim_start();
        let short_cli = matches!(
            cmd,
            "tar" | "git" | "ssh" | "scp" | "sed" | "awk" | "cat" | "ls" | "rm" | "cp" | "mv"
        );
        if (CLI_COMMANDS.binary_search(&cmd).is_ok() || short_cli) && trimmed_args.starts_with('-')
        {
            return Some(EntityKind::CliCommand);
        }
    }

    None
}

fn is_ipv4(s: &str) -> bool {
    let mut count = 0;
    for part in s.split('.') {
        count += 1;
        if count > 4 || part.is_empty() || part.len() > 3 {
            return false;
        }
        if part.parse::<u8>().is_err() {
            return false;
        }
    }
    count == 4
}

fn is_ipv6(s: &str) -> bool {
    if !s.contains(':') || s.len() < 2 || s.len() > 45 {
        return false;
    }
    if s.contains("::") && s.matches("::").count() > 1 {
        return false;
    }
    let colons = s.bytes().filter(|&b| b == b':').count();
    if colons < 2 {
        return false;
    }
    s.split(':')
        .all(|g| g.is_empty() || (g.len() <= 4 && g.bytes().all(|b| b.is_ascii_hexdigit())))
}

fn is_version_string(s: &str) -> bool {
    let body = s
        .strip_prefix('v')
        .or_else(|| s.strip_prefix('V'))
        .unwrap_or(s);
    let core = body.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    (2..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn is_camel_case(s: &str) -> bool {
    if s.len() < 3 || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    let has_lower = s.bytes().any(|b| b.is_ascii_lowercase());
    let has_inner_upper = s.bytes().skip(1).any(|b| b.is_ascii_uppercase());
    has_lower && has_inner_upper && !s.bytes().any(|b| b.is_ascii_digit())
}

fn is_product_or_protocol_code(s: &str) -> bool {
    if !(3..=20).contains(&s.len()) {
        return false;
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return false;
    }
    let has_alpha = s.bytes().any(|b| b.is_ascii_alphabetic());
    let has_digit = s.bytes().any(|b| b.is_ascii_digit());
    let has_upper = s.bytes().any(|b| b.is_ascii_uppercase());
    if !has_alpha || !has_digit {
        return false;
    }
    // Either contains uppercase (RTX4090, IPv6, HTTP403) or starts with a short ASCII prefix + digits
    let alpha_prefix = s.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
    let digit_suffix = s.bytes().rev().take_while(|b| b.is_ascii_digit()).count();
    has_upper || (alpha_prefix + digit_suffix == s.len() && alpha_prefix <= 6 && digit_suffix >= 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_all_protected_entities() {
        assert_eq!(
            detect_protected_entity("https://github.com/VAR7IANT/Lexora"),
            Some(EntityKind::Url)
        );
        assert_eq!(
            detect_protected_entity("192.168.1.1"),
            Some(EntityKind::IpAddress)
        );
        assert_eq!(
            detect_protected_entity("2001:db8::1"),
            Some(EntityKind::IpAddress)
        );
        assert_eq!(detect_protected_entity("::1"), Some(EntityKind::IpAddress));
        assert_eq!(
            detect_protected_entity("dev@lexora.example"),
            Some(EntityKind::Email)
        );
        assert_eq!(
            detect_protected_entity("/etc/nginx/nginx.conf"),
            Some(EntityKind::FilePath)
        );
        assert_eq!(
            detect_protected_entity(r"C:\Users\dev\Cargo.toml"),
            Some(EntityKind::FilePath)
        );
        assert_eq!(
            detect_protected_entity("systemctl"),
            Some(EntityKind::CliCommand)
        );
        assert_eq!(
            detect_protected_entity("snake_case_var"),
            Some(EntityKind::CodeIdentifier)
        );
        assert_eq!(
            detect_protected_entity("camelCaseMethod"),
            Some(EntityKind::CodeIdentifier)
        );
        assert_eq!(
            detect_protected_entity("std::collections::HashMap"),
            Some(EntityKind::CodeIdentifier)
        );
        assert_eq!(
            detect_protected_entity("v0.1.0-alpha.2"),
            Some(EntityKind::Version)
        );
        assert_eq!(detect_protected_entity("3.13.0"), Some(EntityKind::Version));
        assert_eq!(
            detect_protected_entity("RTX4090"),
            Some(EntityKind::ProductModel)
        );
        assert_eq!(
            detect_protected_entity("IPv6"),
            Some(EntityKind::ProductModel)
        );
        assert_eq!(
            detect_protected_entity("HTTP403"),
            Some(EntityKind::ProductModel)
        );
        // Normal pinyin must NOT be falsely classified as protected
        assert_eq!(detect_protected_entity("nihao"), None);
        assert_eq!(detect_protected_entity("diannao"), None);
        assert_eq!(detect_protected_entity("womingtianyaoqubeijing"), None);
    }
}
