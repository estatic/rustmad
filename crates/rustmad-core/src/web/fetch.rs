//! Загрузка страниц из сети с защитой от SSRF.
//!
//! Только `http`/`https`, порты 80/443, публичные адреса (проверка после DNS и для
//! IP-литералов, на каждом перенаправлении), не больше [`MAX_REDIRECTS`]
//! перенаправлений, предел размера и времени.

use crate::config::WebCfg;
use futures_util::StreamExt;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::Url;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

/// Предел перенаправлений.
pub const MAX_REDIRECTS: usize = 5;

/// Какие адреса разрешены.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Net {
    /// Только публичные адреса, порты 80/443. Всегда в службе.
    Public,
    /// Без проверки адресов и портов: только тесты с локальным сервером.
    AnyForTests,
}

/// Тип содержимого страницы: от него зависит обработчик импорта.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageKind {
    Html,
    Pdf,
    Media,
    Other(String),
}

impl PageKind {
    /// Имя для API: `html`, `pdf`, `media`, `other`.
    pub fn name(&self) -> &'static str {
        match self {
            PageKind::Html => "html",
            PageKind::Pdf => "pdf",
            PageKind::Media => "media",
            PageKind::Other(_) => "other",
        }
    }

    /// Текстовое описание типа для человека.
    pub fn mime(&self) -> String {
        match self {
            PageKind::Html => "text/html".into(),
            PageKind::Pdf => "application/pdf".into(),
            PageKind::Media => "video/audio".into(),
            PageKind::Other(t) => t.clone(),
        }
    }
}

/// Тип по заголовку `Content-Type`.
pub fn page_kind(content_type: &str) -> PageKind {
    let t = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match t.as_str() {
        "text/html" | "application/xhtml+xml" => PageKind::Html,
        "application/pdf" => PageKind::Pdf,
        _ if t.starts_with("video/") || t.starts_with("audio/") => PageKind::Media,
        _ => PageKind::Other(t),
    }
}

/// Загруженная страница. Для типов без текста тело не читается (пустое).
#[derive(Debug, Clone)]
pub struct Page {
    pub final_url: String,
    pub kind: PageKind,
    pub body: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("неверный адрес страницы")]
    BadUrl,
    #[error("адрес запрещён: {0}")]
    Blocked(String),
    #[error("страница больше допустимого размера")]
    TooLarge,
    #[error("страница не загрузилась вовремя")]
    Timeout,
    #[error("сайт ответил ошибкой HTTP {0}")]
    Http(u16),
    #[error("ошибка загрузки: {0}")]
    Io(String),
    #[error("страница слишком сложная для разбора")]
    TooComplex,
}

/// Публичный ли адрес: не loopback, не частная сеть, не link-local, не CGNAT,
/// не multicast, не служебные диапазоны, не ULA; IPv4 внутри IPv6 — по IPv4.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public_v4(v4);
            }
            let seg = v6.segments();
            let embedded = |hi: u16, lo: u16| {
                Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8)
            };
            // NAT64 64:ff9b::/96 и 6to4 2002::/16 несут IPv4: проверка по нему.
            if seg[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return is_public_v4(embedded(seg[6], seg[7]));
            }
            if seg[0] == 0x2002 {
                return is_public_v4(embedded(seg[1], seg[2]));
            }
            !(v6.is_loopback()
                || (seg[0] == 0x64 && seg[1] == 0xff9b) // локальный NAT64 64:ff9b:1::/48
                || (seg[0] == 0x2001 && seg[1] < 0x200) // 2001::/23 (Teredo, служебные)
                || (seg[0] & 0xffc0) == 0xfec0 // site-local fec0::/10
                || seg[..4] == [0x100, 0, 0, 0] // discard 100::/64
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg[0] & 0xfe00) == 0xfc00 // ULA fc00::/7
                || (seg[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || (seg[0] == 0x2001 && seg[1] == 0x0db8) // документация
                || (seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0))
            // IPv4-compatible
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64) // CGNAT 100.64/10
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF 192.0.0/24
        || (o[0] == 198 && (o[1] & 0xfe) == 18) // тесты 198.18/15
        || o[0] >= 240)
}

