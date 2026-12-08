//! Wi-Fi for Settings: the nearby and saved networks, read from ``NetworkManager`` with `nmcli -t`.
//!
//! Unlike [`crate::device`], a failed or slow `nmcli` is an error, not a missing value: Settings
//! must say that `NetworkManager` cannot be asked rather than show an empty list.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::Mutex;

use crate::device::{LAN, WIFI, network};

/// A scan with `--rescan auto` can take several seconds on a Pi.
const NMCLI_TIMEOUT: Duration = Duration::from_secs(10);
/// `nmcli --wait` for a connect: `NetworkManager` decides the outcome within this many seconds.
const CONNECT_WAIT_SECS: u32 = 30;
/// The server's own limit for the same call: slightly longer, so `nmcli` reports the failure.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(35);
const WIRELESS: &str = "802-11-wireless";
/// `NetworkManager` device state "need authentication": after a failed connect, a wrong password.
const NEED_AUTH: u32 = 60;
/// Used when the kernel's host name cannot be read.
const DEFAULT_HOSTNAME: &str = "cantina";

/// Names of the schemas below that the `OpenAPI` document must list every field of.
pub const VIEW_SCHEMAS: [&str; 3] = ["WifiView", "WifiNetworkView", "SavedNetworkView"];

/// Payload of `GET /api/settings/wifi`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WifiView {
    /// `false` when `wlan0` does not exist; the lists are then empty.
    pub present: bool,
    /// Whether `eth0` is connected.
    pub lan_connected: bool,
    pub hostname: String,
    /// The network `wlan0` is on, or `null`.
    pub current: Option<String>,
    /// Nearby networks, strongest first, one per name.
    pub networks: Vec<WifiNetworkView>,
    /// Wi-Fi profiles `NetworkManager` has saved.
    pub saved: Vec<SavedNetworkView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WifiNetworkView {
    pub ssid: String,
    /// 0 to 100.
    pub signal_percent: u8,
    pub secured: bool,
    /// A saved profile has this name.
    pub saved: bool,
    pub in_use: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SavedNetworkView {
    /// The `NetworkManager` connection UUID.
    pub id: String,
    pub ssid: String,
}

/// `nmcli` could not be asked, failed, or timed out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiError(pub String);

/// Why a connect did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// A field is invalid; the text names it.
    Invalid(&'static str),
    /// Another Wi-Fi action is running.
    Busy,
    /// A secured network that is not saved needs a password.
    PasswordRequired,
    /// `nmcli` could not be asked.
    Unavailable(String),
    /// `NetworkManager` did not accept the password of a new profile; the text says so.
    WrongPassword(String),
    /// `nmcli` refused or timed out; the text is its message.
    Failed(String),
}

/// Why a forget did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgetError {
    /// Another Wi-Fi action is running.
    Busy,
    /// No saved Wi-Fi network has that id.
    NotFound,
    /// `nmcli` could not be asked or refused the delete; the text is its message.
    Unavailable(String),
}

/// Where to find `nmcli` and the file system; tests point both at stubs.
#[derive(Debug, Clone)]
pub struct Wifi {
    program: PathBuf,
    root: PathBuf,
    timeout: Duration,
    connect_timeout: Duration,
    /// Where the private password directory goes.
    runtime_dir: PathBuf,
    /// Held while a Wi-Fi action runs; a second one is refused, not queued.
    busy: Arc<Mutex<()>>,
    /// What mock mode shows, changed by mock connects until restart.
    mock: Arc<Mutex<WifiView>>,
}

impl Wifi {
    /// The real `nmcli` and the real `/`.
    #[must_use]
    pub fn system() -> Self {
        Self {
            program: "nmcli".into(),
            root: "/".into(),
            timeout: NMCLI_TIMEOUT,
            connect_timeout: CONNECT_TIMEOUT,
            runtime_dir: std::env::var_os("XDG_RUNTIME_DIR")
                .map_or_else(std::env::temp_dir, PathBuf::from),
            busy: Arc::default(),
            mock: Arc::new(Mutex::new(sample())),
        }
    }

