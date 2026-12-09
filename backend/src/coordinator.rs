use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tracing::{debug, info, warn};

use crate::artwork::ArtworkStore;
use crate::model::{
    PairedDeviceView, PlaybackState, PlayerState, SourceId, SourceStatus, TrackMetadata,
    TransportAction, VolumeLevel, VolumePatch, VolumeState,
};
use crate::output::{AudioOutput, OutputView, SelectError};
use crate::settings::write_atomic;
use crate::source::{SourceAdapter, SourceCommand, SourceEvent};

/// Error returned when a user operation cannot be fulfilled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    EmptyVolumePatch,
    NoActiveSource,
    SourceUnavailable(SourceId),
    /// The Source is disabled, so it cannot be selected.
    SourceDisabled(SourceId),
    /// The Source cannot be disabled, so its enabled state cannot change.
    CannotDisable(SourceId),
    /// The enabled state could not be saved; nothing changed.
    StorageFailed(String),
    UnsupportedCapability(&'static str),
    AdapterFailed(String),
    /// No Output has that id.
    OutputNotFound,
    /// The Output is known but not connected.
    OutputUnavailable,
    /// No paired phone has that id.
    DeviceNotFound,
    CoordinatorClosed,
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyVolumePatch => {
                f.write_str("volume patch must specify at least one of 'level' or 'muted'")
            }
            Self::NoActiveSource => f.write_str("no active audio source"),
            Self::SourceUnavailable(source) => write!(f, "source '{source}' is unavailable"),
            Self::SourceDisabled(source) => write!(f, "source '{source}' is disabled"),
            Self::CannotDisable(source) => write!(f, "source '{source}' cannot be disabled"),
            Self::StorageFailed(msg) => write!(f, "saving the enabled sources failed: {msg}"),
            Self::UnsupportedCapability(cap) => {
                write!(f, "active source does not support '{cap}'")
            }
            Self::AdapterFailed(msg) => write!(f, "adapter error: {msg}"),
            Self::OutputNotFound => f.write_str("no audio output has that id"),
            Self::OutputUnavailable => f.write_str("that audio output is not connected"),
            Self::DeviceNotFound => f.write_str("no paired phone has that id"),
            Self::CoordinatorClosed => f.write_str("coordinator task is not running"),
        }
    }
}

impl std::error::Error for CommandError {}

enum CoordinatorRequest {
    PatchVolume {
        patch: VolumePatch,
        reply: oneshot::Sender<Result<VolumeState, CommandError>>,
    },
    SelectSource {
        source: SourceId,
        reply: oneshot::Sender<Result<PlayerState, CommandError>>,
    },
    Transport {
        action: TransportAction,
        reply: oneshot::Sender<Result<SourceId, CommandError>>,
    },
    SelectOutput {
        id: String,
        reply: oneshot::Sender<Result<Vec<OutputView>, CommandError>>,
    },
    SetEnabled {
        source: SourceId,
        enabled: bool,
        reply: oneshot::Sender<Result<SourceStatus, CommandError>>,
    },
    OpenPairing {
        reply: oneshot::Sender<Result<SourceStatus, CommandError>>,
    },
}

/// How long a pairing window lets new phones find and pair with Cantina.
pub const PAIRING_WINDOW: Duration = Duration::from_secs(180);

/// Cheap-to-clone handle used by the HTTP/WS module and adapters to talk to the Coordinator.
#[derive(Debug, Clone)]
pub struct AppHandle {
    state_rx: watch::Receiver<PlayerState>,
    request_tx: mpsc::Sender<CoordinatorRequest>,
    event_tx: mpsc::Sender<SourceEvent>,
    artwork: ArtworkStore,
    /// Asked directly for its paired phones: `BlueZ` owns them, not the Coordinator.
    bluetooth: Option<Arc<dyn SourceAdapter>>,
}

impl AppHandle {
    /// Returns the latest canonical player state snapshot.
    #[must_use]
    pub fn snapshot(&self) -> PlayerState {
        self.state_rx.borrow().clone()
    }

    /// Subscribes to live player state updates for a WebSocket client.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<PlayerState> {
        self.state_rx.clone()
    }

    /// Returns a clone of the source-event sender for receiver adapters.
    #[must_use]
    pub fn event_sender(&self) -> mpsc::Sender<SourceEvent> {
        self.event_tx.clone()
    }

    /// Returns the shared artwork store.
    #[must_use]
    pub const fn artwork(&self) -> &ArtworkStore {
        &self.artwork
    }

    /// Applies a volume and/or mute patch (`level` first, then explicit `muted`) and returns
    /// the updated master [`VolumeState`].
    pub async fn patch_volume(&self, patch: VolumePatch) -> Result<VolumeState, CommandError> {
        if patch.is_empty() {
            return Err(CommandError::EmptyVolumePatch);
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.request_tx
            .send(CoordinatorRequest::PatchVolume {
                patch,
                reply: reply_tx,
            })
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?;

        reply_rx
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?
    }

    /// Selects an available source as active, drops/pauses the previous source, and returns
    /// the updated [`PlayerState`].
    pub async fn select_source(&self, source: SourceId) -> Result<PlayerState, CommandError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.request_tx
            .send(CoordinatorRequest::SelectSource {
                source,
                reply: reply_tx,
            })
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?;

        reply_rx
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?
    }

    /// Switches to the connected Output `id`, publishes that Output's own volume in the
    /// [`PlayerState`], and returns the Outputs as they are afterwards.
    pub async fn select_output(&self, id: String) -> Result<Vec<OutputView>, CommandError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.request_tx
            .send(CoordinatorRequest::SelectOutput {
                id,
                reply: reply_tx,
            })
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?;

        reply_rx
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?
    }

    /// Enables or disables a Source that can be disabled, saves the choice, and returns its
    /// status. Disabling the active Source clears it.
    pub async fn set_enabled(
        &self,
        source: SourceId,
        enabled: bool,
    ) -> Result<SourceStatus, CommandError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.request_tx
            .send(CoordinatorRequest::SetEnabled {
                source,
                enabled,
                reply: reply_tx,
            })
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?;

        reply_rx
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?
    }

    /// Opens a [`PAIRING_WINDOW`] on the enabled Bluetooth Source and returns its status.
    pub async fn open_pairing(&self) -> Result<SourceStatus, CommandError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.request_tx
            .send(CoordinatorRequest::OpenPairing { reply: reply_tx })
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?;

        reply_rx
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?
    }

    /// The phones paired with Bluetooth, by name. `BlueZ` keeps them while Bluetooth is off too.
    pub async fn paired_devices(&self) -> Result<Vec<PairedDeviceView>, CommandError> {
        let Some(bluetooth) = &self.bluetooth else {
            return Ok(Vec::new());
        };
        bluetooth
            .paired_devices()
            .await
            .map_err(CommandError::AdapterFailed)
    }

    /// Forgets the paired phone `id`, so it must pair again to connect; returns the phones left.
    pub async fn forget_device(&self, id: String) -> Result<Vec<PairedDeviceView>, CommandError> {
        let forgotten = match &self.bluetooth {
            Some(bluetooth) => bluetooth
                .forget_device(id)
                .await
                .map_err(CommandError::AdapterFailed)?,
            None => false,
        };
        if !forgotten {
            return Err(CommandError::DeviceNotFound);
        }
        self.paired_devices().await
    }

    /// Dispatches a transport action to the currently active source and returns the [`SourceId`]
    /// that accepted the action.
    pub async fn send_transport(&self, action: TransportAction) -> Result<SourceId, CommandError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.request_tx
            .send(CoordinatorRequest::Transport {
                action,
                reply: reply_tx,
            })
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?;

        reply_rx
            .await
            .map_err(|_| CommandError::CoordinatorClosed)?
    }
}

