use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
};

const PHRASE: &str = "a test archive password";
const FEED: &str = concat!("https://feed.test/list", "?token=private");
const NODE: &str = concat!("vless://", "sample@one.test:443#One");
const SECOND_NODE: &str = concat!("vless://", "sample@two.test:443#Two");

fn sample() -> Profile {
    let mut profile = Profile::default();
    profile
        .install(
            mimo_engine::import(NODE).unwrap(),
            Some(FEED.into()),
            import::Usage {
                interval: Some(3),
                ..Default::default()
            },
        )
        .unwrap();
    profile.rules = "DOMAIN,example.org,PROXY\nMATCH,DIRECT".into();
    profile.mode = 1;
    profile.source_alias = "Day job".into();
    profile
}

#[test]
fn encrypted_archive_authenticates_and_preserves_local_network_preferences() {
    let mut source = sample();
    source.usage.refresh = Schedule::new(24);
    let archive = Archive::take(&source).unwrap();
    assert!(archive.current.usage.refresh.is_none());
    let mut bytes = archive.seal(PHRASE).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("private"));
    let preview = Archive::open(&bytes, PHRASE).unwrap();
    let local = Profile {
        port: 20487,
        metered: false,
        ..Profile::default()
    };
    let nodes = preview.prepare(&local, 1).unwrap();
    assert_eq!(nodes.nodes[0].outbound, source.nodes[0].outbound);
    assert_eq!(nodes.source_alias, "Day job");
    assert_eq!(nodes.port, local.port);
    assert!(!nodes.metered);
    assert!(nodes.usage.refresh.is_none());
    assert!(nodes.rules.is_empty());
    let rules = preview.prepare(&local, 2).unwrap();
    assert_eq!(rules.rules, source.rules);
    assert_eq!(rules.mode, 1);
    assert!(rules.nodes.is_empty());
    assert!(preview.prepare(&local, 0).is_err());
    assert!(matches!(
        Archive::open(&bytes, "other password"),
        Err(CORRUPT)
    ));
    *bytes.last_mut().unwrap() ^= 1;
    assert!(matches!(Archive::open(&bytes, PHRASE), Err(CORRUPT)));
}

#[test]
fn restore_requires_preview_and_valid_selection_and_proxy_off() {
    let mut s = Session::new();
    assert_eq!(s.try_sync(76203, 3, ""), Err(INVALID));
    let mut source = Session::new();
    source.profile = sample();
    let id = source
        .group_text(76300, 0)
        .split('\t')
        .next()
        .unwrap()
        .to_owned();
    source
        .act(46, 0, &format!("1,1;{id}\n2\nAI\nexample.test"))
        .unwrap();
    let bytes = Archive::take(&source.profile)
        .unwrap()
        .seal(PHRASE)
        .unwrap();
    s.sync.preview = Some(Box::new(Archive::open(&bytes, PHRASE).unwrap()));
    assert_eq!(s.sync_number(76210), 0);
    assert_eq!(s.sync_number(76213), 1);
    assert_eq!(s.sync_number(76214), 1);
    assert_eq!(s.try_sync(76203, 2, ""), Err(INVALID_SELECTION));
    s.tun = true;
    assert_eq!(s.try_sync(76203, 3, ""), Err(BUSY));
    assert!(s.profile.rules.is_empty());
    s.tun = false;
    s.try_sync(76203, 3, "").unwrap();
    assert_eq!(s.profile.lists.len(), 1);
    assert_eq!(s.group_text(76302, 0), "One");
    assert!(s.changed && s.sync.preview.is_none());
}

#[test]
fn webdav_rejects_untrusted_address_shapes_and_reused_passwords() {
    for address in [
        "http://host.test/backup",
        concat!("https://", "inline:secret@host.test/backup"),
        "https://host.test/backup?secret",
        "https://host.test/backup#part",
        "https://host.test/",
        "https://host.test/backup\nanother-user",
    ] {
        assert!(matches!(
            Login::parse(&format!("{address}\nuser\npassword\n{PHRASE}")),
            Err(INVALID)
        ));
    }
    assert!(matches!(
        Login::parse(&format!("https://host.test/file\nuser\n{PHRASE}\n{PHRASE}")),
        Err(PASSWORD)
    ));
}

