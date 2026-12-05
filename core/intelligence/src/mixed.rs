//! Chinese-English mixed input boundary segmentation and canonical casing engine.
//! Resolves queries like `aiwangguan -> AI 网关`, `vpszhichiipv6 -> VPS 支持 IPv6`,
//! `githubshangdepr -> GitHub 上的 PR`, `dockerbushumysql -> Docker 部署 MySQL`,
//! `wozhengzaishiyongrustkaifashurufa -> 我正在使用 Rust 开发输入法`,
//! `apijiekoufanhuihttp403 -> API 接口返回 HTTP 403`, `jintiandavalorant -> 今天打 Valorant`.

use crate::pinyin::{is_full_pinyin, segment_pinyin};

/// A single segment produced by mixed Chinese-English boundary decomposition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MixedSegment {
    /// Canonical-cased English / tech term (e.g. "Rust", "IPv6", "GitHub", "PR", "HTTP").
    English(String),
    /// Standalone numeric token (e.g. "403", "2026").
    Number(String),
    /// Lowercase Mandarin Pinyin substring to be decoded by Rime / lexicon.
    Pinyin(String),
}

/// A complete segmentation plan with confidence score.
#[derive(Clone, Debug, PartialEq)]
pub struct MixedPlan {
    pub segments: Vec<MixedSegment>,
    pub confidence: f32,
}

/// Entry in the canonical English/technical term table.
/// `ambiguous_with_pinyin`: true for short 2-3 letter tokens like `ai`, `go`, `pr`, `ui`, `os`, `ip`
/// that require stricter boundary checks so normal pure-Chinese words (`aiqing`, `guojia`) stay intact.
struct CanonicalTerm {
    lower: &'static str,
    canonical: &'static str,
    ambiguous: bool,
    priority: f32,
}

