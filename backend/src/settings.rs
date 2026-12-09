//! Web UI settings: the settings directory, the hashed settings PIN, in-memory sessions, and
//! saving `settings.env`.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, try_generate_salt};
use argon2::{Algorithm, Argon2, Params, Version};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const PIN_FILE: &str = "settings-pin";
const SETTINGS_FILE: &str = "settings.env";
const NAME_KEY: &str = "DEVICE_NAME";
/// How long the apply command may run before it is killed.
const APPLY_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_WRONG_PINS: u8 = 5;
const LOCK_SECS: u64 = 5 * 60;

/// Payload of `GET /api/settings`, read from `settings.env`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SettingsView {
    pub device_name: Option<String>,
}

/// Body of `PATCH /api/settings`: only the fields to change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SettingsPatch {
    /// 1 to 50 letters, digits, spaces, `.`, `_` or `-`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}

#[derive(Debug)]
pub enum SettingsError {
    /// The PIN is not 4–8 digits.
    InvalidPin,
    /// No PIN is set, or the PIN does not match.
    WrongPin,
    /// A PIN already exists, so the first-PIN path is closed.
    PinAlreadySet,
    /// The device name breaks the rule `cantina-apply-settings` enforces.
    InvalidDeviceName,
    /// `settings.env` was written, but the apply command failed.
    ApplyFailed(String),
    /// Too many wrong PINs; login is refused for `retry_after` more seconds.
    Locked {
        retry_after: u64,
    },
    /// No session, or the session ended (a PIN change, Lock settings).
    Unauthorized,
    Io(io::Error),
    Hash(String),
}

/// Wrong PINs since the last correct one, and when the current lock-out ends (Unix seconds).
#[derive(Debug, Default)]
struct Lockout {
    wrong: u8,
    until: u64,
}

