//! The audio Output seam: master volume and mute, the list of Outputs, and which one plays.
//!
//! `PipeWire` keeps a volume per sink and `@DEFAULT_AUDIO_SINK@` follows the default sink, so
//! volume and mute need no Output id. Selecting an Output sets `WirePlumber`'s
//! `default.configured.audio.sink` by sink name, which `WirePlumber` saves across reboots.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tracing::warn;

use crate::adapters::sleep_or_shutdown;
use crate::model::{VolumeLevel, VolumeState};
use crate::source::BoxFuture;

/// How long a switch waits for `PipeWire` to make the chosen sink the default.
const SWITCH_WAIT: Duration = Duration::from_secs(3);
const SWITCH_POLL: Duration = Duration::from_millis(50);
/// How long one `PipeWire` program may run before it is killed and reported.
const RUN_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_SINK: &str = "@DEFAULT_AUDIO_SINK@";
/// How long the watcher waits before starting `pw-metadata -m` again after it exits.
const WATCH_RESTART_DELAY: Duration = Duration::from_secs(1);

/// Names of the schemas below that the `OpenAPI` document must list every field of.
pub const VIEW_SCHEMAS: [&str; 2] = ["AudioView", "OutputView"];

/// What an Output is plugged into. Declared in list order.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum OutputKind {
    Jack,
    Hdmi,
    Usb,
    Dac,
    Other,
}

/// One place the sound can leave the appliance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OutputView {
    /// The `PipeWire` sink name; what `PUT /api/settings/audio` takes.
    pub id: String,
    pub label: String,
    pub kind: OutputKind,
    /// `false` when the device is known but nothing is plugged in; it cannot be selected.
    pub connected: bool,
    /// The Output that is playing now.
    pub active: bool,
}

/// Payload of `GET` and `PUT /api/settings/audio`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AudioView {
    pub outputs: Vec<OutputView>,
}

/// Why a switch did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectError {
    /// No Output has that id.
    NotFound,
    /// The Output is known but not connected.
    Unavailable,
    /// `PipeWire` could not be asked or did not switch; the text says why.
    Failed(String),
}

/// Single-owner Output seam (`PipeWire` on Linux, in-memory mock on macOS).
pub trait AudioOutput: Send + Sync + std::fmt::Debug {
    /// Reads the master volume and mute state of the active Output.
    fn get_volume(&self) -> BoxFuture<'_, Result<VolumeState, String>>;

    /// Sets master volume level (`0..=100`) of the active Output.
    fn set_volume(&self, level: VolumeLevel) -> BoxFuture<'_, Result<VolumeState, String>>;

    /// Sets mute state of the active Output explicitly.
    fn set_mute(&self, muted: bool) -> BoxFuture<'_, Result<VolumeState, String>>;

    /// Lists the Outputs, connected ones and known disconnected ones.
    fn list_outputs(&self) -> BoxFuture<'_, Result<Vec<OutputView>, String>>;

    /// Makes the connected Output `id` the active one. When this returns `Ok`, the volume
    /// methods already act on the new Output.
    fn select_output<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), SelectError>>;

    /// Starts watching for the active Output changing without [`Self::select_output`] (HDMI
    /// unplugged, the sound server falling back). Each `()` means "read the volume again". The
    /// watcher stops when `shutdown` is set or dropped. Call once; call it inside a Tokio runtime.
    fn outside_changes(&self, shutdown: watch::Receiver<bool>) -> mpsc::UnboundedReceiver<()>;
}

/// In-memory Outputs used in macOS mock mode and unit tests: Jack and HDMI, each with its own
/// remembered volume.
#[derive(Debug, Clone)]
pub struct MockOutput {
    state: Arc<Mutex<MockState>>,
    changes: mpsc::UnboundedSender<()>,
    changes_rx: Arc<Mutex<Option<mpsc::UnboundedReceiver<()>>>>,
}

#[derive(Debug)]
struct MockState {
    hdmi_active: bool,
    jack: VolumeState,
    hdmi: VolumeState,
}

impl MockState {
    const fn active(&mut self) -> &mut VolumeState {
        if self.hdmi_active {
            &mut self.hdmi
        } else {
            &mut self.jack
        }
    }
}

const MOCK_JACK: &str = "mock-jack";
const MOCK_HDMI: &str = "mock-hdmi";

impl Default for MockOutput {
    fn default() -> Self {
        Self::new(VolumeState::default())
    }
}

