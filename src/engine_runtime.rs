//! CLI contracts for the external desktop binaries. Keep generated JSON out
//! of command-line arguments, environment variables and configuration files.
use super::{Engine, executable, find_core};
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

pub fn find_engine(engine: Engine) -> Option<PathBuf> {
    let (key, stem) = match engine {
        Engine::Xray => return find_core(),
        Engine::SingBox => ("MIMOTRIP_SING_BOX", "sing-box"),
        Engine::Mihomo => ("MIMOTRIP_MIHOMO", "mihomo"),
        Engine::RustLite => ("MIMOTRIP_XRAY_RUST", "xray-rust"),
    };
    // An explicit but invalid override must not select a different binary.
    if let Some(path) = env::var_os(key) {
        let path = PathBuf::from(path);
        return executable(&path).then_some(path);
    }
    let name = format!("{stem}{}", env::consts::EXE_SUFFIX);
    if let Ok(app) = env::current_exe()
        && let Some(dir) = app.parent()
    {
        for file in [dir.join("cores").join(&name), dir.join(&name)] {
            if executable(&file) {
                return Some(file);
            }
        }
    }
    if let Some(file) = crate::components::engine_index(engine)
        .and_then(crate::components::cached)
        .filter(|p| executable(p))
    {
        return Some(file);
    }
    let paths = env::var_os("PATH").unwrap_or_default();
    let installed = env::split_paths(&paths).map(|dir| dir.join(&name));
    #[cfg(unix)]
    let installed = installed.chain(
        ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(|dir| Path::new(dir).join(&name)),
    );
    let mut installed = installed;
    installed.find(|file| executable(file))
}

