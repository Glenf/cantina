use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::adapters::{MAX_ARTWORK_BYTES, detect_image_content_type};
use crate::artwork::{ArtworkKey, ArtworkStore};
use crate::model::{PlaybackState, SourceId, TrackMetadata, VolumeLevel};
use crate::source::{BoxFuture, SourceAdapter, SourceCommand, SourceEvent};

/// Which D-Bus bus `shairport-sync` registers on (`session` matches Cantina's lingering user setup).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DbusBus {
    #[default]
    Session,
    System,
}

impl DbusBus {
    /// Parses `CANTINA_DBUS_BUS` (`session` or `system`), defaulting to `Session`.
    #[must_use]
    pub fn from_env_str(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("system") {
            Self::System
        } else {
            Self::Session
        }
    }
}

/// Configuration for the `shairport-sync` `AirPlay` 2 adapter.
#[derive(Debug, Clone)]
pub struct AirPlayConfig {
    pub bus: DbusBus,
    /// Allowlisted directory for `file://` cover art URIs emitted via `mpris:artUrl`.
    /// When `None`, local artwork loading fails closed.
    pub cover_art_dir: Option<PathBuf>,
}

impl Default for AirPlayConfig {
    fn default() -> Self {
        let cover_art_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|dir| !dir.is_empty())
            .map(|dir| PathBuf::from(dir).join("shairport-sync/coverart"));
        Self {
            bus: DbusBus::Session,
            cover_art_dir,
        }
    }
}

/// `AirPlay` 2 receiver adapter backed by `shairport-sync` over pure-Rust `zbus` D-Bus/MPRIS.
#[derive(Debug)]
pub struct AirPlayAdapter {
    #[cfg(target_os = "linux")]
    bus: DbusBus,
    #[cfg(not(target_os = "linux"))]
    _config: AirPlayConfig,
}

impl AirPlayAdapter {
    /// Creates the adapter and spawns its Linux D-Bus/MPRIS supervisor bound to `shutdown`.
    #[must_use]
    pub fn spawn(
        config: AirPlayConfig,
        artwork: ArtworkStore,
        events: mpsc::Sender<SourceEvent>,
        shutdown: watch::Receiver<bool>,
    ) -> Arc<Self> {
        #[cfg(target_os = "linux")]
        {
            let adapter = Arc::new(Self { bus: config.bus });
            tokio::spawn(linux::run_supervisor(config, artwork, events, shutdown));
            adapter
        }

        #[cfg(not(target_os = "linux"))]
        {
            let _ = (artwork, events, shutdown);
            Arc::new(Self { _config: config })
        }
    }
}

impl SourceAdapter for AirPlayAdapter {
    fn send_command(&self, command: SourceCommand) -> BoxFuture<'_, Result<(), String>> {
        #[cfg(target_os = "linux")]
        {
            let bus = self.bus;
            Box::pin(async move { linux::send_command(bus, command).await })
        }

        #[cfg(not(target_os = "linux"))]
        {
            let _ = command;
            Box::pin(async { Err("AirPlay D-Bus adapter is only supported on Linux".to_owned()) })
        }
    }
}

/// Holds a cover-less track back briefly. shairport-sync sends each metadata change twice: first
/// without `mpris:artUrl`, then with it 30–50 ms later. Sending the first would blink the cover.
#[derive(Debug, Default)]
pub struct ArtworkHold {
    held: Option<(Instant, TrackMetadata)>,
}

impl ArtworkHold {
    /// How long a cover-less track waits for its cover before it is sent as it is.
    pub const SETTLE: Duration = Duration::from_millis(250);

    /// Returns `true` when `track` is held back to wait for its cover; otherwise send it now.
    /// A newer update replaces the held track but keeps the original deadline.
    pub fn offer(&mut self, track: Option<&TrackMetadata>, now: Instant) -> bool {
        match track {
            Some(meta) if meta.artwork.is_none() => {
                let since = self.held.take().map_or(now, |(since, _)| since);
                self.held = Some((since, meta.clone()));
                true
            }
            _ => {
                self.held = None;
                false
            }
        }
    }

    /// When the held track must be sent without its cover, if one is held.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.held.as_ref().map(|(since, _)| *since + Self::SETTLE)
    }

    /// Takes the held track, if any.
    pub fn take(&mut self) -> Option<TrackMetadata> {
        self.held.take().map(|(_, meta)| meta)
    }
}

