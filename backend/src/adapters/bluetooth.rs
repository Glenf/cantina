//! Bluetooth Source: the `BlueZ` controller and the phones playing through it.
//!
//! Keeps the controller's power and connectable state matching the enabled state the Coordinator
//! sends, reports whether the controller can be used at all, and reports and controls the
//! connected phone's playback.

use std::hash::{BuildHasher, RandomState};
use std::time::Instant;

use crate::model::{
    PairedDeviceView, PlaybackState, SourceCapabilities, TrackMetadata, VolumeLevel,
};

/// The `Adapter1` state the adapter reconciles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per Adapter1 property"
)]
pub struct Observed {
    pub powered: bool,
    pub connectable: bool,
    pub discoverable: bool,
    pub pairable: bool,
    /// rfkill blocks the controller; `BlueZ` refuses to power it, so the Source is unavailable.
    pub blocked: bool,
}

impl Observed {
    /// Builds the observation from `Adapter1`'s `Powered`, `Connectable` and `PowerState`; the
    /// pairing flags start closed.
    #[must_use]
    pub fn new(powered: bool, connectable: bool, power_state: &str) -> Self {
        Self {
            powered,
            connectable,
            discoverable: false,
            pairable: false,
            blocked: power_state == "off-blocked",
        }
    }
}

/// One step towards the desired state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    PowerOn,
    MakeConnectable,
    /// Discoverable and pairable, so a new phone can find Cantina and pair.
    OpenPairing,
    /// Neither discoverable nor pairable; paired phones still connect.
    ClosePairing,
    DisconnectDevices,
    PowerOff,
}

/// The next steps that bring `observed` towards `enabled` and an open or closed `pairing` window.
///
/// Discoverable and pairable only while the window is open. Each step changes a property, and the
/// change triggers the next plan, so a plan only covers what the current observation shows.
#[must_use]
pub const fn plan(enabled: bool, pairing: bool, observed: Observed) -> &'static [Action] {
    let open = observed.discoverable && observed.pairable;
    let any_open = observed.discoverable || observed.pairable;
    if observed.blocked {
        &[]
    } else if !enabled {
        // Powering off ends discoverability; a stale `Pairable` is closed when powered again.
        if observed.powered {
            &[Action::DisconnectDevices, Action::PowerOff]
        } else {
            &[]
        }
    } else if !observed.powered {
        &[Action::PowerOn]
    } else if !observed.connectable {
        &[Action::MakeConnectable]
    } else if pairing && !open {
        &[Action::OpenPairing]
    } else if !pairing && any_open {
        &[Action::ClosePairing]
    } else {
        &[]
    }
}

