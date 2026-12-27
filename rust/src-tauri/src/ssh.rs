use russh::client::{self, Handle};
use russh::ChannelMsg;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};
use tokio::sync::mpsc;

pub enum TermMsg {
    Data(Vec<u8>),
    Resize(u32, u32),
    Close,
}

#[derive(Default)]
pub struct SshSessions(pub Mutex<HashMap<u32, mpsc::UnboundedSender<TermMsg>>>);

pub struct ConnectSpec {
    pub hostname: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub key_pem: Option<String>,
    pub key_pass: Option<String>,
}

/// Handler. `forwarded` receives channels the SERVER opens toward us — that is
/// remote (-R) port forwarding traffic; None for connections that don't use it.
pub struct Client {
    pub forwarded: Option<mpsc::UnboundedSender<russh::Channel<client::Msg>>>,
}

impl Default for Client {
    fn default() -> Self {
        Client { forwarded: None }
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::PublicKey,
    ) -> Result<bool, Self::Error> {
        Ok(true) // LAN tool: trust-on-use, host key pinning is on the roadmap
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if let Some(tx) = &self.forwarded {
            let _ = tx.send(channel);
        }
        Ok(())
    }
}

/// Pooled connections for SFTP / transfers — one shared connection per host,
/// separate from the per-terminal connections spawn_session makes.
#[derive(Default)]
pub struct SshPool(pub tokio::sync::Mutex<HashMap<i64, Arc<Handle<Client>>>>);

/// Drop the pooled connection for a host — releases SFTP/transfer sessions only;
/// terminals keep their own connections (parity with the web app's release button).
#[tauri::command]
pub async fn pool_release(pool: tauri::State<'_, SshPool>, host_id: i64) -> Result<(), String> {
    if let Some(h) = pool.0.lock().await.remove(&host_id) {
        let _ = h.disconnect(russh::Disconnect::ByApplication, "released", "en").await;
    }
    Ok(())
}

pub async fn pooled(pool: &SshPool, host_id: i64, spec: ConnectSpec) -> Result<Arc<Handle<Client>>, String> {
    let mut map = pool.0.lock().await;
    if let Some(h) = map.get(&host_id) {
        if !h.is_closed() {
            return Ok(h.clone());
        }
        map.remove(&host_id);
    }
    let h = Arc::new(connect(&spec).await?);
    map.insert(host_id, h.clone());
    Ok(h)
}

async fn connect(spec: &ConnectSpec) -> Result<Handle<Client>, String> {
    connect_with(spec, Client::default()).await
}

/// A connection that belongs to one caller only.
///
/// Bulk transfers must NOT ride the pooled connection. A multi-hundred-MB
/// stream and the SFTP browsing/stat channels share the session window, and one
/// channel that stops draining wedges the whole session: the other transfer
/// freezes a hair short of done and the next `channel_open_session` comes back
/// as "Channel send error". One connection per transfer keeps that blast radius
/// to the transfer that caused it. The handshake costs a few hundred ms, which
/// is noise next to the 64 MB floor for taking this path at all.
pub async fn dedicated(spec: &ConnectSpec) -> Result<Handle<Client>, String> {
    connect(spec).await
}