static CANONICAL_TERMS: &[CanonicalTerm] = &[
    // Programming languages & ecosystems
    CanonicalTerm {
        lower: "rust",
        canonical: "Rust",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "python",
        canonical: "Python",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "java",
        canonical: "Java",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "javascript",
        canonical: "JavaScript",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "typescript",
        canonical: "TypeScript",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "golang",
        canonical: "Go",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "cpp",
        canonical: "C++",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "csharp",
        canonical: "C#",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "swift",
        canonical: "Swift",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "kotlin",
        canonical: "Kotlin",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "cargo",
        canonical: "Cargo",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "rustup",
        canonical: "rustup",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "nodejs",
        canonical: "Node.js",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "react",
        canonical: "React",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "vue",
        canonical: "Vue",
        ambiguous: false,
        priority: 0.90,
    },
    // OS, tools, platforms
    CanonicalTerm {
        lower: "windows",
        canonical: "Windows",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "linux",
        canonical: "Linux",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "macos",
        canonical: "macOS",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "ubuntu",
        canonical: "Ubuntu",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "debian",
        canonical: "Debian",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "android",
        canonical: "Android",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "ios",
        canonical: "iOS",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "github",
        canonical: "GitHub",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "gitlab",
        canonical: "GitLab",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "git",
        canonical: "Git",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "vscode",
        canonical: "VSCode",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "chrome",
        canonical: "Chrome",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "edge",
        canonical: "Edge",
        ambiguous: false,
        priority: 0.90,
    },
    CanonicalTerm {
        lower: "firefox",
        canonical: "Firefox",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "colab",
        canonical: "Colab",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "excel",
        canonical: "Excel",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "word",
        canonical: "Word",
        ambiguous: false,
        priority: 0.90,
    },
    CanonicalTerm {
        lower: "powerpoint",
        canonical: "PowerPoint",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "markdown",
        canonical: "Markdown",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "powershell",
        canonical: "PowerShell",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "bash",
        canonical: "Bash",
        ambiguous: false,
        priority: 0.90,
    },
    CanonicalTerm {
        lower: "vim",
        canonical: "Vim",
        ambiguous: false,
        priority: 0.90,
    },
    CanonicalTerm {
        lower: "neovim",
        canonical: "Neovim",
        ambiguous: false,
        priority: 0.95,
    },
    // Infrastructure, DB, Cloud, Networking
    CanonicalTerm {
        lower: "docker",
        canonical: "Docker",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "kubernetes",
        canonical: "Kubernetes",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "k8s",
        canonical: "K8s",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "mysql",
        canonical: "MySQL",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "postgresql",
        canonical: "PostgreSQL",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "postgres",
        canonical: "Postgres",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "sqlite",
        canonical: "SQLite",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "redis",
        canonical: "Redis",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "mongodb",
        canonical: "MongoDB",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "nginx",
        canonical: "Nginx",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "caddy",
        canonical: "Caddy",
        ambiguous: false,
        priority: 0.90,
    },
    CanonicalTerm {
        lower: "apache",
        canonical: "Apache",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "cloudflare",
        canonical: "Cloudflare",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "vps",
        canonical: "VPS",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "vpn",
        canonical: "VPN",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "cdn",
        canonical: "CDN",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "dns",
        canonical: "DNS",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "ssh",
        canonical: "SSH",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "tls",
        canonical: "TLS",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "ssl",
        canonical: "SSL",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "tcp",
        canonical: "TCP",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "udp",
        canonical: "UDP",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "https",
        canonical: "HTTPS",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "http",
        canonical: "HTTP",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "ipv6",
        canonical: "IPv6",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "ipv4",
        canonical: "IPv4",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "grpc",
        canonical: "gRPC",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "graphql",
        canonical: "GraphQL",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "websocket",
        canonical: "WebSocket",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "oauth",
        canonical: "OAuth",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "jwt",
        canonical: "JWT",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "api",
        canonical: "API",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "sdk",
        canonical: "SDK",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "cli",
        canonical: "CLI",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "abi",
        canonical: "ABI",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "ffi",
        canonical: "FFI",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "tsf",
        canonical: "TSF",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "json",
        canonical: "JSON",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "yaml",
        canonical: "YAML",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "toml",
        canonical: "TOML",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "xml",
        canonical: "XML",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "html",
        canonical: "HTML",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "css",
        canonical: "CSS",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "sql",
        canonical: "SQL",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "url",
        canonical: "URL",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "pdf",
        canonical: "PDF",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "utf8",
        canonical: "UTF-8",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "sha256",
        canonical: "SHA-256",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "ed25519",
        canonical: "Ed25519",
        ambiguous: false,
        priority: 0.95,
    },
    // AI / ML / Hardware
    CanonicalTerm {
        lower: "pytorch",
        canonical: "PyTorch",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "tensorflow",
        canonical: "TensorFlow",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "onnx",
        canonical: "ONNX",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "cuda",
        canonical: "CUDA",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "gpu",
        canonical: "GPU",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "cpu",
        canonical: "CPU",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "tpu",
        canonical: "TPU",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "llm",
        canonical: "LLM",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "nlp",
        canonical: "NLP",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "gpt",
        canonical: "GPT",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "rag",
        canonical: "RAG",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "openai",
        canonical: "OpenAI",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "gemini",
        canonical: "Gemini",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "claude",
        canonical: "Claude",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "nvidia",
        canonical: "NVIDIA",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "amd",
        canonical: "AMD",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "intel",
        canonical: "Intel",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "arm64",
        canonical: "ARM64",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "x64",
        canonical: "x64",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "ram",
        canonical: "RAM",
        ambiguous: false,
        priority: 0.90,
    },
    CanonicalTerm {
        lower: "ssd",
        canonical: "SSD",
        ambiguous: false,
        priority: 0.95,
    },
    // Gaming & everyday brands
    CanonicalTerm {
        lower: "valorant",
        canonical: "Valorant",
        ambiguous: false,
        priority: 1.0,
    },
    CanonicalTerm {
        lower: "steam",
        canonical: "Steam",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "minecraft",
        canonical: "Minecraft",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "discord",
        canonical: "Discord",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "telegram",
        canonical: "Telegram",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "youtube",
        canonical: "YouTube",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "google",
        canonical: "Google",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "apple",
        canonical: "Apple",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "iphone",
        canonical: "iPhone",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "ipad",
        canonical: "iPad",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "wifi",
        canonical: "Wi-Fi",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "app",
        canonical: "App",
        ambiguous: false,
        priority: 0.90,
    },
    CanonicalTerm {
        lower: "ppt",
        canonical: "PPT",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "kpi",
        canonical: "KPI",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "okr",
        canonical: "OKR",
        ambiguous: false,
        priority: 0.95,
    },
    CanonicalTerm {
        lower: "lexora",
        canonical: "Lexora",
        ambiguous: false,
        priority: 1.0,
    },
    // Ambiguous 2-letter tech acronyms (require boundary & non-Chinese-word validation)
    CanonicalTerm {
        lower: "ai",
        canonical: "AI",
        ambiguous: true,
        priority: 0.92,
    },
    CanonicalTerm {
        lower: "pr",
        canonical: "PR",
        ambiguous: true,
        priority: 0.92,
    },
    CanonicalTerm {
        lower: "ip",
        canonical: "IP",
        ambiguous: true,
        priority: 0.90,
    },
    CanonicalTerm {
        lower: "ui",
        canonical: "UI",
        ambiguous: true,
        priority: 0.90,
    },
    CanonicalTerm {
        lower: "ci",
        canonical: "CI",
        ambiguous: true,
        priority: 0.88,
    },
    CanonicalTerm {
        lower: "os",
        canonical: "OS",
        ambiguous: true,
        priority: 0.88,
    },
    CanonicalTerm {
        lower: "db",
        canonical: "DB",
        ambiguous: true,
        priority: 0.88,
    },
    CanonicalTerm {
        lower: "go",
        canonical: "Go",
        ambiguous: true,
        priority: 0.85,
    },
];

