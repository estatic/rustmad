//! Docker entrypoints: the generated ZeroClaw config is valid TOML with tokens in headers.

use std::path::Path;

fn repo() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn zeroclaw_entrypoint_writes_valid_config() {
    let tmp = std::env::temp_dir().join(format!("rustmad-zc-ep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("bin")).unwrap();
    // Stub daemon: the script ends with `exec zeroclaw daemon`.
    std::fs::write(tmp.join("bin/zeroclaw"), "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            tmp.join("bin/zeroclaw"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    let path = format!(
        "{}:{}",
        tmp.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let st = std::process::Command::new("sh")
        .arg(repo().join("deploy/docker/zeroclaw-entrypoint.sh"))
        .env("HOME", &tmp)
        .env("PATH", path)
        .env("AGENT_DIR", repo().join("agent"))
        .env("PROVIDER_URL", "http://host.docker.internal:11434")
        .env("CHAT_MODEL", "qwen3:8b")
        .env("ZC_MCP_URL", "http://core:8090")
        .env("ZC_API_TOKEN", "a".repeat(64))
        .env("ZC_OPS_TOKEN", "b".repeat(64))
        .status()
        .unwrap();
    assert!(st.success());
    let text = std::fs::read_to_string(tmp.join(".zeroclaw/config.toml")).unwrap();
    let doc: toml::Value = toml::from_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let servers = doc["mcp"]["servers"].as_array().unwrap();
    let by = |n: &str| {
        servers
            .iter()
            .find(|s| s["name"].as_str() == Some(n))
            .unwrap()
            .clone()
    };
    assert_eq!(by("rustmad")["url"].as_str(), Some("http://core:8090/mcp"));
    assert_eq!(
        by("rustmad")["headers"]["Authorization"].as_str(),
        Some(format!("Bearer {}", "a".repeat(64)).as_str())
    );
    assert_eq!(
        by("rustmad_ops")["url"].as_str(),
        Some("http://core:8090/mcp/ops")
    );
    assert_eq!(
        by("rustmad_ops")["headers"]["Authorization"].as_str(),
        Some(format!("Bearer {}", "b".repeat(64)).as_str())
    );
    assert_eq!(doc["gateway"]["require_pairing"].as_bool(), Some(false));
    assert!(text.contains("uri = \"http://host.docker.internal:11434\""));
    assert!(text.contains("model = \"qwen3:8b\""));
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The config comes from the template and `.env` on every start: a volume with an old
/// config (an older template, old tokens) gets the new agents (navigator) and tokens.
#[test]
fn zeroclaw_entrypoint_rewrites_an_old_config() {
    let tmp = std::env::temp_dir().join(format!("rustmad-zc-ep2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("bin")).unwrap();
    std::fs::create_dir_all(tmp.join(".zeroclaw")).unwrap();
    std::fs::write(tmp.join("bin/zeroclaw"), "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            tmp.join("bin/zeroclaw"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    std::fs::write(
        tmp.join(".zeroclaw/config.toml"),
        "schema_version = 4\n# old template, old token\n[agents.assistant]\n",
    )
    .unwrap();
    let path = format!(
        "{}:{}",
        tmp.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let st = std::process::Command::new("sh")
        .arg(repo().join("deploy/docker/zeroclaw-entrypoint.sh"))
        .env("HOME", &tmp)
        .env("PATH", path)
        .env("AGENT_DIR", repo().join("agent"))
        .env("PROVIDER_URL", "http://host.docker.internal:11434")
        .env("CHAT_MODEL", "qwen3:8b")
        .env("ZC_MCP_URL", "http://core:8090")
        .env("ZC_API_TOKEN", "c".repeat(64))
        .env("ZC_OPS_TOKEN", "d".repeat(64))
        .status()
        .unwrap();
    assert!(st.success());
    let text = std::fs::read_to_string(tmp.join(".zeroclaw/config.toml")).unwrap();
    let doc: toml::Value = toml::from_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert!(doc["agents"].get("navigator").is_some(), "{text}");
    assert!(text.contains(&format!("Bearer {}", "c".repeat(64))));
    assert!(!text.contains("old token"));
    // Skill bundles are declared in the template; the skills come from the image.
    assert!(doc["skill_bundles"].get("nav").is_some(), "{text}");
    assert!(doc["skill_bundles"].get("ops").is_some(), "{text}");
    for (bundle, skill, src) in [
        ("nav", "rustmad-navigator", "navigator.md"),
        ("ops", "rustmad-ops", "ops.md"),
    ] {
        let got = std::fs::read_to_string(
            tmp.join(format!(".zeroclaw/shared/skills/{bundle}/{skill}/SKILL.md")),
        )
        .unwrap_or_else(|e| panic!("{bundle}/{skill}: {e}"));
        let want = std::fs::read_to_string(repo().join("agent/skills").join(src)).unwrap();
        assert_eq!(got, want);
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn zeroclaw_build_fits_a_small_vm() {
    // ZeroClaw's release profile (fat LTO, one codegen unit) needs more than 6 GB.
    let d = std::fs::read_to_string(repo().join("deploy/docker/zeroclaw.Dockerfile")).unwrap();
    for v in [
        "CARGO_PROFILE_RELEASE_LTO=false",
        "CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16",
        "CARGO_BUILD_JOBS=2",
    ] {
        assert!(d.contains(v), "{v}");
    }
}

#[test]
fn zeroclaw_home_is_owned_by_the_service_user() {
    // A new named volume copies owner and mode from the image folder; without it the
    // volume is root-owned and the entrypoint cannot write config.toml.
    let d = std::fs::read_to_string(repo().join("deploy/docker/zeroclaw.Dockerfile")).unwrap();
    assert!(
        d.contains("install -d -o zeroclaw -g zeroclaw /home/zeroclaw/.zeroclaw"),
        "{d}"
    );
}
