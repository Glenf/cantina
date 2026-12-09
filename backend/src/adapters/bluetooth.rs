//! Bluetooth Source: keeps the `BlueZ` controller's power and connectable state matching the
//! enabled state the Coordinator sends, and reports whether the controller can be used at all.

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

#[cfg(target_os = "linux")]
pub use linux::BluetoothAdapter;

#[cfg(target_os = "linux")]
mod linux {
    use std::sync::Arc;
    use std::time::Duration;

    use futures_util::StreamExt;
    use tokio::sync::{mpsc, watch};
    use tracing::{debug, info, warn};
    use zbus::fdo::ObjectManagerProxy;
    use zbus::proxy::CacheProperties;
    use zbus::{Connection, OwnedObjectPath, proxy};

    use super::{Action, Observed, plan};
    use crate::adapters::sleep_or_shutdown;
    use crate::model::{SourceCapabilities, SourceId};
    use crate::source::{BoxFuture, SourceAdapter, SourceCommand, SourceEvent};

    const BLUEZ: &str = "org.bluez";
    const ADAPTER_IFACE: &str = "org.bluez.Adapter1";
    const DEVICE_IFACE: &str = "org.bluez.Device1";

    #[proxy(interface = "org.bluez.Adapter1", default_service = "org.bluez")]
    trait Adapter1 {
        #[zbus(property)]
        fn powered(&self) -> zbus::Result<bool>;
        #[zbus(property)]
        fn set_powered(&self, value: bool) -> zbus::Result<()>;
        #[zbus(property)]
        fn connectable(&self) -> zbus::Result<bool>;
        #[zbus(property)]
        fn set_connectable(&self, value: bool) -> zbus::Result<()>;
        /// `on`, `off`, `off-enabling`, `on-disabling` or `off-blocked`.
        #[zbus(property)]
        fn power_state(&self) -> zbus::Result<String>;
    }

    #[proxy(interface = "org.bluez.Device1", default_service = "org.bluez")]
    trait Device1 {
        fn disconnect(&self) -> zbus::Result<()>;
    }

    /// Bluetooth receiver adapter for `BlueZ` on the system bus. It runs all the time, so `BlueZ`
    /// stays managed after bluetoothd or Cantina restarts.
    #[derive(Debug)]
    pub struct BluetoothAdapter {
        /// `None` until the Coordinator sends the desired state; nothing is changed before that.
        desired: watch::Sender<Option<bool>>,
    }

    impl BluetoothAdapter {
        /// Creates the adapter and spawns its `BlueZ` supervisor bound to `shutdown`.
        #[must_use]
        pub fn spawn(
            events: mpsc::Sender<SourceEvent>,
            shutdown: watch::Receiver<bool>,
        ) -> Arc<Self> {
            let (desired, desired_rx) = watch::channel(None);
            tokio::spawn(run_supervisor(desired_rx, events, shutdown));
            Arc::new(Self { desired })
        }
    }

    impl SourceAdapter for BluetoothAdapter {
        fn can_disable(&self) -> bool {
            true
        }

