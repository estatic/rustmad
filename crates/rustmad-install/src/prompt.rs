//! Questions in the terminal: numbered choices, text with a default, yes/no.

use crate::answers::{
    default_dir, default_provider_url, default_repo, mqtt_from_flags, Answers, Flags, IndexChoice,
    Mode, MqttAnswer, DEFAULT_CHAT_MODEL, DEFAULT_EMBED_MODEL, DEFAULT_QDRANT_URL, LANGS,
};
use crate::i18n::t;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

pub struct Prompter<R: BufRead, W: Write> {
    input: R,
    out: W,
}

impl<R: BufRead, W: Write> Prompter<R, W> {
    pub fn new(input: R, out: W) -> Self {
        Prompter { input, out }
    }

    fn line(&mut self) -> io::Result<String> {
        let mut s = String::new();
        if self.input.read_line(&mut s)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no input"));
        }
        Ok(s.trim().to_string())
    }

    /// Numbered choice; returns the index. Empty answer — `default`.
    pub fn choose(
        &mut self,
        title: &str,
        items: &[String],
        default: usize,
        number: &str,
    ) -> io::Result<usize> {
        loop {
            writeln!(self.out, "{title}")?;
            for (i, it) in items.iter().enumerate() {
                writeln!(self.out, "  {}) {it}", i + 1)?;
            }
            write!(self.out, "{number} [{}]: ", default + 1)?;
            self.out.flush()?;
            let l = self.line()?;
            if l.is_empty() {
                return Ok(default);
            }
            if let Ok(n) = l.parse::<usize>() {
                if (1..=items.len()).contains(&n) {
                    return Ok(n - 1);
                }
            }
        }
    }

    /// Text with a default.
    pub fn text(&mut self, q: &str, default: &str) -> io::Result<String> {
        write!(self.out, "{q} [{default}]: ")?;
        self.out.flush()?;
        let l = self.line()?;
        Ok(if l.is_empty() { default.to_string() } else { l })
    }

    /// Yes/no; empty — `default`. Accepts y/n and д/н.
    pub fn yes_no(&mut self, q: &str, default: bool, hint: &str) -> io::Result<bool> {
        loop {
            write!(self.out, "{q} {hint} ")?;
            self.out.flush()?;
            match self.line()?.to_lowercase().as_str() {
                "" => return Ok(default),
                "y" | "yes" | "д" | "да" => return Ok(true),
                "n" | "no" | "н" | "нет" => return Ok(false),
                _ => {}
            }
        }
    }
}

/// Fills the answers: flags first, questions for the rest (language first).
pub fn ask_answers<R: BufRead, W: Write>(f: &Flags, p: &mut Prompter<R, W>) -> io::Result<Answers> {
    if f.yes {
        return Ok(Answers::from_defaults(f));
    }
    let lang = match &f.lang {
        Some(l) => l.clone(),
        None => {
            let items: Vec<String> = [
                "English",
                "Русский",
                "Polski (English texts for now)",
                "Deutsch (English texts for now)",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            LANGS[p.choose("Language", &items, 0, "#")?].to_string()
        }
    };
    let l = lang.as_str();
    let mode = match f.mode {
        Some(m) => m,
        None => {
            let items = vec![
                t(l, "mode_docker"),
                t(l, "mode_local"),
                t(l, "mode_freebsd"),
            ];
            [Mode::Docker, Mode::Local, Mode::FreeBsd]
                [p.choose(&t(l, "mode"), &items, 0, &t(l, "choice"))?]
        }
    };
    let mut a = Answers {
        lang: lang.clone(),
        mode,
        dir: PathBuf::new(),
        provider_url: String::new(),
        chat_model: String::new(),
        embed_model: String::new(),
        assistant: true,
        wiki: true,
        repo: f.repo.clone().unwrap_or_else(default_repo),
        mqtt: mqtt_from_flags(f),
        components: f.components.clone().unwrap_or_default(),
        index: f.index.unwrap_or(IndexChoice::Disk),
        qdrant_url: f.qdrant_url.clone(),
    };
    if mode == Mode::FreeBsd {
        return Ok(a);
    }
    a.dir = match &f.dir {
        Some(d) => d.clone(),
        None => PathBuf::from(p.text(&t(l, "dir"), &default_dir().display().to_string())?),
    };
    a.provider_url = match &f.provider_url {
        Some(u) => u.clone(),
        None => p.text(&t(l, "provider_url"), default_provider_url(mode))?,
    };
    a.chat_model = match &f.chat_model {
        Some(m) => m.clone(),
        None => p.text(&t(l, "chat_model"), DEFAULT_CHAT_MODEL)?,
    };
    a.embed_model = match &f.embed_model {
        Some(m) => m.clone(),
        None => p.text(&t(l, "embed_model"), DEFAULT_EMBED_MODEL)?,
    };
    a.assistant = match f.assistant {
        Some(v) => v,
        None => p.yes_no(&t(l, "assistant"), true, &t(l, "yes_no"))?,
    };
    a.wiki = match f.wiki {
        Some(v) => v,
        None => p.yes_no(&t(l, "wiki"), true, &t(l, "yes_no"))?,
    };
    // Components need the user's existing MQTT broker; an empty host skips them.
    if a.mqtt.is_none() && f.components.as_ref().is_none_or(|c| !c.is_empty()) {
        let host = p.text(&t(l, "mqtt_host"), "")?;
        if !host.trim().is_empty() {
            let port = p.text(&t(l, "mqtt_port"), "1883")?;
            a.mqtt = Some(MqttAnswer {
                host: host.trim().to_string(),
                port: port.trim().parse().unwrap_or(1883),
                user: p.text(&t(l, "mqtt_user"), "rustmad")?,
            });
        }
    }
    if a.mqtt.is_some()
        && f.components.is_none()
        && p.yes_no(&t(l, "maps"), true, &t(l, "yes_no"))?
    {
        a.components = vec!["maps".into()];
    }
    a.index = match f.index {
        Some(i) => i,
        None => {
            let items = vec![t(l, "index_disk"), t(l, "index_qdrant")];
            [IndexChoice::Disk, IndexChoice::Qdrant]
                [p.choose(&t(l, "index"), &items, 0, &t(l, "choice"))?]
        }
    };
    if mode == Mode::Local && a.index == IndexChoice::Qdrant && a.qdrant_url.is_none() {
        a.qdrant_url = Some(p.text(&t(l, "qdrant_url"), DEFAULT_QDRANT_URL)?);
    }
    Ok(a)
}