/// Owns the settings directory and the sessions that unlock it.
pub struct Settings {
    dir: PathBuf,
    // ponytail: sessions never expire and are uncapped; task 5 adds the 30-minute idle expiry and the 16-session cap.
    /// Session token → the PIN hash it logged in with. A different hash on disk ends the session,
    /// so a PIN change by `set-pin`, in another process, ends it too.
    sessions: Mutex<HashMap<String, String>>,
    /// Held for all argon2 work and for a whole PIN change. One hash at a time bounds memory on a
    /// 1 GB Pi under a login flood, attempts queued behind a lock-out skip argon2, and two sessions
    /// cannot both change from the same PIN.
    // ponytail: waiters still hold blocking-pool threads; reject when busy if that pool starves.
    pin_work: Mutex<()>,
    /// Held for a whole save, so saves and their applies never interleave.
    saving: Mutex<()>,
    /// Run after a name change; `None` (mock mode) skips it.
    apply_command: Option<PathBuf>,
    apply_timeout: Duration,
    // ponytail: global counter in memory, reset by a restart (spec's Open risks); Unix seconds follow the wall clock.
    lockout: Mutex<Lockout>,
    /// Unix seconds; tests replace it with [`Settings::with_clock`].
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl Settings {
    /// Uses `dir` for `settings.env` and `settings-pin`, creating it if missing.
    pub fn open(dir: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            sessions: Mutex::default(),
            saving: Mutex::default(),
            apply_command: None,
            apply_timeout: APPLY_TIMEOUT,
            lockout: Mutex::default(),
            clock: Arc::new(|| {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs())
            }),
            pin_work: Mutex::default(),
        })
    }

    /// Runs `command` after each save that changes the device name.
    #[must_use]
    pub fn with_apply_command(mut self, command: PathBuf) -> Self {
        self.apply_command = Some(command);
        self
    }

    /// Shortens the apply limit so tests need not wait 60 s.
    #[cfg(test)]
    #[must_use]
    pub const fn with_apply_timeout(mut self, timeout: Duration) -> Self {
        self.apply_timeout = timeout;
        self
    }

    #[must_use]
    pub fn with_clock(mut self, clock: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        self.clock = Arc::new(clock);
        self
    }

    /// When the lock-out ends (Unix seconds), or `None` when settings are not locked.
    #[must_use]
    pub fn locked_until(&self) -> Option<u64> {
        let until = self
            .lockout
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .until;
        (until > (self.clock)()).then_some(until)
    }

    #[must_use]
    pub fn pin_set(&self) -> bool {
        self.dir.join(PIN_FILE).exists()
    }

    /// Whether `token` is a live session. Reads the PIN hash on disk and ends every session bound
    /// to another hash, or every session when the hash cannot be read.
    #[must_use]
    pub fn has_session(&self, token: &str) -> bool {
        let stored = self.read_hash().ok();
        let mut sessions = self.lock();
        sessions.retain(|_, hash| stored.as_ref() == Some(hash));
        sessions.contains_key(token)
    }

    /// Hashes and stores the first PIN. Refuses once any PIN exists. Blocking (argon2).
    pub fn set_first_pin(&self, pin: &str) -> Result<(), SettingsError> {
        check_pin(pin)?;
        let _work = self.pin_work();
        let hash = hash_pin(pin)?;
        let path = self.dir.join(PIN_FILE);
        let tmp = write_tmp(&path, hash.as_bytes()).map_err(SettingsError::Io)?;
        // A link, unlike a rename, refuses an existing PIN, and the file appears whole: a failed
        // write never leaves an empty PIN file that locks everyone out.
        let linked = fs::hard_link(&tmp, &path);
        let _ = fs::remove_file(&tmp);
        linked.map_err(|err| match err.kind() {
            io::ErrorKind::AlreadyExists => SettingsError::PinAlreadySet,
            _ => SettingsError::Io(err),
        })
    }

    /// Replaces the PIN for the session `token` after checking `current`, and binds that session to
    /// the new hash; every other session still holds the old one and so ends. Blocking (argon2).
    pub fn change_pin(&self, token: &str, current: &str, new: &str) -> Result<(), SettingsError> {
        let _work = self.pin_work();
        if !self.has_session(token) {
            return Err(SettingsError::Unauthorized);
        }
        check_pin(new)?;
        // Same counter as `login`: a wrong current PIN is a wrong PIN, and a lock skips argon2.
        self.check_unlocked()?;
        let matches = pin_matches(current, &self.read_hash().map_err(SettingsError::Io)?)?;
        self.record_attempt(matches)?;
        let hash = hash_pin(new)?;
        write_atomic(&self.dir.join(PIN_FILE), hash.as_bytes()).map_err(SettingsError::Io)?;

        self.lock().insert(token.to_owned(), hash);
        Ok(())
    }

    /// Checks `pin` against the stored hash and starts a session. Blocking (argon2).
    pub fn login(&self, pin: &str) -> Result<String, SettingsError> {
        check_pin(pin)?;
        let _work = self.pin_work();
        // Skip the argon2 work while locked.
        self.check_unlocked()?;
        let stored = match self.read_hash() {
            Ok(stored) => stored,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(SettingsError::WrongPin);
            }
            Err(err) => return Err(SettingsError::Io(err)),
        };
        self.record_attempt(pin_matches(pin, &stored)?)?;

        // 128 bits from the OS RNG (getrandom, via argon2's salt generator).
        let bytes = try_generate_salt().map_err(|err| SettingsError::Hash(err.to_string()))?;
        let token = bytes.iter().fold(String::new(), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        });
        self.lock().insert(token.clone(), stored);
        Ok(token)
    }

    fn pin_work(&self) -> std::sync::MutexGuard<'_, ()> {
        self.pin_work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn check_unlocked(&self) -> Result<(), SettingsError> {
        self.locked_until()
            .map_or(Ok(()), |until| Err(self.locked(until)))
    }

    fn locked(&self, until: u64) -> SettingsError {
        SettingsError::Locked {
            retry_after: until.saturating_sub((self.clock)()),
        }
    }

    /// Counts the attempt. Callers hold `pin_work` and have checked the lock under it.
    fn record_attempt(&self, correct: bool) -> Result<(), SettingsError> {
        let mut lockout = self.lockout.lock().unwrap_or_else(PoisonError::into_inner);
        let now = (self.clock)();
        if correct {
            lockout.wrong = 0;
            return Ok(());
        }
        lockout.wrong += 1;
        if lockout.wrong < MAX_WRONG_PINS {
            return Err(SettingsError::WrongPin);
        }
        lockout.wrong = 0;
        lockout.until = now + LOCK_SECS;
        Err(self.locked(lockout.until))
    }

    pub fn logout(&self, token: &str) {
        self.lock().remove(token);
    }

    /// Reads `settings.env`. A missing file is empty.
    pub fn read_values(&self) -> io::Result<SettingsView> {
        self.read_env().map(|text| parse_env(&text))
    }

    /// Checks the whole patch, rewrites `settings.env` with the changed keys, and runs the apply
    /// command when the name changed. Blocking (file IO and a child process).
    pub fn save(&self, patch: &SettingsPatch) -> Result<SettingsView, SettingsError> {
        let Some(name) = &patch.device_name else {
            return self.read_values().map_err(SettingsError::Io);
        };
        check_device_name(name)?;
        let _saving = self.saving.lock().unwrap_or_else(PoisonError::into_inner);
        let text = self.read_env().map_err(SettingsError::Io)?;
        let old_view = parse_env(&text);
        let new = replace_key(&text, NAME_KEY, name);
        if new == text {
            return Ok(old_view);
        }

        write_atomic(&self.dir.join(SETTINGS_FILE), new.as_bytes()).map_err(SettingsError::Io)?;

        let view = parse_env(&new);
        if view != old_view
            && let Some(command) = &self.apply_command
        {
            run_apply(command, self.apply_timeout)?;
        }
        Ok(view)
    }

    fn read_env(&self) -> io::Result<String> {
        match fs::read_to_string(self.dir.join(SETTINGS_FILE)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            result => result,
        }
    }

    fn read_hash(&self) -> io::Result<String> {
        fs::read_to_string(self.dir.join(PIN_FILE)).map(|text| text.trim().to_owned())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Replaces `path` with `bytes` at mode 0600. The temporary file sits in the same directory, so
/// the rename swaps the file whole: a reader sees the old content or the new, never a partial
/// file. `create_new` won't follow a link or reuse a leftover file with another mode.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::rename(write_tmp(path, bytes)?, path)
}

