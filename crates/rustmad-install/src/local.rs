//! Local services: processes on this computer, no Docker.
//! Linux — `systemd --user` units; macOS — launchd agents; Windows — PowerShell
//! start/stop scripts. Binaries: the core from the repository build, Sausagewiki
//! and ZeroClaw from `cargo install --root <dir>`, `kiwix-serve` from the OS.

use crate::answers::Answers;
use std::path::PathBuf;

/// Pinned sources for `cargo install` (same as the FreeBSD and Docker builds).
pub const SAUSAGEWIKI_GIT: &str = "https://github.com/maghoff/sausagewiki";
pub const SAUSAGEWIKI_REV: &str = "b034dcf61ab299f48b6dce4bad15745e31fc0bca";
pub const ZEROCLAW_GIT: &str = "https://github.com/zeroclaw-labs/zeroclaw";
pub const ZEROCLAW_REV: &str = "6e83982";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Linux,
    MacOs,
    Windows,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// One service: program, arguments, environment.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// A file to write: absolute path and content.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub path: PathBuf,
    pub content: String,
}

fn join(os: Os, base: &std::path::Path, parts: &[&str]) -> String {
    let sep = if os == Os::Windows { "\\" } else { "/" };
    let mut s = base.display().to_string();
    for p in parts {
        if !s.ends_with(sep) {
            s.push_str(sep);
        }
        s.push_str(p);
    }
    s
}