impl MockOutput {
    /// Creates mock Outputs with Jack active at `initial`; HDMI starts at a different level.
    #[must_use]
    pub fn new(initial: VolumeState) -> Self {
        let (changes, changes_rx) = mpsc::unbounded_channel();
        Self {
            changes,
            changes_rx: Arc::new(Mutex::new(Some(changes_rx))),
            state: Arc::new(Mutex::new(MockState {
                hdmi_active: false,
                jack: initial,
                hdmi: VolumeState {
                    level: VolumeLevel::clamped(40),
                    muted: false,
                },
            })),
        }
    }

    /// Plays the part of the sound server moving to Jack or HDMI on its own, and notifies the
    /// watcher.
    pub fn change_outside(&self, hdmi: bool) {
        let _ = self.with_state(|state| state.hdmi_active = hdmi);
        let _ = self.changes.send(());
    }

    fn with_state<T>(&self, call: impl FnOnce(&mut MockState) -> T) -> Result<T, String> {
        let mut guard = self
            .state
            .lock()
            .map_err(|err| format!("mock volume lock poisoned: {err}"))?;
        Ok(call(&mut guard))
    }
}

impl AudioOutput for MockOutput {
    fn get_volume(&self) -> BoxFuture<'_, Result<VolumeState, String>> {
        Box::pin(async move { self.with_state(|state| *state.active()) })
    }

    fn set_volume(&self, level: VolumeLevel) -> BoxFuture<'_, Result<VolumeState, String>> {
        Box::pin(async move {
            self.with_state(|state| {
                let volume = state.active();
                volume.level = level;
                if level.get() > 0 {
                    volume.muted = false;
                }
                *volume
            })
        })
    }

    fn set_mute(&self, muted: bool) -> BoxFuture<'_, Result<VolumeState, String>> {
        Box::pin(async move {
            self.with_state(|state| {
                let volume = state.active();
                volume.muted = muted;
                *volume
            })
        })
    }

    fn list_outputs(&self) -> BoxFuture<'_, Result<Vec<OutputView>, String>> {
        Box::pin(async move {
            self.with_state(|state| {
                let output = |id: &str, label: &str, kind, active| OutputView {
                    id: id.to_owned(),
                    label: label.to_owned(),
                    kind,
                    connected: true,
                    active,
                };
                vec![
                    output(MOCK_JACK, "Jack", OutputKind::Jack, !state.hdmi_active),
                    output(MOCK_HDMI, "HDMI", OutputKind::Hdmi, state.hdmi_active),
                ]
            })
        })
    }

    fn select_output<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), SelectError>> {
        Box::pin(async move {
            let hdmi = match id {
                MOCK_JACK => false,
                MOCK_HDMI => true,
                _ => return Err(SelectError::NotFound),
            };
            self.with_state(|state| state.hdmi_active = hdmi)
                .map_err(SelectError::Failed)
        })
    }

    fn outside_changes(&self, _shutdown: watch::Receiver<bool>) -> mpsc::UnboundedReceiver<()> {
        self.changes_rx
            .lock()
            .ok()
            .and_then(|mut rx| rx.take())
            .unwrap_or_else(|| mpsc::unbounded_channel().1)
    }
}

/// `PipeWire` / `WirePlumber` Outputs: `wpctl` for volume, `pw-dump` to list, `pw-metadata` to
/// select.
#[derive(Debug, Clone)]
pub struct PipeWireOutput {
    wpctl: String,
    pw_dump: String,
    pw_metadata: String,
    run_timeout: Duration,
    switch_wait: Duration,
}

impl Default for PipeWireOutput {
    fn default() -> Self {
        Self::with_programs("wpctl", "pw-dump", "pw-metadata")
    }
}

impl PipeWireOutput {
    /// Uses these programs instead of the ones on `PATH`; tests point them at stubs.
    #[must_use]
    pub fn with_programs(
        wpctl: impl Into<String>,
        pw_dump: impl Into<String>,
        pw_metadata: impl Into<String>,
    ) -> Self {
        Self {
            wpctl: wpctl.into(),
            pw_dump: pw_dump.into(),
            pw_metadata: pw_metadata.into(),
            run_timeout: RUN_TIMEOUT,
            switch_wait: SWITCH_WAIT,
        }
    }

