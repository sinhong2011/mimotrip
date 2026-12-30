//! Offline prediction for CONNECT with a hostname. This is not an observation
//! of the core's decision, a DNS lookup, or evidence of a working tunnel.
use crate::{Profile, abbreviate, group_outbound, language::Language, policy, quick_rules::List};
use mimo_engine::Engine;

fn suffix(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.'))
}

fn unknown(lang: Language, reason: impl Into<String>) -> [String; 3] {
    [
        lang.pick("未能判斷", "无法判断", "Unknown").into(),
        reason.into(),
        "—".into(),
    ]
}

fn result(
    p: &Profile,
    action: &str,
    group: Option<&List>,
    reason: String,
    lang: Language,
) -> [String; 3] {
    let (label, exit) = match action {
        "direct" => (
            lang.pick("直連", "直连", "Direct"),
            lang.pick("本機出口", "本机出口", "Local network").into(),
        ),
        "reject" => (
            lang.pick("封鎖", "拦截", "Block"),
            lang.pick("不轉發", "不转发", "No egress").into(),
        ),
        "proxy" => {
            let node = match group.and_then(|g| g.binding.as_deref()) {
                Some(key) => {
                    let Some(node) = p.node_for(key) else {
                        return unknown(
                            lang,
                            lang.pick("指定節點已移除", "指定节点已移除", "Assigned node missing"),
                        );
                    };
                    Some(node)
                }
                None => p.nodes.get(p.selected),
            };
            let name = match node {
                None => lang
                    .pick("未選擇節點", "未选择节点", "No node selected")
                    .into(),
                // Imported profiles may use the server address as their fallback label.
                Some(n) if n.name.is_empty() || n.name == n.host || n.name.contains("://") => {
                    lang.pick("代理節點", "代理节点", "Proxy node").into()
                }
                Some(n) => abbreviate(&n.name, 36),
            };
            (lang.pick("代理", "代理", "Proxy"), name)
        }
        _ => return unknown(lang, reason),
    };
    [label.into(), reason, exit]
}

