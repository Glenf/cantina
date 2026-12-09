//! Bluetooth Source: the `BlueZ` controller and the phones playing through it.
//!
//! Keeps the controller's power and connectable state matching the enabled state the Coordinator
//! sends, reports whether the controller can be used at all, and reports and controls the
//! connected phone's playback.

use crate::model::{PlaybackState, SourceCapabilities, TrackMetadata, VolumeLevel};

/// The `Adapter1` state the adapter reconciles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observed {
    pub powered: bool,
    pub connectable: bool,
    /// rfkill blocks the controller; `BlueZ` refuses to power it, so the Source is unavailable.
    pub blocked: bool,
}

impl Observed {
    /// Builds the observation from `Adapter1`'s `Powered`, `Connectable` and `PowerState`.
    #[must_use]
    pub fn new(powered: bool, connectable: bool, power_state: &str) -> Self {
        Self {
            powered,
            connectable,
            blocked: power_state == "off-blocked",
        }
    }
}

/// One step towards the desired state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    PowerOn,
    MakeConnectable,
    DisconnectDevices,
    PowerOff,
}

/// The next steps that bring `observed` towards `enabled`. Each step changes a property, and the
/// change triggers the next plan, so a plan only covers what the current observation shows.
#[must_use]
pub const fn plan(enabled: bool, observed: Observed) -> &'static [Action] {
    if observed.blocked {
        &[]
    } else if enabled && !observed.powered {
        &[Action::PowerOn]
    } else if enabled && !observed.connectable {
        &[Action::MakeConnectable]
    } else if !enabled && observed.powered {
        &[Action::DisconnectDevices, Action::PowerOff]
    } else {
        &[]
    }
}

/// What `BlueZ` shows for one connected phone: its audio stream and its AVRCP player, if any.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Phone {
    /// The `Device1` object path. It holds the phone's address, so it is never logged.
    pub device: String,
    /// `MediaTransport1.State` is `active`: audio is flowing to Cantina.
    pub streaming: bool,
    pub player: Option<Player>,
    /// `None` while the phone reports no AVRCP absolute volume.
    pub volume: Option<Volume>,
}

/// A phone's AVRCP absolute volume on one `MediaTransport1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Volume {
    /// The transport object path. It holds the phone's address, so it is never logged.
    pub transport: String,
    /// `MediaTransport1.Volume`, `0..=127`.
    pub avrcp: u16,
}

/// Maps the phone's AVRCP volume (`0..=127`) to a level. Exact inverse of [`level_to_avrcp`], so a
/// level Cantina writes comes back as the same level.
#[must_use]
pub fn avrcp_to_level(avrcp: u16) -> VolumeLevel {
    let level = (u32::from(avrcp) * 100 + 63) / 127;
    VolumeLevel::clamped(u8::try_from(level).unwrap_or(100))
}

/// Maps a level to the AVRCP volume that puts the phone's slider at the same position.
#[must_use]
pub fn level_to_avrcp(level: VolumeLevel) -> u16 {
    (u16::from(level.get()) * 127 + 50) / 100
}

/// The `VolumeChanged` to send when the phone's volume goes from `last` to `now`, as
/// `(level, initial)`. A new transport is a new connection, so its first reading is initial.
///
/// While `settling` (just after connecting) every reading is initial: an iPhone sends its own
/// remembered volume about 2 s after connecting, which must not override Cantina's level.
#[must_use]
pub fn volume_report(
    last: Option<&Volume>,
    now: Option<&Volume>,
    settling: bool,
) -> Option<(VolumeLevel, bool)> {
    let now = now.filter(|&now| last != Some(now))?;
    let initial = settling || last.is_none_or(|last| last.transport != now.transport);
    Some((avrcp_to_level(now.avrcp), initial))
}

/// A phone's `MediaPlayer1`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Player {
    pub path: String,
    /// `MediaPlayer1.Status`: `playing`, `paused`, `stopped`, `forward-seek`, `reverse-seek` or `error`.
    pub status: String,
    pub track: Option<TrackMetadata>,
}