/// Maps an MPRIS `PlaybackStatus` string into Cantina's normalized `PlaybackState`.
#[must_use]
pub fn map_mpris_playback_status(status: &str) -> PlaybackState {
    match status {
        "Playing" => PlaybackState::Playing,
        "Paused" => PlaybackState::Paused,
        _ => PlaybackState::Stopped,
    }
}

/// Maps MPRIS `Player.Volume` (the sender's slider, `0.0..=1.0`) to a level, clamping out-of-range values.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Clamped to [0.0, 1.0] before scaling; NaN casts to 0"
)]
pub fn mpris_volume_to_level(volume: f64) -> VolumeLevel {
    VolumeLevel::clamped((volume.clamp(0.0, 1.0) * 100.0).round() as u8)
}

/// Maps a level to the `SetAirplayVolume` dB that puts the sender's slider at the same position.
#[must_use]
pub fn level_to_airplay_db(level: VolumeLevel) -> f64 {
    // AirPlay's slider is linear from -30 dB (bottom) to 0 dB (top).
    (f64::from(level.get()) - 100.0) * 0.3
}

/// Maps MPRIS `Position` (microseconds) to milliseconds; a negative position is unknown.
#[must_use]
pub fn mpris_position_to_ms(micros: i64) -> Option<u64> {
    u64::try_from(micros).ok().map(|micros| micros / 1_000)
}

/// Track length in milliseconds from shairport-sync's `ProgressString`.
///
/// The string is `start/current/end` RTP timestamps at 44100 per second, wrapping at `u32`.
/// shairport-sync 5.6.3 drops `mpris:length` on a track change; this string still has the span.
#[must_use]
pub fn progress_duration_ms(progress: &str) -> Option<u64> {
    let mut stamps = progress.split('/').map(|part| part.parse::<u32>().ok());
    let (Some(Some(start)), Some(Some(_)), Some(Some(end)), None) =
        (stamps.next(), stamps.next(), stamps.next(), stamps.next())
    else {
        return None;
    };
    let frames = u64::from(end.wrapping_sub(start));
    (frames > 0).then(|| frames * 1_000 / 44_100)
}

/// Parses a `file://` URI into a safe absolute local path, rejecting traversal and NUL bytes.
#[must_use]
pub fn parse_file_uri_path(uri: &str) -> Option<PathBuf> {
    let raw_path = uri
        .strip_prefix("file://localhost")
        .or_else(|| uri.strip_prefix("file://"))?;
    let decoded = percent_decode(raw_path)?;
    if decoded.contains('\0') {
        return None;
    }
    let path = PathBuf::from(decoded);
    if !path.is_absolute() {
        return None;
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return None;
    }
    Some(path)
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while let Some(&byte) = bytes.get(idx) {
        if byte == b'%' {
            let hi = hex_nibble(*bytes.get(idx + 1)?)?;
            let lo = hex_nibble(*bytes.get(idx + 2)?)?;
            out.push((hi << 4) | lo);
            idx += 3;
        } else {
            out.push(byte);
            idx += 1;
        }
    }
    String::from_utf8(out).ok()
}