    #[must_use]
    pub fn with_runtime_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.runtime_dir = dir.into();
        self
    }

    #[must_use]
    pub const fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// The mock view, as changed by mock connects.
    pub async fn mock_view(&self) -> WifiView {
        self.mock.lock().await.clone()
    }

    #[must_use]
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }

    /// A directory laid out like `/`: `sys/class/net/<if>` and `proc/sys/kernel/hostname`.
    #[must_use]
    pub fn with_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.root = root.into();
        self
    }

    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Reads the view. With no `wlan0`, `nmcli` is not run.
    ///
    /// # Errors
    /// [`WifiError`] when `nmcli` cannot be run, exits with an error, or takes too long.
    pub async fn read(&self) -> Result<WifiView, WifiError> {
        let mut view = WifiView {
            lan_connected: network(&self.root, LAN, &[]).is_some_and(|n| n.connected),
            hostname: fs::read_to_string(self.root.join("proc/sys/kernel/hostname"))
                .ok()
                .map(|h| h.trim().to_owned())
                .filter(|h| !h.is_empty())
                .unwrap_or_else(|| DEFAULT_HOSTNAME.to_owned()),
            ..WifiView::default()
        };
        if !self.root.join("sys/class/net").join(WIFI).is_dir() {
            return Ok(view);
        }
        view.present = true;
        let list = self
            .nmcli(&[
                "-t",
                "-f",
                "IN-USE,SIGNAL,SECURITY,SSID",
                "dev",
                "wifi",
                "list",
                "ifname",
                WIFI,
                "--rescan",
                "auto",
            ])
            .await?;
        let profiles = self
            .nmcli(&["-t", "-f", "UUID,TYPE,NAME", "con", "show"])
            .await?;
        for id in parse_wifi_profile_ids(&profiles) {
            let ssid = self
                .nmcli(&["-t", "-g", "802-11-wireless.ssid", "con", "show", &id])
                .await?;
            let ssid = unescape(ssid.trim_end_matches('\n'));
            if !ssid.is_empty() {
                view.saved.push(SavedNetworkView { id, ssid });
            }
        }
        view.networks = parse_nearby(&list);
        for net in &mut view.networks {
            net.saved = view.saved.iter().any(|s| s.ssid == net.ssid);
        }
        view.current = view
            .networks
            .iter()
            .find(|n| n.in_use)
            .map(|n| n.ssid.clone());
        Ok(view)
    }

    async fn nmcli(&self, args: &[&str]) -> Result<String, WifiError> {
        self.run(args, self.timeout).await.map_err(WifiError)
    }

    /// Runs `nmcli`; the error is its stderr message (or why it did not run).
    async fn run(&self, args: &[&str], limit: Duration) -> Result<String, String> {
        let run = Command::new(&self.program)
            .args(args)
            .kill_on_drop(true)
            .output();
        match tokio::time::timeout(limit, run).await {
            Ok(Ok(out)) if out.status.success() => {
                Ok(String::from_utf8_lossy(&out.stdout).into_owned())
            }
            Ok(Ok(out)) => {
                let msg = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                Err(if msg.is_empty() {
                    format!("nmcli failed ({})", out.status)
                } else {
                    msg
                })
            }
            Ok(Err(err)) => Err(format!("nmcli could not run: {err}")),
            Err(_) => Err(format!("nmcli timed out after {} s", limit.as_secs_f64())),
        }
    }

    /// Joins `ssid` and returns the view read afterwards. A saved network uses its stored secret
    /// and ignores `password`; otherwise a profile is added and the password goes to `nmcli` in a
    /// 0600 file, never as an argument. On failure the added profile is deleted, so
    /// `NetworkManager` returns to the previous network; a saved profile is kept.
    ///
    /// The attempt runs in its own task, so it finishes and cleans up even when the caller (the
    /// HTTP request) is dropped.
    ///
    /// # Errors
    /// [`ConnectError`]: invalid input, another action running, a missing or wrong password, or
    /// `nmcli`.
    pub async fn connect(
        &self,
        ssid: &str,
        password: Option<&str>,
    ) -> Result<WifiView, ConnectError> {
        validate(ssid, password)?;
        let busy = Arc::clone(&self.busy)
            .try_lock_owned()
            .map_err(|_| ConnectError::Busy)?;
        let (wifi, ssid, password) = (self.clone(), ssid.to_owned(), password.map(str::to_owned));
        tokio::spawn(async move {
            let _busy = busy;
            wifi.attempt(&ssid, password.as_deref()).await
        })
        .await
        .unwrap_or_else(|e| {
            Err(ConnectError::Failed(format!(
                "the connect task failed: {e}"
            )))
        })
    }

    /// Deletes the saved Wi-Fi profile `id` and returns the view read afterwards. Only Wi-Fi
    /// profiles count, so an Ethernet or loopback UUID is not found. Runs in its own task like
    /// [`Self::connect`].
    ///
    /// # Errors
    /// [`ForgetError`]: another action running, an unknown id, or `nmcli`.
    pub async fn forget(&self, id: &str) -> Result<WifiView, ForgetError> {
        let busy = Arc::clone(&self.busy)
            .try_lock_owned()
            .map_err(|_| ForgetError::Busy)?;
        let (wifi, id) = (self.clone(), id.to_owned());
        tokio::spawn(async move {
            let _busy = busy;
            let unavailable = |e: WifiError| ForgetError::Unavailable(e.0);
            if !wifi
                .read()
                .await
                .map_err(unavailable)?
                .saved
                .iter()
                .any(|s| s.id == id)
            {
                return Err(ForgetError::NotFound);
            }
            wifi.nmcli(&["connection", "delete", "uuid", &id])
                .await
                .map_err(unavailable)?;
            wifi.read().await.map_err(unavailable)
        })
        .await
        .unwrap_or_else(|e| {
            Err(ForgetError::Unavailable(format!(
                "the forget task failed: {e}"
            )))
        })
    }

    /// Mock mode: removes `id` from the sample until restart.
    ///
    /// # Errors
    /// [`ForgetError::NotFound`] for an unknown id.
    pub async fn forget_mock(&self, id: &str) -> Result<WifiView, ForgetError> {
        let mut view = self.mock.lock().await;
        let at = view
            .saved
            .iter()
            .position(|s| s.id == id)
            .ok_or(ForgetError::NotFound)?;
        let ssid = view.saved.remove(at).ssid;
        if view.current.as_deref() == Some(&ssid) {
            view.current = None;
        }
        for net in view.networks.iter_mut().filter(|n| n.ssid == ssid) {
            net.saved = false;
            net.in_use = false;
        }
        Ok(view.clone())
    }

    async fn attempt(&self, ssid: &str, password: Option<&str>) -> Result<WifiView, ConnectError> {
        let unavailable = |e: WifiError| ConnectError::Unavailable(e.0);
        let view = self.read().await.map_err(unavailable)?;
        if !view.present {
            return Err(ConnectError::Unavailable(
                "this Cantina has no Wi-Fi".into(),
            ));
        }
        if let Some(saved) = view.saved.iter().find(|s| s.ssid == ssid) {
            if let Err(reason) = self.up(&saved.id, None).await {
                let (state, _) = self.device_state().await;
                // Stops `NetworkManager` retrying it, so the previous network can come back.
                let _ = self
                    .run(&["connection", "down", "uuid", &saved.id], self.timeout)
                    .await;
                return Err(ConnectError::Failed(if state == Some(NEED_AUTH) {
                    format!("the saved password for {ssid} was not accepted: {reason}")
                } else {
                    reason
                }));
            }
            return self.read().await.map_err(unavailable);
        }
        let known = view.networks.iter().find(|n| n.ssid == ssid);
        let secured = known.map_or_else(|| password.is_some(), |n| n.secured);
        if secured && password.is_none() {
            return Err(ConnectError::PasswordRequired);
        }
        let mut add = vec![
            "connection",
            "add",
            "type",
            "wifi",
            "ifname",
            WIFI,
            "con-name",
            ssid,
            "ssid",
            ssid,
        ];
        if secured {
            add.extend(["wifi-sec.key-mgmt", "wpa-psk"]);
        }
        let added = self
            .run(&add, self.timeout)
            .await
            .map_err(ConnectError::Failed)?;
        let uuid = parse_added_uuid(&added)
            .ok_or_else(|| ConnectError::Failed("nmcli did not report the new profile".into()))?;
        if let Err(reason) = self.up(&uuid, password.filter(|_| secured)).await {
            // Read before the delete, which changes it.
            let (state, connection) = self.device_state().await;
            // `-t` may or may not escape the name; the profile was added with the SSID as name.
            let wrong =
                state == Some(NEED_AUTH) && (connection == ssid || unescape(&connection) == ssid);
            let mut err = if wrong {
                format!("the password for {ssid} was not accepted")
            } else {
                reason
            };
            if let Err(e) = self
                .run(&["connection", "delete", "uuid", &uuid], self.timeout)
                .await
            {
                err = format!("{err}; the new profile could not be removed: {e}");
            }
            return Err(if wrong {
                ConnectError::WrongPassword(err)
            } else {
                ConnectError::Failed(err)
            });
        }
        self.read().await.map_err(unavailable)
    }

    /// `nmcli connection up`, with the password in a file that is removed when this returns.
    async fn up(&self, uuid: &str, password: Option<&str>) -> Result<String, String> {
        let wait = CONNECT_WAIT_SECS.to_string();
        let mut up = vec!["--wait", &wait, "connection", "up", "uuid", uuid];
        let file;
        let file_path;
        if let Some(password) = password {
            file = self
                .password_file(uuid, password)
                .map_err(|e| format!("could not write the password file: {e}"))?;
            file_path = file.0.to_string_lossy().into_owned();
            up.extend(["passwd-file", &file_path]);
        }
        self.run(&up, self.connect_timeout).await
    }

    /// `wlan0`'s state number (`60 (need authentication)` gives 60) and connection name; `None`
    /// and empty when `nmcli` cannot tell.
    async fn device_state(&self) -> (Option<u32>, String) {
        let out = self
            .run(
                &[
                    "-t",
                    "-f",
                    "GENERAL.STATE,GENERAL.CONNECTION",
                    "dev",
                    "show",
                    WIFI,
                ],
                self.timeout,
            )
            .await
            .unwrap_or_default();
        let (mut state, mut connection) = (None, String::new());
        for (key, value) in out.lines().filter_map(|l| l.split_once(':')) {
            match key {
                "GENERAL.STATE" => {
                    state = value.split_whitespace().next().and_then(|n| n.parse().ok());
                }
                "GENERAL.CONNECTION" => value.clone_into(&mut connection),
                _ => {}
            }
        }
        (state, connection)
    }

    /// Mock mode: the same checks, then the sample view with `ssid` current and saved. The
    /// password `wrong-password` for a network that is not saved is refused.
    ///
    /// # Errors
    /// [`ConnectError::Invalid`], [`ConnectError::PasswordRequired`] or
    /// [`ConnectError::WrongPassword`].
    pub async fn connect_mock(
        &self,
        ssid: &str,
        password: Option<&str>,
    ) -> Result<WifiView, ConnectError> {
        validate(ssid, password)?;
        let mut view = self.mock.lock().await;
        let saved = view.saved.iter().any(|s| s.ssid == ssid);
        let secured = view
            .networks
            .iter()
            .find(|n| n.ssid == ssid)
            .map_or_else(|| password.is_some(), |n| n.secured);
        if !saved && secured && password.is_none() {
            return Err(ConnectError::PasswordRequired);
        }
        if !saved && password == Some("wrong-password") {
            return Err(ConnectError::WrongPassword(format!(
                "the password for {ssid} was not accepted"
            )));
        }
        if !saved {
            view.saved.push(SavedNetworkView {
                id: format!("mock-{ssid}"),
                ssid: ssid.into(),
            });
        }
        view.current = Some(ssid.into());
        for net in &mut view.networks {
            net.in_use = net.ssid == ssid;
            net.saved |= net.ssid == ssid;
        }
        Ok(view.clone())
    }

    /// `<runtime dir>/cantina-wifi/<uuid>.passwd`, mode 0600 from creation in a 0700 directory.
    fn password_file(&self, uuid: &str, password: &str) -> std::io::Result<PasswordFile> {
        let dir = self.runtime_dir.join("cantina-wifi");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
        let path = dir.join(format!("{uuid}.passwd"));
        let _ = fs::remove_file(&path);
        let file = PasswordFile(path);
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file.0)?;
        writeln!(f, "802-11-wireless-security.psk:{password}")?;
        Ok(file)
    }
}

