//! Загрузка `rustmad.toml` с оверрайдами из переменных окружения `RUSTMAD_*`.

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Конфигурация rustmad-core. Все службы адресуются по URL.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Config {
    /// Адрес HTTP API rustmad-core. По умолчанию только localhost; наружу — явно.
    #[serde(default = "default_listen")]
    pub listen: String,
    pub qdrant_url: String,
    /// Пусто — Kiwix не настроен.
    #[serde(default)]
    pub kiwix_url: String,
    /// Пусто — вики не настроена.
    #[serde(default)]
    pub wiki_url: String,
    /// Если задан — все запросы к API требуют `Authorization: Bearer <api_token>`.
    #[serde(default)]
    pub api_token: Option<String>,
    /// Токен операций (`/ops/*`, `/mcp/ops`). Нет — создаётся в `ops.token` рядом с конфигом.
    #[serde(default)]
    pub ops_token: Option<String>,
    /// Токен агента (ZeroClaw) для `/mcp/ops`. Нет — файл `agent-ops.token` рядом с конфигом.
    #[serde(default)]
    pub agent_ops_token: Option<String>,
    /// Token of the sync component (`rustmad-sync`): opens only `/ops/sync/*`. None — off.
    #[serde(default)]
    pub sync_ops_token: Option<String>,
    /// Без токена сервер принимает только loopback-`Host` и эти имена (защита от DNS rebinding).
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Каталог библиотеки: `POST /ingest` принимает файлы только отсюда.
    #[serde(default = "default_library_dir")]
    pub library_dir: PathBuf,
    pub embed_model: String,
    /// Размерность векторов модели эмбеддингов (nomic-embed-text — 768, bge-m3 — 1024).
    #[serde(default = "default_embed_dim")]
    pub embed_dim: u64,
    pub provider: ProviderCfg,
    /// Named chat LLM providers; the active one serves chat calls (embeddings stay on
    /// `provider`). Absent — chat calls use `provider.chat()`.
    #[serde(default)]
    pub llm: Option<LlmCfg>,
    /// Шлюз ZeroClaw для чата (`POST /webhook`). Пусто — чат не настроен.
    #[serde(default)]
    pub zeroclaw_url: String,
    /// Токен шлюза (pairing). Не уходит в браузер.
    #[serde(default)]
    pub zeroclaw_token: Option<String>,
    /// Агент ZeroClaw для публичного чата (только инструменты чтения).
    #[serde(default = "default_zeroclaw_agent")]
    pub zeroclaw_agent: String,
    /// Агент ZeroClaw для операций (`POST /ops/chat`, под токеном операций).
    #[serde(default = "default_zeroclaw_ops_agent")]
    pub zeroclaw_ops_agent: String,
    /// ZeroClaw agent for routes and places (`POST /chat` with `agent: "navigator"`).
    #[serde(default = "default_zeroclaw_nav_agent")]
    pub zeroclaw_nav_agent: String,
    /// ZeroClaw agents whose `model_provider` follows `llm.active`.
    #[serde(default = "default_zeroclaw_agents")]
    pub zeroclaw_agents: Vec<String>,
    /// ZeroClaw agent for the map's route review (`POST /maps/review`).
    #[serde(default = "default_zeroclaw_review_agent")]
    pub zeroclaw_review_agent: String,
    /// Манифест курированных тем (D.1): каталог, ссылки, состояние.
    #[serde(default = "default_curate_manifest")]
    pub curate_manifest: PathBuf,
    /// Манифест загруженных файлов (v3 G.1).
    #[serde(default = "default_files_manifest")]
    pub files_manifest: PathBuf,
    /// Предел размера одной загрузки, байт (по умолчанию 64 ГиБ).
    #[serde(default = "default_upload_max_bytes")]
    pub upload_max_bytes: u64,
    /// Кэш переводов (E.1): `<dir>/<lang>/<key>.json`.
    #[serde(default = "default_translations_dir")]
    pub translations_dir: PathBuf,
    /// UI: тема по умолчанию и каталог тем.
    #[serde(default)]
    pub ui: UiCfg,
    /// Индексация загруженных файлов (v3).
    #[serde(default)]
    pub ingest: IngestCfg,
    /// Расшифровка аудио и видео (v3 H.1).
    #[serde(default)]
    pub transcribe: TranscribeCfg,
    /// Реестр компонентов: `[[component]] id, base_url, token`. Нет файла — компонентов нет.
    #[serde(default = "default_components_file")]
    pub components_file: PathBuf,
    /// Кэш манифестов компонентов (без токенов): меню без брокера MQTT.
    #[serde(default = "default_components_cache")]
    pub components_cache: PathBuf,
    /// Брокер MQTT для присутствия и событий компонентов. Нет — компоненты из кэша.
    #[serde(default)]
    pub mqtt: Option<MqttCfg>,
    /// Поиск в сети (SearXNG) и импорт страниц. Пустой `searxng_url` — выключено.
    #[serde(default)]
    pub web: WebCfg,
    /// Хранилище индекса: Qdrant или файлы на диске (`docs/disk-index.md`).
    #[serde(default)]
    pub index: IndexCfg,
    /// Mesh BBS component (`docs/mesh-bbs.md`). No `token_file` — `/mesh/*` is off.
    #[serde(default)]
    pub mesh: MeshCfg,
    /// ZIM sources and downloads (Library tab, "Add books").
    #[serde(default)]
    pub zim: ZimCfg,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct ZimCfg {
    /// The Kiwix OPDS catalog (all entries in one request).
    pub kiwix_catalog_url: String,
    /// Custom sources, the catalog cache and pending downloads. None — the folder of
    /// `files_manifest`.
    pub state_dir: Option<PathBuf>,
}

impl Default for ZimCfg {
    fn default() -> Self {
        Self {
            kiwix_catalog_url: crate::zim_sources::KIWIX_CATALOG.to_string(),
            state_dir: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct MeshCfg {
    /// File with the mesh component token (the installer writes it).
    pub token_file: Option<PathBuf>,
    /// ZeroClaw agent for allowed nodes (whole base).
    pub zeroclaw_mesh_agent: String,
    /// ZeroClaw agent for other nodes (public sources, MCP `/mcp/public`).
    pub zeroclaw_mesh_public_agent: String,
    /// How long `/mesh/ask` waits for the LLM, s.
    pub ask_timeout_secs: u64,
}

impl Default for MeshCfg {
    fn default() -> Self {
        Self {
            token_file: None,
            zeroclaw_mesh_agent: "mesh".into(),
            zeroclaw_mesh_public_agent: "mesh_public".into(),
            ask_timeout_secs: 60,
        }
    }
}

/// Бэкенд индекса.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Qdrant,
    Disk,
}

/// Раздел `[index]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct IndexCfg {
    /// `qdrant` (по умолчанию) или `disk`.
    pub backend: Backend,
    /// Каталог дискового индекса.
    pub dir: PathBuf,
    /// Сколько групп IVF читать на запрос; `None` — max(16, групп / 32).
    pub nprobe: Option<usize>,
}

impl Default for IndexCfg {
    fn default() -> Self {
        Self {
            backend: Backend::Qdrant,
            dir: PathBuf::from("/var/db/rustmad/index"),
            nprobe: None,
        }
    }
}

/// Адрес `chat/completions` провайдера (OpenAI-совместимый API; `/v1` — один раз).
pub fn llm_url(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

/// Поиск в сети через SearXNG-совместимый API и импорт страниц в библиотеку.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct WebCfg {
    /// Адрес SearXNG (`http://searx.home:8888`). Пусто — запросов наружу нет.
    pub searxng_url: String,
    /// Сколько ждать поиск в сети перед вопросом ассистенту, мс.
    pub search_timeout_ms: u64,
    /// Сколько ссылок показывать.
    pub results: usize,
    /// Предел размера страницы, байт.
    pub fetch_max_bytes: u64,
    /// Предел времени загрузки страницы, мс.
    pub fetch_timeout_ms: u64,
    /// Время жизни набора результатов, с.
    pub set_ttl_secs: u64,
    /// Порог косинусного сходства для мержа: не меньше — повтор.
    pub merge_threshold: f32,
    /// Язык поиска SearXNG (`ru`, `en`). Пусто — без параметра.
    pub language: String,
}

impl Default for WebCfg {
    fn default() -> Self {
        Self {
            searxng_url: String::new(),
            search_timeout_ms: 4000,
            results: 8,
            fetch_max_bytes: 5 * 1024 * 1024,
            fetch_timeout_ms: 15000,
            set_ttl_secs: 1800,
            merge_threshold: 0.95,
            language: String::new(),
        }
    }
}

/// Подключение к брокеру MQTT (общий Mosquitto; только темы `rustmad/`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MqttCfg {
    pub host: String,
    #[serde(default = "default_mqtt_port")]
    pub port: u16,
    #[serde(default = "default_mqtt_user")]
    pub user: String,
    pub password: String,
    #[serde(default = "default_mqtt_client_id")]
    pub client_id: String,
}

fn default_mqtt_port() -> u16 {
    1883
}

fn default_mqtt_user() -> String {
    "rustmad".to_string()
}

fn default_mqtt_client_id() -> String {
    "rustmad-core".to_string()
}

fn default_components_file() -> PathBuf {
    PathBuf::from("/usr/local/etc/rustmad/components.toml")
}

fn default_components_cache() -> PathBuf {
    PathBuf::from("/var/db/rustmad/components.json")
}

/// Программы и модель расшифровки речи.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TranscribeCfg {
    #[serde(default = "default_ffmpeg")]
    pub ffmpeg: PathBuf,
    #[serde(default = "default_whisper")]
    pub whisper: PathBuf,
    #[serde(default = "default_whisper_model")]
    pub model: PathBuf,
    /// Предел времени на всю расшифровку одного файла (секунды). Дольше — процесс
    /// убит, файл `failed`: зависшая программа не держит очередь.
    #[serde(default = "default_transcribe_timeout")]
    pub timeout_secs: u64,
}

