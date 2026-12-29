//! Disposable, opt-in developer proxy. No system proxy, certificate store or vault writes.
use serde_json::Value;
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

struct Worker {
    child: Option<Child>,
    rx: Receiver<Value>,
    launch: Instant,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        if let Some(mut sink) = child.stdin.take() {
            let _ = sink.write_all(b"stop\n");
        }
        for _ in 0..10 {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // Allow in-flight requests time to finish cleanup without holding the UI.
        let pid = child.id();
        let _ = std::thread::Builder::new()
            .name(format!("inspect-stop-{pid}"))
            .spawn(move || {
                for _ in 0..150 {
                    if let Ok(Some(_)) = child.try_wait() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
    }
}

#[derive(Default)]
pub struct Inspector {
    // A previous Windows test can still own the fixed port during TIME_WAIT.
    #[cfg(test)]
    test_port: Option<u16>,
    worker: Option<Worker>,
    rows: VecDeque<Value>,
    paused: VecDeque<(u64, Instant)>,
    ca: String,
    status: String,
    selected: Option<u64>,
}

fn executable() -> Result<Command, String> {
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .ok_or("找不到應用程式目錄")?;
    let tools = dir.join("tools");
    #[cfg(test)]
    let tools = std::env::var_os("MIMOTRIP_TEST_INSPECT_TOOLS")
        .map(PathBuf::from)
        .unwrap_or(tools);
    let packaged = tools.join(format!("mimo-inspect{}", std::env::consts::EXE_SUFFIX));
    let mut cmd = if packaged.is_file() {
        Command::new(packaged)
    } else if let Some(path) = crate::components::cached(crate::components::INSPECT) {
        crate::components::verify(crate::components::INSPECT, &path)?;
        Command::new(path)
    } else {
        let python = std::env::var_os("MIMOTRIP_INSPECT_PYTHON")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                dir.join(if cfg!(windows) {
                    ".inspect-venv/Scripts/python.exe"
                } else {
                    ".inspect-venv/bin/python3"
                })
            });
        let script = tools.join("mimo-inspect.py");
        if !python.is_absolute() || !python.is_file() || !script.is_file() {
            return Err("請到「偏好設定 → 下載元件」安裝 HTTPS 檢視工具。".into());
        }
        let mut cmd = Command::new(python);
        cmd.args(["-I", "-u"]).arg(script);
        cmd
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(cmd)
}

fn arguments(mode: usize, input: &str) -> Result<Vec<String>, String> {
    let fields: Vec<_> = input.split('\n').collect();
    if fields.len() != 3 || input.len() > 2048 || fields.iter().any(|x| x.contains(['\r', '\0'])) {
        return Err("請檢查偵錯設定，欄位不可換行".into());
    }
    let invalid = "請指定測試用 HTTPS 網址，不含帳號、查詢參數或片段";
    let url = url::Url::parse(fields[0]).map_err(|_| invalid)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || fields[0].contains(['@', '\\'])
    {
        return Err(invalid.into());
    }
    let port = url.port().unwrap_or(443);
    let host = url.host_str().ok_or(invalid)?;
    if port == 0 || (port == 18089 && matches!(host, "127.0.0.1" | "localhost")) {
        return Err("測試站與偵錯代理不可使用同一個本機埠".into());
    }
    let mut args: Vec<String> = vec![
        "--opt-in".into(),
        "--listen-port".into(),
        "18089".into(),
        "--host".into(),
        host.into(),
        "--target-port".into(),
        port.to_string(),
        "--path".into(),
        url.path().into(),
    ];
    let arg = fields[1];
    match mode {
        0 => {}
        1 => args.push("--breakpoint".into()),
        2 if arg.starts_with('/') && !arg.contains(['?', '#']) => {
            args.extend(["--rewrite-path".into(), arg.into()])
        }
        3 if !arg.is_empty() && arg.len() <= 256 && fields[2].len() <= 256 => {
            args.extend([
                "--replace-from".into(),
                arg.into(),
                "--replace-to".into(),
                fields[2].into(),
            ]);
        }
        4 if std::path::Path::new(arg).is_absolute() && std::path::Path::new(arg).is_file() => {
            args.extend(["--mock-file".into(), arg.into()]);
        }
        _ => return Err("請填寫新路徑、要取代的文字，或本機回應檔的完整路徑".into()),
    }
    Ok(args)
}

impl Inspector {
    pub fn running(&self) -> bool {
        self.worker.is_some()
    }
    pub fn action(&mut self, op: u64, idx: usize, input: &str) -> Result<&'static str, String> {
        match op {
            31 => {
                if self.running() {
                    return Err("已有偵錯工作階段".into());
                }
                let args = arguments(idx, input)?;
                #[cfg(test)]
                let args = {
                    let mut args = args;
                    if let Some(port) = self.test_port {
                        let index = args.iter().position(|s| s == "--listen-port").unwrap();
                        args[index + 1] = port.to_string();
                    }
                    args
                };
                let mut child = executable()?
                    .args(args)
                    .spawn()
                    .map_err(|_| "無法啟動本機 HTTPS 偵錯工具")?;
                let stdout = child.stdout.take().unwrap();
                let (tx, rx) = mpsc::sync_channel(64);
                let worker = Worker {
                    child: Some(child),
                    rx,
                    launch: Instant::now(),
                };
                std::thread::Builder::new()
                    .name("mimo-https".into())
                    .spawn(move || {
                        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                            if line.len() <= 8192
                                && let Ok(item) = serde_json::from_str(&line)
                                && tx.send(item).is_err()
                            {
                                break;
                            }
                        }
                    })
                    .map_err(|_| "無法接收偵錯事件")?;
                self.rows.clear();
                self.selected = None;
                self.status = "建立本次測試憑證中…".into();
                self.worker = Some(worker);
                Ok("正在啟動本機偵錯…")
            }
            32 => {
                self.stop("已停止，臨時憑證不再使用");
                Ok("已停止 HTTPS 偵錯")
            }
            33 | 34 => {
                let id = self.paused.front().ok_or("沒有等待中的請求")?.0;
                let sink = self
                    .worker
                    .as_mut()
                    .and_then(|w| w.child.as_mut()?.stdin.as_mut())
                    .ok_or("偵錯未啟動")?;
                let act = if op == 33 { "resume" } else { "abort" };
                writeln!(sink, "{act} {id}").map_err(|_| "斷點已失效")?;
                self.paused.pop_front();
                Ok(if op == 33 {
                    "已放行請求"
                } else {
                    "已中止請求"
                })
            }
            35 => {
                self.rows.clear();
                self.selected = None;
                Ok("已清除本次請求摘要")
            }
            36 => {
                self.selected = self.rows.get(idx).and_then(|v| v["id"].as_u64());
                Ok("")
            }
            _ => Err("未知偵錯指令".into()),
        }
    }
    fn stop(&mut self, label: &str) {
        self.worker.take();
        self.ca.clear();
        self.paused.clear();
        self.status = label.into();
    }
    fn ingest(&mut self, item: Value) {
        let id = item["id"].as_u64().unwrap_or(0);
        match item["event"].as_str() {
            Some("ready") => {
                self.ca = item["ca"].as_str().unwrap_or("").into();
                self.status = "127.0.0.1:18089  ·  等待測試用戶端".into()
            }
            Some("break") if id > 0 && self.paused.len() < 32 => {
                self.paused.push_back((id, Instant::now()))
            }
            Some("flow") if id > 0 => {
                self.paused.retain(|(n, _)| *n != id);
                if self.rows.len() >= 500 {
                    self.rows.pop_back();
                }
                self.rows.push_front(item);
                self.status = "127.0.0.1:18089  ·  正在擷取".into()
            }
            Some("error") => self.stop("無法啟動，請檢查路徑、埠及工具相依套件"),
            _ => {}
        }
    }
    pub fn poll(&mut self) {
        if !self.running() {
            return;
        }
        for _ in 0..64 {
            let Some(item) = self.worker.as_ref().and_then(|w| w.rx.try_recv().ok()) else {
                break;
            };
            self.ingest(item);
        }
        self.paused.retain(|(_, at)| at.elapsed().as_secs() < 20);
        if let Some(w) = self.worker.as_mut() {
            if w.child
                .as_mut()
                .is_none_or(|c| c.try_wait().ok().flatten().is_some())
            {
                self.stop("服務已結束，請檢查網址、埠和工具相依套件");
            } else if self.ca.is_empty() && w.launch.elapsed().as_secs() > 20 {
                self.stop("啟動逾時，偵錯服務已停止");
            }
        }
    }
    fn detail(&self) -> Option<&Value> {
        self.selected
            .and_then(|id| self.rows.iter().find(|r| r["id"] == id))
            .or_else(|| self.rows.front())
    }
    pub fn number(&self, key: u64) -> u64 {
        match key {
            40 => self.running() as u64,
            41 => self.rows.len() as u64,
            42 => self
                .paused
                .front()
                .map_or(0, |(_, t)| 20u64.saturating_sub(t.elapsed().as_secs())),
            43 => (!self.ca.is_empty()) as u64,
            44..=47 => self
                .detail()
                .and_then(|r| {
                    r[["connectMs", "tlsMs", "serverMs", "ms"][(key - 44) as usize]].as_u64()
                })
                .unwrap_or(0),
            48 => self.rows.iter().filter(|r| r["rewritten"] == true).count() as u64,
            49 => self
                .rows
                .iter()
                .filter(|r| r["status"].as_u64().unwrap_or(0) >= 400)
                .count() as u64,
            6000..=6499 => self
                .rows
                .get((key - 6000) as usize)
                .and_then(|r| r["status"].as_u64())
                .unwrap_or(0),
            _ => 0,
        }
    }
    pub fn display(&self, key: u64, idx: usize) -> String {
        match key {
            40 => return self.status.clone(),
            41 => return self.ca.clone(),
            42 => {
                return self.detail().map_or_else(String::new, |r| {
                    format!(
                        "#{}   {}   {}{}  ·  {}",
                        r["id"],
                        r["method"].as_str().unwrap_or(""),
                        super::abbreviate(r["host"].as_str().unwrap_or(""), 24),
                        super::abbreviate(r["path"].as_str().unwrap_or(""), 25),
                        r["responseType"].as_str().unwrap_or("—")
                    )
                });
            }
            _ => {}
        }
        let Some(row) = self.rows.get(idx) else {
            return String::new();
        };
        match key {
            50 => super::abbreviate(row["host"].as_str().unwrap_or(""), 48),
            43 => row["method"].as_str().unwrap_or("").to_owned(),
            44 => super::abbreviate(row["path"].as_str().unwrap_or(""), 30),
            45 => super::size(row["bytes"].as_u64().unwrap_or(0)),
            46 => format!("{} ms", row["ms"]),
            47 => if row["rewritten"] == true {
                "已改寫"
            } else {
                "原始"
            }
            .into(),
            _ => String::new(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires the packaged inspector in MIMOTRIP_TEST_INSPECT_TOOLS"]
    fn real_local_mock_has_scoped_tls_and_releases_ca() {
        let tools =
            std::env::var_os("MIMOTRIP_TEST_INSPECT_TOOLS").expect("set absolute helper directory");
        assert!(std::path::Path::new(&tools).is_absolute());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.txt");
        std::fs::write(&path, "Mimo local fixture").unwrap();
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut inspector = Inspector {
            test_port: Some(port),
            ..Inspector::default()
        };
        let target = "https://127.0.0.1:8443/ping";
        inspector
            .action(31, 4, &format!("{target}\n{}\n", path.display()))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(22);
        while inspector.ca.is_empty() {
            inspector.poll();
            assert!(
                inspector.running() && Instant::now() < deadline,
                "{}",
                inspector.status
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        let ca = PathBuf::from(inspector.display(41, 0));
        let cert = reqwest::Certificate::from_pem(&std::fs::read(&ca).unwrap()).unwrap();
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::https(format!("http://127.0.0.1:{port}")).unwrap())
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .add_root_certificate(cert)
            .build()
            .unwrap();
        let response = client.get(target).send().unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.bytes().unwrap().as_ref(), b"Mimo local fixture");
        for _ in 0..100 {
            inspector.poll();
            if inspector.number(41) > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(inspector.number(6000), 200);
        assert_eq!(inspector.number(48), 1);
        assert_eq!(inspector.display(44, 0), "/ping");
        inspector.action(32, 0, "").unwrap();
        for _ in 0..100 {
            if !ca.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        panic!("temporary CA retained");
    }
    #[test]
    fn debugger_is_scoped_and_private() {
        for s in [
            "http://localhost",
            "https://user@host.com/",
            "https://a.test/p?a=b",
            "https://localhost:18089/",
            "https://a.test/path#key",
        ] {
            assert!(arguments(0, &format!("{s}\n\n")).is_err())
        }
        let input = "https://127.0.0.1:8443/ping\n/health\n";
        assert!(
            arguments(2, input)
                .unwrap()
                .contains(&"/health".to_string())
        );
        assert!(
            arguments(1, input)
                .unwrap()
                .contains(&"--breakpoint".to_string())
        );
        assert!(arguments(4, input).is_err());
    }
    #[test]
    fn retention_and_breakpoint() {
        let mut a = Inspector::default();
        a.ingest(serde_json::json!({"event":"break","id":1}));
        assert!(a.number(42) > 0);
        for id in 1..=550 {
            a.ingest(serde_json::json!({"event":"flow","id":id,"status":200,"rewritten":id==550,"tlsMs":8}));
        }
        assert_eq!(
            (a.number(41), a.number(42), a.number(48), a.number(45)),
            (500, 0, 1, 8)
        );
        assert_eq!(a.number(6000), 200);
    }
}
