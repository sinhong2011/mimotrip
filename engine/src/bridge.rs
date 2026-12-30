use super::*;
use std::ffi::{CString, c_char};
use zeroize::Zeroize;

fn execute(input: &[u8]) -> Result<Value, String> {
    let obj: Value = serde_json::from_slice(input).map_err(|_| "指令格式錯誤")?;
    let text = obj["input"].as_str().unwrap_or_default();
    let select = || {
        serde_json::from_value::<Selection>(obj["engine"].clone())
            .map_err(|_| "未知核心".to_owned())
    };
    let op = obj["op"].as_str();
    let one = || -> Result<Node, String> {
        if text.len() > 65536 {
            return Err("節點設定過大".into());
        }
        let mut nodes = import(text)?;
        if nodes.len() != 1 {
            return Err("每次限用單一節點".into());
        }
        Ok(nodes.remove(0))
    };
    match op {
        Some(
            name @ ("config_collect" | "config_seal" | "config_open" | "sync_seal" | "sync_open"),
        ) => {
            let name = name.to_owned();
            transfer::command(&name, obj).map_err(String::from)
        }
        Some("merge_rules" | "shared_rules") => {
            let existing = obj["existing"].as_str().unwrap_or_default();
            if existing.len() > 128 * 1024 || text.len() > 128 * 1024 {
                return Err("規則不得超過 128 KiB。".into());
            }
            let rules = if op == Some("shared_rules") {
                routing::shared(text)?
            } else {
                routing::merge(existing, text)?
            };
            if rules.len() > 128 * 1024 {
                return Err("合併後的規則超過 128 KiB。".into());
            }
            routing::validate(&rules)?;
            Ok(json!({"rules":rules}))
        }
        Some("node_share") => {
            let mut node = one()?;
            if let Some(name) = obj["name"].as_str() {
                node.name = name.to_owned();
            }
            Ok(json!({"link":node.share_link().unwrap_or_default()}))
        }
        Some("node_info") => Ok(json!({"sni":edit::sni(&one()?)})),
        Some("import" | "edit_node" | "replace_node" | "create_node") => {
            let nodes = match op {
                Some("create_node") => {
                    let fields = serde_json::from_value(obj["fields"].clone())
                        .map_err(|_| "手動節點欄位格式錯誤。")?;
                    vec![edit::create(&fields)?]
                }
                Some("edit_node") => {
                    let optional = |key: &str| match obj.get(key) {
                        None => Ok(None),
                        Some(value) => value.as_str().map(Some).ok_or("節點欄位格式錯誤"),
                    };
                    let port = obj["port"]
                        .as_u64()
                        .and_then(|p| u16::try_from(p).ok())
                        .ok_or("連接埠應介於 1 與 65535。")?;
                    vec![edit::update(
                        &one()?,
                        obj["name"].as_str().ok_or("缺少節點名稱")?,
                        obj["host"].as_str().ok_or("缺少主機名稱")?,
                        port,
                        optional("sni")?,
                        optional("credential")?,
                    )?]
                }
                Some("replace_node") => vec![edit::replacement(text)?],
                _ => import(text)?,
            };
            let entries: Vec<_> = nodes
                .into_iter()
                .map(|n| {
                    json!({"name":n.name,"host":n.host,"port":n.port,"kind":n.protocol,
                    "transport":n.transport,"security":n.security,"link":n.outbound.to_string()})
                })
                .collect();
            Ok(json!({"nodes":entries}))
        }
        Some("plan") => {
            let rules = obj["rules"].as_str().unwrap_or_default();
            if rules.len() > 128 * 1024 || text.len() > 64 * 1024 {
                return Err("設定過大".into());
            }
            let mode = match obj["mode"].as_str() {
                Some("rule") => 1,
                Some("proxy") => 0,
                Some("direct") => 2,
                _ => return Err("未知分流模式".into()),
            };
            let node = if mode != 2 {
                let mut parsed = import(text)?;
                if parsed.len() != 1 {
                    return Err("每次限用單一節點".into());
                }
                parsed.pop()
            } else {
                None
            };
            let plan = Request {
                node: node.as_ref(),
                mode,
                rules,
                inbound: Inbound::Tunnel,
                selection: select()?,
                available: obj["available"]
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or("未知可用核心")?,
                xray_stats: false,
            }
            .plan()?;
            serde_json::to_value(plan).map_err(|_| "無法產生核心設定".into())
        }
        Some("validate") => {
            routing::validate(text)?;
            Ok(json!({"ok":true}))
        }
        Some("bench_config") => {
            let (port, plan) = bench::prepare(select()?.0.ok_or("請指定測試核心")?)?;
            Ok(json!({"config":plan.config,"port":port}))
        }
        Some(op @ ("bench_transfer" | "bench_udp")) => {
            let port = obj["port"]
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .filter(|&v| v >= 1024)
                .ok_or("無效的測試埠")?;
            if op == "bench_udp" {
                bench::udp(port).map_err(|e| match e.kind() {
                    std::io::ErrorKind::Unsupported => "核心拒絕 SOCKS5 UDP ASSOCIATE".into(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
                        "UDP 回環逾時".into()
                    }
                    _ => "本機 UDP 回環驗證失敗".into(),
                })
            } else {
                bench::transfer(port).map_err(|_| "本機轉發驗證失敗".into())
            }
        }
        _ => Err("不支援此指令".into()),
    }
}