impl Default for TranscribeCfg {
    fn default() -> Self {
        Self {
            ffmpeg: default_ffmpeg(),
            whisper: default_whisper(),
            model: default_whisper_model(),
            timeout_secs: default_transcribe_timeout(),
        }
    }
}

/// 6 часов: запас для долгого видео на CPU.
fn default_transcribe_timeout() -> u64 {
    6 * 3600
}

fn default_ffmpeg() -> PathBuf {
    PathBuf::from("/usr/local/bin/ffmpeg")
}

fn default_whisper() -> PathBuf {
    PathBuf::from("/usr/local/bin/whisper-cli")
}

fn default_whisper_model() -> PathBuf {
    PathBuf::from("/var/db/rustmad/models/ggml-base.bin")
}

/// Индексация загруженных файлов.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct IngestCfg {
    /// Включено — загруженный файл сразу идёт в индексацию. Выключено — ждёт в списке.
    #[serde(default)]
    pub auto_index: bool,
}

/// Настройки UI.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct UiCfg {
    /// Тема по умолчанию (каталог `themes/<theme>/`).
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Каталог тем.
    #[serde(default = "default_themes_dir")]
    pub themes_dir: PathBuf,
    /// Операции UI (`/ops/*`: файлы, настройки, подтверждения) без токена — для всех в LAN.
    /// Требование пользователя: в UI не вводить токены. MCP агента — всегда по токену.
    #[serde(default = "default_open_ops")]
    pub open_ops: bool,
    /// Application language (`ru` by default; `en`, `pl`, `de`).
    #[serde(default)]
    pub lang: crate::i18n::Lang,
}