pub(super) fn explain(
    p: &Profile,
    engine: Option<Engine>,
    host: &str,
    lang: Language,
) -> [String; 3] {
    let invalid = || {
        unknown(
            lang,
            lang.pick("分流設定無效", "分流设置无效", "Invalid routing settings"),
        )
    };
    let Ok(url::Host::Domain(ascii)) = url::Host::parse(host) else {
        return unknown(
            lang,
            lang.pick("請使用網域名稱", "请使用域名", "Use a hostname"),
        );
    };
    let host = ascii.trim_end_matches('.');
    if !p.apps.empty() {
        return unknown(
            lang,
            lang.pick(
                "程式規則優先，需由核心判定",
                "程序规则优先，需由核心判断",
                "App rules take priority. The process determines the route.",
            ),
        );
    }
    match p.mode {
        0 => {
            return result(
                p,
                "proxy",
                None,
                lang.pick("全域模式", "全局模式", "Global mode").into(),
                lang,
            );
        }
        2 => {
            return result(
                p,
                "direct",
                None,
                lang.pick("直連模式", "直连模式", "Direct mode").into(),
                lang,
            );
        }
        1 => {}
        _ => return invalid(),
    }
    let Ok(text) = p.effective_rules() else {
        return invalid();
    };
    let Ok(rules) = policy::parse(&text) else {
        return invalid();
    };
    if (matches!(engine, Some(Engine::RustLite | Engine::SingBox)) && policy::needs_geo(&text))
        || (engine == Some(Engine::RustLite) && policy::needs_process(&text))
    {
        return unknown(
            lang,
            lang.pick(
                "核心不支援進階規則",
                "核心不支持高级规则",
                "Unsupported advanced rules",
            ),
        );
    }
    let slots = group_outbound::slots(&p.rules, &p.lists);
    for (i, rule) in rules.iter().enumerate() {
        let kind = rule.kind.as_str();
        let ordinal = i + 1;
        let yes = match kind {
            "DOMAIN" => host == rule.value,
            "DOMAIN-SUFFIX" => suffix(host, &rule.value),
            "DOMAIN-KEYWORD" => host.contains(&rule.value),
            "MATCH" => true,
            // Xray AsIs and mihomo no-resolve cannot match a bare CONNECT
            // hostname against an IP rule. Don't predict address-dependent
            // decisions when the core's resolving behaviour isn't known.
            "IP-CIDR" | "IP-CIDR6" | "GEOIP"
                if matches!(
                    engine,
                    Some(Engine::Xray | Engine::RustLite | Engine::Mihomo)
                ) =>
            {
                false
            }
            "IP-CIDR" | "IP-CIDR6" | "GEOIP" | "GEOSITE" | "PROCESS-NAME" | "PROCESS-PATH" => {
                let reason = lang.pick("需由核心判定", "需由核心判断", "Core decision required");
                return unknown(lang, format!("#{ordinal} {kind} · {reason}"));
            }
            _ => return invalid(),
        };
        if !yes {
            continue;
        }
        let group = slots
            .get(i)
            .and_then(|s| s.checked_sub(1))
            .and_then(|n| p.lists.get(n));
        let source = if let Some(list) = group {
            let label = lang.pick("群組", "分组", "Group");
            format!("{label} · {}", abbreviate(&list.name, 28))
        } else if kind == "MATCH" {
            lang.pick("其餘連線", "其余连接", "Fallback").into()
        } else {
            lang.pick("手動規則", "手动规则", "Manual").into()
        };
        return result(
            p,
            rule.tag,
            group,
            format!("#{ordinal} {kind} · {source}"),
            lang,
        );
    }
    // Same local suffixes as the shared rule compiler. Only apply these when
    // there was no explicit MATCH. Test below guards against compiler drift.
    let local = ["localhost", "local", "lan", "home.arpa"]
        .iter()
        .any(|d| suffix(host, d));
    let fallback = if local {
        lang.pick("自動 · 本機網域", "自动 · 本地域名", "Auto · Local domain")
    } else {
        lang.pick("自動 · 其餘連線", "自动 · 其余连接", "Auto · Fallback")
    };
    result(
        p,
        if local { "direct" } else { "proxy" },
        None,
        fallback.into(),
        lang,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    use serde_json::json;
    fn profile() -> Profile {
        Profile {
            mode: 1,
            nodes: crate::session_tests::paired_nodes(),
            ..Profile::default()
        }
    }

    #[test]
    fn bound_and_following_groups_keep_manual_priority_and_do_not_leak_credentials() {
        let mut s = Session::new();
        s.profile = profile();
        let id = s
            .group_text(76300, 1)
            .split('\t')
            .next()
            .unwrap()
            .to_owned();
        s.act(46, 0, &format!("1,1;{id}\n2\nAI\nclaude.com"))
            .unwrap();
        s.act(46, 1, "1,1;\n2\nMedia\nvideo.test").unwrap();
        s.profile.rules = "# inline note\nDOMAIN,private.claude.com,REJECT\nMATCH,DIRECT".into();
        let preview =
            |p: &Profile, host: &str| explain(p, Some(Engine::Mihomo), host, Language::En);
        let a = preview(&s.profile, "SUB.Claude.com.");
        assert_eq!(a, ["Proxy", "#2 DOMAIN-SUFFIX · Group · AI", "Two"]);
        assert_eq!(preview(&s.profile, "notclaude.com")[0], "Direct");
        assert_eq!(preview(&s.profile, "private.claude.com")[0], "Block");
        assert_eq!(preview(&s.profile, "video.test")[2], "One");
        s.profile.lists[0].before_manual = Some(0);
        assert_eq!(preview(&s.profile, "private.claude.com")[2], "Two");
        s.profile.nodes.pop();
        assert_eq!(preview(&s.profile, "claude.com")[0], "Unknown");
        s.profile.lists[0].enabled = false;
        assert_eq!(preview(&s.profile, "claude.com")[0], "Direct");
        assert_eq!(preview(&s.profile, "video.test")[2], "One");
    }

    #[test]
    fn engine_dependent_and_advanced_matches_are_not_guessed() {
        let mut p = profile();
        p.rules = "DOMAIN-KEYWORD,early,DIRECT\nGEOSITE,CN,PROXY\nMATCH,REJECT".into();
        assert_eq!(explain(&p, None, "early.test", Language::Hant)[0], "直連");
        assert_eq!(explain(&p, None, "other.test", Language::En)[0], "Unknown");
        p.rules = "PROCESS-PATH,not-absolute,PROXY\nMATCH,DIRECT".into();
        assert_eq!(explain(&p, None, "other.test", Language::En)[0], "Unknown");
        p.rules = "PROCESS-NAME,browser.exe,DIRECT\nMATCH,REJECT".into();
        let r = explain(&p, Some(Engine::Xray), "other.test", Language::En);
        assert_eq!(r[0], "Unknown");
        assert!(!r.join(" ").contains("browser.exe"));
        let sing = explain(&p, Some(Engine::SingBox), "other.test", Language::En);
        assert_eq!(sing, r);
        p.rules = "IP-CIDR,192.0.2.0/24,DIRECT\nDOMAIN,例子.test,REJECT\nMATCH,PROXY".into();
        assert_eq!(
            explain(&p, Some(Engine::Xray), "例子.test", Language::En)[0],
            "Block"
        );
        assert_eq!(
            explain(&p, Some(Engine::SingBox), "例子.test", Language::En)[0],
            "Unknown"
        );
        p.mode = 0;
        assert_eq!(explain(&p, None, "例子.test", Language::En)[0], "Proxy");
        p.mode = 2;
        assert_eq!(explain(&p, None, "例子.test", Language::Hans)[0], "直连");
    }

    #[test]
    fn automatic_local_suffixes_and_explicit_fallback_match_compiler() {
        let mut cfg = json!({"outbounds":[{"tag":"proxy"}]});
        mimo_engine::routing::apply(&mut cfg, 1, "").unwrap();
        let mut p = profile();
        for entry in cfg["routing"]["rules"][0]["domain"].as_array().unwrap() {
            let d = entry.as_str().unwrap().strip_prefix("domain:").unwrap();
            for engine in mimo_engine::ALL {
                assert_eq!(
                    explain(&p, Some(engine), &format!("api.{d}"), Language::En)[0],
                    "Direct"
                );
                assert_eq!(
                    explain(&p, Some(engine), &format!("not{d}"), Language::En)[0],
                    "Proxy"
                );
            }
        }
        p.rules = "MATCH,BLOCK".into();
        assert_eq!(explain(&p, None, "printer.local", Language::En)[0], "Block");
    }
}