/// Разрешена ли цель (первый запрос и каждое перенаправление): схема, порт,
/// IP-литерал. Имена проверяет резолвер.
pub fn redirect_allowed(url: &Url, net: Net) -> bool {
    target_check(url, net).is_ok()
}

fn target_check(url: &Url, net: Net) -> Result<(), FetchError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(FetchError::Blocked(format!(
            "@@srv.t022@@ {}",
            url.scheme()
        )));
    }
    if net == Net::AnyForTests {
        return Ok(());
    }
    match url.port_or_known_default() {
        Some(80) | Some(443) => {}
        Some(p) => return Err(FetchError::Blocked(format!("@@srv.t023@@ {p}"))),
        None => return Err(FetchError::BadUrl),
    }
    let host = url.host_str().ok_or(FetchError::BadUrl)?;
    let literal = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>();
    match literal {
        Ok(ip) if !is_public_ip(ip) => Err(FetchError::Blocked("@@srv.t024@@".into())),
        _ => Ok(()),
    }
}

/// Резолвер: отбрасывает непубличные адреса. Ни одного публичного — ошибка.
struct PublicResolver;

const BLOCKED_DNS: &str = "rustmad: name resolves only to internal addresses";

impl Resolve for PublicResolver {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|a| is_public_ip(a.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(BLOCKED_DNS.into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

pub struct Fetcher {
    net: Net,
    max_bytes: u64,
    http: reqwest::Client,
}

const BLOCKED_REDIRECT: &str = "rustmad: redirect blocked";

impl Fetcher {
    pub fn new(cfg: &WebCfg, net: Net) -> Self {
        let policy = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > MAX_REDIRECTS || !redirect_allowed(attempt.url(), net) {
                attempt.error(BLOCKED_REDIRECT)
            } else {
                attempt.follow()
            }
        });
        let mut b = reqwest::Client::builder()
            .timeout(Duration::from_millis(cfg.fetch_timeout_ms))
            .redirect(policy)
            .user_agent("rustmad/0.1 (offline library import)")
            // Прокси из окружения обошёл бы проверку адресов резолвером.
            .no_proxy();
        if net == Net::Public {
            b = b.dns_resolver(Arc::new(PublicResolver));
        }
        Self {
            net,
            max_bytes: cfg.fetch_max_bytes,
            http: b.build().expect("reqwest client with static config"),
        }
    }

    pub async fn fetch(&self, url: &str) -> Result<Page, FetchError> {
        let u = Url::parse(url).map_err(|_| FetchError::BadUrl)?;
        target_check(&u, self.net)?;
        let resp = self.http.get(u).send().await.map_err(map_err)?;
        if !resp.status().is_success() {
            return Err(FetchError::Http(resp.status().as_u16()));
        }
        let final_url = resp.url().to_string();
        let kind = page_kind(
            resp.headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or(""),
        );
        if kind != PageKind::Html {
            return Ok(Page {
                final_url,
                kind,
                body: Vec::new(),
            });
        }
        if resp.content_length().is_some_and(|n| n > self.max_bytes) {
            return Err(FetchError::TooLarge);
        }
        let mut body = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(map_err)?;
            if (body.len() + chunk.len()) as u64 > self.max_bytes {
                return Err(FetchError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Page {
            final_url,
            kind,
            body,
        })
    }
}

/// Ошибка reqwest → `FetchError`; отказ резолвера и политики — `Blocked`.
fn map_err(e: reqwest::Error) -> FetchError {
    if e.is_timeout() {
        return FetchError::Timeout;
    }
    let mut src: Option<&dyn std::error::Error> = Some(&e);
    while let Some(s) = src {
        let msg = s.to_string();
        if msg.contains(BLOCKED_DNS) {
            return FetchError::Blocked("@@srv.t024@@".into());
        }
        if msg.contains(BLOCKED_REDIRECT) {
            return FetchError::Blocked("@@srv.t025@@".into());
        }
        src = s.source();
    }
    FetchError::Io(e.to_string())
}