/// A password file that deletes itself.
struct PasswordFile(PathBuf);

impl Drop for PasswordFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(Path::new(&self.0));
    }
}

/// `ssid` is 1 to 32 bytes; `password` is 8 to 63 printable ASCII characters or 64 hex digits.
fn validate(ssid: &str, password: Option<&str>) -> Result<(), ConnectError> {
    if !(1..=32).contains(&ssid.len()) {
        return Err(ConnectError::Invalid("ssid"));
    }
    if let Some(p) = password {
        let printable =
            (8..=63).contains(&p.len()) && p.bytes().all(|b| (0x20..=0x7e).contains(&b));
        let hex = p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit());
        if !printable && !hex {
            return Err(ConnectError::Invalid("password"));
        }
    }
    Ok(())
}

/// The UUID in `Connection 'x' (<uuid>) successfully added.`; the words may be translated.
fn parse_added_uuid(output: &str) -> Option<String> {
    output
        .split(['(', ')'])
        .find(|t| t.len() == 36 && t.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .map(str::to_owned)
}

/// Fixed values for mock mode.
#[must_use]
pub fn sample() -> WifiView {
    let net = |ssid: &str, signal_percent, secured, saved, in_use| WifiNetworkView {
        ssid: ssid.into(),
        signal_percent,
        secured,
        saved,
        in_use,
    };
    let saved = |id: &str, ssid: &str| SavedNetworkView {
        id: id.into(),
        ssid: ssid.into(),
    };
    WifiView {
        present: true,
        lan_connected: true,
        hostname: DEFAULT_HOSTNAME.into(),
        current: Some("Hoth".into()),
        networks: vec![
            net("Hoth", 87, true, true, true),
            net("Coruscant", 74, true, true, false),
            net("Crait", 52, true, false, false),
            net("Cafe Guest", 41, false, false, false),
        ],
        saved: vec![
            saved("0b6c1e0e-52f5-4a43-9a3c-3f7d8f0a0001", "Hoth"),
            saved("0b6c1e0e-52f5-4a43-9a3c-3f7d8f0a0002", "Coruscant"),
        ],
    }
}

/// Splits a terse `nmcli` line at the `:` that are not escaped, and unescapes each field.
fn split_terse(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => field.extend(chars.next()),
            ':' => fields.push(std::mem::take(&mut field)),
            _ => field.push(c),
        }
    }
    fields.push(field);
    fields
}

