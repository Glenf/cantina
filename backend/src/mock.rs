use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, watch};

use crate::artwork::ArtworkStore;
use crate::model::{PairedDeviceView, PlaybackState, SourceCapabilities, SourceId, TrackMetadata};
use crate::source::{BoxFuture, SourceAdapter, SourceCommand, SourceEvent};

#[derive(Debug, Clone)]
struct MockTrackSpec {
    title: &'static str,
    artist: &'static str,
    album: &'static str,
    duration_ms: u64,
    accent_a: &'static str,
    accent_b: &'static str,
}

#[derive(Debug)]
struct MockSourceInner {
    available: bool,
    state: PlaybackState,
    track_index: usize,
    position_ms: u64,
}

/// Interactive mock source adapter used on macOS for fast UI and handoff iteration.
#[derive(Debug)]
pub struct MockSourceAdapter {
    id: SourceId,
    capabilities: SourceCapabilities,
    tracks: Vec<TrackMetadata>,
    inner: Mutex<MockSourceInner>,
    events: mpsc::Sender<SourceEvent>,
    /// Bluetooth's made-up paired phones, so Settings can list and forget them.
    paired: Mutex<Vec<PairedDeviceView>>,
}

impl MockSourceAdapter {
    fn new(
        id: SourceId,
        capabilities: SourceCapabilities,
        specs: &[MockTrackSpec],
        artwork: &ArtworkStore,
        events: mpsc::Sender<SourceEvent>,
    ) -> Self {
        let badge = match id {
            SourceId::Airplay => "AIRPLAY 2",
            SourceId::Bluetooth => "BLUETOOTH",
        };
        let tracks = specs
            .iter()
            .map(|spec| {
                let svg = render_mock_artwork(spec.accent_a, spec.accent_b, badge, spec.title);
                let key = artwork.put(id, "image/svg+xml", svg);
                TrackMetadata {
                    title: spec.title.to_owned(),
                    artist: spec.artist.to_owned(),
                    album: spec.album.to_owned(),
                    duration_ms: Some(spec.duration_ms),
                    position_ms: Some(0),
                    artwork: Some(key),
                }
            })
            .collect();
        let paired = if id == SourceId::Bluetooth {
            [("mock-1", "Leia's iPhone"), ("mock-2", "Pixel 8")]
                .map(|(id, name)| PairedDeviceView {
                    id: id.to_owned(),
                    name: name.to_owned(),
                })
                .to_vec()
        } else {
            Vec::new()
        };

        Self {
            id,
            paired: Mutex::new(paired),
            capabilities,
            tracks,
            inner: Mutex::new(MockSourceInner {
                available: true,
                state: PlaybackState::Stopped,
                track_index: 0,
                position_ms: 0,
            }),
            events,
        }
    }

    async fn emit_initial_availability(&self) {
        let _ = self
            .events
            .send(SourceEvent::AvailabilityChanged {
                source: self.id,
                available: true,
                capabilities: self.capabilities,
            })
            .await;
    }

    /// Simulates a user starting a cast to this source from their phone/laptop.
    pub async fn simulate_cast(&self) -> Result<(), String> {
        let track = {
            let mut guard = self
                .inner
                .lock()
                .map_err(|err| format!("mock adapter lock poisoned: {err}"))?;
            if !guard.available {
                return Err(format!("mock source '{}' is offline", self.id));
            }
            guard.state = PlaybackState::Playing;
            guard.position_ms = 0;
            let track = self.current_track_locked(&guard);
            drop(guard);
            track
        };

        let _ = self
            .events
            .send(SourceEvent::MetadataChanged {
                source: self.id,
                track,
            })
            .await;
        let _ = self
            .events
            .send(SourceEvent::PlaybackChanged {
                source: self.id,
                state: PlaybackState::Playing,
            })
            .await;
        Ok(())
    }

    /// Simulates this receiver daemon going offline or coming back online.
    pub async fn set_availability(&self, available: bool) -> Result<(), String> {
        {
            let mut guard = self
                .inner
                .lock()
                .map_err(|err| format!("mock adapter lock poisoned: {err}"))?;
            guard.available = available;
            if !available {
                guard.state = PlaybackState::Stopped;
                guard.position_ms = 0;
            }
        }

        let _ = self
            .events
            .send(SourceEvent::AvailabilityChanged {
                source: self.id,
                available,
                capabilities: self.capabilities,
            })
            .await;
        Ok(())
    }

    async fn tick_one_second(&self) {
        let update = {
            let Ok(mut guard) = self.inner.lock() else {
                return;
            };
            if !guard.available || guard.state != PlaybackState::Playing {
                return;
            }
            let Some(current) = self.tracks.get(guard.track_index) else {
                return;
            };
            let duration = current.duration_ms.unwrap_or(180_000);
            let next_pos = guard.position_ms.saturating_add(1_000);
            if next_pos >= duration {
                guard.track_index = (guard.track_index + 1) % self.tracks.len().max(1);
                guard.position_ms = 0;
            } else {
                guard.position_ms = next_pos;
            }
            self.current_track_locked(&guard)
        };

        let _ = self
            .events
            .send(SourceEvent::MetadataChanged {
                source: self.id,
                track: update,
            })
            .await;
    }

