use serde::Deserialize;
use std::path::PathBuf;

#[derive(Deserialize, Debug)]
#[serde(default)]
pub struct Config {
    /// "llamacpp" | "ollama" | "openai"
    pub backend: String,
    /// Server URL; default 127.0.0.1:8080 (llamacpp, openai) or :11434 (ollama).
    /// llamacpp: connect if it answers, else start our own on this port.
    pub url: Option<String>,
    pub api_key: Option<String>,
    /// Name of an environment variable holding the API key; wins over `api_key`.
    /// Keeps secrets off disk.
    pub api_key_env: Option<String>,
    /// Model name (ollama/openai) or GGUF path / "hf-repo:quant" (llamacpp) to skip auto-pick.
    pub model: Option<String>,
    /// Context size; None = auto from free VRAM.
    pub ctx: Option<u32>,
    /// KV cache type for both K and V: f16 | q8_0 | q4_0.
    pub kv_type: String,
    /// Extra llama-server binaries to consider before PATH.
    pub llama_server: Vec<String>,
    /// VRAM kept free for compute buffers and the desktop.
    pub headroom_mib: u64,
    pub min_ctx: u32,
    /// Permission mode: "ask" (every tool), "reads" (auto-approve read-only tools), "auto" (everything).
    /// Dangerous calls always ask.
    pub mode: String,
    /// UI theme: "auto" | "dark" | "light" | "mono".
    pub theme: String,
    /// Tool rules: a tool name ("write"), "bash:<command prefix>" ("bash:cargo test") or "path:<substring>" (write/edit/patch
    /// to a path containing it, e.g. "path:test_"). Deny wins over allow.
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    /// Compact old turns into the ledger once a request uses this fraction of the context window.
    pub compact_at: f32,
    /// Repo map budget per user turn, in tokens; 0 = off.
    pub map_tokens: usize,
    /// Tool output kept in context: head + tail of this many lines / bytes, the rest saved to a file.
    pub tool_max_lines: usize,
    pub tool_max_bytes: usize,
    /// Model calls per user turn before the turn stops.
    pub max_steps: usize,
    /// Import skills (~/.claude/skills, .claude/skills) and MCP servers (~/.claude.json, .mcp.json) from Claude Code.
    pub claude_import: bool,
    /// `[hooks]`: shell commands per event, run as `sh -c <cmd> hook <event json>` (event JSON in $1), 30 s each.
    /// A nonzero exit from a pre_tool hook blocks the call; post_tool hook output on nonzero exit goes to the model.
    pub hooks: Hooks,
}

#[derive(Deserialize, Debug, Default)]
#[serde(default)]
pub struct Hooks {
    pub pre_tool: Vec<String>,
    pub post_tool: Vec<String>,
    pub session_start: Vec<String>,
    pub session_end: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            backend: "llamacpp".into(),
            url: None,
            api_key: None,
            api_key_env: None,
            model: None,
            ctx: None,
            kv_type: "q8_0".into(),
            llama_server: vec![],
            headroom_mib: 1024,
            min_ctx: 32768,
            mode: "reads".into(),
            theme: "auto".into(),
            allow: vec![],
            deny: vec![],
            compact_at: 0.75,
            map_tokens: 1024,
            tool_max_lines: 80,
            tool_max_bytes: 6000,
            max_steps: 60,
            claude_import: true,
            hooks: Hooks::default(),
        }
    }
}

/// The effective API key: `api_key_env` (read from the environment) wins over a key on disk.
pub fn resolve_api_key(cfg: &Config) -> Option<String> {
    if let Some(name) = &cfg.api_key_env
        && let Ok(v) = std::env::var(name)
        && !v.is_empty()
    {
        return Some(v);
    }
    cfg.api_key.clone()
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// Benchmark switch: `ZORVIK_NO_CUT=1` turns off prompt cache reuse, tool output limits and the terse system line.
/// Repo map / compaction are off via config (`map_tokens = 0`, `compact_at = 9`).
pub fn cut() -> bool {
    std::env::var_os("ZORVIK_NO_CUT").is_none()
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("zorvik")
}

pub fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".cache"))
        .join("zorvik")
}

/// Where `zorvik setup --install-llama` puts llama.cpp builds.
pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
        .join("zorvik")
}

/// `~/.local/share/zorvik/llama.cpp/<build>/llama-server` for every installed build, newest name first.
pub fn llama_install_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(data_dir().join("llama.cpp"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.path())
        .collect();
    v.sort();
    v.reverse();
    v
}

/// Global config, then `.zorvik/config.toml` in the project overriding key by key.
pub fn load(project_root: &std::path::Path) -> Result<Config, String> {
    let mut merged = toml::Table::new();
    for p in [
        config_dir().join("config.toml"),
        project_root.join(".zorvik/config.toml"),
    ] {
        match std::fs::read_to_string(&p) {
            Ok(s) => merge(
                &mut merged,
                s.parse::<toml::Table>()
                    .map_err(|e| format!("{}: {e}", p.display()))?,
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    }
    toml::Value::Table(merged)
        .try_into()
        .map_err(|e| format!("config: {e}"))
}

fn merge(dst: &mut toml::Table, src: toml::Table) {
    for (k, v) in src {
        match (dst.get_mut(&k), v) {
            (Some(toml::Value::Table(d)), toml::Value::Table(s)) => merge(d, s),
            (_, v) => {
                dst.insert(k, v);
            }
        }
    }
}

#[test]
fn project_overrides_global() {
    let mut a: toml::Table = "kv_type = 'q8_0'\nctx = 4096".parse().unwrap();
    merge(&mut a, "ctx = 8192".parse().unwrap());
    let c: Config = toml::Value::Table(a).try_into().unwrap();
    assert_eq!(
        (c.kv_type.as_str(), c.ctx, c.backend.as_str()),
        ("q8_0", Some(8192), "llamacpp")
    );
}
