//! The embedded CLI accepts totals (00), a snapshot (0) or one active ID on its
//! inherited pipe. This never opens a port or writes an access log.
use super::{Entry, INVALID, Metadata, Row, rows_from};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{ChildStdin, ChildStdout},
    sync::Mutex,
};
use zeroize::Zeroizing;

const MAX_REPLY: u64 = 64 * 1024;
// The original desktop CLI emitted seven fields. Old snapshots retain their
// traffic and destinations without attempting to guess the source process.
#[derive(serde::Deserialize)]
struct Record(
    u64,
    String,
    u16,
    bool,
    String,
    u64,
    u64,
    #[serde(default)] String,
);

pub(super) struct Pipe {
    // Only the query worker touches the handles, never the UI thread.
    handles: Mutex<(ChildStdin, BufReader<ChildStdout>)>,
    generation: String,
    mixed: u16,
}

fn parse_id(generation: &str, id: &str) -> Option<u64> {
    let raw = id.strip_prefix(generation)?.strip_prefix('.')?;
    if raw.len() != 16 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(raw, 16).ok().filter(|n| *n != 0)
}

fn read_packet(mut input: impl BufRead) -> Result<Zeroizing<Vec<u8>>, ()> {
    let mut buf = Zeroizing::new(Vec::new());
    input
        .by_ref()
        .take(MAX_REPLY + 1)
        .read_until(b'\n', &mut buf)
        .map_err(|_| ())?;
    if buf.len() as u64 > MAX_REPLY || buf.last() != Some(&b'\n') {
        return Err(());
    }
    Ok(buf)
}

fn read_entries(input: impl BufRead, generation: &str) -> Result<Vec<Entry>, ()> {
    let buf = read_packet(input)?;
    let (ok, data): (bool, Vec<Record>) = serde_json::from_slice(&buf).map_err(|_| ())?;
    if !ok || data.len() > 100 {
        return Err(());
    }
    let entries = data.into_iter().filter(|r| r.0 != 0 && r.2 != 0).map(
        |Record(id, host, port, udp, exit, upload, download, peer)| Entry {
            id: format!("{generation}.{id:016x}"),
            metadata: Metadata {
                host,
                port: port.to_string(),
                lite_peer: peer.parse().ok(),
                network: if udp { "UDP" } else { "TCP" }.into(),
                ..Default::default()
            },
            chains: Some(vec![exit]),
            upload,
            download,
            ..Default::default()
        },
    );
    Ok(entries.collect())
}

#[cfg(test)]
fn read_rows(input: impl BufRead, generation: &str, mixed: u16) -> Result<Vec<Row>, ()> {
    Ok(rows_from(
        read_entries(input, generation)?.into_iter(),
        mixed,
    ))
}

impl Pipe {
    pub(super) fn new(input: ChildStdin, output: ChildStdout, mixed: u16) -> Result<Self, String> {
        let mut bytes = [0u8; 8];
        SystemRandom::new().fill(&mut bytes).map_err(|_| INVALID)?;
        Ok(Self {
            handles: Mutex::new((input, BufReader::new(output))),
            mixed,
            generation: format!("{:016x}", u64::from_le_bytes(bytes)),
        })
    }
    pub(super) fn connection_id(&self, id: &str) -> Option<u64> {
        parse_id(&self.generation, id)
    }
    pub(super) fn totals(&self) -> Result<Option<(u64, u64)>, ()> {
        // A concurrent inspector action skips one sample. Older CLIs parse
        // "00" as a read-only snapshot and return [bool, rows]. Never count
        // those rows as session totals or keep querying an unsupported CLI.
        let Ok(mut pair) = self.handles.try_lock() else {
            return Ok(None);
        };
        pair.0
            .write_all(b"00\n")
            .and_then(|_| pair.0.flush())
            .map_err(|_| ())?;
        let packet = read_packet(&mut pair.1)?;
        serde_json::from_slice(&packet).map(Some).map_err(|_| ())
    }
    pub(super) fn fetch(&self, close: Option<&str>) -> Result<Vec<Row>, ()> {
        let target = match close {
            Some(id) => self.connection_id(id).ok_or(())?,
            None => 0,
        };
        Ok(rows_from(self.query(target)?.into_iter(), self.mixed))
    }
    pub(super) fn snapshot(&self) -> Result<Vec<Entry>, ()> {
        self.query(0)
    }
    fn query(&self, target: u64) -> Result<Vec<Entry>, ()> {
        let mut pair = self.handles.try_lock().map_err(|_| ())?;
        writeln!(pair.0, "{target}")
            .and_then(|_| pair.0.flush())
            .map_err(|_| ())?;
        read_entries(&mut pair.1, &self.generation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_rows_reuse_inspector_sanitization_and_scope_ids_to_launch() {
        let data = serde_json::json!([
            true,
            [
                [7, "sub.example.org", 443, false, "mimo-group-2", 11, 34],
                [8, "bad.user@private.example", 53, true, "private-tag", 1, 2]
            ]
        ]);
        let packet = format!("{data}\n");
        let rows = read_rows(packet.as_bytes(), "launch1", 0).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(parse_id("launch1", &rows[0].id), Some(7));
        assert_eq!(parse_id("launch2", &rows[0].id), None);
        assert_eq!(parse_id("launch1", "launch1.0000000000000000"), None);
        assert_eq!(parse_id("launch1", "launch1.0000000000000001\n0"), None);
        assert_eq!(rows[0].sample.exit, "mimo-group-2");
        assert!(rows[0].sample.app.is_empty() && rows[0].sample.rule.is_empty());
        assert_eq!((rows[0].sample.up, rows[0].sample.down), (11, 34));
        assert!(rows[0].wire.contains("TCP · 443"));
        assert!(!rows[1].wire.contains("private"));
    }
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[test]
    fn mixed_legacy_and_new_rows_only_attribute_a_live_tcp_peer() {
        use std::net::{Ipv4Addr, TcpListener, TcpStream};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let local = listener.local_addr().unwrap();
        let _client = TcpStream::connect(local).unwrap();
        let (_accepted, peer) = listener.accept().unwrap();
        let packet = format!(
            "{}\n",
            serde_json::json!([
                true,
                [
                    [1, "one.test", 443, false, "proxy", 1, 2, peer.to_string()],
                    [2, "two.test", 53, true, "direct", 3, 4, peer.to_string()],
                    [3, "three.test", 443, false, "direct", 5, 6],
                    [4, "four.test", 443, false, "direct", 7, 8, ""]
                ]
            ])
        );
        let rows = read_rows(packet.as_bytes(), "x", local.port()).unwrap();
        assert!(!rows[0].sample.app.is_empty());
        assert!(rows[0].wire.contains(&rows[0].sample.app));
        assert!(rows.iter().all(|r| !r.wire.contains(&peer.to_string())));
        assert!(rows[1..].iter().all(|r| r.sample.app.is_empty()));
    }

    #[test]
    fn incomplete_or_oversize_replies_are_discarded() {
        for bad in ["", "[true,[]]", "[false,[]]\n", "not valid\n"] {
            assert!(read_rows(bad.as_bytes(), "x", 0).is_err());
        }
        let data = vec![b' '; MAX_REPLY as usize + 1];
        assert!(read_rows(data.as_slice(), "x", 0).is_err());
        let rows = vec![(1, "host", 80, false, "direct", 0, 0); 101];
        let packet = format!("{}\n", serde_json::json!([true, rows]));
        assert!(read_rows(packet.as_bytes(), "x", 0).is_err());
    }
}