    fn current_track_locked(&self, guard: &MockSourceInner) -> Option<TrackMetadata> {
        let mut track = self.tracks.get(guard.track_index)?.clone();
        track.position_ms = Some(guard.position_ms);
        Some(track)
    }
}

impl SourceAdapter for MockSourceAdapter {
    fn can_disable(&self) -> bool {
        self.id == SourceId::Bluetooth
    }

    fn send_command(&self, command: SourceCommand) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let (new_state, new_track) = {
                let mut guard = self
                    .inner
                    .lock()
                    .map_err(|err| format!("mock adapter lock poisoned: {err}"))?;
                if !guard.available {
                    return Err(format!("mock source '{}' is offline", self.id));
                }

                let track_count = self.tracks.len().max(1);
                match command {
                    SourceCommand::Play => {
                        guard.state = PlaybackState::Playing;
                    }
                    SourceCommand::Pause => {
                        guard.state = PlaybackState::Paused;
                    }
                    SourceCommand::PlayPause => {
                        guard.state = match guard.state {
                            PlaybackState::Playing => PlaybackState::Paused,
                            PlaybackState::Paused | PlaybackState::Stopped => {
                                PlaybackState::Playing
                            }
                        };
                    }
                    SourceCommand::Next => {
                        guard.track_index = (guard.track_index + 1) % track_count;
                        guard.position_ms = 0;
                        if guard.state == PlaybackState::Stopped {
                            guard.state = PlaybackState::Playing;
                        }
                    }
                    SourceCommand::Previous => {
                        guard.track_index = (guard.track_index + track_count - 1) % track_count;
                        guard.position_ms = 0;
                        if guard.state == PlaybackState::Stopped {
                            guard.state = PlaybackState::Playing;
                        }
                    }
                    // The Coordinator shows the pairing window; a mock has no phones to pair.
                    SourceCommand::SetVolume(_)
                    | SourceCommand::SetEnabled(true)
                    | SourceCommand::OpenPairing(_) => return Ok(()),
                    // Like a phone being disconnected.
                    SourceCommand::SetEnabled(false) => {
                        guard.state = PlaybackState::Stopped;
                        guard.position_ms = 0;
                    }
                    SourceCommand::PauseOrDrop => {
                        guard.state = if self.id == SourceId::Airplay {
                            PlaybackState::Stopped
                        } else {
                            PlaybackState::Paused
                        };
                    }
                }

                let track = if guard.state == PlaybackState::Stopped {
                    None
                } else {
                    self.current_track_locked(&guard)
                };
                (guard.state, track)
            };

            let _ = self
                .events
                .send(SourceEvent::MetadataChanged {
                    source: self.id,
                    track: new_track,
                })
                .await;
            let _ = self
                .events
                .send(SourceEvent::PlaybackChanged {
                    source: self.id,
                    state: new_state,
                })
                .await;
            Ok(())
        })
    }

    fn paired_devices(&self) -> BoxFuture<'_, Result<Vec<PairedDeviceView>, String>> {
        let devices = self
            .paired
            .lock()
            .map(|d| d.clone())
            .map_err(|err| err.to_string());
        Box::pin(async move { devices })
    }

    fn forget_device(&self, id: String) -> BoxFuture<'_, Result<bool, String>> {
        let forgotten = self
            .paired
            .lock()
            .map(|mut devices| {
                let before = devices.len();
                devices.retain(|d| d.id != id);
                devices.len() < before
            })
            .map_err(|err| err.to_string());
        Box::pin(async move { forgotten })
    }
}

/// Handle exposed to `/api/mock/*` endpoints so devs can trigger casts and outages live.
#[derive(Debug, Clone)]
pub struct MockController {
    sources: BTreeMap<SourceId, Arc<MockSourceAdapter>>,
}

impl MockController {
    /// Triggers a simulated cast to `source`.
    pub async fn trigger_cast(&self, source: SourceId) -> Result<(), String> {
        let adapter = self
            .sources
            .get(&source)
            .ok_or_else(|| format!("unknown mock source '{source}'"))?;
        adapter.simulate_cast().await
    }

    /// Toggles simulated daemon availability for `source`.
    pub async fn set_availability(&self, source: SourceId, available: bool) -> Result<(), String> {
        let adapter = self
            .sources
            .get(&source)
            .ok_or_else(|| format!("unknown mock source '{source}'"))?;
        adapter.set_availability(available).await
    }
}