/// Reads the Sources a Settings user enabled: one id per line. A missing file means none.
fn read_enabled(path: &Path) -> Vec<SourceId> {
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .lines()
            .filter_map(|line| {
                SourceId::ALL
                    .into_iter()
                    .find(|id| id.as_str() == line.trim())
            })
            .collect(),
        Err(err) => {
            if err.kind() != io::ErrorKind::NotFound {
                warn!(path = %path.display(), error = %err, "cannot read enabled sources; all off");
            }
            Vec::new()
        }
    }
}

/// Spawns the single-owner Coordinator task using the provided event channel and shutdown signal.
/// `enabled_file` keeps which Sources a Settings user enabled across restarts.
#[must_use]
pub fn spawn_coordinator(
    adapters: BTreeMap<SourceId, Arc<dyn SourceAdapter>>,
    output: Arc<dyn AudioOutput>,
    artwork: ArtworkStore,
    initial_volume: VolumeState,
    enabled_file: PathBuf,
    event_channel: (mpsc::Sender<SourceEvent>, mpsc::Receiver<SourceEvent>),
    shutdown: watch::Receiver<bool>,
) -> AppHandle {
    let mut initial_state = PlayerState::initial(initial_volume);
    let saved = read_enabled(&enabled_file);
    for (id, adapter) in &adapters {
        if let Some(entry) = initial_state.sources.get_mut(id) {
            entry.can_disable = adapter.can_disable();
            entry.enabled = !entry.can_disable || saved.contains(id);
        }
    }
    let (state_tx, state_rx) = watch::channel(initial_state.clone());
    let (request_tx, request_rx) = mpsc::channel(64);
    let (event_tx, event_rx) = event_channel;

    let adapter_locks = adapters
        .keys()
        .copied()
        .map(|id| (id, Arc::new(Mutex::new(()))))
        .collect();

    let output_changes = output.outside_changes(shutdown.clone());
    let bluetooth = adapters.get(&SourceId::Bluetooth).cloned();
    let coordinator = Coordinator {
        state: initial_state,
        tracks: BTreeMap::new(),
        adapters,
        adapter_locks,
        handoff_gen: Arc::new(AtomicU64::new(0)),
        enabled_file,
        output,
        state_tx,
        state_rx: state_rx.clone(),
        request_rx,
        event_rx,
        output_changes,
        shutdown,
    };

    tokio::spawn(coordinator.run());

    AppHandle {
        state_rx,
        request_tx,
        event_tx,
        artwork,
        bluetooth,
    }
}

struct Coordinator {
    state: PlayerState,
    tracks: BTreeMap<SourceId, TrackMetadata>,
    adapters: BTreeMap<SourceId, Arc<dyn SourceAdapter>>,
    adapter_locks: BTreeMap<SourceId, Arc<Mutex<()>>>,
    handoff_gen: Arc<AtomicU64>,
    enabled_file: PathBuf,
    output: Arc<dyn AudioOutput>,
    state_tx: watch::Sender<PlayerState>,
    state_rx: watch::Receiver<PlayerState>,
    request_rx: mpsc::Receiver<CoordinatorRequest>,
    event_rx: mpsc::Receiver<SourceEvent>,
    output_changes: mpsc::UnboundedReceiver<()>,
    shutdown: watch::Receiver<bool>,
}

impl Coordinator {
    async fn run(mut self) {
        // The adapters learn their desired state from here, not from the file.
        for (&source, status) in &self.state.sources {
            if status.can_disable {
                self.dispatch(source, SourceCommand::SetEnabled(status.enabled));
            }
        }
        loop {
            if *self.shutdown.borrow() {
                break;
            }
            tokio::select! {
                changed = self.shutdown.changed() => {
                    if changed.is_err() || *self.shutdown.borrow() {
                        break;
                    }
                }
                Some(event) = self.event_rx.recv() => {
                    self.handle_event(event).await;
                }
                Some(request) = self.request_rx.recv() => {
                    self.handle_request(request).await;
                }
                Some(()) = self.output_changes.recv() => {
                    self.refresh_volume().await;
                }
                else => break,
            }
        }
    }

    fn publish(&self) {
        let _ = self.state_tx.send(self.state.clone());
    }