fn unescape(terse: &str) -> String {
    terse
        .chars()
        .fold((String::new(), false), |(mut out, esc), c| {
            if !esc && c == '\\' {
                (out, true)
            } else {
                out.push(c);
                (out, false)
            }
        })
        .0
}

/// Networks from `nmcli -t -f IN-USE,SIGNAL,SECURITY,SSID dev wifi list`: nameless ones dropped,
/// one entry per name (the strongest, in use if any is), strongest first. `saved` is left false.
fn parse_nearby(output: &str) -> Vec<WifiNetworkView> {
    let mut nets: Vec<WifiNetworkView> = Vec::new();
    for line in output.lines() {
        let [in_use, signal, security, ssid] = split_terse(line).try_into().unwrap_or_default();
        if ssid.is_empty() {
            continue;
        }
        let signal_percent = signal.parse::<u8>().unwrap_or(0).min(100);
        let in_use = in_use == "*";
        let secured = !security.is_empty() && security != "--";
        if let Some(seen) = nets.iter_mut().find(|n| n.ssid == ssid) {
            seen.in_use |= in_use;
            if signal_percent > seen.signal_percent {
                seen.signal_percent = signal_percent;
                seen.secured = secured;
            }
        } else {
            nets.push(WifiNetworkView {
                ssid,
                signal_percent,
                secured,
                saved: false,
                in_use,
            });
        }
    }
    nets.sort_by(|a, b| {
        b.signal_percent
            .cmp(&a.signal_percent)
            .then_with(|| a.ssid.cmp(&b.ssid))
    });
    nets
}