// Only the test fixture substitutes loopback HTTP after production HTTPS validation.
fn local_login(url: &Url) -> Login {
    let mut login = Login::parse(&format!(
        "https://dav.test/snapshot\nuser\napp-password\n{PHRASE}"
    ))
    .unwrap();
    login.url = url.clone();
    login
}
fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut r = BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert!(r.read_line(&mut head).unwrap() > 0);
    }
    let head = head.to_ascii_lowercase();
    assert!(head.contains("\r\nauthorization: basic "));
    assert!(!head.contains("app-password"));
    let size = head
        .lines()
        .find_map(|s| s.strip_prefix("content-length: "))
        .unwrap_or("0")
        .parse()
        .unwrap();
    let mut body = vec![0; size];
    r.read_exact(&mut body).unwrap();
    (head, body)
}

#[test]
fn local_webdav_create_preview_and_conflict_are_conditional_and_do_not_follow_redirects() {
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = Url::parse(&format!("http://{}/snapshot", server.local_addr().unwrap())).unwrap();
    let handle = thread::spawn(move || {
        let mut stored = Vec::new();
        for expected in ["create", "get", "conflict", "redirect"] {
            let (mut socket, _) = server.accept().unwrap();
            let (head, body) = read_request(&mut socket);
            let (status, headers, payload) = match expected {
                "create" => {
                    assert!(head.starts_with("put /snapshot "));
                    assert!(head.contains("\r\nif-none-match: *"));
                    assert!(body.starts_with(b"MTR1"));
                    assert!(!String::from_utf8_lossy(&body).contains("private"));
                    stored = body;
                    ("201 Created", "", &[][..])
                }
                "get" => {
                    assert!(head.starts_with("get /snapshot "));
                    ("200 OK", "ETag: \"a1\"\r\n", stored.as_slice())
                }
                "conflict" => {
                    assert!(head.starts_with("put /snapshot "));
                    assert!(head.contains("\r\nif-match: \"a1\""));
                    ("412 Precondition Failed", "", &[][..])
                }
                _ => ("302 Found", "Location: /elsewhere\r\n", &[][..]),
            };
            write!(
                socket,
                "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            )
            .unwrap();
            socket.write_all(payload).unwrap();
        }
    });
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .no_proxy()
        .redirect(Policy::none())
        .build()
        .unwrap();
    let upload = || Some(Upload::Desktop(Archive::take(&sample()).unwrap()));
    assert!(matches!(
        request(&client, local_login(&url), upload(), None),
        Ok(Reply::Put)
    ));
    let Reply::Get(archive, ticket) = request(&client, local_login(&url), None, None).unwrap()
    else {
        panic!()
    };
    assert_eq!(archive.current.url.as_deref(), Some(FEED));
    assert!(ticket.is_some());
    assert!(matches!(
        request(&client, local_login(&url), upload(), ticket),
        Err(CONFLICT)
    ));
    assert!(matches!(
        request(&client, local_login(&url), None, None),
        Err(REDIRECT)
    ));
    handle.join().unwrap();
}

#[test]
fn portable_webdav_create_preview_update_and_stale_write() {
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = Url::parse(&format!(
        "http://{}/sync.mimosync",
        server.local_addr().unwrap()
    ))
    .unwrap();
    let handle = thread::spawn(move || {
        let mut stored = Vec::new();
        for step in [
            "create", "wrong", "weak", "preview", "update", "read", "stale", "plain",
        ] {
            let (mut stream, _) = server.accept().unwrap();
            let (head, body) = read_request(&mut stream);
            assert!(head.contains("\r\ncache-control: no-store\r\n"));
            let (status, headers, payload) = match step {
                "create" | "update" | "stale" => {
                    assert!(head.starts_with("put /sync.mimosync "));
                    assert!(head.contains("\r\ncontent-type: application/octet-stream\r\n"));
                    assert!(body.starts_with(b"MSS1"));
                    let wire = String::from_utf8_lossy(&body);
                    for secret in [PHRASE, "app-password", "private", "one.test", "example.org"] {
                        assert!(!wire.contains(secret));
                    }
                    match step {
                        "create" => {
                            assert!(head.contains("\r\nif-none-match: *\r\n"));
                            assert!(!head.contains("\r\nif-match:"));
                            stored = body;
                            ("201 Created", "", &[][..])
                        }
                        "update" => {
                            assert!(head.contains("\r\nif-match: \"a1\"\r\n"));
                            assert!(!head.contains("\r\nif-none-match:"));
                            stored = body;
                            ("204 No Content", "", &[][..])
                        }
                        _ => {
                            assert!(head.contains("\r\nif-match: \"a2\"\r\n"));
                            ("412 Precondition Failed", "", &[][..])
                        }
                    }
                }
                _ => {
                    assert!(head.starts_with("get /sync.mimosync "));
                    assert!(body.is_empty());
                    match step {
                        "plain" => ("200 OK", "ETag: \"a3\"\r\n", &b"{\"mode\":1}"[..]),
                        "weak" => ("200 OK", "ETag: W/\"a1\"\r\n", &stored[..]),
                        "read" => ("200 OK", "ETag: \"a2\"\r\n", &stored[..]),
                        _ => ("200 OK", "ETag: \"a1\"\r\n", &stored[..]),
                    }
                }
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            )
            .unwrap();
            stream.write_all(payload).unwrap();
        }
    });
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .no_proxy()
        .redirect(Policy::none())
        .build()
        .unwrap();
    let login = || Login {
        portable: true,
        ..local_login(&url)
    };
    let wrong = || Login {
        phrase: Zeroizing::new("incorrect phrase".into()),
        ..login()
    };
    let upload = |mask| Some(Upload::Portable(export_sync(&sample(), mask).unwrap()));
    let download = || request(&client, login(), None, None);
    assert!(matches!(
        request(&client, login(), upload(3), None),
        Ok(Reply::Put)
    ));
    assert!(matches!(
        request(&client, wrong(), None, None),
        Err(CORRUPT)
    ));
    assert!(matches!(download(), Ok(Reply::Portable(_, None))));
    let Reply::Portable(remote, ticket) = download().unwrap() else {
        panic!()
    };
    assert_eq!(remote.subscriptions, [FEED]);
    assert_eq!(remote.nodes.len(), 1);
    assert!(ticket.is_some());
    assert!(matches!(
        request(&client, login(), upload(2), ticket),
        Ok(Reply::Put)
    ));
    let Reply::Portable(remote, ticket) = download().unwrap() else {
        panic!()
    };
    assert!(
        remote.nodes.is_empty() && remote.subscriptions.is_empty() && remote.selected.is_none()
    );
    assert_eq!(remote.rules, ["DOMAIN,example.org,PROXY"]);
    assert_eq!(remote.fallback.as_deref(), Some("DIRECT"));
    assert!(ticket.is_some());
    assert!(matches!(
        request(&client, login(), upload(3), ticket),
        Err(CONFLICT)
    ));
    assert!(matches!(download(), Err(CORRUPT)));
    handle.join().unwrap();
}

#[test]
fn portable_overwrite_requires_same_file_user_format_and_password_before_network() {
    let url = Url::parse("http://127.0.0.1:1/sync.mimosync").unwrap();
    let client = Client::builder().no_proxy().build().unwrap();
    let cfg = export_sync(&sample(), 3).unwrap();
    let packet = transfer::seal_sync(cfg.clone(), PHRASE).unwrap();
    for change in ["user", "url", "format", "password"] {
        let mut login = local_login(&url);
        login.portable = true;
        let ticket = Ticket {
            url: url.clone(),
            user: login.user.clone(),
            etag: "\"tag\"".into(),
            portable: Some(packet.clone()),
        };
        match change {
            "user" => login.user = Zeroizing::new("another".into()),
            "url" => login.url.set_path("/other"),
            "format" => login.portable = false,
            _ => login.phrase = Zeroizing::new("incorrect phrase".into()),
        }
        let result = request(
            &client,
            login,
            Some(Upload::Portable(cfg.clone())),
            Some(ticket),
        );
        assert_eq!(
            result.err(),
            Some(if change == "password" {
                CORRUPT
            } else {
                CONFLICT
            })
        );
    }
}

#[test]
fn portable_merge_selects_scope_and_is_idempotent() {
    let mut source = Session::new();
    source.profile = sample();
    source.act(46, 0, "1,1\n2\nAI\nexample.test").unwrap();
    let rules = export_sync(&source.profile, 2).unwrap();
    assert!(rules.nodes.is_empty() && rules.subscriptions.is_empty() && rules.selected.is_none());
    assert!(rules.engine.is_none());
    let mut full = export_sync(&source.profile, 3).unwrap();
    assert!(full.engine.is_none());
    full.engine = Some("mihomo".into());
    let mut local = Session::new();
    local.profile.port = 21563;
    local.profile.metered = false;
    local
        .profile
        .install(
            mimo_engine::import(SECOND_NODE).unwrap(),
            None,
            Default::default(),
        )
        .unwrap();
    let engine = local.profile.engine;
    assert_eq!(local.try_sync(76213, 3, ""), Err(INVALID));
    let (sender, worker) = mpsc::channel();
    local.sync.worker = Some(worker);
    sender
        .send(Ok(Reply::Portable(Box::new(full), None)))
        .unwrap();
    local.sync.poll();
    assert_eq!(local.sync_number(76201), 3);
    assert_eq!(local.sync_number(76203), 1);
    assert_eq!(local.sync_number(76213), 1);
    assert_eq!(local.sync_number(76214), 1);
    assert_eq!(local.sync_number(76215), 3);
    assert_eq!(local.try_sync(76213, 0, ""), Err(INVALID_SELECTION));
    local.tun = true;
    assert_eq!(local.try_sync(76213, 3, ""), Err(BUSY));
    local.tun = false;
    local.try_sync(76213, 2, "").unwrap();
    assert_eq!(local.sync_number(76201), 4);
    assert_eq!(counts(&local.profile), (1, 0, 3));
    assert_eq!(local.profile.mode, 1);
    assert_eq!(
        local.profile.effective_rules().unwrap(),
        source.profile.effective_rules().unwrap()
    );
    local.try_sync(76213, 1, "").unwrap();
    assert_eq!(counts(&local.profile), (2, 1, 3));
    assert_eq!(local.profile.nodes[local.profile.selected].name, "Two");
    assert_eq!(local.profile.history[0].url.as_deref(), Some(FEED));
    assert_eq!(local.profile.port, 21563);
    assert!(!local.profile.metered);
    assert_eq!(local.profile.engine, engine);
    let before = serde_json::to_vec(&local.profile).unwrap();
    local.try_sync(76213, 3, "").unwrap();
    assert_eq!(before, serde_json::to_vec(&local.profile).unwrap());
    local.try_sync(76204, 0, "").unwrap();
    assert_eq!(local.sync_number(76203), 0);
    assert_eq!(local.try_sync(76213, 3, ""), Err(INVALID));
}

#[test]
fn portable_conflicting_rules_do_not_commit_new_nodes_or_preferences() {
    let mut s = Session::new();
    s.profile.rules = "DOMAIN,example.org,REJECT".into();
    s.sync.portable = Some(Box::new(export_sync(&sample(), 3).unwrap()));
    let before = serde_json::to_vec(&s.profile).unwrap();
    let revision = s.revision;
    assert_eq!(s.try_sync(76213, 3, ""), Err(RULE_CONFLICT));
    assert_eq!(before, serde_json::to_vec(&s.profile).unwrap());
    assert_eq!(s.revision, revision);
    s.try_sync(76213, 1, "").unwrap();
    assert_eq!(s.profile.rules, "DOMAIN,example.org,REJECT");
    assert_eq!(s.profile.mode, 0);
    assert_eq!(s.profile.nodes[0].name, "One");
}

#[test]
fn portable_actions_refuse_desktop_only_rules_and_unconditional_overwrite() {
    let mut s = Session::new();
    s.profile = sample();
    let login = format!("https://dav.test/sync.mimosync\nuser\napp-password\n{PHRASE}");
    assert_eq!(s.try_sync(76210, 1, &login), Err(INVALID_SELECTION));
    assert_eq!(
        s.try_sync(76211, 0, &login.replace("https:", "http:")),
        Err(INVALID)
    );
    assert_eq!(s.try_sync(76212, 3, &login), Err(CONFLICT));
    let id = s
        .group_text(76300, 0)
        .split('\t')
        .next()
        .unwrap()
        .to_owned();
    s.act(46, 0, &format!("1,1;{id}\n2\nAI\nexample.test"))
        .unwrap();
    assert_eq!(s.try_sync(76210, 3, &login), Err(DESKTOP_ONLY));
    let mut remote = Session::new();
    remote.profile = sample();
    remote.act(46, 0, "1,1\n2\nAI\nexample.test").unwrap();
    s.sync.portable = Some(Box::new(export_sync(&remote.profile, 2).unwrap()));
    assert_eq!(s.try_sync(76213, 2, ""), Err(RULE_CONFLICT));
    assert_eq!(s.group_text(76302, 0), "One");
    s.profile = sample();
    s.act(46, 0, "2\n3\nApps\nExample App.exe").unwrap();
    assert_eq!(s.try_sync(76210, 2, &login), Err(DESKTOP_ONLY));
    s.profile = sample();
    s.profile.rules = "PROCESS-NAME,notepad.exe,DIRECT".into();
    assert_eq!(s.try_sync(76210, 3, &login), Err(DESKTOP_ONLY));
    assert!(s.sync.worker.is_none());
}

fn job(s: &Session) -> Refresh {
    Refresh {
        slot: 0,
        url: Zeroizing::new(FEED.into()),
        revision: s.revision,
        schedule: s.profile.usage.refresh.unwrap(),
        worker: mpsc::channel().1,
    }
}

#[test]
fn opt_in_schedule_keeps_old_nodes_on_failure_and_discards_stale_results() {
    let mut s = Session::new();
    s.profile = sample();
    assert!(!s.sync_enabled());
    assert_eq!(s.try_sync(76205, 2, ""), Err(INVALID));
    s.try_sync(76205, 3, "").unwrap();
    assert!(s.sync_enabled() && s.can_refresh());
    assert_eq!(s.sync_number(76204), 3);
    let active = job(&s);
    s.sync.page = 2;
    assert!(!s.can_refresh());
    s.finish_refresh(active, Err("timeout".into()));
    assert_eq!(s.sync_number(76206), 0);
    s.sync.page = 0;
    s.finish_refresh(job(&s), Err("timeout".into()));
    assert_eq!(s.sync_number(76206), 1);
    assert_eq!(s.profile.nodes[0].name, "One");
    let changed = || {
        Ok((
            mimo_engine::import(SECOND_NODE).unwrap(),
            Some(FEED.into()),
            import::Usage::default(),
        ))
    };
    let stale = job(&s);
    s.revision += 1;
    s.finish_refresh(stale, changed());
    assert_eq!(s.profile.nodes[0].name, "One");
    s.finish_refresh(job(&s), changed());
    assert_eq!(s.profile.nodes[0].name, "Two");
    assert_eq!(s.profile.source_alias, "Day job");
    assert_eq!(s.sync_number(76206), 0);
    let serialized = serde_json::to_vec(&s.profile).unwrap();
    s.profile = serde_json::from_slice(&serialized).unwrap();
    assert_eq!(s.sync_number(76204), 3);
    s.try_sync(76205, 0, "").unwrap();
    assert!(!s.sync_enabled());
}
#[test]
fn inactive_feed_refresh_keeps_active_selection_and_source_order() {
    let mut p = sample();
    p.usage.refresh = Schedule::new(6);
    p.install(
        mimo_engine::import(concat!("vless://", "sample@active.test:443#Active")).unwrap(),
        None,
        Default::default(),
    )
    .unwrap();
    let url = Some(FEED.into());
    assert_eq!(
        p.update_feed(1, (vec![], url.clone(), Default::default())),
        Err(INVALID)
    );
    assert_eq!(p.history[0].nodes[0].name, "One");
    let nodes = mimo_engine::import(SECOND_NODE).unwrap();
    assert_eq!(
        p.update_feed(1, (nodes.clone(), None, Default::default())),
        Err(INVALID)
    );
    p.update_feed(1, (nodes, url, Default::default())).unwrap();
    assert_eq!(p.history[0].nodes[0].name, "Two");
    assert_eq!(p.history[0].source_alias, "Day job");
    assert_eq!(p.history[0].usage.refresh.unwrap().hours, 6);
    assert_eq!(p.nodes[0].name, "Active");
    assert_eq!(p.selected, 0);
}
