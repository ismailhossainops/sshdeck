//! Ping (v1.8.0): one loop per target, from THIS PC or from a saved host.
//!
//! This PC: the Windows ICMP API (`IcmpSendEcho`), which needs no admin rights,
//! opens no console and does not depend on ping.exe's localized output.
//! Saved host: the server's own `ping -c 1`, one per tick, over a connection
//! shared by every ping that starts from that host (never the SFTP pool).

use crate::ssh::{dedicated, run_command_for, Client, ConnectSpec};
use russh::client::Handle;
use serde_json::json;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

const TIMEOUT_MS: u32 = 2000;

#[derive(Default)]
pub struct Pings {
    stops: Mutex<HashMap<u32, Arc<AtomicBool>>>,
    /// live connections by host id; dropped when the last ping using one ends
    origins: Mutex<HashMap<i64, Weak<Origin>>>,
}

#[derive(Default)]
struct Conn {
    handle: Option<Arc<Handle<Client>>>,
    /// a login that failed for good — remembered so that N pings from one host
    /// do not become N failed logins (fail2ban), let alone N per second
    failed: Option<String>,
    connected_once: bool,
}

/// The server a set of pings starts from.
pub(crate) struct Origin {
    conn: tokio::sync::Mutex<Conn>,
    /// sshd allows 10 sessions per connection by default (MaxSessions)
    gate: tokio::sync::Semaphore,
}