/// Tech pinyin suffixes that strongly confirm an ambiguous prefix like `ai` means "AI" not "爱".
static AI_TECH_FOLLOWERS: &[&str] = &[
    "wangguan",
    "moxing",
    "suanfa",
    "zhushou",
    "gongju",
    "yingyong",
    "xinpian",
    "suanli",
    "tuili",
    "xunlian",
    "kaifa",
    "fuwu",
    "pingtai",
    "xitong",
    "jishu",
    "daili",
    "shurufa",
    "biancheng",
    "huitu",
    "shengcheng",
    "yuyin",
];

/// Common pure-Chinese prefixes starting with `ai`/`ci`/`go` that must NEVER be split as English.
static PURE_CHINESE_GUARD: &[&str] = &[
    "aiqing", "aiguo", "airen", "aihao", "aixin", "aizheng", "aichang", "aidao", "aixi", "aimu",
    "cishi", "ciwai", "ciqian", "cihou", "cike", "cichu", "cishu", "ciku", "cihui", "ciyu",
    "cizhi", "cishan", "ciqi",
];

/// Looks up canonical casing for an exact lowercase English/technical term.
pub fn canonical_english(lower: &str) -> Option<&'static str> {
    CANONICAL_TERMS
        .iter()
        .find(|t| t.lower == lower)
        .map(|t| t.canonical)
}