/// Whether a pairing window closing at `deadline` is open at `now`.
#[must_use]
pub fn window_open(deadline: Option<Instant>, now: Instant) -> bool {
    deadline.is_some_and(|deadline| now < deadline)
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

/// The level to report when the phone's volume goes from `last` to `now`. The phone's volume
/// always wins, also on connect: it restores its remembered volume for Cantina when playback
/// starts.
///
/// Repeated while `started_playing`: a reading taken before the phone became the active Source
/// was ignored, and the phone may restore the same value, which `BlueZ` does not signal again.
#[must_use]
pub fn volume_report(
    last: Option<&Volume>,
    now: Option<&Volume>,
    started_playing: bool,
) -> Option<VolumeLevel> {
    let now = now?;
    (started_playing || last != Some(now)).then(|| avrcp_to_level(now.avrcp))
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

/// A `Device1` in `BlueZ`'s store. Personal data: the path holds the address, so none of it is
/// logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDevice {
    pub path: String,
    pub paired: bool,
    /// `Device1.Name`, as the phone announces it; `None` for a device that sent none.
    pub name: Option<String>,
    /// `Device1.Alias`: a name set on the Pi, else `Name`, else made from the address.
    pub alias: String,
}

/// The paired devices by name, each with its path. The id is `key`'s hash of the path: it does
/// not reveal the address, and stays the same while `key` does, that is until Cantina restarts.
#[must_use]
pub fn paired(key: &RandomState, devices: Vec<StoredDevice>) -> Vec<(String, PairedDeviceView)> {
    let mut paired: Vec<_> = devices
        .into_iter()
        .filter(|device| device.paired)
        .map(|device| {
            // Without a `Name`, the alias is the address.
            let name = if device.name.is_some() {
                device.alias
            } else {
                "Unnamed device".to_owned()
            };
            let id = format!("{:016x}", key.hash_one(&device.path));
            (device.path, PairedDeviceView { id, name })
        })
        .collect();
    paired.sort_by(|(_, a), (_, b)| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    paired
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
    use zbus::{
        Connection, DBusError, MessageStream, OwnedObjectPath, OwnedVariant, interface, proxy,
    };

    use super::{
        Action, Observed, Phone, Player, RandomState, StoredDevice, Volume, level_to_avrcp, paired,
        plan, report, select, volume_report, window_open,
    };
    use crate::adapters::sleep_or_shutdown;
    use crate::model::{
        PairedDeviceView, PlaybackState, SourceCapabilities, SourceId, TrackMetadata, VolumeLevel,
    };
    use crate::source::{BoxFuture, SourceAdapter, SourceCommand, SourceEvent};

    const BLUEZ: &str = "org.bluez";
    const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
    const DEVICE_IFACE: &str = "org.bluez.Device1";
    const TRANSPORT_IFACE: &str = "org.bluez.MediaTransport1";
    const PLAYER_IFACE: &str = "org.bluez.MediaPlayer1";

    /// Where Cantina's pairing agent lives on its system-bus connection.
    const AGENT_PATH: &str = "/fi/cantina/agent";
    /// `BlueZ`'s own pairing timeouts outlast the window by this much: a backstop that closes it
    /// should Cantina stop. Cantina closes it first.
    const BLUEZ_TIMEOUT_SLACK: Duration = Duration::from_secs(5);

    /// How long a phone has to honour a handoff pause before it is disconnected.
    const DROP_GRACE: Duration = Duration::from_secs(3);

    type Props = HashMap<String, OwnedVariant>;

    #[proxy(interface = "org.bluez.Adapter1", default_service = "org.bluez")]
    trait Adapter1 {
        #[zbus(property)]
        fn set_powered(&self, value: bool) -> zbus::Result<()>;
        #[zbus(property)]
        fn set_connectable(&self, value: bool) -> zbus::Result<()>;
        #[zbus(property)]
        fn set_alias(&self, value: &str) -> zbus::Result<()>;
        #[zbus(property)]
        fn set_discoverable(&self, value: bool) -> zbus::Result<()>;
        #[zbus(property)]
        fn set_discoverable_timeout(&self, value: u32) -> zbus::Result<()>;
        #[zbus(property)]
        fn set_pairable(&self, value: bool) -> zbus::Result<()>;
        #[zbus(property)]
        fn set_pairable_timeout(&self, value: u32) -> zbus::Result<()>;
        /// Unpairs the device and disconnects it.
        fn remove_device(&self, device: &OwnedObjectPath) -> zbus::Result<()>;
    }

    #[proxy(interface = "org.bluez.Device1", default_service = "org.bluez")]
    trait Device1 {
        fn disconnect(&self) -> zbus::Result<()>;
        #[zbus(property)]
        fn paired(&self) -> zbus::Result<bool>;
        #[zbus(property)]
        fn set_trusted(&self, value: bool) -> zbus::Result<()>;
    }

    #[proxy(
        interface = "org.bluez.AgentManager1",
        default_service = "org.bluez",
        default_path = "/org/bluez"
    )]
    trait AgentManager1 {
        fn register_agent(&self, agent: &OwnedObjectPath, capability: &str) -> zbus::Result<()>;
        fn request_default_agent(&self, agent: &OwnedObjectPath) -> zbus::Result<()>;
    }

    #[derive(Debug, DBusError)]
    #[zbus(prefix = "org.bluez.Error")]
    enum AgentError {
        Rejected,
    }

    /// `BlueZ`'s `NoInputNoOutput` pairing agent. It accepts only while a pairing window is open,
    /// and trusts the phone it accepts, so the phone reconnects later. `BlueZ` does not ask it
    /// about trusted phones, so paired phones reconnect outside the window. With
    /// `NoInputNoOutput` the kernel accepts Just Works pairing by itself: `Pairable`, which only
    /// the window sets, keeps strangers out, and this agent is the second lock.
    struct Agent {
        window: watch::Receiver<Option<Instant>>,
    }

    impl Agent {
        /// Accepts a pairing step (`service` false) or a service (`service` true) while the window
        /// is open. A service is authorized only for a phone that has paired, which is then
        /// trusted so it reconnects later: a device that connected without bonding, once
        /// trusted, could play outside the window and could not be forgotten in Settings, which
        /// lists paired phones. The device path holds the phone's address, so neither it nor the
        /// name is logged.
        async fn accept(
            &self,
            conn: &Connection,
            device: &OwnedObjectPath,
            service: bool,
        ) -> Result<(), AgentError> {
            if !window_open(*self.window.borrow(), Instant::now()) {
                info!("Bluetooth request rejected: no pairing window is open");
                return Err(AgentError::Rejected);
            }
            if service {
                let phone = Device1Proxy::builder(conn)
                    .path(device)
                    .build()
                    .await
                    .map_err(|_| AgentError::Rejected)?;
                if !phone.paired().await.unwrap_or(false) {
                    info!("Bluetooth request rejected: the device has not paired");
                    return Err(AgentError::Rejected);
                }
                if let Err(err) = phone.set_trusted(true).await {
                    warn!(error = %redact(&err), "trusting a newly paired phone failed");
                }
            }
            info!("Bluetooth request accepted in the pairing window");
            Ok(())
        }
    }

    #[allow(
        clippy::unused_self,
        clippy::missing_const_for_fn,
        reason = "BlueZ calls these with nothing for Cantina to do"
    )]
    #[interface(name = "org.bluez.Agent1")]
    impl Agent {
        fn release(&self) {}

        async fn request_authorization(
            &self,
            device: OwnedObjectPath,
            #[zbus(connection)] conn: &Connection,
        ) -> Result<(), AgentError> {
            self.accept(conn, &device, false).await
        }

        async fn request_confirmation(
            &self,
            device: OwnedObjectPath,
            passkey: u32,
            #[zbus(connection)] conn: &Connection,
        ) -> Result<(), AgentError> {
            // Just Works: there is no one to compare the passkey with.
            let _ = passkey;
            self.accept(conn, &device, false).await
        }

        async fn authorize_service(
            &self,
            device: OwnedObjectPath,
            uuid: String,
            #[zbus(connection)] conn: &Connection,
        ) -> Result<(), AgentError> {
            debug!(%uuid, "BlueZ asks to authorize a service");
            self.accept(conn, &device, true).await
        }

        fn cancel(&self) {}
    }

    /// Serves the agent on `conn` and makes it `BlueZ`'s default. A failure leaves pairing
    /// impossible but Bluetooth otherwise working, so it is only logged.
    async fn register_agent(conn: &Connection, window: watch::Receiver<Option<Instant>>) {
        let registered = async {
            conn.object_server()
                .at(AGENT_PATH, Agent { window })
                .await?;
            let path = OwnedObjectPath::try_from(AGENT_PATH)?;
            let manager = AgentManager1Proxy::new(conn).await?;
            manager.register_agent(&path, "NoInputNoOutput").await?;
            manager.request_default_agent(&path).await
        };
        match registered.await {
            Ok(()) => info!("pairing agent registered"),
            Err(err) => warn!(error = %err, "registering the pairing agent failed"),
        }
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
        /// When the pairing window closes; `None` once Bluetooth is disabled.
        pairing: watch::Sender<Option<Instant>>,
        /// Hashes device paths into paired-phone ids.
        key: RandomState,
    }

    impl BluetoothAdapter {
        /// Creates the adapter and spawns its `BlueZ` supervisor bound to `shutdown`. Phones see
        /// the controller as `name`, Cantina's device name.
        #[must_use]
        pub fn spawn(
            name: String,
            events: mpsc::Sender<SourceEvent>,
            shutdown: watch::Receiver<bool>,
        ) -> Arc<Self> {
            let (desired, desired_rx) = watch::channel(None);
            let (pairing, pairing_rx) = watch::channel(None);
            let target = watch::Sender::new(None);
            tokio::spawn(run_supervisor(
                desired_rx,
                pairing_rx,
                target.clone(),
                events,
                shutdown,
                name,
            ));
            Arc::new(Self {
                desired,
                target,
                pairing,
                key: RandomState::new(),
            })
        }
    }

    impl SourceAdapter for BluetoothAdapter {
        fn can_disable(&self) -> bool {
            true
        }

        fn send_command(&self, command: SourceCommand) -> BoxFuture<'_, Result<(), String>> {
            match command {
                SourceCommand::SetEnabled(enabled) => {
                    if !enabled {
                        self.pairing.send_replace(None);
                    }
                    self.desired.send_replace(Some(enabled));
                    Box::pin(async { Ok(()) })
                }
                SourceCommand::OpenPairing(deadline) => {
                    // Never discoverable while off, even if this overtook a switch-off.
                    let on = *self.desired.borrow() == Some(true);
                    if on {
                        self.pairing.send_replace(Some(deadline));
                    }
                    Box::pin(async move {
                        if on {
                            Ok(())
                        } else {
                            Err("Bluetooth is off".into())
                        }
                    })
                }
                SourceCommand::SetVolume(level) => {
                    Box::pin(set_volume(level, self.target.borrow().clone()))
                }
                _ => Box::pin(phone_command(command, self.target.subscribe())),
            }
        }

        fn paired_devices(&self) -> BoxFuture<'_, Result<Vec<PairedDeviceView>, String>> {
            Box::pin(async move {
                let (_, _, devices) = stored_devices().await?;
                Ok(paired(&self.key, devices)
                    .into_iter()
                    .map(|(_, device)| device)
                    .collect())
            })
        }

        fn forget_device(&self, id: String) -> BoxFuture<'_, Result<bool, String>> {
            Box::pin(async move {
                let (conn, adapter_path, devices) = stored_devices().await?;
                let Some((path, _)) = paired(&self.key, devices)
                    .into_iter()
                    .find(|(_, device)| device.id == id)
                else {
                    return Ok(false);
                };
                let path = OwnedObjectPath::try_from(path).map_err(|err| err.to_string())?;
                Adapter1Proxy::builder(&conn)
                    .path(adapter_path)
                    .build()
                    .await
                    .map_err(|err| err.to_string())?
                    .remove_device(&path)
                    .await
                    .map_err(|err| format!("forgetting the phone failed: {}", redact(&err)))?;
                info!("a paired phone was forgotten");
                Ok(true)
            })
        }
    }

    /// The first controller and the devices in its store, read on a connection of their own.
    /// `BlueZ` keeps the store while the controller is off, so this works then too.
    async fn stored_devices() -> Result<(Connection, OwnedObjectPath, Vec<StoredDevice>), String> {
        let conn = Connection::system()
            .await
            .map_err(|err| format!("system D-Bus: {err}"))?;
        let managed = ObjectManagerProxy::builder(&conn)
            .destination(BLUEZ)
            .path("/")
            .build()
            .await
            .map_err(|err| format!("ObjectManager proxy: {err}"))?
            .get_managed_objects()
            .await
            .map_err(|err| format!("BlueZ not reachable: {err}"))?;
        let adapter_path = managed
            .iter()
            .find_map(|(path, ifaces)| ifaces.contains_key(ADAPTER_IFACE).then_some(path))
            .ok_or("no Bluetooth controller")?
            .clone();
        let prefix = format!("{}/", adapter_path.as_str());
        let devices = managed
            .iter()
            .filter(|(path, _)| path.as_str().starts_with(&prefix))
            .filter_map(|(path, ifaces)| {
                let props = ifaces.get(DEVICE_IFACE)?;
                Some(StoredDevice {
                    path: path.as_str().to_owned(),
                    paired: flag(props, "Paired"),
                    name: props
                        .get("Name")
                        .and_then(|val| <&str>::try_from(val).ok())
                        .map(str::to_owned),
                    alias: text(props, "Alias").to_owned(),
                })
            })
            .collect();
        Ok((conn, adapter_path, devices))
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
            .map_err(|err| redact(&err))?
            .set_volume(level_to_avrcp(level))
            .await
            .map_err(|err| format!("setting the phone's volume failed: {}", redact(&err)))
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
            .map_err(|err| redact(&err))?;
        let playing = phone.state() == PlaybackState::Playing;
        let result = match command {
            SourceCommand::Pause => proxy.pause().await,
            SourceCommand::PlayPause if playing => proxy.pause().await,
            SourceCommand::Play | SourceCommand::PlayPause => proxy.play().await,
            SourceCommand::Next => proxy.next().await,
            SourceCommand::Previous => proxy.previous().await,
            SourceCommand::PauseOrDrop => {
                if let Err(err) = proxy.pause().await {
                    warn!(error = %redact(&err), "pausing the phone failed");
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
            SourceCommand::SetVolume(_)
            | SourceCommand::SetEnabled(_)
            | SourceCommand::OpenPairing(_) => Ok(()),
        };
        result.map_err(|err| format!("phone {command:?} failed: {}", redact(&err)))
    }

    async fn disconnect(conn: &Connection, device: &str) -> Result<(), String> {
        Device1Proxy::builder(conn)
            .path(device)
            .build()
            .await
            .map_err(|err| redact(&err))?
            .disconnect()
            .await
            .map_err(|err| format!("disconnecting the phone failed: {}", redact(&err)))
    }

    /// The D-Bus error name only: `BlueZ`'s messages about a device can carry its object path,
    /// which holds the phone's address.
    fn redact(err: &zbus::Error) -> String {
        match err {
            zbus::Error::MethodError(name, _, _) => name.to_string(),
            zbus::Error::FDO(err) => err.name().to_string(),
            _ => "D-Bus error".to_owned(),
        }
    }

    async fn run_supervisor(
        mut desired: watch::Receiver<Option<bool>>,
        mut pairing: watch::Receiver<Option<Instant>>,
        target: watch::Sender<Option<Target>>,
        events: mpsc::Sender<SourceEvent>,
        mut shutdown: watch::Receiver<bool>,
        name: String,
    ) {
        let mut backoff = Duration::from_millis(500);
        let mut available = false;
        loop {
            match monitor_once(
                &mut desired,
                &mut pairing,
                &target,
                &events,
                &mut shutdown,
                &mut available,
                &name,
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
        pairing: &mut watch::Receiver<Option<Instant>>,
        target: &watch::Sender<Option<Target>>,
        events: &mpsc::Sender<SourceEvent>,
        shutdown: &mut watch::Receiver<bool>,
        available: &mut bool,
        name: &str,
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
        // On every connection, so a restarted bluetoothd gets both again.
        if let Err(err) = adapter.set_alias(name).await {
            warn!(error = %err, "setting the Bluetooth name failed");
        }
        register_agent(&conn, pairing.clone()).await;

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

        loop {
            let managed = objects
                .get_managed_objects()
                .await
                .map_err(|err| err.to_string())?;
            let props = managed
                .get(&adapter_path)
                .and_then(|ifaces| ifaces.get(ADAPTER_IFACE))
                .ok_or("the Bluetooth controller went away")?;
            let observed = Observed {
                discoverable: flag(props, "Discoverable"),
                pairable: flag(props, "Pairable"),
                ..Observed::new(
                    flag(props, "Powered"),
                    flag(props, "Connectable"),
                    text(props, "PowerState"),
                )
            };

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
            let started_playing =
                state == PlaybackState::Playing && last_state != Some(PlaybackState::Playing);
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
            if let Some(level) =
                volume_report(last_volume.as_ref(), volume.as_ref(), started_playing)
            {
                debug!(%level, "phone volume");
                let _ = events
                    .send(SourceEvent::VolumeChanged {
                        source: SourceId::Bluetooth,
                        level,
                        initial: false,
                    })
                    .await;
            }
            last_volume = volume;

            let enabled = *desired.borrow_and_update();
            let window = *pairing.borrow_and_update();
            let pairing_open = window_open(window, Instant::now());
            if let Some(enabled) = enabled {
                for &action in plan(enabled, pairing_open, observed) {
                    if let Err(err) = apply(action, &adapter, &managed, &adapter_path, window).await
                    {
                        warn!(?action, error = %err, "BlueZ step failed");
                    }
                }
            }
            let window_closes = tokio::time::Instant::from_std(window.unwrap_or_else(Instant::now));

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
                changed = pairing.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                }
                () = tokio::time::sleep_until(window_closes), if pairing_open => {}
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
        window: Option<Instant>,
    ) -> Result<(), String> {
        info!(?action, "reconciling Bluetooth controller");
        let result = match action {
            Action::PowerOn => adapter.set_powered(true).await,
            Action::MakeConnectable => adapter.set_connectable(true).await,
            Action::OpenPairing => {
                let left = window.map_or(Duration::ZERO, |w| {
                    w.saturating_duration_since(Instant::now())
                });
                let timeout =
                    u32::try_from((left + BLUEZ_TIMEOUT_SLACK).as_secs()).unwrap_or(u32::MAX);
                async {
                    adapter.set_discoverable_timeout(timeout).await?;
                    adapter.set_pairable_timeout(timeout).await?;
                    adapter.set_pairable(true).await?;
                    adapter.set_discoverable(true).await
                }
                .await
            }
            Action::ClosePairing => {
                async {
                    adapter.set_discoverable(false).await?;
                    adapter.set_pairable(false).await
                }
                .await
            }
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
            discoverable: false,
            pairable: false,
            blocked: false,
        }
    }

    const fn with_pairing(discoverable: bool, pairable: bool) -> Observed {
        Observed {
            discoverable,
            pairable,
            ..obs(true, true)
        }
    }

    #[test]
    fn enabling_powers_on_then_makes_connectable() {
        assert_eq!(plan(true, false, obs(false, false)), &[Action::PowerOn]);
        assert_eq!(
            plan(true, false, obs(true, false)),
            &[Action::MakeConnectable]
        );
        assert!(plan(true, false, obs(true, true)).is_empty());
    }

    #[test]
    fn disabling_disconnects_phones_before_powering_off() {
        assert_eq!(
            plan(false, false, obs(true, true)),
            &[Action::DisconnectDevices, Action::PowerOff]
        );
        assert!(plan(false, false, obs(false, false)).is_empty());
        // An open window does not keep a switched-off controller on.
        assert_eq!(
            plan(false, true, with_pairing(true, true)),
            &[Action::DisconnectDevices, Action::PowerOff]
        );
    }

    #[test]
    fn a_window_opens_only_once_connectable_and_closes_when_it_ends() {
        // Powering on and connectable come first.
        assert_eq!(plan(true, true, obs(false, false)), &[Action::PowerOn]);
        assert_eq!(
            plan(true, true, obs(true, false)),
            &[Action::MakeConnectable]
        );
        assert_eq!(
            plan(true, true, with_pairing(false, false)),
            &[Action::OpenPairing]
        );
        // BlueZ's own timeout ended one half early: the window is reopened while it lasts.
        assert_eq!(
            plan(true, true, with_pairing(false, true)),
            &[Action::OpenPairing]
        );
        assert!(plan(true, true, with_pairing(true, true)).is_empty());
        // Window over, or left open by an earlier run: closed, also when only half open.
        assert_eq!(
            plan(true, false, with_pairing(true, true)),
            &[Action::ClosePairing]
        );
        assert_eq!(
            plan(true, false, with_pairing(false, true)),
            &[Action::ClosePairing]
        );
        assert!(plan(true, false, with_pairing(false, false)).is_empty());
    }

    #[test]
    fn paired_phones_are_listed_by_name_with_ids_that_hide_the_address() {
        let device = |path: &str, paired, name: Option<&str>, alias: &str| StoredDevice {
            path: path.to_owned(),
            paired,
            name: name.map(str::to_owned),
            alias: alias.to_owned(),
        };
        let devices = vec![
            device("/org/bluez/hci0/dev_AA", true, Some("Pixel"), "Pixel"),
            device(
                "/org/bluez/hci0/dev_BB",
                false,
                Some("Stranger"),
                "Stranger",
            ),
            device(
                "/org/bluez/hci0/dev_CC",
                true,
                Some("iPhone"),
                "Kitchen phone",
            ),
            device("/org/bluez/hci0/dev_DD", true, None, "DD"),
        ];
        let key = RandomState::new();
        let listed = paired(&key, devices.clone());
        let names: Vec<_> = listed.iter().map(|(_, d)| d.name.as_str()).collect();
        // A name set on the Pi wins; a device without a name does not show its address.
        assert_eq!(names, ["Kitchen phone", "Pixel", "Unnamed device"]);
        assert_eq!(listed[0].0, "/org/bluez/hci0/dev_CC");
        assert!(listed.iter().all(|(path, d)| !path.contains(&d.id)));
        // The same key gives the same ids; another key (a restart) gives others.
        assert_eq!(paired(&key, devices.clone()), listed);
        assert_ne!(paired(&RandomState::new(), devices)[0].1.id, listed[0].1.id);
    }

    #[test]
    fn a_window_is_open_until_its_deadline() {
        let now = Instant::now();
        let later = now + std::time::Duration::from_secs(1);
        assert!(window_open(Some(later), now));
        assert!(!window_open(Some(now), now));
        assert!(!window_open(Some(now), later));
        assert!(!window_open(None, now));
    }

    #[test]
    fn blocked_controller_is_left_alone_whatever_is_desired() {
        let blocked = Observed::new(false, false, "off-blocked");
        assert!(blocked.blocked);
        assert!(plan(true, true, blocked).is_empty());
        assert!(plan(false, false, blocked).is_empty());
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
    fn the_phone_volume_is_reported_on_change_and_when_playback_starts() {
        let vol = |avrcp| Volume {
            transport: "fd0".into(),
            avrcp,
        };
        let half = Some(VolumeLevel::new(50).unwrap());
        // Connect: the phone's volume is reported, not overridden.
        assert_eq!(
            volume_report(None, Some(&vol(127)), false),
            Some(VolumeLevel::MAX)
        );
        // The same reading again: nothing.
        assert_eq!(volume_report(Some(&vol(127)), Some(&vol(127)), false), None);
        // The phone's slider moves.
        assert_eq!(volume_report(Some(&vol(127)), Some(&vol(64)), false), half);
        // Playback starts: repeated, so the now active Source's volume is applied.
        assert_eq!(volume_report(Some(&vol(64)), Some(&vol(64)), true), half);
        // No volume: nothing to send.
        assert_eq!(volume_report(Some(&vol(64)), None, true), None);
    }
}
