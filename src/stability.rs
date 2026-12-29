//! Opt-in local load tests. No profiles, OS proxy settings or WAN traffic.
use crate::{import, memory, runtime};
use serde_json::json;
use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const TIMEOUT: Duration = Duration::from_secs(10);

fn accept(listener: &TcpListener, deadline: Instant) -> TcpStream {
    loop {
        match listener.accept() {
            Ok((stream, peer)) => {
                assert_eq!(peer.ip(), LOCAL);
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                stream.set_write_timeout(Some(TIMEOUT)).unwrap();
                return stream;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(e) => panic!("loopback accept failed: {e}"),
        }
    }
}

#[cfg(windows)]
fn cpu_time(pid: u32) -> Duration {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: only the child is queried. All output pointers remain valid and
    // the opened handle is closed even when the query fails.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        assert!(!handle.is_null());
        let ok = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
        CloseHandle(handle);
        assert_ne!(ok, 0);
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

fn pattern(block: &mut [u8], index: u64) {
    block.fill(index as u8);
    block[..8].copy_from_slice(&index.to_le_bytes());
}

#[test]
#[ignore = "requires a trusted Xray core and 10 GiB of TCP loopback traffic"]
fn ten_gib_downstream() {
    const BLOCK: usize = 256 * 1024;
    const BYTES: u64 = 10 * 1024 * 1024 * 1024;
    const BLOCKS: u64 = BYTES / BLOCK as u64;
    let exe = runtime::find_core().expect("set MIMOTRIP_XRAY");
    let reservation = TcpListener::bind((LOCAL, 0)).unwrap();
    let port = reservation.local_addr().unwrap().port();
    let producer = TcpListener::bind((LOCAL, 0)).unwrap();
    producer.set_nonblocking(true).unwrap();
    let dst = producer.local_addr().unwrap().port();
    let cfg = json!({
        "log":{"loglevel":"none"},
        "inbounds":[{"listen":LOCAL,"port":port,"tag":"local","protocol":"tunnel",
            "settings":{"address":LOCAL,"port":dst,"network":"tcp"}}],
        "outbounds":[{"protocol":"freedom","settings":{"firewall":[
            {"action":"allow","network":"tcp","ip":["127.0.0.1/32"],"port":dst},{"action":"block"}
        ]}}]
    });
    drop(reservation);
    let mut core = runtime::start(&exe, &cfg, port).unwrap();
    let mut client = TcpStream::connect_timeout(&(LOCAL, port).into(), TIMEOUT).unwrap();
    client.set_read_timeout(Some(TIMEOUT)).unwrap();
    client.set_write_timeout(Some(TIMEOUT)).unwrap();
    client.write_all(b"local").unwrap();
    let mut peer = accept(&producer, Instant::now() + TIMEOUT);
    let mut request = [0; 5];
    peer.read_exact(&mut request).unwrap();
    assert_eq!(&request, b"local");
    drop(producer);

    let mut actual = vec![0; BLOCK];
    let mut expected = vec![0; BLOCK];
    let rss = || memory::rss_kib(core.id()).unwrap();
    let before = rss();
    let mut peak = before;
    #[cfg(windows)]
    let cpu_start = cpu_time(core.id());
    let start = Instant::now();
    let writer = thread::spawn(move || {
        let mut block = vec![0; BLOCK];
        for index in 0..BLOCKS {
            pattern(&mut block, index);
            peer.write_all(&block).unwrap();
        }
    });
    for index in 0..BLOCKS {
        client.read_exact(&mut actual).unwrap();
        pattern(&mut expected, index);
        assert!(actual == expected, "bad payload at block {index}");
        if (index + 1) % 64 == 0 {
            // One sample for every 16 MiB, including the final block.
            peak = peak.max(rss());
            assert!(start.elapsed() < Duration::from_secs(180));
        }
    }
    let elapsed = start.elapsed();
    #[cfg(windows)]
    {
        let cpu = cpu_time(core.id()) - cpu_start;
        let cores = cpu.as_secs_f64() / elapsed.as_secs_f64();
        let logical = thread::available_parallelism().unwrap().get();
        println!(
            "Xray CPU {cpu:?}, average {cores:.3} cores, {:.2}% across {logical} logical CPUs",
            cores * 100.0 / logical as f64
        );
    }
    writer.join().unwrap();
    drop(client);
    let after = rss();
    peak = peak.max(after);
    assert!(core.running());
    println!(
        "Verified {BYTES} B in {elapsed:?}, {:.2} MiB/s, Xray RSS start/sample peak/end {before}/{peak}/{after} KiB",
        BYTES as f64 / 1048576.0 / elapsed.as_secs_f64()
    );
}

#[test]
#[ignore = "requires permission for 500 connections to one loopback listener"]
fn five_hundred_local_probes() {
    const COUNT: usize = 500;
    const WORKERS: usize = 8;
    let listener = TcpListener::bind((LOCAL, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let start = Instant::now();
    let workers: Vec<_> = (0..WORKERS)
        .map(|id| {
            thread::spawn(move || {
                (id..COUNT)
                    .step_by(WORKERS)
                    .map(|_| import::probe("127.0.0.1", port).unwrap())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    for _ in 0..COUNT {
        drop(accept(&listener, start + TIMEOUT));
    }
    let mut results: Vec<_> = workers
        .into_iter()
        .flat_map(|w| w.join().unwrap())
        .collect();
    let elapsed = start.elapsed();
    assert_eq!(results.len(), COUNT);
    results.sort_unstable();
    println!(
        "{COUNT} probes with {WORKERS} workers in {elapsed:?}; rounded p50/p95/max {}/{}/{} ms",
        results[COUNT / 2 - 1],
        results[COUNT * 95 / 100 - 1],
        results[COUNT - 1]
    );
}