/// Attempts to segment a mixed Chinese-English lowercase alphanumeric string into
/// ordered `[English | Number | Pinyin]+` segments.
/// Returns `None` if the input is purely Chinese pinyin or has no credible mixed split.
pub fn segment_mixed(raw: &str) -> Option<MixedPlan> {
    let n = raw.len();
    if !(4..=40).contains(&n)
        || !raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return None;
    }
    if PURE_CHINESE_GUARD.iter().any(|&g| raw.starts_with(g)) {
        return None;
    }

    // DP over byte positions 0..=n
    // State: (score, has_english, segments)
    // Maximize score where valid English terms get strong positive reward and valid pinyin spans
    // get moderate reward; unparsable garbage is disallowed.
    #[derive(Clone)]
    struct State {
        score: f32,
        has_english: bool,
        has_pinyin: bool,
        segs: Vec<MixedSegment>,
    }

    let mut dp: Vec<Option<State>> = vec![None; n + 1];
    dp[0] = Some(State {
        score: 0.0,
        has_english: false,
        has_pinyin: false,
        segs: Vec::new(),
    });

    let bytes = raw.as_bytes();
    for i in 0..n {
        let Some(cur) = dp[i].clone() else {
            continue;
        };

        // Transition A: Contiguous digit run (e.g. "403" in "http403")
        if bytes[i].is_ascii_digit() {
            let mut j = i;
            while j < n && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let num = &raw[i..j];
            let cand_score = cur.score + 1.8;
            let replace = dp[j].as_ref().is_none_or(|s| cand_score > s.score);
            if replace {
                let mut segs = cur.segs.clone();
                segs.push(MixedSegment::Number(num.to_owned()));
                dp[j] = Some(State {
                    score: cand_score,
                    has_english: cur.has_english,
                    has_pinyin: cur.has_pinyin,
                    segs,
                });
            }
            continue;
        }

        // Transition B: Canonical English / tech term starting at `i`
        for term in CANONICAL_TERMS {
            let tlen = term.lower.len();
            if i + tlen > n || &raw[i..i + tlen] != term.lower {
                continue;
            }
            if term.ambiguous {
                // Guard ambiguous 2-letter acronyms:
                // - `ai` allowed at start if followed by a known tech follower
                // - `pr` allowed at end or after valid pinyin (e.g. `githubshangdepr`)
                // - `ip`/`ui`/`os`/`db`/`go`/`ci` allowed only when adjacent to another non-pinyin or tech context
                let allowed = match term.lower {
                    "ai" => {
                        let rest = &raw[i + tlen..];
                        i == 0 && AI_TECH_FOLLOWERS.iter().any(|&f| rest.starts_with(f))
                    }
                    "pr" => i + tlen == n && i >= 4 && cur.has_english,
                    _ => cur.has_english && (i + tlen == n || bytes[i + tlen].is_ascii_digit()),
                };
                if !allowed {
                    continue;
                }
            }
            // Prevent eating a substring of a pure valid syllable (e.g. "api" inside "dapi",
            // "edge" inside something else, "git" inside "zgit"): require boundary cleanliness!
            let rest = &raw[i + tlen..];
            let rest_ok = rest.is_empty()
                || bytes[i + tlen].is_ascii_digit()
                || CANONICAL_TERMS.iter().any(|t| rest.starts_with(t.lower))
                || valid_pinyin_prefix_exists(rest);
            if !rest_ok {
                continue;
            }

            let reward = 3.5 + (tlen as f32) * 0.55 * term.priority;
            let cand_score = cur.score + reward;
            let j = i + tlen;
            let replace = dp[j].as_ref().is_none_or(|s| cand_score > s.score);
            if replace {
                let mut segs = cur.segs.clone();
                segs.push(MixedSegment::English(term.canonical.to_owned()));
                dp[j] = Some(State {
                    score: cand_score,
                    has_english: true,
                    has_pinyin: cur.has_pinyin,
                    segs,
                });
            }
        }

        // Transition C: Contiguous valid Pinyin span `raw[i..j]`
        // Stop at the next digit or at every possible boundary `j` where `raw[i..j]` is full pinyin
        let max_j = (i + 32).min(n);
        for j in (i + 1)..=max_j {
            if bytes[j - 1].is_ascii_digit() {
                break;
            }
            let slice = &raw[i..j];
            if !is_full_pinyin(slice) {
                continue;
            }
            // Only emit pinyin transitions that end at string end, before a digit, or before a canonical term
            let next_ok = j == n
                || bytes[j].is_ascii_digit()
                || CANONICAL_TERMS
                    .iter()
                    .any(|t| j + t.lower.len() <= n && &raw[j..j + t.lower.len()] == t.lower);
            if !next_ok {
                continue;
            }
            let syl_count = segment_pinyin(slice).map_or(slice.len(), |v| v.len());
            // Prefer cohesive pinyin chunks with reasonable syllable lengths
            let reward = (slice.len() as f32) * 0.35 - (syl_count as f32) * 0.12;
            let cand_score = cur.score + reward;
            let replace = dp[j].as_ref().is_none_or(|s| cand_score > s.score);
            if replace {
                let mut segs = cur.segs.clone();
                if let Some(MixedSegment::Pinyin(last)) = segs.last_mut() {
                    last.push_str(slice);
                } else {
                    segs.push(MixedSegment::Pinyin(slice.to_owned()));
                }
                dp[j] = Some(State {
                    score: cand_score,
                    has_english: cur.has_english,
                    has_pinyin: true,
                    segs,
                });
            }
        }
    }

    let final_state = dp[n].take()?;
    if !final_state.has_english {
        return None;
    }
    // If the entire input is ALREADY natural full Chinese pinyin (e.g. `xingjiabi` -> 性价比),
    // never split it on a short (<= 3 char) pure-alpha interior acronym like `abi` or `ci`!
    if is_full_pinyin(raw) && !raw.bytes().any(|b| b.is_ascii_digit()) {
        let all_english_short_interior =
            final_state
                .segs
                .iter()
                .enumerate()
                .all(|(idx, seg)| match seg {
                    MixedSegment::English(e) => {
                        idx > 0 && e.len() <= 3 && e.bytes().all(|b| b.is_ascii_alphabetic())
                    }
                    _ => true,
                });
        if all_english_short_interior {
            return None;
        }
    }
    // If input is purely a single English term (no Chinese pinyin and no trailing number),
    // still allow canonical casing (e.g. `ipv6` -> `IPv6`, `http403` -> `HTTP 403`),
    // unless the whole string is pure full pinyin without high-confidence English.
    if !final_state.has_pinyin && final_state.segs.len() == 1 && is_full_pinyin(raw) {
        return None;
    }

    let confidence = (0.78 + (final_state.score / (n as f32 * 2.0)).clamp(0.0, 0.20)).min(0.98);
    Some(MixedPlan {
        segments: final_state.segs,
        confidence,
    })
}

