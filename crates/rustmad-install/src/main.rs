//! `rustmad-install`: asks, writes files, runs commands (each after a yes).
//! Usage: rustmad-install [--lang=ru|en|pl|de] [--mode=docker|local|freebsd]
//!   [--dir=PATH] [--provider-url=URL] [--chat-model=M] [--embed-model=M]
//!   [--no-assistant] [--no-wiki] [--repo=PATH] [--index=disk|qdrant] [--qdrant-url=URL] [--yes]

use rustmad_install::answers::{parse_args, Answers, Mode};
use rustmad_install::components;
use rustmad_install::config::{data_dir, index_change, index_steps, render_config_with};
use rustmad_install::i18n::t;
use rustmad_install::local::{self, Os};
use rustmad_install::prompt::{ask_answers, Prompter};
use std::path::Path;
use std::process::{Command, ExitCode};

struct Ctx<'a> {
    a: &'a Answers,
    yes: bool,
    /// `--index` as given: the FreeBSD installer chooses the index itself without it.
    index_flag: Option<rustmad_install::answers::IndexChoice>,
}

impl Ctx<'_> {
    fn l(&self) -> &str {
        &self.a.lang
    }

    fn confirm(&self, what: &str) -> bool {
        if self.yes {
            return true;
        }
        let mut p = Prompter::new(std::io::stdin().lock(), std::io::stdout());
        println!("{} {what}", t(self.l(), "running"));
        p.yes_no(&t(self.l(), "run_q"), true, &t(self.l(), "yes_no"))
            .unwrap_or(false)
    }

    /// Runs a command after a yes. `false` — declined or failed.
    fn run(&self, cmd: &mut Command) -> bool {
        let shown = format!("{cmd:?}");
        if !self.confirm(&shown) {
            return false;
        }
        match cmd.status() {
            Ok(s) if s.success() => true,
            _ => {
                eprintln!("{} {shown}", t(self.l(), "failed"));
                false
            }
        }
    }

    fn write(&self, path: &Path, content: &str, secret: bool) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, content)?;
        #[cfg(unix)]
        if secret {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        #[cfg(not(unix))]
        let _ = secret;
        println!("{} {}", t(self.l(), "wrote"), path.display());
        Ok(())
    }
}

fn found(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flags = match parse_args(&args) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("rustmad-install: {e}");
            return ExitCode::from(2);
        }
    };
    let a = {
        let mut p = Prompter::new(std::io::stdin().lock(), std::io::stdout());
        match ask_answers(&flags, &mut p) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("rustmad-install: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    if let Err(e) = a.check() {
        eprintln!("rustmad-install: {e}");
        return ExitCode::from(2);
    }
    let ctx = Ctx {
        a: &a,
        yes: flags.yes,
        index_flag: flags.index,
    };
    let r = match a.mode {
        Mode::FreeBsd => freebsd(&ctx),
        Mode::Docker => docker(&ctx),
        Mode::Local => local_services(&ctx),
    };
    match r {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("rustmad-install: {e}");
            ExitCode::FAILURE
        }
    }
}

fn freebsd(ctx: &Ctx) -> std::io::Result<bool> {
    let script = ctx.a.repo.join("installer/install.sh");
    let mut cmd = Command::new("sh");
    cmd.arg(script).arg(format!("--lang={}", ctx.l()));
    if let Some(i) = ctx.index_flag {
        cmd.arg(format!("--index={}", i.as_str()));
    }
    if ctx.yes {
        cmd.arg("--yes");
    }
    Ok(ctx.run(&mut cmd))
}

/// MQTT password: env `MQTT_PASSWORD`, else the one already in `rustmad.toml`
/// (none returned — keep it), else a hidden question. Never a flag, never printed.
fn mqtt_password(ctx: &Ctx, previous: Option<&str>) -> std::io::Result<Option<String>> {
    if ctx.a.mqtt.is_none() {
        return Ok(None);
    }
    if let Ok(p) = std::env::var("MQTT_PASSWORD") {
        return Ok(Some(p));
    }
    let kept = previous
        .and_then(|p| toml::from_str::<toml::Value>(p).ok())
        .and_then(|d| d.get("mqtt")?.get("password")?.as_str().map(str::to_string))
        .is_some_and(|p| !p.is_empty());
    if kept {
        return Ok(None);
    }
    if ctx.yes {
        return Err(std::io::Error::other(
            "set MQTT_PASSWORD in the environment for --yes",
        ));
    }
    rpassword::prompt_password(format!("{}: ", t(ctx.l(), "mqtt_password"))).map(Some)
}

