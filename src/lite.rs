//! Run the saved node without initializing the desktop UI.
use crate::{Profile, memory, runtime, vault};
use mimo_engine::{Engine, Selection};
use serde_json::{Value, json};
use std::{
    env,
    net::{Ipv4Addr, TcpListener},
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const USAGE: &str = "mimo-lite                解鎖並啟動已儲存的節點，按 Ctrl+C 停止
mimo-lite --check        隱藏輸入一條分享連結，透過該節點測試 www.gstatic.com 的 HTTPS 204 回應
mimo-lite --bench-local  測量 10 秒本機閒置記憶體，不讀取節點或連外
mimo-lite --engine auto|xray|sing-box|mihomo|rust-lite   本次指定核心
mimo-lite --bench-engine xray|sing-box|mihomo|rust-lite   實測 32 MiB 本機轉發
mimo-lite --bench-udp xray|sing-box|mihomo|rust-lite   測量本機 SOCKS5 UDP 往返時間";

fn saved_config(selection: Option<Selection>) -> Result<(u16, Engine, Value), String> {
    if !vault::exists() {
        return Err("請先在 MimoTrip 介面選取節點並加密儲存。".into());
    }
    let password = Zeroizing::new(
        rpassword::prompt_password("本機解鎖密碼 › ").map_err(|_| "請在互動式終端機輸入密碼。")?,
    );
    let bytes = Zeroizing::new(vault::load(&password)?);
    drop(password);
    let p: Profile = serde_json::from_slice(&bytes).map_err(|_| "無法讀取節點。")?;
    if p.port < 1024 {
        return Err("無效的本機連接埠".into());
    }
    let plan = p.plan(
        selection.unwrap_or(p.engine),
        crate::installed(),
        false,
        false,
        None,
    )?;
    Ok((p.port, plan.engine, plan.config))
}

fn benchmark(engine: Engine, udp: bool) -> Result<(), String> {
    let path = runtime::find_engine(engine).ok_or("此核心未安裝")?;
    let (port, plan) = mimo_engine::bench::prepare(engine)?;
    let start = Instant::now();
    let mut core = runtime::start_engine(engine, &path, &plan.config, port)?;
    let startup = start.elapsed();
    std::thread::sleep(Duration::from_millis(650));
    let mem = || memory::rss_kib(core.id());
    let idle = mem();
    let mut result = std::thread::scope(|scope| {
        let handle = scope.spawn(|| {
            if udp {
                mimo_engine::bench::udp(port)
            } else {
                mimo_engine::bench::transfer(port)
            }
        });
        let mut peak = idle;
        while !handle.is_finished() {
            peak = peak.max(mem());
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut result = handle
            .join()
            .map_err(|_| "測試工作已中止")?
            .map_err(|e| format!("轉發失敗 · {e}"))?;
        result["core_sample_peak_kib"] = json!(peak.max(mem()));
        Ok::<_, String>(result)
    })?;
    if !core.running() {
        return Err("測試時核心中止".into());
    }
    result["core_idle_kib"] = json!(idle);
    result["engine"] = json!(engine);
    result["startup_us"] = json!(startup.as_micros() as u64);
    result["host_kib"] = json!(memory::rss_kib(std::process::id()));
    drop(core);
    println!("{result}");
    Ok(())
}

fn bench_config() -> Result<(u16, Value), String> {
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map_err(|_| "無法分配本機測試埠。")?
        .port();
    let config = json!({
        "log": {"loglevel": "none"},
        "inbounds": [{"protocol":"socks", "listen":"127.0.0.1", "port":port}],
        "outbounds": [{"protocol":"blackhole"}]
    });
    Ok((port, config))
}

fn check_link() -> Result<(), String> {
    let exe = runtime::find_core().ok_or("找不到 Xray")?;
    let raw = Zeroizing::new(
        rpassword::prompt_password("請貼上單一節點分享連結（隱藏輸入） › ")
            .map_err(|_| "無法讀取輸入")?,
    );
    let text = raw.trim();
    if ![
        "vless://",
        "vless\\://",
        "ss://",
        "vmess://",
        "trojan://",
        "hysteria2://",
        "hy2://",
    ]
    .into_iter()
    .any(|prefix| text.starts_with(prefix))
        || text.contains(['\r', '\n'])
    {
        return Err("請輸入單一分享連結".into());
    }
    let (nodes, _) = crate::import::read(text)?;
    let node = nodes.first().ok_or("無法解析節點")?;
    let (port, _) = bench_config()?;
    let mut config = crate::subscription::config(node, port);
    crate::routing::apply(&mut config, 0, "")?;
    let mut core = runtime::start(&exe, &config, port)?;
    println!(
        "{} / {} / {} · 本機核心已啟動",
        node.protocol, node.transport, node.security
    );
    let ms = crate::check_proxy(port)?;
    if !core.running() {
        return Err("核心已停止".into());
    }
    println!("HTTPS 204 · {ms} ms");
    if let (Some(a), Some(b)) = (
        memory::rss_kib(std::process::id()),
        memory::rss_kib(core.id()),
    ) {
        println!("rss_kib={a} xray_rss_kib={b}");
    }
    Ok(())
}

pub fn run() -> Result<(), String> {
    let mut args = env::args_os().skip(1);
    let mut chosen = None;
    let bench = match (args.next(), args.next()) {
        (Some(cmd), Some(value))
            if (cmd == "--engine" || cmd == "--bench-engine" || cmd == "--bench-udp")
                && args.next().is_none() =>
        {
            let pref = if value == "auto" {
                Selection(None)
            } else {
                let v = Value::String(value.into_string().map_err(|_| USAGE)?);
                Selection(Some(serde_json::from_value(v).map_err(|_| USAGE)?))
            };
            if cmd != "--engine" {
                return benchmark(pref.0.ok_or(USAGE)?, cmd == "--bench-udp");
            }
            chosen = Some(pref);
            false
        }
        (None, None) => false,
        (Some(arg), None) if arg == "--system-proxy-lease" => return crate::lease::serve(),
        (Some(arg), None) if arg == "--check" => return check_link(),
        (Some(arg), None) if arg == "--bench-local" => true,
        (Some(arg), None) if arg == "--help" || arg == "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => return Err(USAGE.into()),
    };
    let _instance = if bench {
        None
    } else {
        Some(vault::instance()?)
    };
    let (port, engine, config) = if bench {
        let (port, cfg) = bench_config()?;
        (port, Engine::Xray, cfg)
    } else {
        saved_config(chosen)?
    };
    let exe = runtime::find_engine(engine).ok_or("找不到指定的核心")?;
    let (stop, signal) = mpsc::sync_channel(1);
    ctrlc::set_handler(move || {
        let _ = stop.try_send(());
    })
    .map_err(|_| "無法註冊終止訊號。")?;
    let mut core = runtime::start_engine(engine, &exe, &config, port)?;
    drop(config);
    let start = Instant::now();
    let pid = std::process::id();
    if bench {
        println!("pid={pid} xray_pid={} port={port} seconds=10", core.id());
    } else {
        println!(
            "{} · HTTP / SOCKS5 · 127.0.0.1:{port}  已啟動，按 Ctrl+C 停止。",
            engine.label()
        );
    }
    loop {
        if !core.running() {
            return Err(format!("{} 意外停止，請檢查節點設定。", engine.label()));
        }
        if bench && start.elapsed() >= Duration::from_secs(10) {
            let rss = memory::rss_kib(pid).ok_or("無法取得程式常駐記憶體。")?;
            let xray = memory::rss_kib(core.id()).ok_or("無法取得 Xray 常駐記憶體。")?;
            println!(
                "rss_kib={rss} xray_rss_kib={xray} total_rss_kib={}",
                rss + xray
            );
            break;
        }
        if signal.recv_timeout(Duration::from_secs(1)) != Err(RecvTimeoutError::Timeout) {
            break;
        }
    }
    // Core's Drop reaps our child on both successful and error returns.
    Ok(())
}

#[cfg(test)]
#[test]
fn benchmark_has_no_external_route() {
    let (port, config) = bench_config().unwrap();
    assert_ne!(port, 0);
    assert_eq!(config["inbounds"][0]["listen"], "127.0.0.1");
    assert_eq!(config["inbounds"][0]["port"], port);
    assert_eq!(config["outbounds"], json!([{"protocol":"blackhole"}]));
}