/// UUIDs of the Wi-Fi profiles in `nmcli -t -f UUID,TYPE,NAME con show`.
fn parse_wifi_profile_ids(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = split_terse(line).into_iter();
            let (id, kind) = (fields.next()?, fields.next()?);
            (kind == WIRELESS && !id.is_empty()).then_some(id)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terse_fields_split_on_unescaped_colons_only() {
        assert_eq!(
            split_terse(r"*:80:WPA2:Caf\: \\Bar"),
            ["*", "80", "WPA2", r"Caf: \Bar"]
        );
        assert_eq!(split_terse(" :40::"), [" ", "40", "", ""]);
    }

    #[test]
    fn nearby_drops_empty_names_merges_duplicates_and_sorts_strongest_first() {
        let out = "\
 :45:WPA2:Crait
*:70:WPA2:Hoth
 :88:WPA2:Hoth
 :90:WPA2:
 :60::Cafe Guest
 :61:--:Open Door
 :30:WPA2:Caf\\: Bar
garbage
 :xx:WPA2:No Signal
";
        let nets = parse_nearby(out);
        let summary: Vec<_> = nets
            .iter()
            .map(|n| (n.ssid.as_str(), n.signal_percent, n.secured, n.in_use))
            .collect();
        assert_eq!(
            summary,
            [
                ("Hoth", 88, true, true),
                ("Open Door", 61, false, false),
                ("Cafe Guest", 60, false, false),
                ("Crait", 45, true, false),
                ("Caf: Bar", 30, true, false),
                ("No Signal", 0, true, false),
            ]
        );
    }

    #[test]
    fn checks_ssid_and_password_shape() {
        let hex = "a".repeat(64);
        assert_eq!(validate("", None), Err(ConnectError::Invalid("ssid")));
        assert_eq!(
            validate("ä".repeat(17).as_str(), None),
            Err(ConnectError::Invalid("ssid"))
        );
        assert_eq!(validate("ä".repeat(16).as_str(), Some("12345678")), Ok(()));
        assert_eq!(
            validate("x", Some("1234567")),
            Err(ConnectError::Invalid("password"))
        );
        assert_eq!(
            validate("x", Some(&"z".repeat(64))),
            Err(ConnectError::Invalid("password"))
        );
        assert_eq!(validate("x", Some(&hex)), Ok(()));
        assert_eq!(validate("x", Some("pass word")), Ok(()));
        assert_eq!(
            validate("x", Some("pass\u{7}word")),
            Err(ConnectError::Invalid("password"))
        );
    }

    #[test]
    fn added_uuid_is_found_in_the_message() {
        let id = "0b6c1e0e-52f5-4a43-9a3c-3f7d8f0a0001";
        let out = format!("Connection 'Crait' ({id}) successfully added.\n");
        assert_eq!(parse_added_uuid(&out).as_deref(), Some(id));
        assert_eq!(parse_added_uuid("nope"), None);
    }

    #[test]
    fn profiles_keep_only_wifi_uuids() {
        let out = "\
aaaa-1:802-11-wireless:netplan-wlan0-Coruscant
bbbb-2:802-3-ethernet:Wired connection 1
cccc-3:802-11-wireless:Hoth
dddd-4:loopback:lo
";
        assert_eq!(parse_wifi_profile_ids(out), ["aaaa-1", "cccc-3"]);
    }
}