const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Reads a local `file://` cover art image safely and stores it in `ArtworkStore`.
///
/// Fails closed when `allowed_dir` is `None`, checks canonical directory containment, opens once
/// with `O_NOFOLLOW`, validates `fstat`, and enforces a bounded read (`MAX_ARTWORK_BYTES`) plus
/// raster magic-byte detection.
pub async fn load_local_artwork(
    artwork: &ArtworkStore,
    source: SourceId,
    art_url: &str,
    allowed_dir: Option<&Path>,
) -> Option<ArtworkKey> {
    let dir = allowed_dir?;
    let parsed = parse_file_uri_path(art_url)?;
    let canonical_dir = tokio::fs::canonicalize(dir).await.ok()?;
    let canonical = tokio::fs::canonicalize(&parsed).await.ok()?;
    if !canonical.starts_with(&canonical_dir) {
        return None;
    }

    let mut open_opts = tokio::fs::OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    open_opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);

    let file = open_opts.open(&canonical).await.ok()?;
    let metadata = file.metadata().await.ok()?;
    if !metadata.is_file() || metadata.len() > MAX_ARTWORK_BYTES as u64 {
        return None;
    }

    let mut bytes = Vec::new();
    let max_plus_one = (MAX_ARTWORK_BYTES as u64).saturating_add(1);
    file.take(max_plus_one).read_to_end(&mut bytes).await.ok()?;
    if bytes.len() > MAX_ARTWORK_BYTES {
        return None;
    }

    let content_type = detect_image_content_type(&bytes)?;
    Some(artwork.put(source, content_type, bytes))
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::time::Duration;

    use futures_util::StreamExt;
    use tokio::sync::{mpsc, watch};
    use tracing::{debug, info, warn};
    use zbus::proxy::{CacheProperties, PropertyStream};
    use zbus::{Connection, OwnedVariant, proxy};

    use super::{
        AirPlayConfig, ArtworkHold, DbusBus, level_to_airplay_db, load_local_artwork,
        map_mpris_playback_status, mpris_position_to_ms, mpris_volume_to_level,
        progress_duration_ms,
    };
    use crate::adapters::sleep_or_shutdown;
    use crate::artwork::ArtworkStore;
    use crate::model::{PlaybackState, SourceCapabilities, SourceId, TrackMetadata};
    use crate::source::{SourceCommand, SourceEvent};
    use tokio::time::Instant;

    #[proxy(
        interface = "org.gnome.ShairportSync",
        default_service = "org.gnome.ShairportSync",
        default_path = "/org/gnome/ShairportSync"
    )]
    trait ShairportSync {
        #[zbus(property)]
        fn active(&self) -> zbus::Result<bool>;

        fn drop_session(&self) -> zbus::Result<()>;
    }

    #[proxy(
        interface = "org.gnome.ShairportSync.RemoteControl",
        default_service = "org.gnome.ShairportSync",
        default_path = "/org/gnome/ShairportSync"
    )]
    trait RemoteControl {
        fn set_airplay_volume(&self, volume: f64) -> zbus::Result<()>;

        /// `start/current/end` RTP timestamps of the current track.
        #[zbus(property)]
        fn progress_string(&self) -> zbus::Result<String>;
    }

    #[proxy(
        interface = "org.mpris.MediaPlayer2.Player",
        default_service = "org.mpris.MediaPlayer2.ShairportSync",
        default_path = "/org/mpris/MediaPlayer2"
    )]
    trait MprisPlayer {
        #[zbus(property)]
        fn playback_status(&self) -> zbus::Result<String>;

        #[zbus(property)]
        fn metadata(&self) -> zbus::Result<HashMap<String, OwnedVariant>>;

        /// Elapsed time in microseconds. shairport-sync emits no change signal while it advances.
        #[zbus(property)]
        fn position(&self) -> zbus::Result<i64>;

        /// Sender slider position, reported even with `ignore_volume_control = "yes"`.
        #[zbus(property)]
        fn volume(&self) -> zbus::Result<f64>;

        #[zbus(property)]
        fn can_play(&self) -> zbus::Result<bool>;

        #[zbus(property)]
        fn can_pause(&self) -> zbus::Result<bool>;

        #[zbus(property)]
        fn can_go_next(&self) -> zbus::Result<bool>;

        #[zbus(property)]
        fn can_go_previous(&self) -> zbus::Result<bool>;

        fn play(&self) -> zbus::Result<()>;
        fn pause(&self) -> zbus::Result<()>;
        fn play_pause(&self) -> zbus::Result<()>;
        fn next(&self) -> zbus::Result<()>;
        fn previous(&self) -> zbus::Result<()>;
    }

    async fn connect_bus(bus: DbusBus) -> Result<Connection, String> {
        let result = match bus {
            DbusBus::Session => Connection::session().await,
            DbusBus::System => Connection::system().await,
        };
        result.map_err(|err| format!("failed to connect to {bus:?} D-Bus: {err}"))
    }

    pub(super) async fn send_command(bus: DbusBus, command: SourceCommand) -> Result<(), String> {
        let conn = connect_bus(bus).await?;
        match command {
            // AirPlay cannot be disabled or paired, so the Coordinator never sends these.
            SourceCommand::SetEnabled(_) | SourceCommand::OpenPairing(_) => Ok(()),
            SourceCommand::PauseOrDrop => {
                let proxy = ShairportSyncProxy::new(&conn)
                    .await
                    .map_err(|err| format!("shairport-sync D-Bus proxy error: {err}"))?;
                proxy
                    .drop_session()
                    .await
                    .map_err(|err| format!("shairport-sync DropSession failed: {err}"))
            }
            SourceCommand::SetVolume(level) => {
                let remote = RemoteControlProxy::new(&conn)
                    .await
                    .map_err(|err| format!("shairport-sync RemoteControl proxy error: {err}"))?;
                remote
                    .set_airplay_volume(level_to_airplay_db(level))
                    .await
                    .map_err(|err| format!("shairport-sync SetAirplayVolume failed: {err}"))
            }
            SourceCommand::Play
            | SourceCommand::Pause
            | SourceCommand::PlayPause
            | SourceCommand::Next
            | SourceCommand::Previous => {
                let player = MprisPlayerProxy::new(&conn)
                    .await
                    .map_err(|err| format!("shairport-sync MPRIS proxy error: {err}"))?;
                let res = match command {
                    SourceCommand::Play => player.play().await,
                    SourceCommand::Pause => player.pause().await,
                    SourceCommand::PlayPause => player.play_pause().await,
                    SourceCommand::Next => player.next().await,
                    SourceCommand::Previous => player.previous().await,
                    SourceCommand::PauseOrDrop
                    | SourceCommand::SetVolume(_)
                    | SourceCommand::SetEnabled(_)
                    | SourceCommand::OpenPairing(_) => Ok(()),
                };
                res.map_err(|err| format!("shairport-sync MPRIS command failed: {err}"))
            }
        }
    }

    pub(super) async fn run_supervisor(
        config: AirPlayConfig,
        artwork: ArtworkStore,
        events: mpsc::Sender<SourceEvent>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let mut backoff = Duration::from_millis(500);
        let mut was_available = false;

        loop {
            if *shutdown.borrow() {
                break;
            }

            match monitor_once(
                &config,
                &artwork,
                &events,
                &mut shutdown,
                &mut was_available,
            )
            .await
            {
                Ok(()) => break,
                Err(err) => {
                    debug!(error = %err, "shairport-sync D-Bus monitor disconnected");
                }
            }

            if was_available {
                was_available = false;
                let _ = events
                    .send(SourceEvent::AvailabilityChanged {
                        source: SourceId::Airplay,
                        available: false,
                        capabilities: SourceCapabilities::default(),
                    })
                    .await;
            }

            if !sleep_or_shutdown(backoff, &mut shutdown).await {
                break;
            }
            backoff = (backoff * 2).min(Duration::from_secs(5));
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one D-Bus session loop; split when it next changes"
    )]
    async fn monitor_once(
        config: &AirPlayConfig,
        artwork: &ArtworkStore,
        events: &mpsc::Sender<SourceEvent>,
        shutdown: &mut watch::Receiver<bool>,
        was_available: &mut bool,
    ) -> Result<(), String> {
        let conn = connect_bus(config.bus).await?;
        // Cached proxies drive PropertiesChanged streams; uncached proxies always query D-Bus live.
        let native = ShairportSyncProxy::new(&conn)
            .await
            .map_err(|err| format!("shairport-sync proxy init failed: {err}"))?;
        let native_live = ShairportSyncProxy::builder(&conn)
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .map_err(|err| format!("shairport-sync live proxy init failed: {err}"))?;
        let player = MprisPlayerProxy::new(&conn)
            .await
            .map_err(|err| format!("shairport-sync MPRIS init failed: {err}"))?;
        let player_live = MprisPlayerProxy::builder(&conn)
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .map_err(|err| format!("shairport-sync MPRIS live init failed: {err}"))?;
        let remote = RemoteControlProxy::new(&conn)
            .await
            .map_err(|err| format!("shairport-sync RemoteControl init failed: {err}"))?;
        let remote_live = RemoteControlProxy::builder(&conn)
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .map_err(|err| format!("shairport-sync RemoteControl live init failed: {err}"))?;

        // Subscribe to owner changes before the initial live probe so a quick exit is never missed.
        let mut owner_stream = native
            .inner()
            .receive_owner_changed()
            .await
            .map_err(|err| format!("failed to watch shairport-sync D-Bus owner: {err}"))?;
        let mut active_stream = native.receive_active_changed().await;
        let mut status_stream = player.receive_playback_status_changed().await;
        let mut meta_stream = player.receive_metadata_changed().await;
        let mut can_play_stream = player.receive_can_play_changed().await;
        let mut can_pause_stream = player.receive_can_pause_changed().await;
        let mut can_next_stream = player.receive_can_go_next_changed().await;
        let mut can_prev_stream = player.receive_can_go_previous_changed().await;
        let mut volume_stream = player.receive_volume_changed().await;
        let mut progress_stream = remote.receive_progress_string_changed().await;

        let mut is_active = native_live
            .active()
            .await
            .map_err(|err| format!("shairport-sync not reachable on D-Bus: {err}"))?;
        // A session's first volume report is its connect level, which Cantina overrides with its own.
        // Starting mid-session counts too: the volume stream first yields the current value.
        let mut volume_initial = is_active;

        info!(bus = ?config.bus, active = is_active, "connected to shairport-sync D-Bus");
        let mut last_caps = read_capabilities(&player_live).await;
        *was_available = true;
        let _ = events
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Airplay,
                available: true,
                capabilities: last_caps,
            })
            .await;

        // The last track sent, kept so the position poll does not re-read the cover art.
        let mut track = None;
        let mut art_hold = ArtworkHold::default();
        let mut playing = sync_player_state(
            &player_live,
            &remote_live,
            is_active,
            &mut last_caps,
            &mut track,
            config,
            artwork,
            events,
        )
        .await;

        // MPRIS `Position` changes without a signal, so poll it while playing.
        let mut position_tick = tokio::time::interval(Duration::from_secs(1));
        position_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut health_tick = tokio::time::interval(Duration::from_secs(5));
        health_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                // Handle `Active` before the volume report that follows it, so the session's first
                // report is the one marked initial.
                biased;
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                }
                maybe_owner = owner_stream.next() => {
                    match maybe_owner {
                        Some(Some(_)) => {}
                        Some(None) => {
                            warn!("shairport-sync D-Bus owner vanished");
                            return Err("shairport-sync owner lost".into());
                        }
                        None => return Err("shairport-sync owner stream ended".into()),
                    }
                }
                maybe_active = active_stream.next() => {
                    let Some(prop) = maybe_active else {
                        return Err("active property stream ended".into());
                    };
                    let active = prop.get().await.unwrap_or(false);
                    volume_initial |= active && !is_active;
                    is_active = active;
                    art_hold.take();
                    playing = sync_player_state(
                        &player_live,
                        &remote_live,
                        is_active,
                        &mut last_caps,
                        &mut track,
                        config,
                        artwork,
                        events,
                    )
                    .await;
                }
                maybe_status = status_stream.next() => {
                    let Some(prop) = maybe_status else {
                        return Err("playback_status stream ended".into());
                    };
                    if !is_active {
                        continue;
                    }
                    if let Ok(status) = prop.get().await {
                        let state = map_mpris_playback_status(&status);
                        playing = state == PlaybackState::Playing;
                        let _ = events
                            .send(SourceEvent::PlaybackChanged {
                                source: SourceId::Airplay,
                                state,
                            })
                            .await;
                    }
                }
                maybe_meta = meta_stream.next() => {
                    let Some(prop) = maybe_meta else {
                        return Err("metadata stream ended".into());
                    };
                    if !is_active {
                        continue;
                    }
                    if let Ok(map) = prop.get().await {
                        let next = extract_mpris_track(&map, &remote_live, config, artwork).await;
                        if !art_hold.offer(next.as_ref(), Instant::now()) {
                            track = next;
                            send_track(&player_live, &mut track, events).await;
                        }
                    }
                }
                () = tokio::time::sleep_until(art_hold.deadline().unwrap_or_else(Instant::now)),
                    if art_hold.deadline().is_some() =>
                {
                    track = art_hold.take();
                    send_track(&player_live, &mut track, events).await;
                }
                maybe_volume = volume_stream.next() => {
                    let Some(prop) = maybe_volume else {
                        return Err("volume stream ended".into());
                    };
                    if !is_active {
                        continue;
                    }
                    if let Ok(volume) = prop.get().await {
                        let _ = events
                            .send(SourceEvent::VolumeChanged {
                                source: SourceId::Airplay,
                                level: mpris_volume_to_level(volume),
                                initial: std::mem::take(&mut volume_initial),
                            })
                            .await;
                    }
                }
                cap_ok = next_capability_change(
                    &mut can_play_stream,
                    &mut can_pause_stream,
                    &mut can_next_stream,
                    &mut can_prev_stream,
                ) => {
                    if !cap_ok {
                        return Err("capability property stream ended".into());
                    }
                    refresh_capabilities(&player_live, &mut last_caps, events).await;
                }
                maybe_progress = progress_stream.next() => {
                    if maybe_progress.is_none() {
                        return Err("progress string stream ended".into());
                    }
                    // shairport-sync may send the new track's progress after its metadata.
                    if is_active && refresh_fallback_duration(&player_live, &remote_live, &mut track).await {
                        send_track(&player_live, &mut track, events).await;
                    }
                }
                _ = position_tick.tick(), if playing && track.is_some() => {
                    send_track(&player_live, &mut track, events).await;
                }
                _ = health_tick.tick() => {
                    if let Err(err) = native_live.active().await {
                        warn!(error = %err, "shairport-sync health probe failed");
                        return Err(format!("health probe failed: {err}"));
                    }
                }
            }
        }
    }

    async fn next_capability_change(
        can_play: &mut PropertyStream<'_, bool>,
        can_pause: &mut PropertyStream<'_, bool>,
        can_next: &mut PropertyStream<'_, bool>,
        can_prev: &mut PropertyStream<'_, bool>,
    ) -> bool {
        tokio::select! {
            ev = can_play.next() => ev.is_some(),
            ev = can_pause.next() => ev.is_some(),
            ev = can_next.next() => ev.is_some(),
            ev = can_prev.next() => ev.is_some(),
        }
    }

    async fn read_capabilities(player_live: &MprisPlayerProxy<'_>) -> SourceCapabilities {
        let can_play = player_live.can_play().await.unwrap_or(false);
        let can_pause = player_live.can_pause().await.unwrap_or(false);
        let can_next = player_live.can_go_next().await.unwrap_or(false);
        let can_previous = player_live.can_go_previous().await.unwrap_or(false);
        SourceCapabilities {
            can_play_pause: can_play || can_pause,
            can_next,
            can_previous,
        }
    }

    async fn refresh_capabilities(
        player_live: &MprisPlayerProxy<'_>,
        last_caps: &mut SourceCapabilities,
        events: &mpsc::Sender<SourceEvent>,
    ) {
        let caps = read_capabilities(player_live).await;
        if caps != *last_caps {
            *last_caps = caps;
            let _ = events
                .send(SourceEvent::AvailabilityChanged {
                    source: SourceId::Airplay,
                    available: true,
                    capabilities: caps,
                })
                .await;
        }
    }

    /// Refreshes `track`'s position from MPRIS and sends it.
    async fn send_track(
        player_live: &MprisPlayerProxy<'_>,
        track: &mut Option<TrackMetadata>,
        events: &mpsc::Sender<SourceEvent>,
    ) {
        if let Some(meta) = track.as_mut() {
            meta.position_ms = player_live
                .position()
                .await
                .ok()
                .and_then(mpris_position_to_ms);
        }
        let _ = events
            .send(SourceEvent::MetadataChanged {
                source: SourceId::Airplay,
                track: track.clone(),
            })
            .await;
    }

    /// Sends the current track and playback state; returns whether the session is playing.
    #[expect(
        clippy::too_many_arguments,
        reason = "Loop state is borrowed from monitor_once; a struct would only rename it"
    )]
    async fn sync_player_state(
        player_live: &MprisPlayerProxy<'_>,
        remote_live: &RemoteControlProxy<'_>,
        active: bool,
        last_caps: &mut SourceCapabilities,
        track: &mut Option<TrackMetadata>,
        config: &AirPlayConfig,
        artwork: &ArtworkStore,
        events: &mpsc::Sender<SourceEvent>,
    ) -> bool {
        refresh_capabilities(player_live, last_caps, events).await;

        if !active {
            *track = None;
            let _ = events
                .send(SourceEvent::MetadataChanged {
                    source: SourceId::Airplay,
                    track: None,
                })
                .await;
            let _ = events
                .send(SourceEvent::PlaybackChanged {
                    source: SourceId::Airplay,
                    state: PlaybackState::Stopped,
                })
                .await;
            return false;
        }

        if let Ok(map) = player_live.metadata().await {
            *track = extract_mpris_track(&map, remote_live, config, artwork).await;
            send_track(player_live, track, events).await;
        }

        let state = player_live
            .playback_status()
            .await
            .map_or(PlaybackState::Playing, |raw| {
                map_mpris_playback_status(&raw)
            });
        let _ = events
            .send(SourceEvent::PlaybackChanged {
                source: SourceId::Airplay,
                state,
            })
            .await;
        state == PlaybackState::Playing
    }

    fn mpris_length_ms(map: &HashMap<String, OwnedVariant>) -> Option<u64> {
        map.get("mpris:length")
            .and_then(|val| {
                u64::try_from(val)
                    .ok()
                    .or_else(|| i64::try_from(val).ok().and_then(|v| u64::try_from(v).ok()))
            })
            .map(|micros| micros / 1_000)
    }

    async fn progress_fallback_ms(remote_live: &RemoteControlProxy<'_>) -> Option<u64> {
        let progress = remote_live.progress_string().await.ok()?;
        progress_duration_ms(&progress)
    }

    /// Re-derives `track`'s length from `ProgressString` when MPRIS has none; returns whether it changed.
    async fn refresh_fallback_duration(
        player_live: &MprisPlayerProxy<'_>,
        remote_live: &RemoteControlProxy<'_>,
        track: &mut Option<TrackMetadata>,
    ) -> bool {
        let Some(meta) = track.as_mut() else {
            return false;
        };
        let map = player_live.metadata().await.unwrap_or_default();
        if mpris_length_ms(&map).is_some() {
            return false;
        }
        let duration_ms = progress_fallback_ms(remote_live).await;
        let changed = meta.duration_ms != duration_ms;
        meta.duration_ms = duration_ms;
        changed
    }

    async fn extract_mpris_track(
        map: &HashMap<String, OwnedVariant>,
        remote_live: &RemoteControlProxy<'_>,
        config: &AirPlayConfig,
        artwork: &ArtworkStore,
    ) -> Option<TrackMetadata> {
        let title = map
            .get("xesam:title")
            .and_then(|val| <&str>::try_from(val).ok())
            .unwrap_or_default()
            .to_owned();
        let artist = map
            .get("xesam:artist")
            .and_then(|val| Vec::<String>::try_from(val.try_clone().ok()?).ok())
            .map(|items| items.join(", "))
            .unwrap_or_default();
        let album = map
            .get("xesam:album")
            .and_then(|val| <&str>::try_from(val).ok())
            .unwrap_or_default()
            .to_owned();

        if title.is_empty() && artist.is_empty() && album.is_empty() {
            return None;
        }

        let duration_ms = match mpris_length_ms(map) {
            Some(ms) => Some(ms),
            None => progress_fallback_ms(remote_live).await,
        };

        let artwork = match map
            .get("mpris:artUrl")
            .and_then(|val| <&str>::try_from(val).ok())
        {
            Some(art_url) => {
                load_local_artwork(
                    artwork,
                    SourceId::Airplay,
                    art_url,
                    config.cover_art_dir.as_deref(),
                )
                .await
            }
            None => None,
        };

        Some(TrackMetadata {
            title,
            artist,
            album,
            duration_ms,
            position_ms: None,
            artwork,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TINY_JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];

    #[test]
    fn parses_file_uris_and_blocks_traversal() {
        assert_eq!(
            parse_file_uri_path("file:///run/user/1000/shairport-sync/coverart/cover%201.jpg"),
            Some(PathBuf::from(
                "/run/user/1000/shairport-sync/coverart/cover 1.jpg"
            ))
        );
        assert_eq!(parse_file_uri_path("file:///tmp/../etc/passwd"), None);
        assert_eq!(parse_file_uri_path("http://example.com/art.jpg"), None);
        assert_eq!(parse_file_uri_path("file://relative/path.jpg"), None);
    }

    fn airplay_track(art: Option<&str>) -> TrackMetadata {
        TrackMetadata {
            title: "Zombie".into(),
            artist: "The Cranberries".into(),
            album: String::new(),
            duration_ms: None,
            position_ms: None,
            artwork: art.map(|hash| ArtworkKey::new(SourceId::Airplay, hash)),
        }
    }

    #[test]
    fn artwork_hold_waits_for_the_cover_shairport_sends_next() {
        let start = Instant::now();
        let mut hold = ArtworkHold::default();

        // Observed on the Pi: cover-less update, then the same update with the cover ~30 ms later.
        assert!(hold.offer(Some(&airplay_track(None)), start));
        assert_eq!(hold.deadline(), Some(start + ArtworkHold::SETTLE));
        assert!(!hold.offer(
            Some(&airplay_track(Some("cover"))),
            start + Duration::from_millis(30)
        ));
        assert_eq!(hold.deadline(), None);
    }

    #[test]
    fn artwork_hold_keeps_the_first_deadline_and_sends_the_latest_track() {
        let start = Instant::now();
        let mut hold = ArtworkHold::default();
        let mut later = airplay_track(None);
        later.title = "Linger".into();

        assert!(hold.offer(Some(&airplay_track(None)), start));
        assert!(hold.offer(Some(&later), start + Duration::from_millis(100)));
        assert_eq!(hold.deadline(), Some(start + ArtworkHold::SETTLE));
        assert_eq!(hold.take(), Some(later));
        assert_eq!(hold.deadline(), None);
    }

    #[test]
    fn artwork_hold_sends_no_track_at_once_and_drops_a_held_one() {
        let start = Instant::now();
        let mut hold = ArtworkHold::default();

        assert!(hold.offer(Some(&airplay_track(None)), start));
        assert!(!hold.offer(None, start));
        assert_eq!(hold.take(), None);
    }

    #[test]
    fn maps_mpris_playback_states() {
        assert_eq!(map_mpris_playback_status("Playing"), PlaybackState::Playing);
        assert_eq!(map_mpris_playback_status("Paused"), PlaybackState::Paused);
        assert_eq!(map_mpris_playback_status("Stopped"), PlaybackState::Stopped);
        assert_eq!(map_mpris_playback_status("Unknown"), PlaybackState::Stopped);
    }

    #[test]
    fn maps_sender_slider_to_level_and_back_to_airplay_db() {
        assert_eq!(mpris_volume_to_level(0.0).get(), 0);
        assert_eq!(mpris_volume_to_level(0.333_333).get(), 33);
        assert_eq!(mpris_volume_to_level(0.0625).get(), 6);
        assert_eq!(mpris_volume_to_level(0.996).get(), 100);
        assert_eq!(mpris_volume_to_level(1.0).get(), 100);
        assert_eq!(mpris_volume_to_level(1.5).get(), 100);
        assert_eq!(mpris_volume_to_level(-0.2).get(), 0);
        assert_eq!(mpris_volume_to_level(f64::NAN).get(), 0);

        assert!((level_to_airplay_db(VolumeLevel::MIN) - -30.0).abs() < f64::EPSILON);
        assert!((level_to_airplay_db(VolumeLevel::clamped(60)) - -12.0).abs() < 1e-9);
        assert!(level_to_airplay_db(VolumeLevel::MAX).abs() < f64::EPSILON);
    }

    #[test]
    fn derives_track_length_from_progress_string() {
        // Observed on the Pi for a 3:06 track whose MPRIS metadata had no `mpris:length`.
        assert_eq!(
            progress_duration_ms("116985580/116991743/125230516"),
            Some(186_960)
        );
        // RTP timestamps wrap around u32.
        assert_eq!(
            progress_duration_ms("4294962296/4294962296/39100"),
            Some(1_000)
        );
        assert_eq!(progress_duration_ms("5/5/5"), None);
        assert_eq!(progress_duration_ms(""), None);
        assert_eq!(progress_duration_ms("1/2"), None);
        assert_eq!(progress_duration_ms("a/b/c"), None);
    }

    #[test]
    fn maps_mpris_position_micros_to_ms() {
        assert_eq!(mpris_position_to_ms(27_737_691), Some(27_737));
        assert_eq!(mpris_position_to_ms(0), Some(0));
        assert_eq!(mpris_position_to_ms(-1), None);
    }

    #[tokio::test]
    async fn load_local_artwork_fails_closed_and_blocks_outside_and_symlinks() {
        let base =
            std::env::temp_dir().join(format!("cantina-airplay-test-{}", std::process::id()));
        let allowed = base.join("coverart");
        let outside = base.join("outside");
        tokio::fs::create_dir_all(&allowed).await.unwrap();
        tokio::fs::create_dir_all(&outside).await.unwrap();

        let good_file = allowed.join("cover.jpg");
        let bad_file = outside.join("secret.jpg");
        tokio::fs::write(&good_file, TINY_JPEG).await.unwrap();
        tokio::fs::write(&bad_file, TINY_JPEG).await.unwrap();

        let artwork = ArtworkStore::new();
        let good_uri = format!("file://{}", good_file.display());
        let bad_uri = format!("file://{}", bad_file.display());

        // Fails closed when allowed_dir is None.
        assert_eq!(
            load_local_artwork(&artwork, SourceId::Airplay, &good_uri, None).await,
            None
        );

        let loaded = load_local_artwork(&artwork, SourceId::Airplay, &good_uri, Some(&allowed))
            .await
            .unwrap();
        assert_eq!(loaded.source(), SourceId::Airplay);
        assert!(artwork.get(&loaded).is_some());

        assert_eq!(
            load_local_artwork(&artwork, SourceId::Airplay, &bad_uri, Some(&allowed)).await,
            None
        );

        #[cfg(unix)]
        {
            let link = allowed.join("escape.jpg");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&bad_file, &link).unwrap();
            let link_uri = format!("file://{}", link.display());
            assert_eq!(
                load_local_artwork(&artwork, SourceId::Airplay, &link_uri, Some(&allowed)).await,
                None
            );
        }

        let _ = tokio::fs::remove_dir_all(&base).await;
    }
}