/// # Safety
/// Caller lends len readable bytes for this call only. Free a nonnull result exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mimo_command_v1(input: *const u8, len: usize) -> *mut c_char {
    if input.is_null() || len == 0 || len > 4 * 1024 * 1024 {
        return std::ptr::null_mut();
    }
    let result = std::panic::catch_unwind(|| {
        // SAFETY: non-null and length are checked above, caller guarantees a valid slice.
        let data = unsafe { std::slice::from_raw_parts(input, len) };
        let answer = execute(data).unwrap_or_else(|message| json!({"error":message}));
        CString::new(answer.to_string())
            .map(CString::into_raw)
            .unwrap_or(std::ptr::null_mut())
    });
    result.unwrap_or(std::ptr::null_mut())
}

/// # Safety
/// Pointer must have been returned by mimo_command_v1, unmodified and not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mimo_release_v1(ptr: *mut c_char) {
    if !ptr.is_null() {
        // SAFETY: ownership returns from the Swift bridge.
        unsafe { CString::from_raw(ptr) }
            .into_bytes_with_nul()
            .zeroize()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn call(v: Value) -> Value {
        let data = v.to_string();
        unsafe {
            let raw = mimo_command_v1(data.as_ptr(), data.len());
            assert!(!raw.is_null());
            let answer = serde_json::from_slice(std::ffi::CStr::from_ptr(raw).to_bytes()).unwrap();
            mimo_release_v1(raw);
            answer
        }
    }
    #[test]
    fn swift_webdav_interoperates_with_desktop() {
        use base64::prelude::{BASE64_STANDARD, Engine as _};
        let phrase = "本機測試用密碼 only";
        let mut config = transfer::Config::default();
        config
            .subscriptions
            .push("https://feed.example.org/source".into());
        config.rules.push("DOMAIN,example.org,PROXY".into());
        let sealed = call(json!({"op":"sync_seal","password":phrase,"config":config}));
        let data = BASE64_STANDARD
            .decode(sealed["data"].as_str().unwrap())
            .unwrap();
        assert!(transfer::open_sync(&data, phrase).unwrap() == config);
        let local = transfer::seal_sync(config.clone(), phrase).unwrap();
        let opened =
            call(json!({"op":"sync_open","password":phrase,"data":BASE64_STANDARD.encode(local)}));
        assert_eq!(opened["config"], json!(config));
        let invalid = call(json!({"op":"sync_open","password":phrase,"data":"invalid!"}));
        assert!(invalid["error"].is_string() && invalid.get("config").is_none());
    }
    #[test]
    fn swift_command_roundtrip() {
        let v = call(
            json!({"op":"import","input":"vless://00000000-0000-4000-a000-000000000001@127.0.0.1:1234#Try"}),
        );
        assert_eq!(v["nodes"][0]["name"], "Try");
        let shared =
            call(json!({"op":"node_share","input":v["nodes"][0]["link"],"name":"Try another"}));
        let uri = shared["link"].as_str().unwrap();
        assert!(uri.starts_with("vless://") && uri.ends_with("#Try%20another"));
        let copied = call(json!({"op":"import","input":uri}));
        assert_eq!(copied["nodes"][0]["link"], v["nodes"][0]["link"]);
        for engine in ALL {
            let p = call(
                json!({"op":"plan","engine":engine,"input":v["nodes"][0]["link"],"mode":"rule","available":15,"rules":"DOMAIN,test.invalid,REJECT"}),
            );
            assert_eq!(p["engine"], json!(engine));
            assert!(!p["config"].is_null());
        }
        assert!(
            call(json!({"op":"plan","mode":"direct","engine":"invalid","available":15}))["error"]
                .is_string()
        );
        assert!(
            call(json!({"op":"plan","mode":"direct","engine":"mihomo","available":1}))["error"]
                .is_string()
        );
    }
}