pub(super) fn prepare(engine: Engine, exe: &Path) -> Result<(Command, Option<TempDir>), String> {
    if let Some(index) = crate::components::engine_index(engine) {
        crate::components::verify(index, exe)?;
    }
    let mut command = Command::new(std::path::absolute(exe).map_err(|_| "無法解析核心路徑。")?);
    if engine == Engine::Xray {
        // Xray otherwise appends files from a global configuration directory.
        command
            .args(["run", "-format=json", "-config=stdin:"])
            .env_remove("xray.location.confdir")
            .env_remove("XRAY_LOCATION_CONFDIR");
        return Ok((command, None));
    }

    // Never inherit CLASH_CONFIG_STRING, controller overrides, post-up/down
    // scripts or a user's pre-existing profile. The app owns the cache lifetime.
    let mut builder = tempfile::Builder::new();
    builder.prefix("mimo-engine-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir().map_err(|_| "無法建立核心暫存目錄。")?;
    let home = dir.path();
    command
        .env_clear()
        .current_dir(home)
        .env("HOME", home)
        .env("TMPDIR", home)
        .env("XDG_CACHE_HOME", home)
        .env("XDG_CONFIG_HOME", home);
    #[cfg(windows)]
    {
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(value) = env::var_os(key) {
                command.env(key, value);
            }
        }
        for key in ["USERPROFILE", "LOCALAPPDATA", "APPDATA", "TEMP", "TMP"] {
            command.env(key, home);
        }
    }
    match engine {
        Engine::SingBox => command.args(["run", "-c", "stdin"]),
        Engine::Mihomo => command.arg("-d").arg(home).args(["-f", "-"]),
        // The MimoTrip build of xray-rust 0.12 adds stdin support to run.
        Engine::RustLite => command.args(["run", "-config", "-"]),
        Engine::Xray => unreachable!(),
    };
    Ok((command, Some(dir)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{observe, start_engine};
    use mimo_engine::{ALL, Inbound, Request, Selection};
    use ring::rand::{SecureRandom, SystemRandom};
    use serde_json::json;
    use std::net::{Ipv4Addr, TcpListener};
    use std::time::{Duration, Instant};

    #[test]
    fn non_xray_processes_use_private_stdin_and_temporary_home() {
        for engine in [Engine::SingBox, Engine::Mihomo, Engine::RustLite] {
            let (cmd, dir) = prepare(engine, &env::current_exe().unwrap()).unwrap();
            let home = dir.unwrap();
            assert_eq!(cmd.get_current_dir(), Some(home.path()));
            let args: Vec<_> = cmd.get_args().collect();
            let source = if engine == Engine::SingBox {
                "stdin"
            } else {
                "-"
            };
            assert_eq!(args.last().unwrap().to_str(), Some(source));
            assert!(!args.iter().any(|a| a.to_string_lossy().contains('{')));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    home.path().metadata().unwrap().permissions().mode() & 0o077,
                    0
                );
            }
        }
    }

    #[test]
    #[ignore = "set MIMOTRIP_XRAY to a trusted Xray with optional sibling engines"]
    fn installed_engines_bind_and_release() {
        let xray = PathBuf::from(env::var_os("MIMOTRIP_XRAY").unwrap());
        let dir = xray.parent().unwrap();
        let local = Ipv4Addr::LOCALHOST;
        let server_port = TcpListener::bind((local, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut random = [0u8; 16];
        SystemRandom::new().fill(&mut random).unwrap();
        let hex = format!("{:032x}", u128::from_be_bytes(random));
        let id = format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        );
        // bench::transfer creates a fresh ephemeral TCP endpoint on each call.
        let mut server_config = json!({
            "inbounds":[{"listen":local,"port":server_port,"protocol":"vless","tag":"local",
                "settings":{"clients":[{"id":id}],"decryption":"none"}}],
            "outbounds":[{"protocol":"blackhole","tag":"deny"},
                {"protocol":"freedom","tag":"echo","settings":{"firewall":[
                    {"action":"allow","network":"tcp","ip":["127.0.0.1/32"],"port":"1024-65535"},
                    {"action":"block"}]}}],
            "routing":{"rules":[{"type":"field","network":"tcp","ip":["127.0.0.1/32"],
                "port":"1024-65535","outboundTag":"echo"}]}
        });
        observe(&mut server_config);
        let server = start_engine(Engine::Xray, &xray, &server_config, server_port).unwrap();
        let nodes = mimo_engine::import(&format!(
            "vless://{id}@{local}:{server_port}?encryption=none&type=tcp&security=none"
        ))
        .unwrap();
        let addr = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap();
        for (engine, stem) in ALL
            .into_iter()
            .zip(["xray", "sing-box", "mihomo", "xray-rust"])
        {
            let exe = if engine == Engine::Xray {
                xray.clone()
            } else {
                let path = dir.join(format!("{stem}{}", env::consts::EXE_SUFFIX));
                if !path.exists() {
                    continue;
                }
                path
            };
            let plan = Request {
                node: Some(&nodes[0]),
                mode: 0,
                rules: "",
                inbound: Inbound::Mixed(addr.port()),
                selection: Selection(Some(engine)),
                available: engine.mask(),
                xray_stats: false,
            }
            .plan()
            .unwrap();
            let mut core = start_engine(engine, &exe, &plan.config, addr.port()).unwrap();
            let home = core._workspace.as_ref().map(|w| w.path().to_owned());
            let before = server.destinations();
            let stats = mimo_engine::bench::transfer(addr.port())
                .unwrap_or_else(|e| panic!("{} VLESS transfer: {e}", engine.label()));
            assert_eq!(stats["bytes"], 32 * 1024 * 1024);
            // A client that silently bypassed VLESS and used DIRECT must fail.
            let end = Instant::now() + Duration::from_secs(2);
            while server.destinations() == before && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_ne!(
                server.destinations(),
                before,
                "{} bypassed VLESS",
                engine.label()
            );
            assert!(core.running());
            drop(core);
            assert!(home.is_none_or(|p| !p.exists()));
            TcpListener::bind(addr).unwrap();
            println!("{} VLESS OK, released {} {stats}", engine.label(), addr);
        }
    }
}