/// Writes `rustmad.toml` (tokens kept from the old file), the component files and the
/// data folders.
fn write_config(ctx: &Ctx) -> std::io::Result<String> {
    let path = ctx.a.dir.join("rustmad.toml");
    let previous = std::fs::read_to_string(&path).ok();
    let pw = mqtt_password(ctx, previous.as_deref())?;
    let cfg = render_config_with(ctx.a, previous.as_deref(), pw.as_deref());
    ctx.write(&path, &cfg, true)?;
    if !ctx.a.components.is_empty() {
        let reg_path = ctx.a.dir.join("components.toml");
        let prev_reg = std::fs::read_to_string(&reg_path).ok();
        let registry = components::render_registry(ctx.a, prev_reg.as_deref());
        ctx.write(&reg_path, &registry, true)?;
        let password = toml::from_str::<toml::Value>(&cfg)
            .ok()
            .and_then(|d| d.get("mqtt")?.get("password")?.as_str().map(str::to_string))
            .unwrap_or_default();
        if components::needs_fetch(ctx.a) {
            let token = components::fetch_token(&registry).unwrap_or_default();
            let fetch = components::render_fetch_toml(ctx.a, &token, &password);
            ctx.write(&ctx.a.dir.join("fetch.toml"), &fetch, true)?;
            std::fs::create_dir_all(ctx.a.dir.join("data"))?;
            if ctx.a.mode == Mode::Local {
                std::fs::create_dir_all(ctx.a.dir.join("data").join(".fetch"))?;
            }
        }
        if ctx.a.has("mesh") {
            let token = components::mesh_token(&registry).unwrap_or_default();
            let mesh = components::render_mesh_toml(ctx.a, &token, &password);
            ctx.write(&ctx.a.dir.join("mesh.toml"), &mesh, true)?;
            let tpath = ctx.a.dir.join("mesh-core.token");
            let prev = std::fs::read_to_string(&tpath).ok();
            let core_token = components::mesh_core_token(prev.as_deref());
            ctx.write(&tpath, &format!("{core_token}\n"), true)?;
            std::fs::create_dir_all(ctx.a.dir.join("data").join("mesh"))?;
        }
        if ctx.a.has("maps") {
            let token = components::maps_token(&registry).unwrap_or_default();
            let maps = components::render_maps_toml(ctx.a, &token, &password);
            ctx.write(&ctx.a.dir.join("maps.toml"), &maps, true)?;
            std::fs::create_dir_all(ctx.a.dir.join("data").join("maps"))?;
        }
    }
    if let Some((from, to)) = index_change(ctx.a, previous.as_deref()) {
        println!("{}", t(ctx.l(), "index_change"));
        for (i, s) in index_steps(ctx.a, from, to).iter().enumerate() {
            println!("  {}. {s}", i + 1);
        }
    }
    if ctx.a.mode == Mode::Local {
        let data = data_dir(ctx.a);
        for d in ["library", "index", "kiwix", "logs"] {
            std::fs::create_dir_all(Path::new(&data).join(d))?;
        }
    }
    Ok(cfg)
}