    /// Bounds how long one program may run and how long a switch waits for the new default;
    /// tests make both short.
    #[must_use]
    pub const fn with_timeouts(mut self, run: Duration, switch_wait: Duration) -> Self {
        self.run_timeout = run;
        self.switch_wait = switch_wait;
        self
    }

    async fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let limit = self.run_timeout;
        // `kill_on_drop`: when the timeout drops the future, the child is killed.
        let output = tokio::time::timeout(
            limit,
            Command::new(program).args(args).kill_on_drop(true).output(),
        )
        .await
        .map_err(|_| format!("'{program}' did not finish within {}s", limit.as_secs_f32()))?
        .map_err(|err| format!("failed to execute '{program}': {err}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "'{program}' exited with {}: {}",
                output.status,
                stderr.trim()
            ));
        }

        String::from_utf8(output.stdout)
            .map_err(|err| format!("'{program}' emitted non-UTF-8 output: {err}"))
    }

    async fn run_wpctl(&self, args: &[&str]) -> Result<String, String> {
        self.run(&self.wpctl, args).await
    }

    async fn read_current(&self) -> Result<VolumeState, String> {
        let stdout = self.run_wpctl(&["get-volume", DEFAULT_SINK]).await?;
        parse_wpctl_volume(&stdout)
            .ok_or_else(|| format!("unexpected wpctl get-volume output: '{}'", stdout.trim()))
    }

    async fn list(&self) -> Result<Vec<OutputView>, String> {
        classify(&self.run(&self.pw_dump, &[]).await?)
    }

    /// Polls until `id` is the active Output, or `switch_wait` passes. The error carries the
    /// last `pw-dump` failure, if any, so a broken listing is not reported as a slow switch.
    async fn wait_until_active(&self, id: &str) -> Result<(), String> {
        let mut last_error: Option<String> = None;
        let polling = async {
            loop {
                match self.list().await {
                    Ok(outputs) if outputs.iter().any(|o| o.active && o.id == id) => return,
                    Ok(_) => last_error = None,
                    Err(err) => last_error = Some(err),
                }
                tokio::time::sleep(SWITCH_POLL).await;
            }
        };
        if tokio::time::timeout(self.switch_wait, polling)
            .await
            .is_ok()
        {
            return Ok(());
        }
        let saved = format!(
            "'{id}' was saved as the Output but PipeWire did not switch to it in time; it may still switch"
        );
        Err(match last_error {
            Some(cause) => format!("{saved} (last check failed: {cause})"),
            None => saved,
        })
    }
}

impl AudioOutput for PipeWireOutput {
    fn get_volume(&self) -> BoxFuture<'_, Result<VolumeState, String>> {
        Box::pin(async move { self.read_current().await })
    }

    fn set_volume(&self, level: VolumeLevel) -> BoxFuture<'_, Result<VolumeState, String>> {
        Box::pin(async move {
            let scalar = format_wpctl_scalar(level);
            self.run_wpctl(&["set-volume", "-l", "1.0", DEFAULT_SINK, &scalar])
                .await?;
            if level.get() > 0 {
                self.run_wpctl(&["set-mute", DEFAULT_SINK, "0"]).await?;
            }
            self.read_current().await
        })
    }

    fn set_mute(&self, muted: bool) -> BoxFuture<'_, Result<VolumeState, String>> {
        Box::pin(async move {
            let flag = if muted { "1" } else { "0" };
            self.run_wpctl(&["set-mute", DEFAULT_SINK, flag]).await?;
            self.read_current().await
        })
    }

    fn list_outputs(&self) -> BoxFuture<'_, Result<Vec<OutputView>, String>> {
        Box::pin(async move { self.list().await })
    }

    fn select_output<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), SelectError>> {
        Box::pin(async move {
            let outputs = self.list().await.map_err(SelectError::Failed)?;
            match outputs.iter().find(|o| o.id == id) {
                None => return Err(SelectError::NotFound),
                Some(o) if !o.connected => return Err(SelectError::Unavailable),
                Some(_) => {}
            }
            let name = serde_json::json!({ "name": id }).to_string();
            self.run(
                &self.pw_metadata,
                &[
                    "-n",
                    "default",
                    "0",
                    "default.configured.audio.sink",
                    &name,
                    "Spa:String:JSON",
                ],
            )
            .await
            .map_err(SelectError::Failed)?;
            // WirePlumber moves `@DEFAULT_AUDIO_SINK@` a moment later; a volume read before
            // that would still be the previous Output's.
            self.wait_until_active(id)
                .await
                .map_err(SelectError::Failed)
        })
    }

    fn outside_changes(&self, shutdown: watch::Receiver<bool>) -> mpsc::UnboundedReceiver<()> {
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(watch_default_sink(self.pw_metadata.clone(), tx, shutdown));
        rx
    }
}

