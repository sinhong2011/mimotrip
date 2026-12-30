//! Explicit one-shot Windows launch. The sender passes a password line
//! followed by an encrypted .mimoconfig on an inherited pipe, then EOF.
//! No secrets in file paths, arguments, environment variables or logs.
use crate::Profile;
use std::{
    io::{self, Read},
    os::windows::io::{AsHandle, AsRawHandle},
    sync::mpsc,
    thread,
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};
use zeroize::Zeroizing;

const MAX: usize = 128 * 1024 + 1024;
const ERROR: &str = "無法還原本次連線。請確認設定碼與密碼，再重新啟動。";

fn decode(bytes: &[u8]) -> Option<Profile> {
    if bytes.len() > MAX {
        return None;
    }
    let mut lines = std::str::from_utf8(bytes).ok()?.lines();
    let password = lines.next().filter(|s| !s.is_empty() && s.len() <= 1024)?;
    let frames = lines.take(257).map(str::to_owned).collect::<Vec<_>>();
    if !(1..=256).contains(&frames.len()) {
        return None;
    }
    let config = mimo_engine::transfer::open(&frames, password).ok()?;
    if config.nodes.is_empty() {
        return None;
    }
    let mut profile = Profile::default();
    profile.merge_config(&config).ok()?;
    Some(profile)
}

pub(super) fn receive() -> Result<Profile, String> {
    let handle = io::stdin()
        .as_handle()
        .try_clone_to_owned()
        .map_err(|_| ERROR)?;
    // SAFETY: the owned handle stays live during this query.
    if unsafe { GetFileType(handle.as_raw_handle()) } != FILE_TYPE_PIPE {
        return Err(ERROR.into());
    }
    let (send, recv) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("mimo-session".into())
        .spawn(move || {
            let mut data = Zeroizing::new(Vec::with_capacity(MAX + 1));
            let mut pipe = std::fs::File::from(handle).take((MAX + 1) as u64);
            if pipe.read_to_end(&mut data).is_ok() {
                let _ = send.send(decode(&data));
            }
        })
        .map_err(|_| ERROR)?;
    recv.recv_timeout(Duration::from_secs(5))
        .ok()
        .flatten()
        .ok_or_else(|| ERROR.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mimo_engine::{
        Engine,
        transfer::{self, Config, Group, Node},
    };

    #[test]
    fn handoff_requires_an_authenticated_profile_and_preserves_routing() {
        let password = "local test only 57";
        let mut cfg = Config::default();
        cfg.nodes.push(Node {
            name: "example".into(),
            link: "vless://00000000-0000-4000-a000-000000000001@example.org:443?encryption=none&security=tls&type=tcp#example".into(),
            source: None,
        });
        cfg.selected = Some(0);
        cfg.engine = Some("xray".into());
        cfg.mode = Some(1);
        cfg.groups.push(Group {
            name: "example".into(),
            suffix: true,
            enabled: true,
            action: "PROXY".into(),
            entries: vec!["example.org".into()],
        });
        cfg.fallback = Some("DIRECT".into());
        let frames = transfer::seal(cfg, password).unwrap().join("\n");
        let p = decode(format!("{password}\r\n{frames}\n").as_bytes()).unwrap();
        assert_eq!((p.nodes.len(), p.mode, p.port), (1, 1, 10818));
        assert_eq!(p.engine.0, Some(Engine::Xray));
        assert!(p.metered);
        assert_eq!(
            p.effective_rules().unwrap().trim(),
            "DOMAIN-SUFFIX,example.org,PROXY\nMATCH,DIRECT"
        );
        assert!(decode(format!("wrong password\n{frames}").as_bytes()).is_none());
        assert!(decode(b"password\nvless://invalid").is_none());
        assert!(decode(&vec![0; MAX + 1]).is_none());
    }
}