fn docker(ctx: &Ctx) -> std::io::Result<bool> {
    let cfg = write_config(ctx)?;
    let info = Command::new("docker")
        .args(["info", "--format", "{{.Name}}|{{.OperatingSystem}}"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let gateway = rustmad_install::compose::needs_host_gateway(&info);
    let (compose, env) = rustmad_install::compose::render_compose_for(ctx.a, &cfg, gateway);
    ctx.write(&ctx.a.dir.join("compose.yaml"), &compose, false)?;
    ctx.write(&ctx.a.dir.join(".env"), &env, true)?;
    let ok = Command::new("docker")
        .args(["compose", "version"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        println!("{}", t(ctx.l(), "hint_docker"));
        return Ok(false);
    }
    // Images one by one: parallel Rust builds run out of memory in a small Docker VM.
    let built = rustmad_install::compose::build_services(ctx.a)
        .into_iter()
        .all(|svc| {
            ctx.run(
                Command::new("docker")
                    .args(["compose", "build", svc])
                    .current_dir(&ctx.a.dir),
            )
        });
    let up = built
        && ctx.run(
            Command::new("docker")
                .args(["compose", "up", "-d"])
                .current_dir(&ctx.a.dir),
        );
    if up {
        println!("{} http://localhost:8090/", t(ctx.l(), "done"));
    }
    Ok(up)
}

fn local_services(ctx: &Ctx) -> std::io::Result<bool> {
    let a = ctx.a;
    let os = Os::current();
    let cfg = write_config(ctx)?;
    if !found("cargo") {
        println!("{}", t(ctx.l(), "hint_cargo"));
        return Ok(false);
    }
    // Binaries.
    let core = a.repo.join("target/release").join(if os == Os::Windows {
        "rustmad-core.exe"
    } else {
        "rustmad-core"
    });
    if !core.exists() {
        ctx.run(
            Command::new("cargo")
                .args(["build", "--release", "-p", "rustmad-core"])
                .current_dir(&a.repo),
        );
    }
    let root = a.dir.display().to_string();
    if components::needs_fetch(a) {
        ctx.run(
            Command::new("cargo")
                .args(["build", "--release", "-p", "rustmad-fetch"])
                .current_dir(&a.repo),
        );
        let v = Command::new("curl")
            .arg("-V")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        if !local::curl_has_ssh(&v) {
            eprintln!(
                "warning: curl is missing or has no sftp/scp: downloads over ssh will fail (http, https, ftp work)"
            );
        }
    }
    if a.has("mesh") {
        ctx.run(
            Command::new("cargo")
                .args(["build", "--release", "-p", "rustmad-mesh"])
                .current_dir(&a.repo),
        );
    }
    if a.has("maps") {
        ctx.run(
            Command::new("cargo")
                .args(["build", "--release", "-p", "rustmad-maps"])
                .current_dir(&a.repo),
        );
        ctx.run(Command::new("cargo").args([
            "install",
            "--locked",
            "versatiles@5.16.0",
            "--root",
            &root,
        ]));
        let maps_bin = a.repo.join("target/release").join(if os == Os::Windows {
            "rustmad-maps.exe"
        } else {
            "rustmad-maps"
        });
        ctx.run(
            Command::new(maps_bin)
                .arg("fetch-assets")
                .arg(a.dir.join("maps.toml")),
        );
    }
    if a.wiki {
        ctx.run(Command::new("cargo").args([
            "install",
            "--locked",
            "--git",
            local::SAUSAGEWIKI_GIT,
            "--rev",
            local::SAUSAGEWIKI_REV,
            "--root",
            &root,
            "sausagewiki",
        ]));
    }
    if a.assistant {
        ctx.run(Command::new("cargo").args([
            "install",
            "--locked",
            "--git",
            local::ZEROCLAW_GIT,
            "--rev",
            local::ZEROCLAW_REV,
            "--root",
            &root,
            "zeroclaw",
        ]));
        let zc = a.dir.join("assistant/.zeroclaw/config.toml");
        if !zc.exists() {
            let tpl = std::fs::read_to_string(a.repo.join("agent/zeroclaw.toml"))?;
            let doc: toml::Value =
                toml::from_str(&cfg).unwrap_or(toml::Value::Table(Default::default()));
            let tok = |k: &str| {
                doc.get(k)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            let text = local::render_zeroclaw_config(
                &tpl,
                &a.provider_url,
                &a.chat_model,
                "http://localhost:8090",
                &tok("api_token"),
                &tok("agent_ops_token"),
                "127.0.0.1",
            );
            ctx.write(&zc, &text, true)?;
        }
    }
    if !found("kiwix-serve") {
        println!(
            "{} kiwix-serve. {}",
            t(ctx.l(), "missing"),
            t(ctx.l(), "hint_kiwix")
        );
    }
    // Service files.
    for f in local::render_local(a, os) {
        ctx.write(&f.path, &f.content, false)?;
    }
    let names: Vec<String> = local::specs(a, os).into_iter().map(|s| s.name).collect();
    let started = match os {
        Os::Linux => {
            let units: Vec<String> = names
                .iter()
                .map(|n| format!("rustmad-{n}.service"))
                .collect();
            ctx.run(Command::new("systemctl").args(["--user", "daemon-reload"]))
                && ctx.run(
                    Command::new("systemctl")
                        .args(["--user", "enable", "--now"])
                        .args(&units),
                )
        }
        Os::MacOs => names.iter().all(|n| {
            let plist = local::render_local(a, os)
                .into_iter()
                .find(|f| f.path.ends_with(format!("org.rustmad.{n}.plist")))
                .map(|f| f.path);
            plist.is_some_and(|p| ctx.run(Command::new("launchctl").arg("load").arg("-w").arg(p)))
        }),
        Os::Windows => {
            println!(
                "{} {}",
                t(ctx.l(), "windows_start"),
                a.dir.join("start-rustmad.ps1").display()
            );
            println!("{}", t(ctx.l(), "add_zim_windows"));
            true
        }
    };
    if started {
        println!("{} http://localhost:8090/", t(ctx.l(), "done"));
    }
    Ok(started)
}