/// Connect + authenticate with a caller-supplied handler (used by remote tunnels
/// that need the forwarded-channel callback).
pub async fn connect_with(spec: &ConnectSpec, handler: Client) -> Result<Handle<Client>, String> {
    let config = Arc::new(client::Config {
        keepalive_interval: Some(std::time::Duration::from_secs(20)),
        ..Default::default()
    });
    let mut handle = client::connect(config, (spec.hostname.as_str(), spec.port), handler)
        .await
        .map_err(|e| format!("connect failed: {e}"))?;

    let user = spec.username.clone();
    if let Some(pem) = &spec.key_pem {
        let key = russh::keys::decode_secret_key(pem, spec.key_pass.as_deref())
            .map_err(|e| format!("bad private key: {e}"))?;
        let hash = handle
            .best_supported_rsa_hash()
            .await
            .map_err(|e| e.to_string())?
            .flatten();
        let r = handle
            .authenticate_publickey(
                user.clone(),
                russh::keys::PrivateKeyWithHashAlg::new(Arc::new(key), hash),
            )
            .await
            .map_err(|e| format!("key auth failed: {e}"))?;
        if r.success() {
            return Ok(handle);
        }
        return Err("key rejected by server".into());
    }

    let pw = spec.password.clone().unwrap_or_default();
    // 1) plain password (servers with PasswordAuthentication yes)
    let r = handle
        .authenticate_password(user.clone(), pw.clone())
        .await
        .map_err(|e| format!("auth failed: {e}"))?;
    if r.success() {
        return Ok(handle);
    }
    // 2) keyboard-interactive — Ubuntu default (PAM), what OpenSSH/asyncssh fall back to
    let mut resp = handle
        .authenticate_keyboard_interactive_start(user.clone(), None)
        .await
        .map_err(|e| format!("auth failed: {e}"))?;
    for _ in 0..8 {
        use client::KeyboardInteractiveAuthResponse as K;
        match resp {
            K::Success => return Ok(handle),
            K::Failure { .. } => break,
            K::InfoRequest { prompts, .. } => {
                let answers = prompts.iter().map(|_| pw.clone()).collect();
                resp = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|e| format!("auth failed: {e}"))?;
            }
        }
    }
    Err("authentication rejected (password / keyboard-interactive)".into())
}

/// Section 3 lists every filesystem (the frontend picks the real disks out of
/// it). `timeout` because one dead NFS mount hangs `df` outright and would take
/// the whole poll with it; a failure falls back to `/` alone. A partial `df`
/// plus the fallback can list `/` twice — the parser dedupes by device.
const STATS_CMD: &str = "head -1 /proc/stat; echo @@; \
grep -E '^(MemTotal|MemAvailable)' /proc/meminfo; echo @@; \
{ timeout 3 df -kPT || df -kP /; } 2>/dev/null; echo @@; \
cat /proc/net/dev; echo @@; \
cut -d' ' -f1 /proc/uptime; echo @@; \
cut -d' ' -f1-3 /proc/loadavg; echo @@; \
if [ -e /run/utmp ] || [ -e /var/run/utmp ]; then who; else echo @w; fi; echo @@; \
cat /proc/diskstats; echo @@; \
for d in /sys/class/net/*/device; do [ -e \"$d\" ] && { d=${d%/device}; echo \"${d##*/}\"; }; done 2>/dev/null";

/// systemd without utmp support (Ubuntu 26.04) has no login file, so `who` prints
/// nothing. `w` still knows every session. The widths stop it cutting names and IPs.
const W_CMD: &str = "PROCPS_USERLEN=32 PROCPS_FROMLEN=45 w -h 2>/dev/null";
/// `w` scans every process, so it runs far less often than the poll itself.
const W_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// `w -h` rows as `who`-style lines ("user pts/0 10:01 (1.2.3.4)"). Sessions without
/// a terminal (SFTP, background commands) have an empty TTY column and are dropped.
fn w_to_who(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 4 || !(f[1].starts_with("pts/") || f[1].starts_with("tty")) {
            continue;
        }
        out += &format!("{} {} {}", f[0], f[1], f[3]);
        if f[2] != "-" {
            out += &format!(" ({})", f[2]);
        }
        out.push('\n');
    }
    out
}

/// One monitoring poll. `users` remembers the last `w` answer between polls; it is
/// only used when the server says it has no login file.
async fn poll_stats(
    handle: &Handle<Client>,
    users: &mut Option<(std::time::Instant, String)>,
) -> Option<String> {
    let text = run_command(handle, STATS_CMD).await?;
    if !text.contains("\n@w\n") {
        return Some(text);
    }
    if !matches!(users, Some((at, _)) if at.elapsed() < W_EVERY) {
        // a missed answer keeps the previous list and waits for the next turn
        let list = match run_command(handle, W_CMD).await {
            Some(t) => w_to_who(&t),
            None => users.take().map(|u| u.1).unwrap_or_default(),
        };
        *users = Some((std::time::Instant::now(), list));
    }
    let list = users.as_ref().map(|u| u.1.as_str()).unwrap_or("");
    Some(text.replacen("\n@w\n", &format!("\n{list}"), 1))
}

