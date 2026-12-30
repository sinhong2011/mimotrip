//! Project the ordered desktop policy onto the host information a PAC sees.
//! Only a proven DIRECT decision bypasses the core. In particular, PAC cannot
//! enforce a block, choose a pinned node, identify a process or read Geo data.
use crate::{
    Profile, pac,
    policy::{self, Rule},
};
use std::net::IpAddr;

const MAX_SCRIPT: usize = 512 * 1024;
// Keep the implicit fallback in sync with the shared engine. An explicit
// MATCH, even one that proxies private addresses, replaces this whole block.
const AUTO: &str = "\
DOMAIN-SUFFIX,localhost,DIRECT
DOMAIN-SUFFIX,local,DIRECT
DOMAIN-SUFFIX,lan,DIRECT
DOMAIN-SUFFIX,home.arpa,DIRECT
IP-CIDR,10.0.0.0/8,DIRECT
IP-CIDR,172.16.0.0/12,DIRECT
IP-CIDR,192.168.0.0/16,DIRECT
IP-CIDR,169.254.0.0/16,DIRECT
IP-CIDR,127.0.0.0/8,DIRECT
IP-CIDR6,::1/128,DIRECT
IP-CIDR6,fc00::/7,DIRECT
IP-CIDR6,fe80::/10,DIRECT
MATCH,PROXY";

pub(super) struct Plan {
    rows: Vec<Rule>,
    bypass: String,
    script: String,
}

pub(super) fn compile(profile: &Profile, bypass: &str) -> Result<Plan, String> {
    let rules = if profile.mode == 1 {
        profile.effective_rules()?
    } else {
        String::new()
    };
    compile_for(
        &rules,
        profile.mode,
        profile.port,
        !profile.apps.empty(),
        bypass,
    )
}

pub(super) fn compile_for(
    rules: &str,
    mode: u64,
    port: u16,
    has_apps: bool,
    bypass: &str,
) -> Result<Plan, String> {
    if port < 1024 || mode > 2 {
        return Err("PAC 的分流模式或本機埠無效。".into());
    }
    let mut rows = if has_apps || mode != 1 {
        let (kind, tag) = match (has_apps, mode) {
            (true, _) => ("APP", "core"),
            (_, 0) => ("GLOBAL", "proxy"),
            _ => ("DIRECT", "direct"),
        };
        vec![Rule {
            kind: kind.into(),
            value: String::new(),
            tag,
        }]
    } else {
        policy::parse(rules)?
    };
    // From this point on only the core can determine the first matching
    // rule. Never expose a process path, app identity or Geo dataset in PAC.
    if let Some(i) = rows.iter().position(|r| {
        !matches!(
            r.kind.as_str(),
            "DOMAIN"
                | "DOMAIN-SUFFIX"
                | "DOMAIN-KEYWORD"
                | "IP-CIDR"
                | "IP-CIDR6"
                | "MATCH"
                | "GLOBAL"
                | "DIRECT"
                | "APP"
        )
    }) {
        rows.truncate(i + 1);
        rows[i].value = String::new();
        rows[i].tag = "core";
    } else if rows.last().is_none_or(|r| !r.value.is_empty()) {
        let mut auto = policy::parse(AUTO)?;
        auto.last_mut().unwrap().kind = "AUTO".into();
        rows.extend(auto);
    }
    // Store policy data separately from executable code. Values are already
    // validated by policy::parse, including IDNA and CIDR host-bit checks.
    let data: Vec<_> = rows
        .iter()
        .map(|r| (&r.kind, &r.value, r.tag == "direct"))
        .collect();
    let json = serde_json::to_string(&data).map_err(|_| "無法建立 PAC。")?;
    let script = format!(
        "{}\nvar mimoProxy = \"PROXY 127.0.0.1:{port}\";\nvar mimoRules = {json};\n{PROGRAM}",
        pac::bypass_js(bypass)
    );
    if script.len() > MAX_SCRIPT {
        return Err("PAC 超過 512 KiB，請減少規則。".into());
    }
    Ok(Plan {
        rows,
        bypass: bypass.into(),
        script,
    })
}

fn in_network(address: IpAddr, network: &str) -> bool {
    let Some((base, bits)) = network.split_once('/') else {
        return false;
    };
    let Ok(bits) = bits.parse::<u32>() else {
        return false;
    };
    match (address, base.parse()) {
        (IpAddr::V4(ip), Ok(IpAddr::V4(net))) => {
            (ip.to_bits() ^ net.to_bits()).leading_zeros() >= bits
        }
        (IpAddr::V6(ip), Ok(IpAddr::V6(net))) => {
            (ip.to_bits() ^ net.to_bits()).leading_zeros() >= bits
        }
        _ => false,
    }
}