    fn bump_handoff_generation(&self) -> u64 {
        self.handoff_gen.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn dispatch_pause_or_drop(&self, source: SourceId, expected_gen: u64) {
        let Some(adapter) = self.adapters.get(&source).cloned() else {
            return;
        };
        let Some(lock) = self.adapter_locks.get(&source).cloned() else {
            return;
        };
        let handoff_gen = Arc::clone(&self.handoff_gen);
        let state_rx = self.state_rx.clone();

        tokio::spawn(async move {
            let _guard = lock.lock().await;
            // Skip stale handoff drops if another switch occurred or this source resumed.
            if handoff_gen.load(Ordering::Acquire) != expected_gen
                || state_rx.borrow().active_source == Some(source)
            {
                return;
            }
            if let Err(err) = adapter.send_command(SourceCommand::PauseOrDrop).await {
                warn!(%source, error = %err, "failed to pause/drop previous source on handoff");
            }
        });
    }

    /// Sends `command` to `source` without blocking the loop; a failure is only logged.
    fn dispatch(&self, source: SourceId, command: SourceCommand) {
        let Some(adapter) = self.adapters.get(&source).cloned() else {
            return;
        };
        let Some(lock) = self.adapter_locks.get(&source).cloned() else {
            return;
        };
        tokio::spawn(async move {
            let _guard = lock.lock().await;
            if let Err(err) = adapter.send_command(command).await {
                warn!(%source, ?command, error = %err, "source command failed");
            }
        });
    }

    /// Moves `source`'s own volume slider; senders may ignore it.
    fn dispatch_set_volume(&self, source: SourceId, level: VolumeLevel) {
        self.dispatch(source, SourceCommand::SetVolume(level));
    }

    /// Forgets `source`'s playback and track; if it was active, nothing is active afterwards.
    fn stop_source(&mut self, source: SourceId) {
        if let Some(entry) = self.state.sources.get_mut(&source) {
            entry.state = PlaybackState::Stopped;
        }
        self.tracks.remove(&source);
        if self.state.active_source == Some(source) {
            self.bump_handoff_generation();
            self.state.active_source = None;
            self.state.playback = PlaybackState::Stopped;
            self.state.track = None;
        }
    }

    async fn handle_event(&mut self, event: SourceEvent) {
        let source = event.source();
        let enabled = self.state.sources.get(&source).is_some_and(|s| s.enabled);
        // A disabled Source still reports whether it can be reached, but nothing else counts.
        if !enabled && !matches!(event, SourceEvent::AvailabilityChanged { .. }) {
            debug!(%source, "ignoring event from disabled source");
            return;
        }
        match event {
            SourceEvent::AvailabilityChanged {
                source,
                available,
                capabilities,
            } => {
                if let Some(entry) = self.state.sources.get_mut(&source) {
                    entry.available = available;
                    entry.capabilities = capabilities;
                }
                if !available {
                    self.stop_source(source);
                }
                self.publish();
            }
            SourceEvent::PlaybackChanged { source, state } => {
                if let Some(entry) = self.state.sources.get_mut(&source) {
                    entry.state = state;
                }

                if state == PlaybackState::Playing {
                    let previous = self.state.active_source;
                    if previous != Some(source) {
                        info!(from = ?previous, to = %source, "automatic source handoff");
                        let generation = self.bump_handoff_generation();
                        self.state.active_source = Some(source);
                        self.state.track = self.tracks.get(&source).cloned();
                        if let Some(prev) = previous {
                            if let Some(prev_entry) = self.state.sources.get_mut(&prev) {
                                prev_entry.state = PlaybackState::Paused;
                            }
                            self.state.playback = PlaybackState::Playing;
                            self.publish();
                            self.dispatch_pause_or_drop(prev, generation);
                            return;
                        }
                    }
                    self.state.playback = PlaybackState::Playing;
                } else if self.state.active_source == Some(source) {
                    self.state.playback = state;
                    if state == PlaybackState::Stopped {
                        self.tracks.remove(&source);
                        self.state.track = None;
                    }
                }

                self.publish();
            }
            SourceEvent::MetadataChanged { source, track } => {
                match track {
                    Some(meta) => {
                        self.tracks.insert(source, meta);
                    }
                    None => {
                        self.tracks.remove(&source);
                    }
                }
                if self.state.active_source == Some(source) {
                    self.state.track = self.tracks.get(&source).cloned();
                }
                self.publish();
            }
            SourceEvent::VolumeChanged {
                source,
                level,
                initial,
            } => {
                if initial {
                    // Cantina keeps its level on connect; the sender's slider follows it. Not gated
                    // on the active source: a session's first report can precede its `Playing`.
                    self.dispatch_set_volume(source, self.state.volume.level);
                } else if self.state.active_source == Some(source)
                    && level != self.state.volume.level
                {
                    // Never pushed back: the sender already shows this level.
                    match self.output.set_volume(level).await {
                        Ok(updated) => {
                            self.state.volume = updated;
                            self.publish();
                        }
                        Err(err) => warn!(%source, error = %err, "failed to apply source volume"),
                    }
                }
            }
        }
    }

    async fn handle_request(&mut self, request: CoordinatorRequest) {
        match request {
            CoordinatorRequest::PatchVolume { patch, reply } => {
                let result = self.apply_volume_patch(patch).await;
                let _ = reply.send(result);
            }
            CoordinatorRequest::SelectSource { source, reply } => {
                let result = self.apply_select_source(source);
                let _ = reply.send(result);
            }
            CoordinatorRequest::Transport { action, reply } => {
                let result = self.dispatch_transport(action).await;
                let _ = reply.send(result);
            }
            CoordinatorRequest::SelectOutput { id, reply } => {
                let result = self.apply_select_output(&id).await;
                let _ = reply.send(result);
            }
            CoordinatorRequest::SetEnabled {
                source,
                enabled,
                reply,
            } => {
                let result = self.apply_set_enabled(source, enabled);
                let _ = reply.send(result);
            }
            CoordinatorRequest::OpenPairing { reply } => {
                let _ = reply.send(self.apply_open_pairing());
            }
        }
    }

    async fn apply_volume_patch(
        &mut self,
        patch: VolumePatch,
    ) -> Result<VolumeState, CommandError> {
        if patch.is_empty() {
            return Err(CommandError::EmptyVolumePatch);
        }

        if let Some(level) = patch.level {
            self.state.volume = self
                .output
                .set_volume(level)
                .await
                .map_err(CommandError::AdapterFailed)?;
            if let Some(active) = self.state.active_source {
                self.dispatch_set_volume(active, self.state.volume.level);
            }
        }

        if let Some(muted) = patch.muted {
            match self.output.set_mute(muted).await {
                Ok(updated) => self.state.volume = updated,
                Err(err) => {
                    if patch.level.is_some() {
                        // Hardware volume already changed; publish partial state before returning error.
                        self.publish();
                    }
                    return Err(CommandError::AdapterFailed(err));
                }
            }
        }

        self.publish();
        Ok(self.state.volume)
    }

    /// Takes `volume` as the master volume: stores it, pushes it to the active Source and
    /// publishes. Callers decide whether an unchanged level is worth publishing.
    fn adopt_volume(&mut self, volume: VolumeState) {
        self.state.volume = volume;
        if let Some(active) = self.state.active_source {
            self.dispatch_set_volume(active, volume.level);
        }
        self.publish();
    }

    /// The Output changed without us: show the new Output's own level, if it differs.
    async fn refresh_volume(&mut self) {
        match self.output.get_volume().await {
            Ok(volume) if volume != self.state.volume => self.adopt_volume(volume),
            Ok(_) => {}
            Err(err) => warn!(error = %err, "volume read after an Output change failed"),
        }
    }

    async fn apply_select_output(&mut self, id: &str) -> Result<Vec<OutputView>, CommandError> {
        self.output
            .select_output(id)
            .await
            .map_err(|err| match err {
                SelectError::NotFound => CommandError::OutputNotFound,
                SelectError::Unavailable => CommandError::OutputUnavailable,
                SelectError::Failed(msg) => CommandError::AdapterFailed(msg),
            })?;
        // Each Output remembers its own level, so the one in Player State is the old Output's.
        let volume = self
            .output
            .get_volume()
            .await
            .map_err(CommandError::AdapterFailed)?;
        self.adopt_volume(volume);
        self.output
            .list_outputs()
            .await
            .map_err(CommandError::AdapterFailed)
    }

    fn apply_set_enabled(
        &mut self,
        source: SourceId,
        enabled: bool,
    ) -> Result<SourceStatus, CommandError> {
        let mut status = self
            .state
            .sources
            .get(&source)
            .filter(|status| status.can_disable)
            .cloned()
            .ok_or(CommandError::CannotDisable(source))?;
        if status.enabled != enabled {
            // Saved first, so a failed write changes nothing.
            let lines = self
                .state
                .sources
                .iter()
                .filter(|&(&id, s)| s.can_disable && if id == source { enabled } else { s.enabled })
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            write_atomic(&self.enabled_file, lines.as_bytes())
                .map_err(|err| CommandError::StorageFailed(err.to_string()))?;
            if let Some(entry) = self.state.sources.get_mut(&source) {
                entry.enabled = enabled;
            }
            if !enabled {
                self.stop_source(source);
                // The adapter closes the window when it is disabled.
                if let Some(entry) = self.state.sources.get_mut(&source) {
                    entry.pairing_until = None;
                }
            }
            info!(%source, enabled, "source enabled state changed");
            self.publish();
            status = self.state.sources.get(&source).cloned().unwrap_or_default();
        }
        // Sent even when unchanged: the adapter reconciles to it, so a repeat is harmless.
        self.dispatch(source, SourceCommand::SetEnabled(enabled));
        Ok(status)
    }

    fn apply_open_pairing(&mut self) -> Result<SourceStatus, CommandError> {
        let source = SourceId::Bluetooth;
        let entry = self
            .state
            .sources
            .get_mut(&source)
            .filter(|status| status.enabled)
            .ok_or(CommandError::SourceDisabled(source))?;
        // No controller (bluetoothd down, rfkill-blocked): no phone could find Cantina.
        if !entry.available {
            return Err(CommandError::SourceUnavailable(source));
        }
        // Wall-clock for the wire; the UI corrects for its own clock with the `Date` header offset.
        let closes = SystemTime::now() + PAIRING_WINDOW;
        entry.pairing_until = closes
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|since| since.as_secs());
        let status = entry.clone();
        info!(%source, "pairing window opened");
        self.publish();
        self.dispatch(
            source,
            SourceCommand::OpenPairing(Instant::now() + PAIRING_WINDOW),
        );
        Ok(status)
    }