fn exe(os: Os, name: &str) -> String {
    if os == Os::Windows {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// Services for the answers.
pub fn specs(a: &Answers, os: Os) -> Vec<Spec> {
    let d = |parts: &[&str]| join(os, &a.dir, parts);
    let mut out = vec![Spec {
        name: "core".into(),
        program: join(
            os,
            &a.repo,
            &["target", "release", &exe(os, "rustmad-core")],
        ),
        args: vec![d(&["rustmad.toml"])],
        env: vec![],
    }];
    // Kiwix: Linux/macOS — the sync loop (adds new ZIM files); Windows — the
    // library file only (add new ZIM files with kiwix-manage; see README-local).
    out.push(if os == Os::Windows {
        Spec {
            name: "kiwix".into(),
            program: exe(os, "kiwix-serve"),
            args: vec![
                "--port".into(),
                "8080".into(),
                "--library".into(),
                "--monitorLibrary".into(),
                d(&["data", "kiwix", "library.xml"]),
            ],
            env: vec![],
        }
    } else {
        Spec {
            name: "kiwix".into(),
            program: "/bin/sh".into(),
            args: vec![join(
                os,
                &a.repo,
                &["deploy", "docker", "kiwix-entrypoint.sh"],
            )],
            env: vec![
                ("KIWIX_DIR".into(), d(&["data", "kiwix"])),
                ("KIWIX_SHARED".into(), d(&["data", "library"])),
                (
                    "KIWIX_SYNC_SCRIPT".into(),
                    join(
                        os,
                        &a.repo,
                        &["deploy", "kiwix", "freebsd", "kiwix-sync.sh"],
                    ),
                ),
            ],
        }
    });
    if crate::components::needs_fetch(a) {
        out.push(Spec {
            name: "fetch".into(),
            program: join(
                os,
                &a.repo,
                &["target", "release", &exe(os, "rustmad-fetch")],
            ),
            args: vec![d(&["fetch.toml"])],
            env: vec![],
        });
    }
    if a.has("mesh") {
        out.push(Spec {
            name: "mesh".into(),
            program: join(
                os,
                &a.repo,
                &["target", "release", &exe(os, "rustmad-mesh")],
            ),
            args: vec![d(&["mesh.toml"])],
            env: vec![],
        });
    }
    if a.has("maps") {
        out.push(Spec {
            name: "maps".into(),
            program: join(
                os,
                &a.repo,
                &["target", "release", &exe(os, "rustmad-maps")],
            ),
            args: vec![d(&["maps.toml"])],
            env: vec![],
        });
    }
    if a.wiki {
        out.push(Spec {
            name: "wiki".into(),
            program: d(&["bin", &exe(os, "sausagewiki")]),
            args: vec![
                "--address".into(),
                "127.0.0.1".into(),
                "--port".into(),
                "8081".into(),
                d(&["data", "wiki.db"]),
            ],
            env: vec![],
        });
    }
    if a.assistant {
        let home = d(&["assistant"]);
        let mut env = vec![("HOME".into(), home.clone())];
        if os == Os::Windows {
            env.push(("USERPROFILE".into(), home));
        }
        out.push(Spec {
            name: "assistant".into(),
            program: d(&["bin", &exe(os, "zeroclaw")]),
            args: vec!["daemon".into(), "--host".into(), "127.0.0.1".into()],
            env,
        });
    }
    out
}

fn systemd(s: &Spec) -> String {
    let mut u = format!(
        "[Unit]\nDescription=rustmad {}\nAfter=network-online.target\n\n[Service]\n",
        s.name
    );
    for (k, v) in &s.env {
        u.push_str(&format!("Environment={k}={v}\n"));
    }
    u.push_str(&format!("ExecStart={} {}\n", s.program, s.args.join(" ")));
    u.push_str("Restart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n");
    u
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn launchd(s: &Spec, log_dir: &str) -> String {
    let mut p = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
    );
    p.push_str(&format!(
        "  <key>Label</key><string>org.rustmad.{}</string>\n",
        s.name
    ));
    p.push_str("  <key>ProgramArguments</key>\n  <array>\n");
    for a in std::iter::once(&s.program).chain(&s.args) {
        p.push_str(&format!("    <string>{}</string>\n", xml(a)));
    }
    p.push_str("  </array>\n");
    if !s.env.is_empty() {
        p.push_str("  <key>EnvironmentVariables</key>\n  <dict>\n");
        for (k, v) in &s.env {
            p.push_str(&format!(
                "    <key>{}</key><string>{}</string>\n",
                xml(k),
                xml(v)
            ));
        }
        p.push_str("  </dict>\n");
    }
    p.push_str("  <key>RunAtLoad</key><true/>\n  <key>KeepAlive</key><true/>\n");
    p.push_str(&format!(
        "  <key>StandardErrorPath</key><string>{}/{}.log</string>\n",
        xml(log_dir),
        s.name
    ));
    p.push_str("</dict>\n</plist>\n");
    p
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn windows_start(specs: &[Spec]) -> String {
    let mut s = String::from("# rustmad — start local services (written by rustmad-install).\n");
    for sp in specs {
        for (k, v) in &sp.env {
            s.push_str(&format!("$env:{k} = {}\n", ps_quote(v)));
        }
        let args: Vec<String> = sp.args.iter().map(|a| ps_quote(a)).collect();
        s.push_str(&format!(
            "Start-Process -WindowStyle Hidden -FilePath {} -ArgumentList @({})\n",
            ps_quote(&sp.program),
            args.join(", ")
        ));
    }
    s
}

fn windows_stop(specs: &[Spec]) -> String {
    let mut s = String::from("# rustmad — stop local services (written by rustmad-install).\n");
    for sp in specs {
        let name = std::path::Path::new(&sp.program.replace('\\', "/"))
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        s.push_str(&format!(
            "Stop-Process -Name {} -ErrorAction SilentlyContinue\n",
            ps_quote(&name)
        ));
    }
    s
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Service files for the OS. Paths: units and agents under the user's home,
/// Windows scripts in the install folder.
pub fn render_local(a: &Answers, os: Os) -> Vec<File> {
    let sp = specs(a, os);
    match os {
        Os::Linux => sp
            .iter()
            .map(|s| File {
                path: home()
                    .join(".config/systemd/user")
                    .join(format!("rustmad-{}.service", s.name)),
                content: systemd(s),
            })
            .collect(),
        Os::MacOs => {
            let logs = join(os, &a.dir, &["logs"]);
            sp.iter()
                .map(|s| File {
                    path: home()
                        .join("Library/LaunchAgents")
                        .join(format!("org.rustmad.{}.plist", s.name)),
                    content: launchd(s, &logs),
                })
                .collect()
        }
        Os::Windows => vec![
            File {
                path: PathBuf::from(join(os, &a.dir, &["start-rustmad.ps1"])),
                content: windows_start(&sp),
            },
            File {
                path: PathBuf::from(join(os, &a.dir, &["stop-rustmad.ps1"])),
                content: windows_stop(&sp),
            },
        ],
    }
}

/// ZeroClaw config from `agent/zeroclaw.toml`: provider, model, MCP URLs with
/// tokens in headers, gateway without pairing on `host`. Same rules as
/// `deploy/docker/zeroclaw-entrypoint.sh`.
pub fn render_zeroclaw_config(
    template: &str,
    provider_url: &str,
    chat_model: &str,
    mcp_base: &str,
    api_token: &str,
    ops_token: &str,
    host: &str,
) -> String {
    let q = |s: &str| toml::Value::String(s.to_string()).to_string();
    let mut out = String::new();
    for line in template.lines() {
        let l = line.replace("@@CHAT_MODEL@@", chat_model);
        if l.starts_with("uri = ") {
            out.push_str(&format!("uri = {}\n", q(provider_url)));
        } else if l.starts_with("url = \"https://rustmad.home/mcp/ops\"") {
            out.push_str(&format!("url = {}\n", q(&format!("{mcp_base}/mcp/ops"))));
            out.push_str(&format!(
                "headers = {{ Authorization = {} }}\n",
                q(&format!("Bearer {ops_token}"))
            ));
        } else if l.starts_with("url = \"https://rustmad.home/mcp\"") {
            out.push_str(&format!("url = {}\n", q(&format!("{mcp_base}/mcp"))));
            out.push_str(&format!(
                "headers = {{ Authorization = {} }}\n",
                q(&format!("Bearer {api_token}"))
            ));
        } else {
            out.push_str(&l);
            out.push('\n');
        }
    }
    out.push_str(&format!(
        "\n[gateway]\nhost = {}\nport = 42617\nrequire_pairing = false\nallow_public_bind = false\n",
        q(host)
    ));
    out
}

/// `curl -V` output: whether its protocols include `sftp` and `scp` (downloads over ssh).
pub fn curl_has_ssh(curl_v: &str) -> bool {
    curl_v
        .lines()
        .find_map(|l| l.strip_prefix("Protocols:"))
        .is_some_and(|p| {
            let p: Vec<&str> = p.split_whitespace().collect();
            p.contains(&"sftp") && p.contains(&"scp")
        })
}