/// Writes `bytes` to `<path>.tmp` at mode 0600 and syncs it, ready to swap into `path`.
fn write_tmp(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let _ = fs::remove_file(&tmp);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(bytes).and_then(|()| file.sync_all())?;
    Ok(tmp)
}

/// Reads the new PIN from the first line of `input` and writes its hash to `dir`, whether or not
/// a PIN exists.
///
/// This is `cantina-server set-pin`. The running server ends every session on its next settings
/// request, because the hash on disk differs. Blocking (argon2). The error text is for the
/// terminal and never holds the PIN.
pub fn set_pin(dir: &Path, mut input: impl BufRead) -> Result<(), String> {
    let mut line = String::new();
    input
        .read_line(&mut line)
        .map_err(|err| format!("cannot read the PIN from stdin: {err}"))?;
    let pin = line.trim_end_matches(['\r', '\n']);
    check_pin(pin).map_err(|_| "the PIN must be 4 to 8 digits".to_owned())?;
    let hash = hash_pin(pin).map_err(|err| format!("cannot hash the PIN: {err:?}"))?;
    let path = dir.join(PIN_FILE);
    fs::create_dir_all(dir)
        .and_then(|()| write_atomic(&path, hash.as_bytes()))
        .map_err(|err| format!("cannot write {}: {err}", path.display()))
}

/// Runs the apply command; kills it and fails when it outlives `timeout`.
fn run_apply(command: &Path, timeout: Duration) -> Result<(), SettingsError> {
    let failed = SettingsError::ApplyFailed;
    let mut child = Command::new(command)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| failed(err.to_string()))?;
    let mut stderr = child.stderr.take();
    // Read on a thread so a chatty child cannot fill the pipe while we poll.
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().map_err(|err| failed(err.to_string()))? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                // The reader is left behind: a grandchild may still hold the pipe open.
                return Err(failed(format!(
                    "timed out after {}s",
                    timeout.as_secs_f32()
                )));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let stderr = reader.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(failed(format!("{status}: {}", stderr.trim())))
    }
}

/// `KEY=value` lines, last key wins, never sourced; an empty value is unset.
fn parse_env(text: &str) -> SettingsView {
    let mut view = SettingsView::default();
    for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
        // No trim: the apply script only matches a key at the start of the line.
        if key == NAME_KEY {
            view.device_name = (!value.is_empty()).then(|| value.to_owned());
        }
    }
    view
}

fn check_pin(pin: &str) -> Result<(), SettingsError> {
    if (4..=8).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(SettingsError::InvalidPin)
    }
}

/// The rule of `deploy/rpi/apply-settings.sh`: `^[A-Za-z0-9 ._-]{1,50}$`.
fn check_device_name(name: &str) -> Result<(), SettingsError> {
    if (1..=50).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
    {
        Ok(())
    } else {
        Err(SettingsError::InvalidDeviceName)
    }
}

/// Sets `key` to `value` on the line of its last occurrence, drops earlier ones, and appends it
/// when absent. Every other line stays as it was.
fn replace_key(text: &str, key: &str, value: &str) -> String {
    let is_key = |line: &str| line.split_once('=').is_some_and(|(k, _)| k == key);
    let last = text
        .lines()
        .enumerate()
        .filter(|(_, line)| is_key(line))
        .map(|(index, _)| index)
        .last();
    let mut out = String::new();
    for (index, line) in text.lines().enumerate() {
        if Some(index) == last {
            let _ = writeln!(out, "{key}={value}");
        } else if !is_key(line) {
            let _ = writeln!(out, "{line}");
        }
    }
    if last.is_none() {
        let _ = writeln!(out, "{key}={value}");
    }
    out
}

fn hash_pin(pin: &str) -> Result<String, SettingsError> {
    hasher()
        .hash_password(pin.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|err| SettingsError::Hash(err.to_string()))
}

fn pin_matches(pin: &str, stored: &str) -> Result<bool, SettingsError> {
    let hash = PasswordHash::new(stored).map_err(|err| SettingsError::Hash(err.to_string()))?;
    Ok(hasher().verify_password(pin.as_bytes(), &hash).is_ok())
}

/// Argon2id at 7 MiB, 5 passes (an OWASP-listed setting): a short burst on a 1 GB Pi.
fn hasher() -> Argon2<'static> {
    let params = Params::new(7 * 1024, 5, 1, None).unwrap_or_default();
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}