impl Origin {
    pub(crate) fn new() -> Self {
        Origin { conn: Default::default(), gate: tokio::sync::Semaphore::new(6) }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub(crate) enum Reply {
    Ok(f64),
    /// sent, but no good answer: counts as loss
    Lost(String),
    /// nothing was sent (no route to the origin server, unknown name): not loss
    Error(String),
    /// no point in trying again
    Fatal(String),
}

/* ---------- from this PC ---------- */

#[cfg(windows)]
mod icmp {
    use super::Reply;
    use std::ffi::c_void;
    use std::net::IpAddr;
    use std::ptr::{null, null_mut};
    use std::time::Instant;

    #[link(name = "iphlpapi")]
    extern "system" {
        fn IcmpCreateFile() -> isize;
        fn Icmp6CreateFile() -> isize;
        fn IcmpCloseHandle(h: isize) -> i32;
        fn IcmpSendEcho(h: isize, dest: u32, data: *const c_void, len: u16, opts: *const c_void,
                        reply: *mut c_void, reply_len: u32, timeout: u32) -> u32;
        fn Icmp6SendEcho2(h: isize, event: isize, apc: *const c_void, ctx: *const c_void,
                          src: *const SockAddr6, dest: *const SockAddr6, data: *const c_void, len: u16,
                          opts: *const c_void, reply: *mut c_void, reply_len: u32, timeout: u32) -> u32;
    }

    #[repr(C)]
    struct SockAddr6 { family: u16, port: u16, flow: u32, addr: [u8; 16], scope: u32 }

    /// Blocking. Status and round-trip time sit at fixed offsets in the reply:
    /// 4/8 in ICMP_ECHO_REPLY, 28/32 in ICMPV6_ECHO_REPLY (after a packed
    /// 26-byte address).
    pub fn send(ip: IpAddr, timeout: u32) -> Reply {
        let data = *b"SSHDeck ping SSHDeck ping SSHDec";
        let mut buf = [0u64; 64]; // u64 for alignment; 512 bytes
        let (data_p, buf_p, buf_len) = (data.as_ptr().cast(), buf.as_mut_ptr().cast::<c_void>(), 512u32);
        let t0 = Instant::now();
        let (n, os_err, off) = unsafe {
            let h = if ip.is_ipv4() { IcmpCreateFile() } else { Icmp6CreateFile() };
            if h == -1 {
                return Reply::Error(format!("ICMP unavailable: {}", std::io::Error::last_os_error()));
            }
            let n = match ip {
                IpAddr::V4(v4) => IcmpSendEcho(h, u32::from_ne_bytes(v4.octets()), data_p, 32, null(), buf_p, buf_len, timeout),
                IpAddr::V6(v6) => {
                    let any = SockAddr6 { family: 23, port: 0, flow: 0, addr: [0; 16], scope: 0 };
                    let dst = SockAddr6 { family: 23, port: 0, flow: 0, addr: v6.octets(), scope: 0 };
                    Icmp6SendEcho2(h, 0, null(), null_mut::<c_void>(), &any, &dst, data_p, 32, null(), buf_p, buf_len, timeout)
                }
            };
            let e = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
            IcmpCloseHandle(h);
            (n, e, if ip.is_ipv4() { 1 } else { 7 })
        };
        let took = t0.elapsed().as_secs_f64() * 1000.0;
        let word = |i: usize| (buf[i / 2] >> (32 * (i % 2))) as u32;
        let status = if n == 0 { os_err } else { word(off) };
        match status {
            0 if n > 0 => {
                // Windows reports whole milliseconds; our own clock fills in the fraction
                let ms = word(off + 1) as f64;
                Reply::Ok(took.clamp(ms, ms + 0.99))
            }
            11010 => Reply::Lost("timed out".into()),
            11002 => Reply::Lost("network unreachable".into()),
            11003 => Reply::Lost("host unreachable".into()),
            11004 | 11005 => Reply::Lost("blocked at the destination".into()),
            11013 | 11014 => Reply::Lost("TTL expired (routing loop?)".into()),
            1231 | 1232 => Reply::Lost("this PC has no route to it".into()),
            e => Reply::Lost(format!("failed (Windows error {e})")),
        }
    }
}

pub(crate) async fn local_once(ip: IpAddr) -> Reply {
    #[cfg(windows)]
    return tokio::task::spawn_blocking(move || icmp::send(ip, TIMEOUT_MS)).await
        .unwrap_or_else(|e| Reply::Error(e.to_string()));
    #[cfg(not(windows))]
    match tokio::process::Command::new("sh").arg("-c").arg(command(&ip.to_string())).output().await {
        Ok(o) => parse(&String::from_utf8_lossy(&o.stdout)),
        Err(e) => Reply::Error(e.to_string()),
    }
}

/* ---------- from a saved host ---------- */

/// `target` has passed `valid_target`, so it needs no quoting; it is quoted anyway.
fn command(target: &str) -> String {
    format!("LC_ALL=C ping -c 1 -W {} '{target}' 2>&1", TIMEOUT_MS / 1000)
}

/// Reads iputils and busybox output alike.
fn parse(out: &str) -> Reply {
    if let Some(i) = out.find("time=").or_else(|| out.find("time<")) {
        let num: String = out[i + 5..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if let Ok(ms) = num.parse() {
            return Reply::Ok(ms);
        }
    }
    let low = out.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    if has(&["ping: not found", "ping: command not found", "ping: no such file"]) {
        Reply::Fatal("ping is not installed on that server".into())
    } else if has(&["operation not permitted", "permission denied"]) {
        Reply::Fatal("that server does not let this user ping".into())
    } else if has(&["name or service not known", "bad address", "unknown host", "failure in name resolution", "no address associated"]) {
        Reply::Error("that server cannot resolve the name".into())
    } else if low.contains("unreachable") {
        Reply::Lost(if low.contains("network") { "network unreachable" } else { "host unreachable" }.into())
    } else if has(&["packet loss", "transmitted"]) {
        Reply::Lost("timed out".into())
    } else {
        let line = out.lines().find(|l| !l.trim().is_empty()).unwrap_or("the server gave no output").trim();
        Reply::Error(line.chars().take(120).collect())
    }
}

pub(crate) async fn remote_once<F>(origin: &Origin, spec: F, target: &str) -> Reply
where
    F: FnOnce() -> Result<ConnectSpec, String>,
{
    let handle = {
        let mut c = origin.conn.lock().await;
        if let Some(e) = &c.failed {
            return Reply::Fatal(e.clone());
        }
        match &c.handle {
            Some(h) if !h.is_closed() => h.clone(),
            _ => {
                let made = match spec() {
                    Ok(s) => tokio::time::timeout(Duration::from_secs(15), dedicated(&s)).await
                        .unwrap_or_else(|_| Err("connect failed: timed out".into())),
                    Err(e) => Err(e),
                };
                match made {
                    Ok(h) => {
                        let h = Arc::new(h);
                        c.handle = Some(h.clone());
                        c.connected_once = true;
                        h
                    }
                    // was fine before and the network is what failed: keep trying
                    Err(e) if c.connected_once && e.starts_with("connect failed") =>
                        return Reply::Error(format!("lost the server we ping from — {e}")),
                    Err(e) => {
                        let e = format!("cannot log in to the server we ping from — {e}");
                        c.failed = Some(e.clone());
                        return Reply::Fatal(e);
                    }
                }
            }
        }
    };
    let _slot = origin.gate.acquire().await;
    match run_command_for(&handle, &command(target), Duration::from_secs(12)).await {
        Some(out) => parse(&out),
        None => {
            // no answer at all: do not trust this connection for the next one
            let mut c = origin.conn.lock().await;
            if c.handle.as_ref().is_some_and(|h| Arc::ptr_eq(h, &handle)) {
                c.handle = None;
            }
            Reply::Error("the server we ping from stopped answering".into())
        }
    }
}

/* ---------- commands ---------- */

fn valid_target(t: &str) -> bool {
    t.parse::<IpAddr>().is_ok() || crate::scan::is_hostname(t)
}

/// Starts pinging and returns at once. Emits `ping-{id}`:
/// `{kind:"reply"|"lost"|"error", ms, msg, addr}` per attempt, then `{kind:"end", msg}`
/// when `count` is reached (0 = until stopped) or there is no point in going on.
#[tauri::command]
pub async fn ping_start(
    app: AppHandle,
    pings: State<'_, Pings>,
    id: u32,
    host_id: Option<i64>,
    target: String,
    interval_ms: u64,
    count: u32,
) -> Result<(), String> {
    if !valid_target(&target) {
        return Err(format!("'{target}' is not an IP or DNS name{}",
            if target.contains('/') { " (use the Scanner for a whole subnet)" } else { "" }));
    }
    let interval = Duration::from_millis(interval_ms.clamp(200, 60_000));
    let stop = Arc::new(AtomicBool::new(false));
    pings.stops.lock().unwrap().insert(id, stop.clone());
    let origin = host_id.map(|h| {
        let mut map = pings.origins.lock().unwrap();
        map.get(&h).and_then(Weak::upgrade).unwrap_or_else(|| {
            let o = Arc::new(Origin::new());
            map.insert(h, Arc::downgrade(&o));
            o
        })
    });

    tauri::async_runtime::spawn(async move {
        let ev = format!("ping-{id}");
        let mut ip: Option<IpAddr> = target.parse().ok();
        let mut sent = 0;
        let mut end = String::new();
        while !stop.load(Relaxed) {
            let t0 = Instant::now();
            let r = match (&origin, host_id) {
                (Some(o), Some(h)) => remote_once(o, || crate::build_spec(&app, h), &target).await,
                _ => {
                    if ip.is_none() {
                        ip = tokio::net::lookup_host((target.as_str(), 0)).await.ok()
                            .and_then(|a| a.map(|a| a.ip()).min_by_key(|ip| !ip.is_ipv4()));
                    }
                    match ip {
                        Some(ip) => local_once(ip).await,
                        None => Reply::Error("this PC cannot resolve the name".into()),
                    }
                }
            };
            if stop.load(Relaxed) { break; }
            let addr = ip.map(|i| i.to_string());
            let mut wait = interval;
            match r {
                Reply::Ok(ms) => { let _ = app.emit(&ev, json!({ "kind": "reply", "ms": ms, "addr": addr })); }
                Reply::Lost(msg) => { let _ = app.emit(&ev, json!({ "kind": "lost", "msg": msg, "addr": addr })); }
                Reply::Error(msg) => {
                    let _ = app.emit(&ev, json!({ "kind": "error", "msg": msg, "addr": addr }));
                    wait = wait.max(Duration::from_secs(5));
                }
                Reply::Fatal(msg) => {
                    crate::log::warn(&app, "ping", format!("{target}: {msg}"));
                    end = msg;
                    break;
                }
            }
            sent += 1;
            if count > 0 && sent >= count { break; }
            tokio::time::sleep(wait.saturating_sub(t0.elapsed())).await;
        }
        let _ = app.emit(&ev, json!({ "kind": "end", "msg": end }));
        app.state::<Pings>().stops.lock().unwrap().remove(&id);
        // last ping from this server: say goodbye instead of leaving it open
        if let Some(o) = origin.filter(|o| Arc::strong_count(o) == 1) {
            if let Some(h) = o.conn.lock().await.handle.take() {
                let _ = h.disconnect(russh::Disconnect::ByApplication, "ping finished", "en").await;
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn ping_stop(pings: State<'_, Pings>, id: u32) -> Result<(), String> {
    if let Some(f) = pings.stops.lock().unwrap().get(&id) {
        f.store(true, Relaxed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ping_output() {
        let ok = "PING 10.0.0.1 (10.0.0.1) 56(84) bytes of data.\n64 bytes from 10.0.0.1: icmp_seq=1 ttl=64 time=0.482 ms\n\n--- 10.0.0.1 ping statistics ---\n1 packets transmitted, 1 received, 0% packet loss, time 0ms\n";
        assert_eq!(parse(ok), Reply::Ok(0.482));
        assert_eq!(parse("64 bytes from 1.1.1.1: seq=0 ttl=57 time=12.301 ms"), Reply::Ok(12.301));
        // the summary's "time 0ms" must not read as a reply
        assert_eq!(parse("1 packets transmitted, 0 received, 100% packet loss, time 0ms"), Reply::Lost("timed out".into()));
        assert_eq!(parse("From 10.0.0.9 icmp_seq=1 Destination Host Unreachable\n1 packets transmitted, 0 received, +1 errors, 100% packet loss"), Reply::Lost("host unreachable".into()));
        assert!(matches!(parse("ping: nope.lan: Name or service not known"), Reply::Error(_)));
        assert!(matches!(parse("ping: bad address 'nope.lan'"), Reply::Error(_)));
        assert!(matches!(parse("sh: 1: ping: not found"), Reply::Fatal(_)));
        assert!(matches!(parse("bash: line 1: ping: command not found"), Reply::Fatal(_)));
        assert!(matches!(parse(""), Reply::Error(_)));
    }

    #[test]
    fn rejects_bad_targets() {
        for t in ["10.0.0.0/24", "-f", "a;reboot", "a'b", "$(x)", "a b", ""] {
            assert!(!valid_target(t), "{t}");
        }
        for t in ["10.0.0.1", "::1", "db.lan", "cache-0", "my_host"] {
            assert!(valid_target(t), "{t}");
        }
    }

    #[tokio::test]
    async fn pings_loopback() {
        for ip in ["127.0.0.1", "::1"] {
            let r = local_once(ip.parse().unwrap()).await;
            assert!(matches!(r, Reply::Ok(ms) if ms < 50.0), "{ip}: {r:?}");
        }
    }

    /// Needs a throwaway sshd (see .claude/skills/test-desktop), so it is opt-in:
    /// `cargo test --release ping::tests::through -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn through_a_real_server() {
        let spec = |pw: &str, port: u16| ConnectSpec { hostname: "127.0.0.1".into(), port, username: "test".into(),
            password: Some(pw.into()), key_pem: None, key_pass: None };
        let o = Origin::new();
        let r = remote_once(&o, || Ok(spec("testpw", 52299)), "127.0.0.1").await;
        assert!(matches!(r, Reply::Ok(ms) if ms < 50.0), "loopback: {r:?}");
        let never = || -> Result<ConnectSpec, String> { panic!("must reuse the connection") };
        let r = remote_once(&o, never, "localhost").await;
        assert!(matches!(r, Reply::Ok(_)), "name resolved by the server: {r:?}");
        let r = remote_once(&o, never, "nope.invalid").await;
        assert!(matches!(r, Reply::Error(_)), "unknown name: {r:?}");
        let t = Instant::now();
        let r = remote_once(&o, never, "192.0.2.1").await;
        assert!(matches!(r, Reply::Lost(_)) && t.elapsed() < Duration::from_secs(4), "dead host: {r:?} {:?}", t.elapsed());

        // more pings at once than sshd's MaxSessions (10)
        let o = Arc::new(o);
        let mut set = tokio::task::JoinSet::new();
        for _ in 0..30 {
            let o = o.clone();
            set.spawn(async move { remote_once(&o, || Err("must reuse".into()), "127.0.0.1").await });
        }
        while let Some(r) = set.join_next().await {
            assert!(matches!(r, Ok(Reply::Ok(_))), "30 at once: {r:?}");
        }

        // a dropped connection is an error or a reconnect, never packet loss
        let h = o.conn.lock().await.handle.clone().unwrap();
        let _ = h.disconnect(russh::Disconnect::ByApplication, "test", "en").await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        let r = remote_once(&o, || Ok(spec("testpw", 1)), "127.0.0.1").await;
        assert!(matches!(r, Reply::Error(_)), "server away: {r:?}");
        let r = remote_once(&o, || Ok(spec("testpw", 52299)), "127.0.0.1").await;
        assert!(matches!(r, Reply::Ok(_)), "server back: {r:?}");

        // a wrong password is tried once, not once per ping
        let o = Origin::new();
        let r = remote_once(&o, || Ok(spec("wrong", 52299)), "127.0.0.1").await;
        assert!(matches!(r, Reply::Fatal(_)), "wrong password: {r:?}");
        let r = remote_once(&o, never, "127.0.0.1").await;
        assert!(matches!(r, Reply::Fatal(_)), "no second login: {r:?}");
        println!("all remote checks passed");
    }
}