impl Phone {
    /// `Playing` only while audio flows and the phone has not said it paused: a player can say
    /// `playing` with its audio routed elsewhere, and the stream outlives a pause for a moment.
    /// A connected phone is never `Stopped`, so an idle one keeps its track and the active Source.
    #[must_use]
    pub fn state(&self) -> PlaybackState {
        if self.streaming && self.player.as_ref().is_none_or(|p| p.status != "paused") {
            PlaybackState::Playing
        } else {
            PlaybackState::Paused
        }
    }
}

/// The phone the Source reports: the newest to start playing, else one still playing (`current`
/// first), else `current`, else any. `was_playing` holds the devices playing at the last look.
#[must_use]
pub fn select<'a>(
    phones: &'a [Phone],
    current: Option<&str>,
    was_playing: &[String],
) -> Option<&'a Phone> {
    let is_current = |p: &&Phone| Some(p.device.as_str()) == current;
    let mut playing = phones
        .iter()
        .filter(|p| p.state() == PlaybackState::Playing);
    playing
        .clone()
        .find(|p| !was_playing.contains(&p.device))
        .or_else(|| playing.clone().find(is_current))
        .or_else(|| playing.next())
        .or_else(|| phones.iter().find(is_current))
        .or_else(|| phones.first())
}

/// The playback state, track and controls the Source reports for `phone`; `None` means no phone.
#[must_use]
pub fn report(phone: Option<&Phone>) -> (PlaybackState, Option<TrackMetadata>, SourceCapabilities) {
    let Some(phone) = phone else {
        return (PlaybackState::Stopped, None, SourceCapabilities::default());
    };
    let has_player = phone.player.is_some();
    let capabilities = SourceCapabilities {
        can_play_pause: has_player,
        can_next: has_player,
        can_previous: has_player,
    };
    let track = phone.player.as_ref().and_then(|p| p.track.clone());
    (phone.state(), track, capabilities)
}