    fn apply_select_source(&mut self, source: SourceId) -> Result<PlayerState, CommandError> {
        let status = self
            .state
            .sources
            .get(&source)
            .cloned()
            .ok_or(CommandError::SourceUnavailable(source))?;
        if !status.available {
            return Err(CommandError::SourceUnavailable(source));
        }
        if !status.enabled {
            return Err(CommandError::SourceDisabled(source));
        }

        let previous = self.state.active_source;
        let generation = self.bump_handoff_generation();
        self.state.active_source = Some(source);
        self.state.playback = status.state;
        self.state.track = self.tracks.get(&source).cloned();
        self.publish();

        if let Some(prev) = previous
            && prev != source
        {
            self.dispatch_pause_or_drop(prev, generation);
        }
        Ok(self.state.clone())
    }

    async fn dispatch_transport(&self, action: TransportAction) -> Result<SourceId, CommandError> {
        let source_command = match action {
            TransportAction::PlayPause => SourceCommand::PlayPause,
            TransportAction::Play => SourceCommand::Play,
            TransportAction::Pause => SourceCommand::Pause,
            TransportAction::Next => SourceCommand::Next,
            TransportAction::Previous => SourceCommand::Previous,
        };

        let active = self
            .state
            .active_source
            .ok_or(CommandError::NoActiveSource)?;
        let status = self
            .state
            .sources
            .get(&active)
            .ok_or(CommandError::SourceUnavailable(active))?;

        if !status.available {
            return Err(CommandError::SourceUnavailable(active));
        }

        let missing_capability = match source_command {
            SourceCommand::Play | SourceCommand::Pause | SourceCommand::PlayPause => {
                (!status.capabilities.can_play_pause).then_some("play_pause")
            }
            SourceCommand::Next => (!status.capabilities.can_next).then_some("next"),
            SourceCommand::Previous => (!status.capabilities.can_previous).then_some("previous"),
            SourceCommand::PauseOrDrop
            | SourceCommand::SetVolume(_)
            | SourceCommand::SetEnabled(_)
            | SourceCommand::OpenPairing(_) => None,
        };

        if let Some(cap_name) = missing_capability {
            return Err(CommandError::UnsupportedCapability(cap_name));
        }

        let adapter = self
            .adapters
            .get(&active)
            .cloned()
            .ok_or(CommandError::SourceUnavailable(active))?;
        let lock = self
            .adapter_locks
            .get(&active)
            .cloned()
            .ok_or(CommandError::SourceUnavailable(active))?;

        let _guard = lock.lock().await;
        adapter
            .send_command(source_command)
            .await
            .map_err(CommandError::AdapterFailed)?;

        Ok(active)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex as StdMutex;
    use std::time::Duration;

    use tokio::sync::Notify;

    use super::*;
    use crate::model::SourceCapabilities;
    use crate::output::MockOutput;
    use crate::source::BoxFuture;

    #[derive(Debug)]
    struct RecordingAdapter {
        id: SourceId,
        received: Arc<StdMutex<Vec<SourceCommand>>>,
        notified: Arc<Notify>,
        /// A test holding this for writing keeps each command running after it is recorded.
        hold: Arc<tokio::sync::RwLock<()>>,
    }

    impl RecordingAdapter {
        fn new(id: SourceId) -> (Arc<Self>, Arc<StdMutex<Vec<SourceCommand>>>, Arc<Notify>) {
            let received = Arc::new(StdMutex::new(Vec::new()));
            let notified = Arc::new(Notify::new());
            let adapter = Arc::new(Self {
                id,
                received: Arc::clone(&received),
                notified: Arc::clone(&notified),
                hold: Arc::default(),
            });
            (adapter, received, notified)
        }
    }

    impl SourceAdapter for RecordingAdapter {
        fn can_disable(&self) -> bool {
            self.id == SourceId::Bluetooth
        }

        fn send_command(&self, command: SourceCommand) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async move {
                self.received.lock().unwrap().push(command);
                self.notified.notify_waiters();
                let _running = self.hold.read().await;
                Ok(())
            })
        }
    }

    #[tokio::test]
    async fn volume_patch_applies_level_before_explicit_mute_and_rejects_empty() {
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let handle = spawn_coordinator(
            BTreeMap::new(),
            Arc::new(MockOutput::default()),
            ArtworkStore::new(),
            VolumeState::default(),
            scratch_enabled_file(),
            mpsc::channel(16),
            shutdown_rx,
        );

        assert_eq!(
            handle.patch_volume(VolumePatch::default()).await,
            Err(CommandError::EmptyVolumePatch)
        );

        // Applying level > 0 auto-unmutes inside MockOutput, so explicit muted: true must win.
        let updated = handle
            .patch_volume(VolumePatch {
                level: Some(VolumeLevel::new(40).unwrap()),
                muted: Some(true),
            })
            .await
            .unwrap();
        assert_eq!(updated.level.get(), 40);
        assert!(updated.muted);
        assert_eq!(handle.snapshot().volume, updated);
    }

    #[derive(Debug)]
    struct FailingMuteVolume {
        inner: MockOutput,
    }

    impl AudioOutput for FailingMuteVolume {
        fn get_volume(&self) -> BoxFuture<'_, Result<VolumeState, String>> {
            self.inner.get_volume()
        }

        fn set_volume(&self, level: VolumeLevel) -> BoxFuture<'_, Result<VolumeState, String>> {
            self.inner.set_volume(level)
        }

        fn set_mute(&self, _muted: bool) -> BoxFuture<'_, Result<VolumeState, String>> {
            Box::pin(async { Err("wpctl set-mute failed".to_owned()) })
        }

        fn list_outputs(&self) -> BoxFuture<'_, Result<Vec<OutputView>, String>> {
            self.inner.list_outputs()
        }

        fn select_output<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), SelectError>> {
            self.inner.select_output(id)
        }

        fn outside_changes(&self, shutdown: watch::Receiver<bool>) -> mpsc::UnboundedReceiver<()> {
            self.inner.outside_changes(shutdown)
        }
    }

    #[tokio::test]
    async fn an_output_change_outside_cantina_updates_the_volume_once() {
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let jack = VolumeState {
            level: VolumeLevel::clamped(25),
            muted: false,
        };
        let output = MockOutput::new(jack);
        let handle = spawn_coordinator(
            BTreeMap::new(),
            Arc::new(output.clone()),
            ArtworkStore::new(),
            jack,
            scratch_enabled_file(),
            mpsc::channel(16),
            shutdown_rx,
        );
        let mut rx = handle.subscribe();

        output.change_outside(true);
        tokio::time::timeout(Duration::from_secs(2), rx.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rx.borrow_and_update().volume.level.get(), 40);

        // The watcher echoing a switch Cantina made itself changes nothing a second time.
        handle.select_output("mock-jack".to_owned()).await.unwrap();
        assert_eq!(rx.borrow_and_update().volume, jack);
        output.change_outside(false);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!rx.has_changed().unwrap());
        assert_eq!(handle.snapshot().volume, jack);
    }

    #[tokio::test]
    async fn selecting_an_output_publishes_that_outputs_own_volume() {
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let jack = VolumeState {
            level: VolumeLevel::clamped(25),
            muted: false,
        };
        let handle = spawn_coordinator(
            BTreeMap::new(),
            Arc::new(MockOutput::new(jack)),
            ArtworkStore::new(),
            jack,
            scratch_enabled_file(),
            mpsc::channel(16),
            shutdown_rx,
        );
        let mut rx = handle.subscribe();

        let outputs = handle.select_output("mock-hdmi".to_owned()).await.unwrap();
        assert_eq!(outputs.iter().find(|o| o.active).unwrap().id, "mock-hdmi");
        assert_ne!(handle.snapshot().volume.level, jack.level);
        let hdmi_level = handle.snapshot().volume.level;
        rx.changed().await.unwrap();
        assert_eq!(rx.borrow().volume.level, hdmi_level);

        handle.select_output("mock-jack".to_owned()).await.unwrap();
        assert_eq!(handle.snapshot().volume, jack);
    }

    #[tokio::test]
    async fn selecting_an_unknown_output_changes_nothing() {
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let output = MockOutput::default();
        let handle = spawn_coordinator(
            BTreeMap::new(),
            Arc::new(output.clone()),
            ArtworkStore::new(),
            VolumeState::default(),
            scratch_enabled_file(),
            mpsc::channel(16),
            shutdown_rx,
        );

        let err = handle.select_output("nope".to_owned()).await.unwrap_err();
        assert_eq!(err, CommandError::OutputNotFound);
        assert_eq!(handle.snapshot().volume, VolumeState::default());
        let outputs = output.list_outputs().await.unwrap();
        assert_eq!(outputs.iter().find(|o| o.active).unwrap().id, "mock-jack");
    }

    #[tokio::test]
    async fn volume_patch_commits_and_publishes_level_when_subsequent_mute_fails() {
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let handle = spawn_coordinator(
            BTreeMap::new(),
            Arc::new(FailingMuteVolume {
                inner: MockOutput::default(),
            }),
            ArtworkStore::new(),
            VolumeState::default(),
            scratch_enabled_file(),
            mpsc::channel(16),
            shutdown_rx,
        );
        let mut rx = handle.subscribe();

        let err = handle
            .patch_volume(VolumePatch {
                level: Some(VolumeLevel::new(72).unwrap()),
                muted: Some(true),
            })
            .await
            .unwrap_err();
        assert!(matches!(err, CommandError::AdapterFailed(_)));

        rx.changed().await.unwrap();
        let published = rx.borrow().volume;
        assert_eq!(published.level.get(), 72);
        assert!(!published.muted);
    }

    #[tokio::test]
    async fn unsupported_transport_capability_returns_error() {
        let (airplay, airplay_cmds, _) = RecordingAdapter::new(SourceId::Airplay);
        let mut adapters: BTreeMap<SourceId, Arc<dyn SourceAdapter>> = BTreeMap::new();
        adapters.insert(SourceId::Airplay, airplay);

        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let handle = spawn_coordinator(
            adapters,
            Arc::new(MockOutput::default()),
            ArtworkStore::new(),
            VolumeState::default(),
            scratch_enabled_file(),
            mpsc::channel(64),
            shutdown_rx,
        );
        let events = handle.event_sender();
        let mut rx = handle.subscribe();

        events
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Airplay,
                available: true,
                capabilities: SourceCapabilities {
                    can_play_pause: true,
                    can_next: false,
                    can_previous: false,
                },
            })
            .await
            .unwrap();
        events
            .send(SourceEvent::PlaybackChanged {
                source: SourceId::Airplay,
                state: PlaybackState::Playing,
            })
            .await
            .unwrap();

        while rx.borrow().active_source != Some(SourceId::Airplay) {
            rx.changed().await.unwrap();
        }

        let err = handle
            .send_transport(TransportAction::Next)
            .await
            .unwrap_err();
        assert_eq!(err, CommandError::UnsupportedCapability("next"));
        assert!(airplay_cmds.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn offline_active_source_clears_state_and_recovers() {
        let (airplay, _, _) = RecordingAdapter::new(SourceId::Airplay);
        let mut adapters: BTreeMap<SourceId, Arc<dyn SourceAdapter>> = BTreeMap::new();
        adapters.insert(SourceId::Airplay, airplay);

        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let handle = spawn_coordinator(
            adapters,
            Arc::new(MockOutput::default()),
            ArtworkStore::new(),
            VolumeState::default(),
            scratch_enabled_file(),
            mpsc::channel(64),
            shutdown_rx,
        );
        let events = handle.event_sender();
        let mut rx = handle.subscribe();

        let caps = SourceCapabilities {
            can_play_pause: true,
            can_next: true,
            can_previous: true,
        };
        events
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Airplay,
                available: true,
                capabilities: caps,
            })
            .await
            .unwrap();
        events
            .send(SourceEvent::PlaybackChanged {
                source: SourceId::Airplay,
                state: PlaybackState::Playing,
            })
            .await
            .unwrap();

        while rx.borrow().active_source != Some(SourceId::Airplay) {
            rx.changed().await.unwrap();
        }

        events
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Airplay,
                available: false,
                capabilities: caps,
            })
            .await
            .unwrap();

        while rx.borrow().active_source.is_some() {
            rx.changed().await.unwrap();
        }

        let snapshot = handle.snapshot();
        assert_eq!(snapshot.playback, PlaybackState::Stopped);
        assert!(!snapshot.sources.get(&SourceId::Airplay).unwrap().available);
    }

    #[derive(Debug)]
    struct FailingAdapter(Arc<Notify>);

    impl SourceAdapter for FailingAdapter {
        fn send_command(&self, _command: SourceCommand) -> BoxFuture<'_, Result<(), String>> {
            self.0.notify_waiters();
            Box::pin(async { Err("sender ignored push".to_owned()) })
        }
    }

    fn level(value: u8) -> VolumeLevel {
        VolumeLevel::new(value).unwrap()
    }

    /// Spawns a coordinator with `adapter` as the active, playing `AirPlay` source.
    async fn spawn_active_airplay(
        adapter: Arc<dyn SourceAdapter>,
        volume: VolumeState,
    ) -> (AppHandle, watch::Receiver<PlayerState>, watch::Sender<bool>) {
        let mut adapters: BTreeMap<SourceId, Arc<dyn SourceAdapter>> = BTreeMap::new();
        adapters.insert(SourceId::Airplay, adapter);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let handle = spawn_coordinator(
            adapters,
            Arc::new(MockOutput::new(volume)),
            ArtworkStore::new(),
            volume,
            scratch_enabled_file(),
            mpsc::channel(64),
            shutdown_rx,
        );
        let events = handle.event_sender();
        let mut rx = handle.subscribe();
        events
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Airplay,
                available: true,
                capabilities: SourceCapabilities::default(),
            })
            .await
            .unwrap();
        events
            .send(SourceEvent::PlaybackChanged {
                source: SourceId::Airplay,
                state: PlaybackState::Playing,
            })
            .await
            .unwrap();
        while rx.borrow_and_update().active_source != Some(SourceId::Airplay) {
            rx.changed().await.unwrap();
        }
        (handle, rx, shutdown_tx)
    }

    /// Sends `event` followed by a no-op event (the availability `spawn_active_airplay` already
    /// reported) and waits until the coordinator has handled both.
    async fn send_and_settle(
        handle: &AppHandle,
        rx: &mut watch::Receiver<PlayerState>,
        event: SourceEvent,
    ) {
        let events = handle.event_sender();
        events.send(event).await.unwrap();
        rx.borrow_and_update();
        events
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Airplay,
                available: true,
                capabilities: SourceCapabilities::default(),
            })
            .await
            .unwrap();
        rx.changed().await.unwrap();
    }

    #[tokio::test]
    async fn volume_report_from_inactive_source_is_ignored() {
        let (airplay, cmds, _) = RecordingAdapter::new(SourceId::Airplay);
        let (handle, mut rx, _shutdown) =
            spawn_active_airplay(airplay, VolumeState::default()).await;
        // Going offline clears the active source; the settle event brings AirPlay back inactive.
        handle
            .event_sender()
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Airplay,
                available: false,
                capabilities: SourceCapabilities::default(),
            })
            .await
            .unwrap();
        while rx.borrow_and_update().active_source.is_some() {
            rx.changed().await.unwrap();
        }

        send_and_settle(
            &handle,
            &mut rx,
            SourceEvent::VolumeChanged {
                source: SourceId::Airplay,
                level: level(20),
                initial: false,
            },
        )
        .await;

        assert_eq!(handle.snapshot().volume, VolumeState::default());
        assert!(cmds.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn initial_volume_report_keeps_level_and_pushes_it_to_sender() {
        let (airplay, cmds, notify) = RecordingAdapter::new(SourceId::Airplay);
        let (handle, mut rx, _shutdown) =
            spawn_active_airplay(airplay, VolumeState::default()).await;

        let pushed = notify.notified();
        send_and_settle(
            &handle,
            &mut rx,
            SourceEvent::VolumeChanged {
                source: SourceId::Airplay,
                level: level(20),
                initial: true,
            },
        )
        .await;
        tokio::time::timeout(Duration::from_secs(1), pushed)
            .await
            .unwrap();

        assert_eq!(handle.snapshot().volume.level, VolumeLevel::DEFAULT);
        assert_eq!(
            *cmds.lock().unwrap(),
            vec![SourceCommand::SetVolume(VolumeLevel::DEFAULT)]
        );
    }

    #[tokio::test]
    async fn sender_volume_change_applies_without_push_back_and_equal_level_is_noop() {
        let (airplay, cmds, notify) = RecordingAdapter::new(SourceId::Airplay);
        let muted = VolumeState {
            level: VolumeLevel::DEFAULT,
            muted: true,
        };
        let (handle, mut rx, _shutdown) = spawn_active_airplay(airplay, muted).await;

        // MockOutput unmutes on any set_volume, so staying muted proves no write.
        send_and_settle(
            &handle,
            &mut rx,
            SourceEvent::VolumeChanged {
                source: SourceId::Airplay,
                level: VolumeLevel::DEFAULT,
                initial: false,
            },
        )
        .await;
        assert_eq!(handle.snapshot().volume, muted);

        send_and_settle(
            &handle,
            &mut rx,
            SourceEvent::VolumeChanged {
                source: SourceId::Airplay,
                level: level(30),
                initial: false,
            },
        )
        .await;
        assert_eq!(handle.snapshot().volume.level, level(30));

        // A later web change is the only push, so the sender's 30 was never echoed back.
        let pushed = notify.notified();
        handle
            .patch_volume(VolumePatch {
                level: Some(level(40)),
                muted: None,
            })
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), pushed)
            .await
            .unwrap();
        assert_eq!(
            *cmds.lock().unwrap(),
            vec![SourceCommand::SetVolume(level(40))]
        );
    }

    #[tokio::test]
    async fn web_level_patch_pushes_to_active_source_and_mute_only_patch_does_not() {
        let (airplay, cmds, notify) = RecordingAdapter::new(SourceId::Airplay);
        let (handle, _rx, _shutdown) = spawn_active_airplay(airplay, VolumeState::default()).await;

        handle
            .patch_volume(VolumePatch {
                level: None,
                muted: Some(true),
            })
            .await
            .unwrap();
        let pushed = notify.notified();
        handle
            .patch_volume(VolumePatch {
                level: Some(level(20)),
                muted: None,
            })
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), pushed)
            .await
            .unwrap();

        assert_eq!(
            *cmds.lock().unwrap(),
            vec![SourceCommand::SetVolume(level(20))]
        );
    }

    #[tokio::test]
    async fn failed_volume_push_does_not_fail_web_patch() {
        let attempted = Arc::new(Notify::new());
        let (handle, _rx, _shutdown) = spawn_active_airplay(
            Arc::new(FailingAdapter(Arc::clone(&attempted))),
            VolumeState::default(),
        )
        .await;

        let pushed = attempted.notified();
        let updated = handle
            .patch_volume(VolumePatch {
                level: Some(level(20)),
                muted: None,
            })
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), pushed)
            .await
            .unwrap();

        assert_eq!(updated.level, level(20));
    }

    /// A path in a fresh directory of its own, with no enabled-sources file yet.
    fn scratch_enabled_file() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cantina-test-enabled-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("sources-enabled")
    }

    type Commands = Arc<StdMutex<Vec<SourceCommand>>>;

    /// Spawns `AirPlay` and Bluetooth recording adapters with both reported available.
    async fn spawn_two_sources(
        enabled_file: PathBuf,
    ) -> (AppHandle, Commands, Commands, watch::Sender<bool>) {
        let (bluetooth, bluetooth_cmds, _) = RecordingAdapter::new(SourceId::Bluetooth);
        let (handle, airplay_cmds, shutdown) = spawn_with_bluetooth(enabled_file, bluetooth).await;
        (handle, airplay_cmds, bluetooth_cmds, shutdown)
    }

    /// Like [`spawn_two_sources`], with the given Bluetooth adapter.
    async fn spawn_with_bluetooth(
        enabled_file: PathBuf,
        bluetooth: Arc<RecordingAdapter>,
    ) -> (AppHandle, Commands, watch::Sender<bool>) {
        let (airplay, airplay_cmds, _) = RecordingAdapter::new(SourceId::Airplay);
        let mut adapters: BTreeMap<SourceId, Arc<dyn SourceAdapter>> = BTreeMap::new();
        adapters.insert(SourceId::Airplay, airplay);
        adapters.insert(SourceId::Bluetooth, bluetooth);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let handle = spawn_coordinator(
            adapters,
            Arc::new(MockOutput::default()),
            ArtworkStore::new(),
            VolumeState::default(),
            enabled_file,
            mpsc::channel(64),
            shutdown_rx,
        );
        let mut rx = handle.subscribe();
        for source in SourceId::ALL {
            handle
                .event_sender()
                .send(SourceEvent::AvailabilityChanged {
                    source,
                    available: true,
                    capabilities: SourceCapabilities::default(),
                })
                .await
                .unwrap();
        }
        while !rx.borrow_and_update().sources.values().all(|s| s.available) {
            rx.changed().await.unwrap();
        }
        (handle, airplay_cmds, shutdown_tx)
    }

    /// Waits until `cmds` has received `command`.
    async fn wait_for_command(cmds: &Commands, command: SourceCommand) {
        wait_for_times(cmds, command, 1).await;
    }

    /// Waits until `cmds` has received `command` at least `times` times.
    async fn wait_for_times(cmds: &Commands, command: SourceCommand, times: usize) {
        let count = || {
            cmds.lock()
                .unwrap()
                .iter()
                .filter(|&&c| c == command)
                .count()
        };
        tokio::time::timeout(Duration::from_secs(1), async {
            while count() < times {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{command:?} never arrived {times} times"));
    }

    async fn wait_for_active(rx: &mut watch::Receiver<PlayerState>, source: Option<SourceId>) {
        while rx.borrow_and_update().active_source != source {
            rx.changed().await.unwrap();
        }
    }

    #[tokio::test]
    async fn airplay_taking_over_pauses_or_drops_bluetooth() {
        let (handle, _, bluetooth_cmds, _shutdown) =
            spawn_two_sources(scratch_enabled_file()).await;
        handle.set_enabled(SourceId::Bluetooth, true).await.unwrap();
        let events = handle.event_sender();
        let mut rx = handle.subscribe();
        events.send(playing(SourceId::Bluetooth)).await.unwrap();
        wait_for_active(&mut rx, Some(SourceId::Bluetooth)).await;

        events.send(playing(SourceId::Airplay)).await.unwrap();
        wait_for_active(&mut rx, Some(SourceId::Airplay)).await;
        wait_for_command(&bluetooth_cmds, SourceCommand::PauseOrDrop).await;
        assert_eq!(
            handle.snapshot().sources[&SourceId::Bluetooth].state,
            PlaybackState::Paused
        );
    }

    /// Bluetooth plays, then `AirPlay` takes over while Bluetooth's adapter is busy, so the
    /// pause-or-drop for Bluetooth is still queued. Dropping the guard lets it run.
    async fn airplay_takes_over_from_busy_bluetooth() -> (
        AppHandle,
        Commands,
        tokio::sync::OwnedRwLockWriteGuard<()>,
        watch::Sender<bool>,
    ) {
        let (bluetooth, bluetooth_cmds, _) = RecordingAdapter::new(SourceId::Bluetooth);
        let busy = Arc::clone(&bluetooth.hold).write_owned().await;
        let (handle, _, shutdown) = spawn_with_bluetooth(scratch_enabled_file(), bluetooth).await;
        handle.set_enabled(SourceId::Bluetooth, true).await.unwrap();
        let events = handle.event_sender();
        let mut rx = handle.subscribe();
        events.send(playing(SourceId::Bluetooth)).await.unwrap();
        wait_for_active(&mut rx, Some(SourceId::Bluetooth)).await;
        events.send(playing(SourceId::Airplay)).await.unwrap();
        wait_for_active(&mut rx, Some(SourceId::Airplay)).await;
        (handle, bluetooth_cmds, busy, shutdown)
    }

    /// Releases Bluetooth's adapter and returns once every command queued before now has run.
    async fn drain_bluetooth(
        handle: &AppHandle,
        cmds: &Commands,
        busy: tokio::sync::OwnedRwLockWriteGuard<()>,
    ) {
        drop(busy);
        // Queued behind the pause-or-drop; the first `SetEnabled(true)` came from the setup.
        handle.set_enabled(SourceId::Bluetooth, true).await.unwrap();
        wait_for_times(cmds, SourceCommand::SetEnabled(true), 2).await;
    }

    #[tokio::test]
    async fn a_pause_or_drop_is_skipped_when_bluetooth_resumed_first() {
        let (handle, bluetooth_cmds, busy, _shutdown) =
            airplay_takes_over_from_busy_bluetooth().await;
        let mut rx = handle.subscribe();
        handle
            .event_sender()
            .send(playing(SourceId::Bluetooth))
            .await
            .unwrap();
        wait_for_active(&mut rx, Some(SourceId::Bluetooth)).await;

        drain_bluetooth(&handle, &bluetooth_cmds, busy).await;
        assert!(
            !bluetooth_cmds
                .lock()
                .unwrap()
                .contains(&SourceCommand::PauseOrDrop)
        );
    }

    #[tokio::test]
    async fn a_pause_or_drop_is_skipped_when_another_switch_happened_first() {
        let (handle, bluetooth_cmds, busy, _shutdown) =
            airplay_takes_over_from_busy_bluetooth().await;
        let mut rx = handle.subscribe();
        // `AirPlay` going away clears the active Source: a switch that does not resume Bluetooth.
        handle
            .event_sender()
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Airplay,
                available: false,
                capabilities: SourceCapabilities::default(),
            })
            .await
            .unwrap();
        wait_for_active(&mut rx, None).await;

        drain_bluetooth(&handle, &bluetooth_cmds, busy).await;
        assert!(
            !bluetooth_cmds
                .lock()
                .unwrap()
                .contains(&SourceCommand::PauseOrDrop)
        );
    }

    fn playing(source: SourceId) -> SourceEvent {
        SourceEvent::PlaybackChanged {
            source,
            state: PlaybackState::Playing,
        }
    }

    #[tokio::test]
    async fn bluetooth_starts_disabled_and_a_switched_on_state_survives_a_restart() {
        let file = scratch_enabled_file();
        let (handle, _, bluetooth_cmds, shutdown) = spawn_two_sources(file.clone()).await;

        let sources = handle.snapshot().sources;
        assert!(sources[&SourceId::Airplay].enabled);
        assert!(!sources[&SourceId::Airplay].can_disable);
        assert!(!sources[&SourceId::Bluetooth].enabled);
        assert!(sources[&SourceId::Bluetooth].can_disable);
        wait_for_command(&bluetooth_cmds, SourceCommand::SetEnabled(false)).await;

        let status = handle.set_enabled(SourceId::Bluetooth, true).await.unwrap();
        assert!(status.enabled);
        assert!(handle.snapshot().sources[&SourceId::Bluetooth].enabled);
        wait_for_command(&bluetooth_cmds, SourceCommand::SetEnabled(true)).await;
        shutdown.send(true).unwrap();

        let (restarted, _, bluetooth_cmds, _shutdown) = spawn_two_sources(file).await;
        assert!(restarted.snapshot().sources[&SourceId::Bluetooth].enabled);
        wait_for_command(&bluetooth_cmds, SourceCommand::SetEnabled(true)).await;
    }

    #[tokio::test]
    async fn events_from_a_disabled_source_never_change_the_active_source() {
        let (handle, airplay_cmds, bluetooth_cmds, _shutdown) =
            spawn_two_sources(scratch_enabled_file()).await;
        let events = handle.event_sender();
        let mut rx = handle.subscribe();
        events.send(playing(SourceId::Airplay)).await.unwrap();
        while rx.borrow_and_update().active_source != Some(SourceId::Airplay) {
            rx.changed().await.unwrap();
        }

        events.send(playing(SourceId::Bluetooth)).await.unwrap();
        events
            .send(SourceEvent::MetadataChanged {
                source: SourceId::Bluetooth,
                track: None,
            })
            .await
            .unwrap();
        // Handled in order, so once this lands the Bluetooth events above were seen.
        events.send(playing(SourceId::Airplay)).await.unwrap();
        rx.changed().await.unwrap();

        let snapshot = handle.snapshot();
        assert_eq!(snapshot.active_source, Some(SourceId::Airplay));
        assert_eq!(
            snapshot.sources[&SourceId::Bluetooth].state,
            PlaybackState::Stopped
        );
        assert_eq!(
            handle.select_source(SourceId::Bluetooth).await.unwrap_err(),
            CommandError::SourceDisabled(SourceId::Bluetooth)
        );

        // Once enabled, the same event hands off; disabling the active Source clears it.
        handle.set_enabled(SourceId::Bluetooth, true).await.unwrap();
        events.send(playing(SourceId::Bluetooth)).await.unwrap();
        while rx.borrow_and_update().active_source != Some(SourceId::Bluetooth) {
            rx.changed().await.unwrap();
        }
        wait_for_command(&airplay_cmds, SourceCommand::PauseOrDrop).await;

        handle
            .set_enabled(SourceId::Bluetooth, false)
            .await
            .unwrap();
        let snapshot = handle.snapshot();
        assert_eq!(snapshot.active_source, None);
        assert_eq!(snapshot.playback, PlaybackState::Stopped);
        assert_eq!(
            snapshot.sources[&SourceId::Bluetooth].state,
            PlaybackState::Stopped
        );
        let sent = bluetooth_cmds.lock().unwrap().clone();
        assert_eq!(sent.last(), Some(&SourceCommand::SetEnabled(false)));
    }

    #[tokio::test]
    async fn airplay_cannot_be_switched_and_a_failed_save_changes_nothing() {
        let (handle, _, _, _shutdown) =
            spawn_two_sources(PathBuf::from("/nonexistent-cantina-dir/sources-enabled")).await;

        assert_eq!(
            handle.set_enabled(SourceId::Airplay, false).await,
            Err(CommandError::CannotDisable(SourceId::Airplay))
        );
        assert!(matches!(
            handle.set_enabled(SourceId::Bluetooth, true).await,
            Err(CommandError::StorageFailed(_))
        ));
        let sources = handle.snapshot().sources;
        assert!(sources[&SourceId::Airplay].enabled);
        assert!(!sources[&SourceId::Bluetooth].enabled);
    }

    #[tokio::test]
    async fn a_pairing_window_needs_bluetooth_on_and_closes_when_it_is_switched_off() {
        let (handle, _, bluetooth_cmds, _shutdown) =
            spawn_two_sources(scratch_enabled_file()).await;
        let opened = |cmds: &Commands| {
            cmds.lock()
                .unwrap()
                .iter()
                .any(|c| matches!(c, SourceCommand::OpenPairing(_)))
        };
        assert_eq!(
            handle.open_pairing().await,
            Err(CommandError::SourceDisabled(SourceId::Bluetooth))
        );

        handle.set_enabled(SourceId::Bluetooth, true).await.unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let until = handle.open_pairing().await.unwrap().pairing_until.unwrap();
        assert!((now + PAIRING_WINDOW).as_secs().abs_diff(until) <= 1);
        let bluetooth = || handle.snapshot().sources[&SourceId::Bluetooth].clone();
        assert_eq!(bluetooth().pairing_until, Some(until));
        tokio::time::timeout(Duration::from_secs(1), async {
            while !opened(&bluetooth_cmds) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();

        handle
            .set_enabled(SourceId::Bluetooth, false)
            .await
            .unwrap();
        assert_eq!(bluetooth().pairing_until, None);
        wait_for_command(&bluetooth_cmds, SourceCommand::SetEnabled(false)).await;
    }

    #[tokio::test]
    async fn shutdown_signal_terminates_coordinator_cleanly() {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let handle = spawn_coordinator(
            BTreeMap::new(),
            Arc::new(MockOutput::default()),
            ArtworkStore::new(),
            VolumeState::default(),
            scratch_enabled_file(),
            mpsc::channel(8),
            shutdown_rx,
        );
        let mut rx = handle.subscribe();
        shutdown_tx.send(true).unwrap();
        assert!(rx.changed().await.is_err());
    }
}