impl Default for UiCfg {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            themes_dir: default_themes_dir(),
            open_ops: default_open_ops(),
            lang: crate::i18n::Lang::default(),
        }
    }
}

fn default_open_ops() -> bool {
    true
}

fn default_theme() -> String {
    "terminal".to_string()
}

fn default_themes_dir() -> PathBuf {
    PathBuf::from("themes")
}

fn default_library_dir() -> PathBuf {
    PathBuf::from("library")
}

fn default_embed_dim() -> u64 {
    768
}

fn default_zeroclaw_agent() -> String {
    "assistant".to_string()
}

fn default_curate_manifest() -> PathBuf {
    PathBuf::from("/var/db/rustmad/curated.json")
}

fn default_files_manifest() -> PathBuf {
    PathBuf::from("/var/db/rustmad/files.json")
}

fn default_upload_max_bytes() -> u64 {
    crate::files::DEFAULT_MAX_BYTES
}

fn default_translations_dir() -> PathBuf {
    PathBuf::from("/var/db/rustmad/translations")
}

fn default_zeroclaw_ops_agent() -> String {
    "operator".to_string()
}

fn default_zeroclaw_nav_agent() -> String {
    "navigator".to_string()
}

fn default_zeroclaw_agents() -> Vec<String> {
    ["assistant", "operator", "navigator", "reviewer"]
        .map(String::from)
        .to_vec()
}

fn default_zeroclaw_review_agent() -> String {
    "reviewer".to_string()
}

fn default_listen() -> String {
    "127.0.0.1:8090".to_string()
}