const AIRPLAY_MOCK_TRACKS: [MockTrackSpec; 2] = [
    MockTrackSpec {
        title: "Windowlicker",
        artist: "Aphex Twin",
        album: "Windowlicker EP",
        duration_ms: 367_000,
        accent_a: "#38bdf8",
        accent_b: "#1e1b4b",
    },
    MockTrackSpec {
        title: "Roygbiv",
        artist: "Boards of Canada",
        album: "Music Has the Right to Children",
        duration_ms: 151_000,
        accent_a: "#0ea5e9",
        accent_b: "#0f172a",
    },
];

const BLUETOOTH_MOCK_TRACKS: [MockTrackSpec; 2] = [
    MockTrackSpec {
        title: "Teardrop",
        artist: "Massive Attack",
        album: "Mezzanine",
        duration_ms: 330_000,
        accent_a: "#818cf8",
        accent_b: "#1e1b4b",
    },
    MockTrackSpec {
        title: "Glory Box",
        artist: "Portishead",
        album: "Dummy",
        duration_ms: 306_000,
        accent_a: "#6366f1",
        accent_b: "#111827",
    },
];

/// Builds the simulated sources, returns both `SourceAdapter` map and `MockController`,
/// and spawns initial readiness + 1s progress ticker bound to `shutdown`.
#[must_use]
pub fn build_mock_sources(
    artwork: &ArtworkStore,
    events: &mpsc::Sender<SourceEvent>,
    mut shutdown: watch::Receiver<bool>,
) -> (BTreeMap<SourceId, Arc<dyn SourceAdapter>>, MockController) {
    // AirPlay mirrors real-world DACP senders that support play/pause but not remote skip.
    let airplay_caps = SourceCapabilities {
        can_play_pause: true,
        can_next: false,
        can_previous: false,
    };

    // AVRCP phones offer the full transport.
    let bluetooth_caps = SourceCapabilities {
        can_play_pause: true,
        can_next: true,
        can_previous: true,
    };

    let sources: BTreeMap<SourceId, Arc<MockSourceAdapter>> = [
        (SourceId::Airplay, airplay_caps, &AIRPLAY_MOCK_TRACKS),
        (SourceId::Bluetooth, bluetooth_caps, &BLUETOOTH_MOCK_TRACKS),
    ]
    .into_iter()
    .map(|(id, caps, tracks)| {
        let adapter = MockSourceAdapter::new(id, caps, tracks, artwork, events.clone());
        (id, Arc::new(adapter))
    })
    .collect();

    let mut dyn_map: BTreeMap<SourceId, Arc<dyn SourceAdapter>> = BTreeMap::new();
    for (&id, adapter) in &sources {
        dyn_map.insert(id, adapter.clone());
    }

    let controller = MockController { sources };

    let init_controller = controller.clone();
    tokio::spawn(async move {
        for adapter in init_controller.sources.values() {
            adapter.emit_initial_availability().await;
        }
        let _ = init_controller.trigger_cast(SourceId::Airplay).await;

        let mut interval = tokio::time::interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if *shutdown.borrow() {
                break;
            }
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    for adapter in init_controller.sources.values() {
                        adapter.tick_one_second().await;
                    }
                }
            }
        }
    });

    (dyn_map, controller)
}

fn render_mock_artwork(accent_a: &str, accent_b: &str, badge: &str, title: &str) -> Vec<u8> {
    let escaped_badge = escape_xml(badge);
    let escaped_title = escape_xml(title);
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 600" width="600" height="600">
  <defs>
    <linearGradient id="bg" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="{accent_a}"/>
      <stop offset="100%" stop-color="{accent_b}"/>
    </linearGradient>
    <radialGradient id="glow" cx="30%" cy="25%" r="70%">
      <stop offset="0%" stop-color="#ffffff" stop-opacity="0.22"/>
      <stop offset="100%" stop-color="#000000" stop-opacity="0.35"/>
    </radialGradient>
  </defs>
  <rect width="600" height="600" fill="url(#bg)"/>
  <rect width="600" height="600" fill="url(#glow)"/>
  <circle cx="300" cy="275" r="158" fill="#09090b" fill-opacity="0.52" stroke="#ffffff" stroke-opacity="0.18" stroke-width="2"/>
  <circle cx="300" cy="275" r="112" fill="none" stroke="#ffffff" stroke-opacity="0.12" stroke-width="1.5"/>
  <circle cx="300" cy="275" r="68" fill="none" stroke="#ffffff" stroke-opacity="0.14" stroke-width="1.5"/>
  <circle cx="300" cy="275" r="34" fill="url(#bg)" stroke="#ffffff" stroke-opacity="0.4" stroke-width="2"/>
  <circle cx="300" cy="275" r="9" fill="#09090b"/>
  <text x="48" y="80" fill="#ffffff" fill-opacity="0.82" font-family="ui-monospace, SFMono-Regular, Menlo, monospace" font-size="22" letter-spacing="4">{escaped_badge}</text>
  <text x="48" y="542" fill="#ffffff" fill-opacity="0.92" font-family="system-ui, -apple-system, sans-serif" font-size="30" font-weight="600">{escaped_title}</text>
</svg>"##,
    )
    .into_bytes()
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}