        fn send_command(&self, command: SourceCommand) -> BoxFuture<'_, Result<(), String>> {
            if let SourceCommand::SetEnabled(enabled) = command {
                self.desired.send_replace(Some(enabled));
            }
            // ponytail: playback, volume and handoff commands are no-ops until the phone's player is read (T4+).
            Box::pin(async { Ok(()) })
        }
    }

    async fn run_supervisor(
        mut desired: watch::Receiver<Option<bool>>,
        events: mpsc::Sender<SourceEvent>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        let mut backoff = Duration::from_millis(500);
        let mut available = false;
        loop {
            match monitor_once(&mut desired, &events, &mut shutdown, &mut available).await {
                Ok(()) => break,
                Err(err) => debug!(error = %err, "BlueZ monitor disconnected"),
            }
            if available {
                available = false;
                send_availability(&events, false).await;
                // A restarted bluetoothd comes back within seconds; re-apply quickly.
                backoff = Duration::from_millis(500);
            }
            if !sleep_or_shutdown(backoff, &mut shutdown).await {
                break;
            }
            backoff = (backoff * 2).min(Duration::from_secs(5));
        }
    }

    async fn send_availability(events: &mpsc::Sender<SourceEvent>, available: bool) {
        let _ = events
            .send(SourceEvent::AvailabilityChanged {
                source: SourceId::Bluetooth,
                available,
                capabilities: SourceCapabilities::default(),
            })
            .await;
    }

    /// Watches the first `BlueZ` controller until bluetoothd goes away or the controller cannot be
    /// read, reconciling it on every change. Returns `Ok` only on shutdown.
    async fn monitor_once(
        desired: &mut watch::Receiver<Option<bool>>,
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
        // Subscribe before reading anything so a bluetoothd restart in between is not missed.
        let mut owner_stream = objects
            .inner()
            .receive_owner_changed()
            .await
            .map_err(|err| format!("watching the BlueZ owner: {err}"))?;

        let adapter_path = objects
            .get_managed_objects()
            .await
            .map_err(|err| format!("BlueZ not reachable: {err}"))?
            .into_iter()
            .find_map(|(path, ifaces)| ifaces.contains_key(ADAPTER_IFACE).then_some(path))
            .ok_or("no Bluetooth controller")?;

        let adapter = Adapter1Proxy::builder(&conn)
            .path(adapter_path.clone())
            .build()
            .await
            .map_err(|err| format!("Adapter1 proxy: {err}"))?;
        let adapter_live = Adapter1Proxy::builder(&conn)
            .path(adapter_path.clone())
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .map_err(|err| format!("Adapter1 proxy: {err}"))?;
        let mut powered_stream = adapter.receive_powered_changed().await;
        let mut connectable_stream = adapter.receive_connectable_changed().await;
        let mut power_state_stream = adapter.receive_power_state_changed().await;
        info!(adapter = %adapter_path, "connected to BlueZ");

        // Retries a failed step and doubles as the health probe.
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            let observed = Observed::new(
                adapter_live.powered().await.map_err(|e| e.to_string())?,
                adapter_live
                    .connectable()
                    .await
                    .map_err(|e| e.to_string())?,
                &adapter_live
                    .power_state()
                    .await
                    .map_err(|e| e.to_string())?,
            );
            if *available == observed.blocked {
                *available = !observed.blocked;
                if observed.blocked {
                    warn!("Bluetooth controller is rfkill-blocked");
                }
                send_availability(events, *available).await;
            }
            let enabled = *desired.borrow_and_update();
            if let Some(enabled) = enabled {
                for &action in plan(enabled, observed) {
                    if let Err(err) = apply(action, &adapter_live, &objects, &adapter_path).await {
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
                Some(_) = powered_stream.next() => {}
                Some(_) = connectable_stream.next() => {}
                Some(_) = power_state_stream.next() => {}
                _ = tick.tick() => {}
            }
        }
    }

    async fn apply(
        action: Action,
        adapter: &Adapter1Proxy<'_>,
        objects: &ObjectManagerProxy<'_>,
        adapter_path: &OwnedObjectPath,
    ) -> zbus::Result<()> {
        info!(?action, "reconciling Bluetooth controller");
        match action {
            Action::PowerOn => adapter.set_powered(true).await,
            Action::MakeConnectable => adapter.set_connectable(true).await,
            Action::PowerOff => adapter.set_powered(false).await,
            Action::DisconnectDevices => {
                let prefix = format!("{}/", adapter_path.as_str());
                for (path, ifaces) in objects.get_managed_objects().await? {
                    let connected = ifaces
                        .get(DEVICE_IFACE)
                        .and_then(|props| props.get("Connected"))
                        .and_then(|val| bool::try_from(val).ok())
                        .unwrap_or(false);
                    if !connected || !path.as_str().starts_with(&prefix) {
                        continue;
                    }
                    // The path carries the phone's address, so it is not logged.
                    let device = Device1Proxy::builder(adapter.inner().connection())
                        .path(path)
                        .build()
                        .await?;
                    if let Err(err) = device.disconnect().await {
                        warn!(error = %err, "disconnecting a phone failed");
                    }
                }
                Ok(())
            }
        }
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
}