impl Plan {
    pub(super) fn script(&self) -> String {
        self.script.clone()
    }

    pub(super) fn decision(&self, host: &str) -> (&'static str, String) {
        let name = host.to_ascii_lowercase();
        let host = name
            .trim_end_matches('.')
            .trim_start_matches('[')
            .trim_end_matches(']');
        let ip = host.parse::<IpAddr>().ok();
        if host.is_empty() || !host.is_ascii() || host.contains(':') && ip.is_none() {
            return ("core", "HOST".into());
        }
        if let Some(reason) = pac::bypassed(&self.bypass, host) {
            return ("bypass", reason);
        }
        for r in &self.rows {
            let value = r.value.as_str();
            let hit = match r.kind.as_str() {
                "DOMAIN" => host == value,
                "DOMAIN-SUFFIX" => {
                    host == value || host.strip_suffix(value).is_some_and(|p| p.ends_with('.'))
                }
                "DOMAIN-KEYWORD" => ip.is_none() && host.contains(value),
                "IP-CIDR" | "IP-CIDR6" => ip.is_some_and(|a| in_network(a, value)),
                _ => true,
            };
            if hit {
                let reason = if value.is_empty() {
                    r.kind.clone()
                } else {
                    format!("{},{}", r.kind, crate::abbreviate(value, 72))
                };
                return (r.tag, reason);
            }
        }
        ("core", "MATCH".into())
    }
}

// ES5 only. Parse numeric literals ourselves. PAC's isInNet and dnsResolve
// could issue a second, local DNS query for a name routed via the proxy.
const PROGRAM: &str = r#"
function mimoV4(host) {
    var parts = host.split("."), bytes = [], i;
    if (parts.length !== 4) return null;
    for (i = 0; i < 4; i++) {
        if (!/^(0|[1-9][0-9]{0,2})$/.test(parts[i]) || +parts[i] > 255) return null;
        bytes.push(+parts[i]);
    }
    return bytes;
}
function mimoAddress(host) {
    if (host.indexOf(":") < 0) return mimoV4(host);
    var end, v4, halves, left, right, words, i, n, bytes = [];
    if (host.indexOf(".") >= 0) {
        end = host.lastIndexOf(":") + 1;
        v4 = mimoV4(host.slice(end));
        if (!v4) return null;
        host = host.slice(0, end) + (v4[0]*256+v4[1]).toString(16)
            + ":" + (v4[2]*256+v4[3]).toString(16);
    }
    halves = host.toLowerCase().split("::");
    if (halves.length > 2) return null;
    left = halves[0] ? halves[0].split(":") : [];
    right = halves[1] ? halves[1].split(":") : [];
    if (halves.length === 2) {
        if (left.length + right.length >= 8) return null;
        while (left.length + right.length < 8) left.push("0");
    }
    words = left.concat(right);
    if (words.length !== 8) return null;
    for (i = 0; i < 8; i++) {
        if (!/^[0-9a-f]{1,4}$/.test(words[i])) return null;
        n = parseInt(words[i], 16);
        bytes.push(n >> 8, n & 255);
    }
    return bytes;
}
function mimoContains(ip, cidr) {
    if (!ip) return false;
    var p = cidr.split("/"), net = mimoAddress(p[0]), bits = +p[1], i;
    if (!net || ip.length !== net.length) return false;
    for (i = 0; bits > 0; i++, bits -= 8) {
        if ((ip[i] ^ net[i]) >> Math.max(0, 8-bits)) return false;
    }
    return true;
}
function FindProxyForURL(url, host) {
    host = host.toLowerCase().replace(/\.+$/, "").replace(/^\[|\]$/g, "");
    var ip = mimoAddress(host), i, row, v, hit;
    if (!host || /[^\x00-\x7f]/.test(host) || (!ip && host.indexOf(":") >= 0)) return mimoProxy;
    if (bypass(host)) return "DIRECT";
    for (i = 0; i < mimoRules.length; i++) {
        row = mimoRules[i];
        v = row[1];
        switch (row[0]) {
            case "DOMAIN": hit = host === v; break;
            case "DOMAIN-SUFFIX": hit = host === v || host.slice(-1-v.length) === "."+v; break;
            case "DOMAIN-KEYWORD": hit = !ip && host.indexOf(v) >= 0; break;
            case "IP-CIDR": case "IP-CIDR6": hit = mimoContains(ip, v); break;
            default: hit = true;
        }
        if (hit) return row[2] ? "DIRECT" : mimoProxy;
    }
    return mimoProxy;
}
"#;

#[cfg(test)]
#[path = "pac_rules_tests.rs"]
mod tests;