/// OpenAI-совместимый провайдер LLM и эмбеддингов.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct ProviderCfg {
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: Option<String>,
    /// Separate OpenAI-compatible server for chat calls (curation, translation, web
    /// summaries), e.g. llama.cpp. Embeddings stay on `base_url`. Empty — same server.
    #[serde(default)]
    pub chat_base_url: Option<String>,
    /// API key of `chat_base_url`. `api_key` never goes to the chat server.
    #[serde(default)]
    pub chat_api_key: Option<String>,
    /// Model folder of a local llama.cpp server (OS image), read-only: `chat/*.gguf` and
    /// `embed/*.gguf`. With it Status says "waiting for a model" while a folder is empty.
    #[serde(default)]
    pub models_dir: Option<std::path::PathBuf>,
}

impl ProviderCfg {
    /// Provider for chat calls: `chat_base_url` with its own key, or this provider.
    pub fn chat(&self) -> ProviderCfg {
        match self.chat_base_url.as_deref().map(str::trim) {
            Some(url) if !url.is_empty() => ProviderCfg {
                base_url: url.to_string(),
                model: self.model.clone(),
                api_key: self.chat_api_key.clone(),
                chat_base_url: None,
                chat_api_key: None,
                models_dir: None,
            },
            _ => self.clone(),
        }
    }
}

/// `[llm]`: named chat providers and the active one.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LlmCfg {
    pub active: String,
    #[serde(default)]
    pub providers: std::collections::BTreeMap<String, LlmProvider>,
}

/// One chat provider: an OpenAI-compatible server and the matching ZeroClaw provider alias.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LlmProvider {
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub api_key: Option<String>,
    /// ZeroClaw `providers.models` alias for the same server (`llamacpp.pc`).
    #[serde(default)]
    pub zeroclaw_provider: Option<String>,
}