fn valid_pinyin_prefix_exists(s: &str) -> bool {
    let max_len = s.len().min(6);
    for len in 1..=max_len {
        if is_full_pinyin(&s[..len]) {
            return true;
        }
    }
    false
}

/// Formats resolved mixed segments with standard Chinese-English spacing
/// (e.g., `["AI", "网关"] -> "AI 网关"`, `["我正在使用", "Rust", "开发输入法"] -> "我正在使用 Rust 开发输入法"`,
/// `["API", "接口返回", "HTTP", "403"] -> "API 接口返回 HTTP 403"`).
pub fn join_mixed_tokens(parts: &[String]) -> String {
    let mut out = String::new();
    for part in parts {
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            let prev_ascii = out
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric());
            let next_ascii = part
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());
            if prev_ascii || next_ascii {
                out.push(' ');
            }
        }
        out.push_str(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_real_mixed_queries() {
        let plan = segment_mixed("aiwangguan").expect("aiwangguan");
        assert_eq!(
            plan.segments,
            vec![
                MixedSegment::English("AI".into()),
                MixedSegment::Pinyin("wangguan".into()),
            ]
        );

        let plan = segment_mixed("vpszhichiipv6").expect("vpszhichiipv6");
        assert_eq!(
            plan.segments,
            vec![
                MixedSegment::English("VPS".into()),
                MixedSegment::Pinyin("zhichi".into()),
                MixedSegment::English("IPv6".into()),
            ]
        );

        let plan = segment_mixed("githubshangdepr").expect("githubshangdepr");
        assert_eq!(
            plan.segments,
            vec![
                MixedSegment::English("GitHub".into()),
                MixedSegment::Pinyin("shangde".into()),
                MixedSegment::English("PR".into()),
            ]
        );

        let plan = segment_mixed("dockerbushumysql").expect("dockerbushumysql");
        assert_eq!(
            plan.segments,
            vec![
                MixedSegment::English("Docker".into()),
                MixedSegment::Pinyin("bushu".into()),
                MixedSegment::English("MySQL".into()),
            ]
        );

        let plan = segment_mixed("apijiekoufanhuihttp403").expect("apijiekoufanhuihttp403");
        assert_eq!(
            plan.segments,
            vec![
                MixedSegment::English("API".into()),
                MixedSegment::Pinyin("jiekoufanhui".into()),
                MixedSegment::English("HTTP".into()),
                MixedSegment::Number("403".into()),
            ]
        );

        let plan = segment_mixed("wozhengzaishiyongrustkaifashurufa").expect("rust long");
        assert_eq!(
            plan.segments,
            vec![
                MixedSegment::Pinyin("wozhengzaishiyong".into()),
                MixedSegment::English("Rust".into()),
                MixedSegment::Pinyin("kaifashurufa".into()),
            ]
        );

        let plan = segment_mixed("jintiandavalorant").expect("valorant");
        assert_eq!(
            plan.segments,
            vec![
                MixedSegment::Pinyin("jintianda".into()),
                MixedSegment::English("Valorant".into()),
            ]
        );
    }

    #[test]
    fn does_not_corrupt_pure_chinese() {
        assert_eq!(segment_mixed("aiqing"), None);
        assert_eq!(segment_mixed("nihao"), None);
        assert_eq!(segment_mixed("womingtianyaoqubeijing"), None);
    }

    #[test]
    fn joins_with_proper_cjk_ascii_spacing() {
        assert_eq!(join_mixed_tokens(&["AI".into(), "网关".into()]), "AI 网关");
        assert_eq!(
            join_mixed_tokens(&["我正在使用".into(), "Rust".into(), "开发输入法".into()]),
            "我正在使用 Rust 开发输入法"
        );
        assert_eq!(
            join_mixed_tokens(&["API".into(), "接口返回".into(), "HTTP".into(), "403".into()]),
            "API 接口返回 HTTP 403"
        );
    }
}