/// Runs `pw-metadata -m -n default` and sends `()` whenever the actual default sink changes,
/// restarting the program if it exits, until `shutdown` is set or `changes` is closed.
async fn watch_default_sink(
    program: String,
    changes: mpsc::UnboundedSender<()>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut last: Option<String> = None;
    loop {
        let child = Command::new(&program)
            .args(["-m", "-n", "default"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn();
        match child {
            Ok(mut child) => {
                if let Some(stdout) = child.stdout.take() {
                    let mut lines = BufReader::new(stdout).lines();
                    loop {
                        let line = tokio::select! {
                            line = lines.next_line() => line,
                            _ = shutdown.changed() => return,
                        };
                        let Ok(Some(line)) = line else { break };
                        let Some(sink) = parse_default_sink(&line) else {
                            continue;
                        };
                        if last.as_deref() != Some(&sink) {
                            last = Some(sink);
                            if changes.send(()).is_err() {
                                return;
                            }
                        }
                    }
                }
                warn!(program, "pw-metadata watcher exited; restarting");
            }
            Err(err) => warn!(program, error = %err, "failed to start pw-metadata watcher"),
        }
        if !sleep_or_shutdown(WATCH_RESTART_DELAY, &mut shutdown).await {
            return;
        }
    }
}

/// The sink name in a `pw-metadata -m` line that updates `default.audio.sink` (the actual
/// default, not `default.configured.audio.sink`); `None` for any other line, including a
/// deletion (`value:''`).
fn parse_default_sink(line: &str) -> Option<String> {
    let rest = line
        .strip_prefix("update:")?
        .split_once(" key:'default.audio.sink' value:'")?
        .1;
    let json = rest.split_once("' type:").map_or(rest, |(json, _)| json);
    serde_json::from_str::<Value>(json)
        .ok()?
        .get("name")?
        .as_str()
        .map(str::to_owned)
}

/// The parts of a `pw-dump` object that Output listing reads; everything else is ignored.
#[derive(Debug, Deserialize)]
struct DumpObject {
    #[serde(rename = "type")]
    kind: String,
    /// Metadata objects name themselves here (`metadata.name`).
    props: Option<Props>,
    info: Option<DumpInfo>,
    #[serde(default)]
    metadata: Vec<MetadataEntry>,
}

#[derive(Debug, Deserialize)]
struct DumpInfo {
    props: Option<Props>,
    params: Option<DumpParams>,
}

#[derive(Debug, Deserialize)]
struct DumpParams {
    #[serde(default, rename = "EnumProfile")]
    enum_profile: Vec<Profile>,
}

#[derive(Debug, Deserialize)]
struct Profile {
    name: String,
    description: Option<String>,
    available: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MetadataEntry {
    key: String,
    value: Value,
}

#[derive(Debug, Default, Deserialize)]
struct Props(HashMap<String, Value>);

impl Props {
    fn text(&self, key: &str) -> Option<&str> {
        self.0.get(key)?.as_str()
    }
}

fn text<'a>(props: Option<&'a Props>, key: &str) -> Option<&'a str> {
    props?.text(key)
}

/// The kind of an Output from its sink name, ALSA card name and bus. The one place that knows
/// which hardware is which; a new DAC is a new row.
fn kind_of(name: &str, card: &str, bus: &str) -> OutputKind {
    let (name, card) = (name.to_lowercase(), card.to_lowercase());
    let has = |needle: &str| name.contains(needle) || card.contains(needle);
    if card.contains("bcm2835 headphones") {
        OutputKind::Jack
    } else if has("vc4-hdmi") || has("hdmi") {
        OutputKind::Hdmi
    } else if bus == "usb" || name.starts_with("alsa_output.usb-") {
        OutputKind::Usb
    } else if has("hifiberry") || has("dac") {
        OutputKind::Dac
    } else {
        OutputKind::Other
    }
}

/// What the list shows: the kind's own name for the built-in Outputs, `described` otherwise.
fn label_of(kind: OutputKind, described: String) -> String {
    match kind {
        OutputKind::Jack => "Jack".to_owned(),
        OutputKind::Hdmi => "HDMI".to_owned(),
        _ => described,
    }
}

/// Lists the Outputs in a `pw-dump` document, sorted by kind, then id.
///
/// Every ALSA sink is listed as connected. An ALSA output profile whose device reports
/// `available: no` and has no sink (unplugged HDMI) is listed as not connected. `active` is the
/// sink in `default.audio.sink`, or in `default.configured.audio.sink` when the actual default is
/// absent.
///
/// # Errors
/// A text message when `dump` is not a `pw-dump` document.
pub fn classify(dump: &str) -> Result<Vec<OutputView>, String> {
    const ALSA: Option<&str> = Some("alsa");
    let objects: Vec<DumpObject> =
        serde_json::from_str(dump).map_err(|err| format!("unexpected pw-dump output: {err}"))?;
    let default = |key: &str| {
        objects
            .iter()
            .filter(|o| o.kind == "PipeWire:Interface:Metadata")
            .filter(|o| text(o.props.as_ref(), "metadata.name") == Some("default"))
            .flat_map(|o| &o.metadata)
            .find(|entry| entry.key == key)
            .and_then(|entry| entry.value.get("name")?.as_str())
    };
    let active = default("default.audio.sink").or_else(|| default("default.configured.audio.sink"));
    let infos = |kind: &'static str| {
        objects
            .iter()
            .filter(move |o| o.kind == kind)
            .filter_map(|o| o.info.as_ref())
            .filter(|info| text(info.props.as_ref(), "device.api") == ALSA)
    };

    let mut outputs: Vec<OutputView> = infos("PipeWire:Interface:Node")
        .filter(|info| text(info.props.as_ref(), "media.class") == Some("Audio/Sink"))
        .filter_map(|info| {
            let props = info.props.as_ref();
            let id = text(props, "node.name")?;
            let kind = kind_of(
                id,
                text(props, "alsa.card_name").unwrap_or_default(),
                text(props, "device.bus").unwrap_or_default(),
            );
            let described = text(props, "node.description").unwrap_or(id).to_owned();
            Some(OutputView {
                id: id.to_owned(),
                label: label_of(kind, described),
                kind,
                connected: true,
                active: active == Some(id),
            })
        })
        .collect();

    for info in infos("PipeWire:Interface:Device") {
        let props = info.props.as_ref();
        let Some(card) = text(props, "device.name").and_then(|n| n.strip_prefix("alsa_card."))
        else {
            continue;
        };
        for profile in info.params.iter().flat_map(|p| &p.enum_profile) {
            let Some(suffix) = profile.name.strip_prefix("output:") else {
                continue;
            };
            let id = format!("alsa_output.{card}.{suffix}");
            if profile.available.as_deref() != Some("no") || outputs.iter().any(|o| o.id == id) {
                continue;
            }
            let kind = kind_of(
                &id,
                text(props, "alsa.card_name").unwrap_or_default(),
                text(props, "device.bus").unwrap_or_default(),
            );
            let described = format!(
                "{} {}",
                text(props, "device.description").unwrap_or(card),
                profile
                    .description
                    .as_deref()
                    .map_or(suffix, |d| d.trim_end_matches(" Output"))
            );
            outputs.push(OutputView {
                id,
                label: label_of(kind, described),
                kind,
                connected: false,
                active: false,
            });
        }
    }

    outputs.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));
    Ok(outputs)
}

