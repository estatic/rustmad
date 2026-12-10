//! Command-line flags and the final answers.

use std::path::PathBuf;

pub const LANGS: [&str; 4] = ["en", "ru", "pl", "de"];
/// Components the installer can add.
pub const COMPONENTS: [&str; 2] = ["maps", "mesh"];

/// The user's existing MQTT broker (the password is never part of the answers).
#[derive(Debug, Clone, PartialEq)]
pub struct MqttAnswer {
    pub host: String,
    pub port: u16,
    pub user: String,
}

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

/// Search index of the core (`[index] backend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexChoice {
    /// Files on disk: low memory, slower search.
    Disk,
    /// A Qdrant server: fast search, several GB of RAM.
    Qdrant,
}

impl IndexChoice {
    pub fn parse(s: &str) -> Result<IndexChoice, String> {
        match s {
            "disk" => Ok(IndexChoice::Disk),
            "qdrant" => Ok(IndexChoice::Qdrant),
            _ => Err(format!("unknown index {s:?}: use disk or qdrant")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            IndexChoice::Disk => "disk",
            IndexChoice::Qdrant => "qdrant",
        }
    }
}

/// Default Qdrant address for local services.
pub const DEFAULT_QDRANT_URL: &str = "http://localhost:6333";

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
    pub mqtt_host: Option<String>,
    pub mqtt_port: Option<u16>,
    pub mqtt_user: Option<String>,
    pub components: Option<Vec<String>>,
    pub index: Option<IndexChoice>,
    pub qdrant_url: Option<String>,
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
            "--mqtt-host" => f.mqtt_host = Some(need()?),
            "--mqtt-port" => {
                let v = need()?;
                f.mqtt_port = Some(v.parse().map_err(|_| format!("bad --mqtt-port {v:?}"))?);
            }
            "--mqtt-user" => f.mqtt_user = Some(need()?),
            "--no-components" => f.components = Some(Vec::new()),
            "--components" => {
                let v = need()?;
                let list: Vec<String> = v
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                if let Some(bad) = list.iter().find(|c| !COMPONENTS.contains(&c.as_str())) {
                    return Err(format!(
                        "unknown component {bad:?}: use {}",
                        COMPONENTS.join(", ")
                    ));
                }
                f.components = Some(list);
            }
            "--index" => f.index = Some(IndexChoice::parse(&need()?)?),
            "--qdrant-url" => f.qdrant_url = Some(need()?),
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
    /// Existing broker for components; none — no components.
    pub mqtt: Option<MqttAnswer>,
    /// Components to install (`maps`).
    pub components: Vec<String>,
    pub index: IndexChoice,
    /// Qdrant for local services (`--qdrant-url`); Docker uses its own `qdrant` service.
    pub qdrant_url: Option<String>,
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
            lang: f.lang.clone().unwrap_or_else(|| "en".into()),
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
            mqtt: mqtt_from_flags(f),
            components: f.components.clone().unwrap_or_default(),
            index: f.index.unwrap_or(IndexChoice::Disk),
            qdrant_url: f.qdrant_url.clone(),
        }
    }

    /// Refuse before anything is written: components need a broker; local services
    /// with Qdrant need its address (the installer does not install Qdrant).
    pub fn check(&self) -> Result<(), String> {
        if !self.components.is_empty() && self.mqtt.is_none() {
            return Err(format!(
                "components ({}) need an MQTT broker: give --mqtt-host",
                self.components.join(", ")
            ));
        }
        self.validate()
    }

    /// The index part of [`Answers::check`].
    pub fn validate(&self) -> Result<(), String> {
        if self.mode == Mode::Local
            && self.index == IndexChoice::Qdrant
            && self.qdrant_url.is_none()
        {
            return Err("--index=qdrant in local mode needs --qdrant-url=URL".into());
        }
        Ok(())
    }

    pub fn has(&self, component: &str) -> bool {
        self.components.iter().any(|c| c == component)
    }
}

pub fn mqtt_from_flags(f: &Flags) -> Option<MqttAnswer> {
    f.mqtt_host.as_ref().map(|h| MqttAnswer {
        host: h.clone(),
        port: f.mqtt_port.unwrap_or(1883),
        user: f.mqtt_user.clone().unwrap_or_else(|| "rustmad".into()),
    })
}