#[cfg(target_os = "linux")]
pub use linux::BluetoothAdapter;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::{BTreeMap, HashMap};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use futures_util::StreamExt;
    use tokio::sync::{mpsc, watch};
    use tracing::{debug, info, warn};
    use zbus::fdo::{ManagedObjects, ObjectManagerProxy};
    use zbus::proxy::CacheProperties;
    use zbus::{Connection, MessageStream, OwnedObjectPath, OwnedVariant, proxy};

    use super::{
        Action, Observed, Phone, Player, Volume, level_to_avrcp, plan, report, select,
        volume_report,
    };
    use crate::adapters::sleep_or_shutdown;
    use crate::model::{PlaybackState, SourceCapabilities, SourceId, TrackMetadata, VolumeLevel};
    use crate::source::{BoxFuture, SourceAdapter, SourceCommand, SourceEvent};

    const BLUEZ: &str = "org.bluez";
    const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
    const DEVICE_IFACE: &str = "org.bluez.Device1";
    const TRANSPORT_IFACE: &str = "org.bluez.MediaTransport1";
    const PLAYER_IFACE: &str = "org.bluez.MediaPlayer1";

    /// How long a phone has to honour a handoff pause before it is disconnected.
    const DROP_GRACE: Duration = Duration::from_secs(3);
    /// How long after a phone connects its volume reports count as part of connecting.
    const VOLUME_SETTLE: Duration = Duration::from_secs(5);

    type Props = HashMap<String, OwnedVariant>;

    #[proxy(interface = "org.bluez.Adapter1", default_service = "org.bluez")]
    trait Adapter1 {
        #[zbus(property)]
        fn set_powered(&self, value: bool) -> zbus::Result<()>;
        #[zbus(property)]
        fn set_connectable(&self, value: bool) -> zbus::Result<()>;
    }

    #[proxy(interface = "org.bluez.Device1", default_service = "org.bluez")]
    trait Device1 {
        fn disconnect(&self) -> zbus::Result<()>;
    }

    #[proxy(interface = "org.bluez.MediaTransport1", default_service = "org.bluez")]
    trait MediaTransport1 {
        /// Writing it sends the level to the phone over AVRCP.
        #[zbus(property)]
        fn set_volume(&self, value: u16) -> zbus::Result<()>;
    }

    #[proxy(interface = "org.bluez.MediaPlayer1", default_service = "org.bluez")]
    trait MediaPlayer1 {
        fn play(&self) -> zbus::Result<()>;
        fn pause(&self) -> zbus::Result<()>;
        fn next(&self) -> zbus::Result<()>;
        fn previous(&self) -> zbus::Result<()>;
    }

    /// The phone the Source reports, with the connection that reaches it.
    #[derive(Debug, Clone)]
    struct Target {
        conn: Connection,
        phone: Phone,
    }

    /// Bluetooth receiver adapter for `BlueZ` on the system bus. It runs all the time, so `BlueZ`
    /// stays managed after bluetoothd or Cantina restarts.
    #[derive(Debug)]
    pub struct BluetoothAdapter {
        /// `None` until the Coordinator sends the desired state; nothing is changed before that.
        desired: watch::Sender<Option<bool>>,
        /// Kept current by the supervisor; `None` while no phone is connected.
        target: watch::Sender<Option<Target>>,
    }

    impl BluetoothAdapter {
        /// Creates the adapter and spawns its `BlueZ` supervisor bound to `shutdown`.
        #[must_use]
        pub fn spawn(
            events: mpsc::Sender<SourceEvent>,
            shutdown: watch::Receiver<bool>,
        ) -> Arc<Self> {
            let (desired, desired_rx) = watch::channel(None);
            let target = watch::Sender::new(None);
            tokio::spawn(run_supervisor(desired_rx, target.clone(), events, shutdown));
            Arc::new(Self { desired, target })
        }
    }

    impl SourceAdapter for BluetoothAdapter {
        fn can_disable(&self) -> bool {
            true
        }

        fn send_command(&self, command: SourceCommand) -> BoxFuture<'_, Result<(), String>> {
            match command {
                SourceCommand::SetEnabled(enabled) => {
                    self.desired.send_replace(Some(enabled));
                    Box::pin(async { Ok(()) })
                }
                SourceCommand::SetVolume(level) => {
                    Box::pin(set_volume(level, self.target.borrow().clone()))
                }
                _ => Box::pin(phone_command(command, self.target.subscribe())),
            }
        }
    }

    /// Moves the reported phone's slider to `level`; nothing to do without one. `BlueZ` reports
    /// the written value back, which maps to the same level, so the Coordinator ignores the echo.
    async fn set_volume(level: VolumeLevel, target: Option<Target>) -> Result<(), String> {
        let Some((conn, volume)) = target.and_then(|t| Some((t.conn, t.phone.volume?))) else {
            return Ok(());
        };
        MediaTransport1Proxy::builder(&conn)
            .path(volume.transport.as_str())
            .build()
            .await
            .map_err(|err| err.to_string())?
            .set_volume(level_to_avrcp(level))
            .await
            .map_err(|err| format!("setting the phone's volume failed: {err}"))
    }

    /// Sends a transport command or a handoff pause to the reported phone.
    async fn phone_command(
        command: SourceCommand,
        mut target: watch::Receiver<Option<Target>>,
    ) -> Result<(), String> {
        let Some(Target { conn, phone }) = target.borrow_and_update().clone() else {
            return if command == SourceCommand::PauseOrDrop {
                Ok(())
            } else {
                Err("no phone connected".into())
            };
        };
        let Some(player) = &phone.player else {
            return if command == SourceCommand::PauseOrDrop {
                disconnect(&conn, &phone.device).await
            } else {
                Err("the phone offers no playback control".into())
            };
        };
        let proxy = MediaPlayer1Proxy::builder(&conn)
            .path(player.path.as_str())
            .build()
            .await
            .map_err(|err| err.to_string())?;
        let playing = phone.state() == PlaybackState::Playing;
        let result = match command {
            SourceCommand::Pause => proxy.pause().await,
            SourceCommand::PlayPause if playing => proxy.pause().await,
            SourceCommand::Play | SourceCommand::PlayPause => proxy.play().await,
            SourceCommand::Next => proxy.next().await,
            SourceCommand::Previous => proxy.previous().await,
            SourceCommand::PauseOrDrop => {
                if let Err(err) = proxy.pause().await {
                    warn!(error = %err, "pausing the phone failed");
                }
                let still_playing = |t: &Option<Target>| {
                    t.as_ref().is_some_and(|t| {
                        t.phone.device == phone.device && t.phone.state() == PlaybackState::Playing
                    })
                };
                let ignored =
                    tokio::time::timeout(DROP_GRACE, target.wait_for(|t| !still_playing(t)))
                        .await
                        .is_err();
                if !ignored {
                    return Ok(());
                }
                info!("phone ignored the handoff pause; disconnecting it");
                return disconnect(&conn, &phone.device).await;
            }
            SourceCommand::SetVolume(_) | SourceCommand::SetEnabled(_) => Ok(()),
        };
        result.map_err(|err| format!("phone {command:?} failed: {err}"))
    }

    async fn disconnect(conn: &Connection, device: &str) -> Result<(), String> {
        Device1Proxy::builder(conn)
            .path(device)
            .build()
            .await
            .map_err(|err| err.to_string())?
            .disconnect()
            .await
            .map_err(|err| format!("disconnecting the phone failed: {err}"))
    }

    async fn run_supervisor(
        mut desired: watch::Receiver<Option<bool>>,
        target: watch::Sender<Option<Target>>,
        events: mpsc::Sender<SourceEvent>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let mut backoff = Duration::from_millis(500);
        let mut available = false;
        loop {
            match monitor_once(
                &mut desired,
                &target,
                &events,
                &mut shutdown,
                &mut available,
            )
            .await
            {
                Ok(()) => break,
                Err(err) => debug!(error = %err, "BlueZ monitor disconnected"),
            }
            target.send_replace(None);
            if available {
                available = false;
                send_availability(&events, false, SourceCapabilities::default()).await;
                // A restarted bluetoothd comes back within seconds; re-apply quickly.
                backoff = Duration::from_millis(500);
            }
            if !sleep_or_shutdown(backoff, &mut shutdown).await {
                break;
            }
            backoff = (backoff * 2).min(Duration::from_secs(5));
        }
    }

    async fn send_availability(
        events: &mpsc::Sender<SourceEvent>,
        available: bool,
        capabilities: SourceCapabilities,
    ) {
        let _ = events
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Bluetooth,
                available,
                capabilities,
            })
            .await;
    }

    fn flag(props: &Props, name: &str) -> bool {
        props
            .get(name)
            .and_then(|val| bool::try_from(val).ok())
            .unwrap_or(false)
    }

    fn text<'a>(props: &'a Props, name: &str) -> &'a str {
        props
            .get(name)
            .and_then(|val| <&str>::try_from(val).ok())
            .unwrap_or_default()
    }

    fn device_of(props: &Props) -> Option<String> {
        props
            .get("Device")
            .and_then(|val| OwnedObjectPath::try_from(val.try_clone().ok()?).ok())
            .map(|path| path.as_str().to_owned())
    }

    /// `MediaPlayer1.Track` and `Position`; `None` while the phone names no track.
    fn track(props: &Props) -> Option<TrackMetadata> {
        let track: Props = props.get("Track")?.try_clone().ok()?.try_into().ok()?;
        let (title, artist, album) = (
            text(&track, "Title"),
            text(&track, "Artist"),
            text(&track, "Album"),
        );
        if title.is_empty() && artist.is_empty() && album.is_empty() {
            return None;
        }
        let millis = |props: &Props, name: &str| {
            props
                .get(name)
                .and_then(|val| u32::try_from(val).ok())
                .map(u64::from)
        };
        Some(TrackMetadata {
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: album.to_owned(),
            duration_ms: millis(&track, "Duration").filter(|&ms| ms > 0),
            position_ms: millis(props, "Position"),
            artwork: None,
        })
    }

    /// The connected phones, read from their transports and players.
    fn phones(managed: &ManagedObjects) -> Vec<Phone> {
        let mut phones: BTreeMap<String, Phone> = BTreeMap::new();
        // Sorted so a phone with two players reports the same one every time.
        let sorted: BTreeMap<_, _> = managed.iter().map(|(k, v)| (k.as_str(), v)).collect();
        for (path, ifaces) in sorted {
            for (iface, props) in ifaces {
                let wanted = matches!(iface.as_str(), TRANSPORT_IFACE | PLAYER_IFACE);
                let Some(device) = device_of(props).filter(|_| wanted) else {
                    continue;
                };
                let phone = phones.entry(device.clone()).or_insert_with(|| Phone {
                    device,
                    ..Phone::default()
                });
                match iface.as_str() {
                    TRANSPORT_IFACE => {
                        let active = text(props, "State") == "active";
                        let avrcp = props.get("Volume").and_then(|v| u16::try_from(v).ok());
                        if let Some(avrcp) = avrcp.filter(|_| active || phone.volume.is_none()) {
                            phone.volume = Some(Volume {
                                transport: path.to_owned(),
                                avrcp,
                            });
                        }
                        phone.streaming |= active;
                    }
                    PLAYER_IFACE => {
                        let status = text(props, "Status");
                        if phone.player.as_ref().is_none_or(|p| p.status != "playing") {
                            phone.player = Some(Player {
                                path: path.to_owned(),
                                status: status.to_owned(),
                                track: track(props),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        phones.into_values().collect()
    }

    /// Watches the first `BlueZ` controller and its phones until bluetoothd goes away or the
    /// controller cannot be read, reconciling and reporting on every change. Returns `Ok` only on
    /// shutdown.
    #[expect(
        clippy::too_many_lines,
        reason = "one D-Bus session loop; split when it next changes"
    )]
    async fn monitor_once(
        desired: &mut watch::Receiver<Option<bool>>,
        target: &watch::Sender<Option<Target>>,
        events: &mpsc::Sender<SourceEvent>,
        shutdown: &mut watch::Receiver<bool>,
        available: &mut bool,
    ) -> Result<(), String> {
        let conn = Connection::system()
            .await
            .map_err(|err| format!("system D-Bus: {err}"))?;
        let objects = ObjectManagerProxy::builder(&conn)
            .destination(BLUEZ)
            .path("/")
            .build()
            .await
            .map_err(|err| format!("ObjectManager proxy: {err}"))?;
        // Subscribe before reading anything so a bluetoothd restart or a change in between is not
        // missed. Every BlueZ signal (property changes, objects added or removed) triggers a re-read.
        let mut owner_stream = objects
            .inner()
            .receive_owner_changed()
            .await
            .map_err(|err| format!("watching the BlueZ owner: {err}"))?;
        let mut signals =
            MessageStream::for_match_rule("type='signal',sender='org.bluez'", &conn, None)
                .await
                .map_err(|err| format!("watching BlueZ signals: {err}"))?;

        let adapter_path = objects
            .get_managed_objects()
            .await
            .map_err(|err| format!("BlueZ not reachable: {err}"))?
            .into_iter()
            .find_map(|(path, ifaces)| ifaces.contains_key(ADAPTER_IFACE).then_some(path))
            .ok_or("no Bluetooth controller")?;
        let adapter = Adapter1Proxy::builder(&conn)
            .path(adapter_path.clone())
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .map_err(|err| format!("Adapter1 proxy: {err}"))?;
        info!(adapter = %adapter_path, "connected to BlueZ");

        // Retries a failed step and doubles as the health probe.
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // `MediaPlayer1.Position` advances without a signal, so re-read it while playing.
        let mut position_tick = tokio::time::interval(Duration::from_secs(1));
        position_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut current: Option<String> = None;
        let mut was_playing: Vec<String> = Vec::new();
        let mut last_availability = None;
        let mut last_track = None;
        let mut last_state = None;
        let mut last_volume: Option<Volume> = None;
        let mut connected_at: Option<(String, Instant)> = None;

        loop {
            let managed = objects
                .get_managed_objects()
                .await
                .map_err(|err| err.to_string())?;
            let props = managed
                .get(&adapter_path)
                .and_then(|ifaces| ifaces.get(ADAPTER_IFACE))
                .ok_or("the Bluetooth controller went away")?;
            let observed = Observed::new(
                flag(props, "Powered"),
                flag(props, "Connectable"),
                text(props, "PowerState"),
            );

            let phones = phones(&managed);
            let phone = select(&phones, current.as_deref(), &was_playing);
            current = phone.map(|p| p.device.clone());
            was_playing = phones
                .iter()
                .filter(|p| p.state() == PlaybackState::Playing)
                .map(|p| p.device.clone())
                .collect();
            target.send_replace(phone.map(|phone| Target {
                conn: conn.clone(),
                phone: phone.clone(),
            }));
            let (state, track, capabilities) = report(phone);

            // Capabilities first and the track before the state, so a handoff shows the track.
            let availability = (!observed.blocked, capabilities);
            if last_availability != Some(availability) {
                if observed.blocked {
                    warn!("Bluetooth controller is rfkill-blocked");
                }
                *available = availability.0;
                send_availability(events, availability.0, capabilities).await;
                last_availability = Some(availability);
            }
            if last_track.as_ref() != Some(&track) {
                last_track = Some(track.clone());
                let _ = events
                    .send(SourceEvent::MetadataChanged {
                        source: SourceId::Bluetooth,
                        track,
                    })
                    .await;
            }
            if last_state != Some(state) {
                last_state = Some(state);
                debug!(?state, "phone playback");
                let _ = events
                    .send(SourceEvent::PlaybackChanged {
                        source: SourceId::Bluetooth,
                        state,
                    })
                    .await;
            }
            let volume = phone.and_then(|p| p.volume.clone());
            let transport = volume.as_ref().map(|v| &v.transport);
            if transport != connected_at.as_ref().map(|(t, _)| t) {
                connected_at = transport.map(|t| (t.clone(), Instant::now()));
            }
            let settling = connected_at
                .as_ref()
                .is_some_and(|(_, at)| at.elapsed() < VOLUME_SETTLE);
            if let Some((level, initial)) =
                volume_report(last_volume.as_ref(), volume.as_ref(), settling)
            {
                debug!(%level, initial, "phone volume");
                let _ = events
                    .send(SourceEvent::VolumeChanged {
                        source: SourceId::Bluetooth,
                        level,
                        initial,
                    })
                    .await;
            }
            last_volume = volume;

            let enabled = *desired.borrow_and_update();
            if let Some(enabled) = enabled {
                for &action in plan(enabled, observed) {
                    if let Err(err) = apply(action, &adapter, &managed, &adapter_path).await {
                        warn!(?action, error = %err, "BlueZ step failed");
                    }
                }
            }

            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                }
                owner = owner_stream.next() => {
                    if !matches!(owner, Some(Some(_))) {
                        return Err("bluetoothd left the bus".into());
                    }
                }
                changed = desired.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                }
                signal = signals.next() => {
                    if signal.is_none() {
                        return Err("BlueZ signal stream ended".into());
                    }
                }
                _ = position_tick.tick(), if state == PlaybackState::Playing => {}
                _ = tick.tick() => {}
            }
        }
    }

    async fn apply(
        action: Action,
        adapter: &Adapter1Proxy<'_>,
        managed: &ManagedObjects,
        adapter_path: &OwnedObjectPath,
    ) -> Result<(), String> {
        info!(?action, "reconciling Bluetooth controller");
        let result = match action {
            Action::PowerOn => adapter.set_powered(true).await,
            Action::MakeConnectable => adapter.set_connectable(true).await,
            Action::PowerOff => adapter.set_powered(false).await,
            Action::DisconnectDevices => {
                let prefix = format!("{}/", adapter_path.as_str());
                for (path, ifaces) in managed {
                    let connected = ifaces
                        .get(DEVICE_IFACE)
                        .is_some_and(|props| flag(props, "Connected"));
                    if !connected || !path.as_str().starts_with(&prefix) {
                        continue;
                    }
                    // The path carries the phone's address, so it is not logged.
                    if let Err(err) = disconnect(adapter.inner().connection(), path.as_str()).await
                    {
                        warn!(error = %err, "disconnecting a phone failed");
                    }
                }
                Ok(())
            }
        };
        result.map_err(|err| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn obs(powered: bool, connectable: bool) -> Observed {
        Observed {
            powered,
            connectable,
            blocked: false,
        }
    }

    #[test]
    fn enabling_powers_on_then_makes_connectable() {
        assert_eq!(plan(true, obs(false, false)), &[Action::PowerOn]);
        assert_eq!(plan(true, obs(true, false)), &[Action::MakeConnectable]);
        assert!(plan(true, obs(true, true)).is_empty());
    }

    #[test]
    fn disabling_disconnects_phones_before_powering_off() {
        assert_eq!(
            plan(false, obs(true, true)),
            &[Action::DisconnectDevices, Action::PowerOff]
        );
        assert!(plan(false, obs(false, false)).is_empty());
    }

    #[test]
    fn blocked_controller_is_left_alone_whatever_is_desired() {
        let blocked = Observed::new(false, false, "off-blocked");
        assert!(blocked.blocked);
        assert!(plan(true, blocked).is_empty());
        assert!(plan(false, blocked).is_empty());
        assert!(!Observed::new(false, false, "off").blocked);
        assert!(!Observed::new(true, true, "on").blocked);
    }

    fn phone(device: &str, streaming: bool, status: Option<&str>) -> Phone {
        Phone {
            device: device.into(),
            streaming,
            player: status.map(|status| Player {
                path: format!("{device}/player0"),
                status: status.into(),
                track: Some(TrackMetadata {
                    title: "Song".into(),
                    artist: "Band".into(),
                    album: String::new(),
                    duration_ms: Some(180_000),
                    position_ms: Some(1_000),
                    artwork: None,
                }),
            }),
            volume: None,
        }
    }

    #[test]
    fn playing_needs_flowing_audio_that_the_phone_has_not_paused() {
        use PlaybackState::{Paused, Playing};
        assert_eq!(phone("a", true, None).state(), Playing);
        assert_eq!(phone("a", true, Some("playing")).state(), Playing);
        // Some players never update `Status`; flowing audio still counts.
        assert_eq!(phone("a", true, Some("stopped")).state(), Playing);
        // The stream outlives a pause briefly; the phone's word wins.
        assert_eq!(phone("a", true, Some("paused")).state(), Paused);
        // Audio routed elsewhere, or idle: connected but not playing here.
        assert_eq!(phone("a", false, Some("playing")).state(), Paused);
        assert_eq!(phone("a", false, Some("stopped")).state(), Paused);
        assert_eq!(phone("a", false, None).state(), Paused);
    }

    #[test]
    fn an_idle_phone_keeps_its_track_and_only_no_phone_is_stopped() {
        let idle = phone("a", false, Some("stopped"));
        let (state, track, caps) = report(Some(&idle));
        assert_eq!(state, PlaybackState::Paused);
        assert_eq!(track.unwrap().title, "Song");
        assert!(caps.can_play_pause && caps.can_next && caps.can_previous);

        let (state, track, caps) = report(Some(&phone("a", true, None)));
        assert_eq!(state, PlaybackState::Playing);
        assert_eq!(track, None);
        assert_eq!(caps, SourceCapabilities::default());

        assert_eq!(
            report(None),
            (PlaybackState::Stopped, None, SourceCapabilities::default())
        );
    }

    #[test]
    fn the_newest_playing_phone_wins_and_a_choice_holds() {
        let device = |p: Option<&Phone>| p.map(|p| p.device.clone());
        let a_plays = [phone("a", true, None), phone("b", false, None)];
        assert_eq!(device(select(&a_plays, None, &[])), Some("a".into()));

        // B starts while A keeps playing: B is newer.
        let both = [phone("a", true, None), phone("b", true, None)];
        let was = ["a".to_owned()];
        assert_eq!(device(select(&both, Some("a"), &was)), Some("b".into()));
        // Next look: both were playing, so the current choice holds.
        let was = ["a".to_owned(), "b".to_owned()];
        assert_eq!(device(select(&both, Some("b"), &was)), Some("b".into()));

        // B pauses while A still plays: A takes over.
        let a_only = [phone("a", true, None), phone("b", false, None)];
        assert_eq!(device(select(&a_only, Some("b"), &was)), Some("a".into()));

        // Nobody plays: keep the current phone, else any, else none.
        let idle = [phone("a", false, None), phone("b", false, None)];
        assert_eq!(device(select(&idle, Some("b"), &[])), Some("b".into()));
        assert_eq!(device(select(&idle, Some("gone"), &[])), Some("a".into()));
        assert_eq!(select(&[], Some("a"), &[]), None);
    }

    #[test]
    fn avrcp_volume_maps_to_levels_and_back_without_drift() {
        let level = |v| VolumeLevel::new(v).unwrap();
        assert_eq!(level_to_avrcp(level(100)), 127);
        assert_eq!(level_to_avrcp(level(0)), 0);
        assert_eq!(level_to_avrcp(level(50)), 64);
        assert_eq!(avrcp_to_level(127), level(100));
        assert_eq!(avrcp_to_level(0), level(0));
        assert_eq!(avrcp_to_level(64), level(50));
        // Readings seen from an iPhone.
        assert_eq!(avrcp_to_level(47), level(37));
        assert_eq!(avrcp_to_level(31), level(24));
        // Out of range from a misbehaving phone: full.
        assert_eq!(avrcp_to_level(u16::MAX), level(100));
        // A level Cantina writes is echoed back as itself, for every level.
        for v in 0..=100 {
            assert_eq!(avrcp_to_level(level_to_avrcp(level(v))), level(v));
        }
        // Phone steps settle on a fixed point after one round trip.
        for avrcp in 0..=127 {
            let once = avrcp_to_level(avrcp);
            assert_eq!(avrcp_to_level(level_to_avrcp(once)), once);
        }
    }

    #[test]
    fn a_new_transport_reports_initial_and_repeats_are_dropped() {
        let vol = |transport: &str, avrcp| Volume {
            transport: transport.into(),
            avrcp,
        };
        let full = VolumeLevel::MAX;
        // Connect: first reading is initial.
        assert_eq!(
            volume_report(None, Some(&vol("fd0", 127)), false),
            Some((full, true))
        );
        // The same reading again: nothing.
        assert_eq!(
            volume_report(Some(&vol("fd0", 127)), Some(&vol("fd0", 127)), false),
            None
        );
        // The phone's slider moves: adopted, not initial.
        assert_eq!(
            volume_report(Some(&vol("fd0", 127)), Some(&vol("fd0", 64)), false),
            Some((VolumeLevel::new(50).unwrap(), false))
        );
        // Another phone or a reconnect on a new transport: initial again.
        assert_eq!(
            volume_report(Some(&vol("fd0", 64)), Some(&vol("fd1", 127)), false),
            Some((full, true))
        );
        // Settling after connect: the phone's late change is initial too, so Cantina's level wins.
        assert_eq!(
            volume_report(Some(&vol("fd1", 127)), Some(&vol("fd1", 64)), true),
            Some((VolumeLevel::new(50).unwrap(), true))
        );
        // No volume: nothing to send.
        assert_eq!(volume_report(Some(&vol("fd0", 64)), None, false), None);
    }
}