/// Formats a validated [`VolumeLevel`] (`0..=100`) as a `wpctl` scalar string (`0.00`..`1.00`).
#[must_use]
pub fn format_wpctl_scalar(level: VolumeLevel) -> String {
    let raw = level.get();
    format!("{}.{:02}", raw / 100, raw % 100)
}

/// Parses `wpctl get-volume @DEFAULT_AUDIO_SINK@` output (e.g. `Volume: 0.55` or `Volume: 0.55 [MUTED]`).
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Scalar is validated finite and clamped to [0.0, 1.0] before multiplying by 100"
)]
pub fn parse_wpctl_volume(output: &str) -> Option<VolumeState> {
    let trimmed = output.trim();
    let rest = trimmed.strip_prefix("Volume:")?.trim();
    let mut parts = rest.split_whitespace();
    let scalar: f64 = parts.next()?.parse().ok()?;
    if !scalar.is_finite() {
        return None;
    }
    let muted = rest.contains("[MUTED]");
    let clamped = scalar.clamp(0.0, 1.0);
    let level = VolumeLevel::clamped((clamped * 100.0).round() as u8);
    Some(VolumeState { level, muted })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const JACK: &str = "alsa_output.platform-3f00b840.mailbox.stereo-fallback";
    pub const HDMI: &str = "alsa_output.platform-3f902000.hdmi.hdmi-stereo";
    pub const JACK_AND_HDMI: &str = include_str!("../tests/fixtures/pw-dump-jack-hdmi.json");
    const HDMI_UNPLUGGED: &str = include_str!("../tests/fixtures/pw-dump-hdmi-unplugged.json");

    fn output(
        id: &str,
        label: &str,
        kind: OutputKind,
        connected: bool,
        active: bool,
    ) -> OutputView {
        OutputView {
            id: id.to_owned(),
            label: label.to_owned(),
            kind,
            connected,
            active,
        }
    }

    #[test]
    fn classifies_jack_and_hdmi_with_the_jack_active() {
        assert_eq!(
            classify(JACK_AND_HDMI).unwrap(),
            [
                output(JACK, "Jack", OutputKind::Jack, true, true),
                output(HDMI, "HDMI", OutputKind::Hdmi, true, false),
            ]
        );
    }

    #[test]
    fn lists_unplugged_hdmi_as_not_connected_and_never_active() {
        assert_eq!(
            classify(HDMI_UNPLUGGED).unwrap(),
            [
                output(JACK, "Jack", OutputKind::Jack, true, true),
                output(HDMI, "HDMI", OutputKind::Hdmi, false, false),
            ]
        );
    }

    #[test]
    fn active_follows_the_actual_default_and_falls_back_to_the_configured_one() {
        let mut dump: Value = serde_json::from_str(JACK_AND_HDMI).unwrap();
        let entries = dump
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter(|o| o["props"]["metadata.name"] == "default")
            .flat_map(|o| o["metadata"].as_array_mut().unwrap());
        for entry in entries {
            if entry["key"] == "default.audio.sink" {
                entry["value"] = serde_json::json!({ "name": HDMI });
            }
        }
        let actual = classify(&dump.to_string()).unwrap();
        assert_eq!(actual.iter().find(|o| o.active).unwrap().id, HDMI);

        let not_running = JACK_AND_HDMI.replace("default.audio.sink", "default.audio.other");
        let configured = classify(&not_running).unwrap();
        assert_eq!(configured.iter().find(|o| o.active).unwrap().id, JACK);
    }

    #[test]
    fn rejects_output_that_is_not_a_pw_dump_document() {
        assert!(classify("not json").is_err());
        assert!(classify("{}").is_err());
    }

    #[test]
    fn kinds_come_from_card_name_bus_and_sink_name() {
        let kind = |name, card, bus| kind_of(name, card, bus);
        assert_eq!(
            kind("alsa_output.x", "bcm2835 Headphones", ""),
            OutputKind::Jack
        );
        assert_eq!(
            kind("alsa_output.x.hdmi-stereo", "vc4-hdmi", ""),
            OutputKind::Hdmi
        );
        assert_eq!(
            kind("alsa_output.usb-Dragonfly.analog-stereo", "", "usb"),
            OutputKind::Usb
        );
        assert_eq!(
            kind("alsa_output.usb-Dac.analog-stereo", "USB DAC", "usb"),
            OutputKind::Usb
        );
        assert_eq!(
            kind(
                "alsa_output.platform-soc_sound.stereo-fallback",
                "snd_rpi_hifiberry_dacplus",
                ""
            ),
            OutputKind::Dac
        );
        assert_eq!(
            kind(
                "alsa_output.pci-0000_00_1f.3.analog-stereo",
                "HDA Intel PCH",
                ""
            ),
            OutputKind::Other
        );
    }

    #[tokio::test]
    async fn mock_outputs_remember_their_own_volume() {
        let mock = MockOutput::default();
        mock.set_volume(VolumeLevel::clamped(30)).await.unwrap();
        mock.select_output(MOCK_HDMI).await.unwrap();
        let hdmi = mock.get_volume().await.unwrap();
        assert_ne!(hdmi.level, VolumeLevel::clamped(30));
        mock.set_volume(VolumeLevel::clamped(90)).await.unwrap();
        mock.select_output(MOCK_JACK).await.unwrap();
        assert_eq!(
            mock.get_volume().await.unwrap().level,
            VolumeLevel::clamped(30)
        );
        mock.select_output(MOCK_HDMI).await.unwrap();
        assert_eq!(
            mock.get_volume().await.unwrap().level,
            VolumeLevel::clamped(90)
        );
        assert_eq!(mock.select_output("nope").await, Err(SelectError::NotFound));
        let listed = mock.list_outputs().await.unwrap();
        assert_eq!(listed.iter().find(|o| o.active).unwrap().id, MOCK_HDMI);
    }

    #[test]
    fn parses_only_default_audio_sink_updates() {
        let sink = parse_default_sink;
        assert_eq!(
            sink(&format!(
                "update: id:0 key:'default.audio.sink' value:'{{\"name\":\"{JACK}\"}}' type:'Spa:String:JSON'"
            )),
            Some(JACK.to_owned())
        );
        for line in [
            format!("update: id:0 key:'default.configured.audio.sink' value:'{{\"name\":\"{HDMI}\"}}' type:'Spa:String:JSON'"),
            "update: id:0 key:'default.audio.source' value:'{\"name\":\"mic\"}' type:'Spa:String:JSON'".to_owned(),
            "Found \"default\" metadata 40".to_owned(),
            "update: id:0 key:'default.audio.sink' value:'' type:''".to_owned(),
            "remove: id:0 key:'default.audio.sink'".to_owned(),
            "update: id:0 key:'default.audio.sink' value:'not json' type:'x'".to_owned(),
            String::new(),
        ] {
            assert_eq!(sink(&line), None, "{line}");
        }
    }

    #[tokio::test]
    async fn watcher_reports_changed_sinks_only_and_restarts_the_program() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("cantina-test-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pw-metadata");
        // Every run prints the same sink twice, then a sink named after the run count, then exits.
        let script = "#!/bin/sh\nd=$(dirname \"$0\")\nn=$(cat \"$d/n\" 2>/dev/null || echo 0)\nn=$((n+1))\necho $n > \"$d/n\"\nl() { echo \"update: id:0 key:'default.audio.sink' value:'{\\\"name\\\":\\\"$1\\\"}' type:'Spa:String:JSON'\"; }\nl same\nl same\nl run$n\n";
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = PipeWireOutput::with_programs("", "", path.display().to_string());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut rx = output.outside_changes(shutdown_rx);

        // Run 1: same, run1. Run 2 (after the restart): run2 only, `same` is not new.
        for _ in 0..3 {
            tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap();
        }
        assert!(std::fs::read_to_string(dir.join("n")).unwrap().trim() >= "2");
        let _ = shutdown_tx.send(true);
    }

    /// A directory with stub `pw-dump` and `pw-metadata` programs.
    ///
    /// `pw-dump` prints `dump.json`, and `pw-metadata` records its arguments in `calls` and, like `WirePlumber`,
    /// then switches the dump to `after.json`.
    pub fn stub_pipewire(before: &str, after: &str) -> (PipeWireOutput, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cantina-test-pipewire-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("dump.json"), before).unwrap();
        std::fs::write(dir.join("after.json"), after).unwrap();
        let program = |name: &str, script: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\nd=$(dirname \"$0\")\n{script}")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path.display().to_string()
        };
        let output = PipeWireOutput::with_programs(
            "/nonexistent/wpctl",
            program("pw-dump", "cat \"$d/dump.json\"\n"),
            program(
                "pw-metadata",
                "[ \"$1\" = -m ] && exec sleep 60\nprintf '%s\\n' \"$*\" >> \"$d/calls\"\ncp \"$d/after.json\" \"$d/dump.json\"\n",
            ),
        );
        (output, dir)
    }

    fn with_active(dump: &str, sink: &str) -> String {
        let mut dump: Value = serde_json::from_str(dump).unwrap();
        for entry in dump
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter(|o| o["props"]["metadata.name"] == "default")
            .flat_map(|o| o["metadata"].as_array_mut().unwrap())
        {
            if entry["key"] == "default.audio.sink" {
                entry["value"] = serde_json::json!({ "name": sink });
            }
        }
        dump.to_string()
    }

    #[tokio::test]
    async fn pipewire_selects_by_sink_name_and_waits_for_the_default_to_move() {
        let (output, dir) = stub_pipewire(JACK_AND_HDMI, &with_active(JACK_AND_HDMI, HDMI));
        output.select_output(HDMI).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("calls")).unwrap(),
            format!(
                "-n default 0 default.configured.audio.sink {{\"name\":\"{HDMI}\"}} Spa:String:JSON\n"
            )
        );
        let listed = output.list_outputs().await.unwrap();
        assert_eq!(listed.iter().find(|o| o.active).unwrap().id, HDMI);
    }

    #[tokio::test]
    async fn pipewire_refuses_unknown_and_disconnected_outputs_without_switching() {
        let (output, dir) = stub_pipewire(HDMI_UNPLUGGED, HDMI_UNPLUGGED);
        assert_eq!(
            output.select_output("nope").await,
            Err(SelectError::NotFound)
        );
        assert_eq!(
            output.select_output(HDMI).await,
            Err(SelectError::Unavailable)
        );
        assert!(!dir.join("calls").exists());
    }

    #[tokio::test]
    async fn a_switch_that_never_completes_says_the_output_was_saved() {
        let (output, _dir) = stub_pipewire(JACK_AND_HDMI, JACK_AND_HDMI);
        let output = output.with_timeouts(Duration::from_secs(5), Duration::from_millis(200));
        let Err(SelectError::Failed(text)) = output.select_output(HDMI).await else {
            panic!("expected a failed switch");
        };
        assert!(text.contains("saved"), "{text}");
        assert!(text.contains("may still switch"), "{text}");
        assert!(!text.contains("last check failed"), "{text}");
    }

    #[tokio::test]
    async fn a_failing_pw_dump_during_a_switch_is_named_in_the_error() {
        let (output, dir) = stub_pipewire(JACK_AND_HDMI, JACK_AND_HDMI);
        // After the metadata write, `pw-dump` starts failing.
        std::fs::write(
            dir.join("pw-metadata"),
            "#!/bin/sh\nd=$(dirname \"$0\")\nprintf '#!/bin/sh\\necho core is down >&2\\nexit 3\\n' > \"$d/pw-dump\"\n",
        )
        .unwrap();
        let output = output.with_timeouts(Duration::from_secs(5), Duration::from_millis(300));
        let Err(SelectError::Failed(text)) = output.select_output(HDMI).await else {
            panic!("expected a failed switch");
        };
        assert!(text.contains("last check failed"), "{text}");
        assert!(text.contains("pw-dump"), "{text}");
        assert!(text.contains("core is down"), "{text}");
    }

    #[tokio::test]
    async fn a_program_that_hangs_is_killed_and_named() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("cantina-test-hang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pw-dump");
        std::fs::write(&path, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let program = path.display().to_string();
        let output = PipeWireOutput::with_programs("", &program, "")
            .with_timeouts(Duration::from_millis(200), Duration::from_secs(3));
        let started = std::time::Instant::now();
        let err = output.list_outputs().await.unwrap_err();
        assert!(
            err.contains(&program) && err.contains("did not finish"),
            "{err}"
        );
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn formats_wpctl_scalars_without_float_drift() {
        assert_eq!(format_wpctl_scalar(VolumeLevel::MIN), "0.00");
        assert_eq!(format_wpctl_scalar(VolumeLevel::clamped(7)), "0.07");
        assert_eq!(format_wpctl_scalar(VolumeLevel::clamped(65)), "0.65");
        assert_eq!(format_wpctl_scalar(VolumeLevel::MAX), "1.00");
        assert_eq!(format_wpctl_scalar(VolumeLevel::clamped(150)), "1.00");
    }

    #[test]
    fn parses_unmuted_wpctl_output() {
        assert_eq!(
            parse_wpctl_volume("Volume: 0.65\n"),
            Some(VolumeState {
                level: VolumeLevel::clamped(65),
                muted: false,
            })
        );
    }

    #[test]
    fn parses_muted_wpctl_output_and_clamps() {
        assert_eq!(
            parse_wpctl_volume("Volume: 1.25 [MUTED]"),
            Some(VolumeState {
                level: VolumeLevel::MAX,
                muted: true,
            })
        );
    }

    #[test]
    fn rejects_non_finite_wpctl_values() {
        assert_eq!(parse_wpctl_volume("Volume: NaN"), None);
        assert_eq!(parse_wpctl_volume("Volume: inf"), None);
        assert_eq!(parse_wpctl_volume("Volume: -inf [MUTED]"), None);
    }
}
