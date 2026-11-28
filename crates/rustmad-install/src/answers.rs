//! Command-line flags and the final answers.

use std::path::PathBuf;

pub const LANGS: [&str; 4] = ["ru", "en", "pl", "de"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Docker Compose.
    Docker,
    /// Processes on this computer (systemd --user, launchd, PowerShell).
    Local,
    /// FreeBSD jails: `installer/install.sh`.
    FreeBsd,
}

impl Mode {
    pub fn parse(s: &str) -> Result<Mode, String> {
        match s {
            "docker" => Ok(Mode::Docker),
            "local" => Ok(Mode::Local),
            "freebsd" => Ok(Mode::FreeBsd),
            _ => Err(format!("unknown mode {s:?}: use docker, local or freebsd")),
        }
    }
}

/// Values from flags; `None` — ask (or default with `--yes`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Flags {
    pub lang: Option<String>,
    pub mode: Option<Mode>,
    pub dir: Option<PathBuf>,
    pub provider_url: Option<String>,
    pub chat_model: Option<String>,
    pub embed_model: Option<String>,
    pub assistant: Option<bool>,
    pub wiki: Option<bool>,
    pub repo: Option<PathBuf>,
    pub yes: bool,
}

pub fn parse_args(args: &[String]) -> Result<Flags, String> {
    let mut f = Flags::default();
    for a in args {
        let (k, v) = a
            .split_once('=')
            .map_or((a.as_str(), None), |(k, v)| (k, Some(v)));
        let need = || v.map(str::to_string).ok_or(format!("{k} needs a value"));
        match k {
            "--lang" => {
                let l = need()?;
                if !LANGS.contains(&l.as_str()) {
                    return Err(format!("unknown language {l:?}: use ru, en, pl or de"));
                }
                f.lang = Some(l);
            }
            "--mode" => f.mode = Some(Mode::parse(&need()?)?),
            "--dir" => f.dir = Some(PathBuf::from(need()?)),
            "--provider-url" => f.provider_url = Some(need()?),
            "--chat-model" => f.chat_model = Some(need()?),
            "--embed-model" => f.embed_model = Some(need()?),
            "--no-assistant" => f.assistant = Some(false),
            "--no-wiki" => f.wiki = Some(false),
            "--repo" => f.repo = Some(PathBuf::from(need()?)),
            "--yes" => f.yes = true,
            _ => return Err(format!("unknown flag {a}")),
        }
    }
    Ok(f)
}

/// All answers, ready to render files.
#[derive(Debug, Clone, PartialEq)]
pub struct Answers {
    pub lang: String,
    pub mode: Mode,
    pub dir: PathBuf,
    pub provider_url: String,
    pub chat_model: String,
    pub embed_model: String,
    pub assistant: bool,
    pub wiki: bool,
    /// The rustmad repository (build context, themes, agent files).
    pub repo: PathBuf,
}

/// The repository this installer was built from.
pub fn default_repo() -> PathBuf {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    p.canonicalize().unwrap_or(p)
}

pub const DEFAULT_CHAT_MODEL: &str = "qwen3:8b";
pub const DEFAULT_EMBED_MODEL: &str = "nomic-embed-text";

/// Default install folder: `~/rustmad` (`%USERPROFILE%\rustmad` on Windows).
pub fn default_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("rustmad")
}

/// Default Ollama URL for a mode: containers reach the host by name.
pub fn default_provider_url(mode: Mode) -> &'static str {
    match mode {
        Mode::Docker => "http://host.docker.internal:11434",
        _ => "http://localhost:11434",
    }
}

impl Answers {
    /// Flags plus defaults (the `--yes` path).
    pub fn from_defaults(f: &Flags) -> Answers {
        let mode = f.mode.unwrap_or(Mode::Docker);
        Answers {
            lang: f.lang.clone().unwrap_or_else(|| "ru".into()),
            mode,
            dir: f.dir.clone().unwrap_or_else(default_dir),
            provider_url: f
                .provider_url
                .clone()
                .unwrap_or_else(|| default_provider_url(mode).into()),
            chat_model: f
                .chat_model
                .clone()
                .unwrap_or_else(|| DEFAULT_CHAT_MODEL.into()),
            embed_model: f
                .embed_model
                .clone()
                .unwrap_or_else(|| DEFAULT_EMBED_MODEL.into()),
            assistant: f.assistant.unwrap_or(true),
            wiki: f.wiki.unwrap_or(true),
            repo: f.repo.clone().unwrap_or_else(default_repo),
        }
    }
}