impl LlmProvider {
    /// As a provider for chat calls (its own key only).
    pub fn to_provider(&self) -> ProviderCfg {
        ProviderCfg {
            base_url: self.base_url.clone(),
            model: self.model.clone(),
            api_key: self.api_key.clone(),
            chat_base_url: None,
            chat_api_key: None,
            models_dir: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read config file {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid config: {0}")]
    Invalid(String),
    #[error("invalid {key}: {value:?}")]
    Env { key: &'static str, value: String },
}

impl Config {
    /// Provider for chat calls: the active `[llm]` entry, else `provider.chat()`.
    pub fn chat_provider(&self) -> ProviderCfg {
        match &self.llm {
            Some(l) => l
                .providers
                .get(&l.active)
                .map(LlmProvider::to_provider)
                .unwrap_or_else(|| self.provider.chat()),
            None => self.provider.chat(),
        }
    }

    /// Читает TOML-файл и применяет оверрайды из окружения процесса.
    /// The folder of the ZIM sources state (`[zim] state_dir`, else beside `files_manifest`).
    pub fn zim_state_dir(&self) -> PathBuf {
        self.zim.state_dir.clone().unwrap_or_else(|| {
            self.files_manifest
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        })
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        Self::load_with_env(path, |key| std::env::var(key).ok())
    }

    /// Как [`Config::load`], но источник переменных окружения задаёт вызывающий.
    pub fn load_with_env(
        path: &Path,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&text, env)
    }

    /// Разбирает TOML из строки и применяет оверрайды `RUSTMAD_*`.
    pub fn from_toml_str(
        text: &str,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let mut cfg: Config = toml::from_str(text)?;
        if let Some(l) = &cfg.llm {
            if !l.providers.contains_key(&l.active) {
                return Err(ConfigError::Invalid(format!(
                    "llm.active {:?} is not in [llm.providers]",
                    l.active
                )));
            }
        }
        let set = |key: &str, field: &mut String| {
            if let Some(value) = env(key) {
                *field = value;
            }
        };
        set("RUSTMAD_LISTEN", &mut cfg.listen);
        set("RUSTMAD_QDRANT_URL", &mut cfg.qdrant_url);
        set("RUSTMAD_KIWIX_URL", &mut cfg.kiwix_url);
        set("RUSTMAD_WIKI_URL", &mut cfg.wiki_url);
        set("RUSTMAD_EMBED_MODEL", &mut cfg.embed_model);
        set("RUSTMAD_PROVIDER_BASE_URL", &mut cfg.provider.base_url);
        set("RUSTMAD_PROVIDER_MODEL", &mut cfg.provider.model);
        if let Some(token) = env("RUSTMAD_API_TOKEN") {
            cfg.api_token = Some(token);
        }
        if let Some(token) = env("RUSTMAD_OPS_TOKEN") {
            cfg.ops_token = Some(token);
        }
        if let Some(v) = env("RUSTMAD_AUTO_INDEX") {
            cfg.ingest.auto_index = matches!(v.trim(), "1" | "true" | "yes");
        }
        if let Some(token) = env("RUSTMAD_AGENT_OPS_TOKEN") {
            cfg.agent_ops_token = Some(token);
        }
        if let Some(token) = env("RUSTMAD_SYNC_OPS_TOKEN") {
            cfg.sync_ops_token = Some(token);
        }
        if let Some(hosts) = env("RUSTMAD_ALLOWED_HOSTS") {
            cfg.allowed_hosts = hosts
                .split(',')
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(String::from)
                .collect();
        }
        if let Some(dir) = env("RUSTMAD_LIBRARY_DIR") {
            cfg.library_dir = PathBuf::from(dir);
        }
        if let Some(key) = env("RUSTMAD_PROVIDER_API_KEY") {
            cfg.provider.api_key = Some(key);
        }
        if let Some(url) = env("RUSTMAD_PROVIDER_CHAT_BASE_URL") {
            cfg.provider.chat_base_url = Some(url);
        }
        if let Some(key) = env("RUSTMAD_PROVIDER_CHAT_API_KEY") {
            cfg.provider.chat_api_key = Some(key);
        }
        set("RUSTMAD_UI_THEME", &mut cfg.ui.theme);
        set("RUSTMAD_ZEROCLAW_URL", &mut cfg.zeroclaw_url);
        set("RUSTMAD_ZEROCLAW_AGENT", &mut cfg.zeroclaw_agent);
        set("RUSTMAD_ZEROCLAW_NAV_AGENT", &mut cfg.zeroclaw_nav_agent);
        set(
            "RUSTMAD_ZEROCLAW_REVIEW_AGENT",
            &mut cfg.zeroclaw_review_agent,
        );
        if let Some(token) = env("RUSTMAD_ZEROCLAW_TOKEN") {
            cfg.zeroclaw_token = Some(token);
        }
        if let Some(dim) = env("RUSTMAD_EMBED_DIM") {
            cfg.embed_dim = match dim.trim().parse() {
                Ok(n) if n > 0 => n,
                _ => {
                    return Err(ConfigError::Env {
                        key: "RUSTMAD_EMBED_DIM",
                        value: dim,
                    })
                }
            };
        }
        if let Some(l) = env("RUSTMAD_UI_LANG") {
            cfg.ui.lang = l.parse().map_err(|_| ConfigError::Env {
                key: "RUSTMAD_UI_LANG",
                value: l,
            })?;
        }
        if let Some(dir) = env("RUSTMAD_THEMES_DIR") {
            cfg.ui.themes_dir = PathBuf::from(dir);
        }
        if let Some(b) = env("RUSTMAD_INDEX_BACKEND") {
            cfg.index.backend = match b.trim() {
                "qdrant" => Backend::Qdrant,
                "disk" => Backend::Disk,
                _ => {
                    return Err(ConfigError::Env {
                        key: "RUSTMAD_INDEX_BACKEND",
                        value: b,
                    })
                }
            };
        }
        if let Some(dir) = env("RUSTMAD_INDEX_DIR") {
            cfg.index.dir = PathBuf::from(dir);
        }
        Ok(cfg)
    }
}

/// Writes `[index] backend` into a config file: replaces the `backend` line of
/// `[index]`, adds the key to an existing `[index]`, or appends the section. Other
/// lines and comments stay. Written in place: the owner and mode of the file stay
/// (the core user may write the file but not create files next to it).
pub fn set_index_backend(path: &Path, backend: Backend) -> std::io::Result<()> {
    let text = std::fs::read_to_string(path)?;
    let line = format!(
        "backend = \"{}\"",
        match backend {
            Backend::Qdrant => "qdrant",
            Backend::Disk => "disk",
        }
    );
    let mut out: Vec<String> = Vec::new();
    let (mut in_index, mut seen, mut done) = (false, false, false);
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            if in_index && !done {
                out.push(line.clone());
                done = true;
            }
            in_index = t == "[index]";
            seen |= in_index;
        } else if in_index && !done && t.split('=').next().map(str::trim) == Some("backend") {
            out.push(line.clone());
            done = true;
            continue;
        }
        out.push(l.to_string());
    }
    if in_index && !done {
        out.push(line.clone());
    }
    let mut s = out.join("\n");
    if text.ends_with('\n') || !seen {
        s.push('\n');
    }
    if !seen {
        s.push_str(&format!("\n[index]\n{line}\n"));
    }
    std::fs::write(path, s)
}