/// Spawn an interactive SSH terminal session; terminal I/O flows over
/// the same `pty-out-{id}` / `pty-exit-{id}` events the local PTY uses,
/// plus `stats-{id}` with the raw monitoring command output every second.
pub fn spawn_session(app: AppHandle, sessions: &SshSessions, id: u32, spec: ConnectSpec) {
    let (tx, mut rx) = mpsc::unbounded_channel::<TermMsg>();
    sessions.0.lock().unwrap().insert(id, tx);

    tauri::async_runtime::spawn(async move {
        let emit_err = |msg: &str| {
            let _ = app.emit(
                &format!("pty-out-{id}"),
                format!("\r\n\x1b[1;31m✗ {msg}\x1b[0m\r\n").into_bytes(),
            );
        };

        let handle = match connect(&spec).await {
            Ok(h) => Arc::new(h),
            Err(e) => {
                emit_err(&e);
                let _ = app.emit(&format!("pty-exit-{id}"), ());
                return;
            }
        };

        let mut channel = match handle.channel_open_session().await {
            Ok(c) => c,
            Err(e) => {
                emit_err(&e.to_string());
                let _ = app.emit(&format!("pty-exit-{id}"), ());
                return;
            }
        };
        let pty_ok = channel
            .request_pty(false, "xterm-256color", 80, 24, 0, 0, &[])
            .await
            .and(channel.request_shell(false).await);
        if let Err(e) = pty_ok {
            emit_err(&e.to_string());
            let _ = app.emit(&format!("pty-exit-{id}"), ());
            return;
        }

        // stats loop on extra channels of the same connection
        let stats_handle = handle.clone();
        let stats_app = app.clone();
        let label = format!("{}@{}", spec.username, spec.hostname);
        let stats_task = tauri::async_runtime::spawn(async move {
            // one slow poll is not a reason to give up on the whole session
            const MAX_MISSES: u32 = 5;
            let mut misses: u32 = 0;
            let mut users = None;
            loop {
                match poll_stats(&stats_handle, &mut users).await {
                    Some(text) => {
                        if misses > 0 {
                            crate::log::info(
                                &stats_app,
                                "stats",
                                format!("{label}: monitoring recovered after {misses} missed poll(s)"),
                            );
                        }
                        misses = 0;
                        let _ = stats_app.emit(&format!("stats-{id}"), text);
                    }
                    None => {
                        misses += 1;
                        crate::log::warn(
                            &stats_app,
                            "stats",
                            format!("{label}: no reply to the monitoring command ({misses}/{MAX_MISSES})"),
                        );
                        if misses >= MAX_MISSES {
                            crate::log::error(
                                &stats_app,
                                "stats",
                                format!("{label}: monitoring stopped after {MAX_MISSES} failed polls"),
                            );
                            break;
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
            }
        });

        loop {
            tokio::select! {
                msg = channel.wait() => {
                    match msg {
                        Some(ChannelMsg::Data { ref data }) => {
                            let _ = app.emit(&format!("pty-out-{id}"), data.to_vec());
                        }
                        Some(ChannelMsg::ExtendedData { ref data, .. }) => {
                            let _ = app.emit(&format!("pty-out-{id}"), data.to_vec());
                        }
                        Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) | None => break,
                        _ => {}
                    }
                }
                cmd = rx.recv() => {
                    match cmd {
                        Some(TermMsg::Data(bytes)) => { let _ = channel.data(&bytes[..]).await; }
                        Some(TermMsg::Resize(cols, rows)) => {
                            let _ = channel.window_change(cols, rows, 0, 0).await;
                        }
                        Some(TermMsg::Close) | None => break,
                    }
                }
            }
        }

        stats_task.abort();
        let _ = app.emit(&format!("pty-exit-{id}"), ());
    });
}

/// Longest we will wait on a one-shot command. Every caller here is a small
/// query — a stat, a capability probe, a compression sample — so anything past
/// this means the connection is wedged, not that the command is slow.
const CMD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub(crate) async fn run_command(handle: &Handle<Client>, cmd: &str) -> Option<String> {
    run_command_for(handle, cmd, CMD_TIMEOUT).await
}

/// Same, with a caller-chosen limit — `du` over a big tree legitimately takes
/// minutes, which the 30 s default would cut short and misreport.
pub(crate) async fn run_command_for(
    handle: &Handle<Client>,
    cmd: &str,
    limit: std::time::Duration,
) -> Option<String> {
    // Without this an upload that has sent every byte can sit at "running"
    // forever: the bytes are gone, and the `stat` that confirms the size never
    // comes back. A timeout turns that into a resumable error instead.
    tokio::time::timeout(limit, async {
        let mut channel = handle.channel_open_session().await.ok()?;
        channel.exec(true, cmd).await.ok()?;
        let mut out = Vec::new();
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { ref data } => out.extend_from_slice(data),
                ChannelMsg::Eof | ChannelMsg::Close => break,
                _ => {}
            }
        }
        Some(String::from_utf8_lossy(&out).into_owned())
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn w_rows() {
        let w = "\
test                                      127.0.0.1                                     10:01           0.00s   ?    sshd-session: test [priv]
a-very-long-username             pts/10   127.0.0.1                                     10:01    4.00s  0.00s   ?    sleep 18
ops                              pts/8    ::1                                           Thu10    4.00s  0.00s   ?    sleep 18
root                             tty1     -                                             26Dec26  4.00s  0.00s   ?    -bash
";
        assert_eq!(w_to_who(w), "a-very-long-username pts/10 10:01 (127.0.0.1)\nops pts/8 Thu10 (::1)\nroot tty1 26Dec26\n");
        assert_eq!(w_to_who(""), "");
    }

    /// Needs an sshd without a login file on 52299 (Ubuntu 26.04 with systemd), test/testpw:
    /// `cargo test --release ssh::tests::users -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn users_on_a_real_server() {
        let spec = ConnectSpec { hostname: "127.0.0.1".into(), port: 52299, username: "test".into(),
            password: Some("testpw".into()), key_pem: None, key_pass: None };
        let h = connect(&spec).await.unwrap();
        let section = |t: &str| t.split("@@").nth(6).unwrap().trim().to_string();
        let mut users = None;
        let t = poll_stats(&h, &mut users).await.unwrap();
        assert_eq!(t.split("@@").count(), 9, "{t}");
        let before = section(&t);
        println!("before:\n{before}\n");
        assert!(!before.contains("test pts"), "no terminal yet: {before}");

        let ch = h.channel_open_session().await.unwrap();
        ch.request_pty(false, "xterm", 80, 24, 0, 0, &[]).await.unwrap();
        ch.request_shell(false).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        assert_eq!(section(&poll_stats(&h, &mut users).await.unwrap()), before, "reused within 10 s");
        tokio::time::sleep(W_EVERY).await;
        let after = section(&poll_stats(&h, &mut users).await.unwrap());
        println!("after:\n{after}");
        assert_eq!(after.matches("test pts/").count(), 1, "{after}");
    }

    /// Same, on a server that has the login file: `who` is used and `w` never runs.
    #[tokio::test]
    #[ignore]
    async fn users_with_a_login_file() {
        let spec = ConnectSpec { hostname: "127.0.0.1".into(), port: 52298, username: "test".into(),
            password: Some("testpw".into()), key_pem: None, key_pass: None };
        let h = connect(&spec).await.unwrap();
        let mut users = None;
        let t = poll_stats(&h, &mut users).await.unwrap();
        assert!(users.is_none() && !t.contains("@w") && t.split("@@").count() == 9, "{t}");
    }
}
