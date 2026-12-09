use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::artwork::ArtworkKey;

/// Supported receiver audio sources.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum SourceId {
    Airplay,
    Bluetooth,
}

impl SourceId {
    /// All known sources in canonical display order.
    pub const ALL: [Self; 2] = [Self::Airplay, Self::Bluetooth];

    /// Stable lowercase identifier used in paths, keys, and logs.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Airplay => "airplay",
            Self::Bluetooth => "bluetooth",
        }
    }
}

impl fmt::Display for SourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Normalized playback state for a source or the overall appliance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackState {
    #[default]
    Stopped,
    Paused,
    Playing,
}

/// Master output loudness percentage constrained to `0..=100`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct VolumeLevel(u8);

impl JsonSchema for VolumeLevel {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("VolumeLevel")
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "integer",
            "minimum": 0,
            "maximum": 100,
            "description": "Master output loudness percentage (0..=100)."
        })
    }
}

impl VolumeLevel {
    /// Silent output (`0%`).
    pub const MIN: Self = Self(0);
    /// Full-scale output (`100%`).
    pub const MAX: Self = Self(100);
    /// Default startup loudness (`55%`).
    pub const DEFAULT: Self = Self(55);

    /// Constructs a validated volume level, returning `None` if `value > 100`.
    #[must_use]
    pub const fn new(value: u8) -> Option<Self> {
        if value <= 100 {
            Some(Self(value))
        } else {
            None
        }
    }

    /// Clamps an external reading (such as `wpctl` output) into `0..=100`.
    #[must_use]
    pub const fn clamped(value: u8) -> Self {
        if value > 100 { Self(100) } else { Self(value) }
    }

    /// Returns the inner integer percentage (`0..=100`).
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for VolumeLevel {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl TryFrom<u8> for VolumeLevel {
    type Error = &'static str;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::new(value).ok_or("volume level must be between 0 and 100")
    }
}

impl<'de> Deserialize<'de> for VolumeLevel {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = u8::deserialize(deserializer)?;
        Self::try_from(raw).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for VolumeLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Normalized active track metadata inside the domain (transport-agnostic).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<u64>,
    pub position_ms: Option<u64>,
    pub artwork: Option<ArtworkKey>,
}

/// Unified `PipeWire` / mock master volume state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VolumeState {
    pub level: VolumeLevel,
    pub muted: bool,
}

impl Default for VolumeState {
    fn default() -> Self {
        Self {
            level: VolumeLevel::DEFAULT,
            muted: false,
        }
    }
}

/// Partial update to master volume and/or mute state (`PATCH /api/player/volume`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct VolumePatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<VolumeLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
}

impl VolumePatch {
    /// Returns `true` when neither `level` nor `muted` was supplied.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.level.is_none() && self.muted.is_none()
    }
}

/// Transport control action dispatched to the currently active source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TransportAction {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
}

/// Transport capabilities reported by a source adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct SourceCapabilities {
    pub can_play_pause: bool,
    pub can_next: bool,
    pub can_previous: bool,
}

/// Per-source availability, enabled flag, playback state, and capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct SourceStatus {
    pub available: bool,
    /// Whether the Source may accept audio at all; a Source with no adapter is never enabled.
    pub enabled: bool,
    /// Whether a Settings user may switch `enabled`; a Source that cannot is always enabled.
    pub can_disable: bool,
    pub state: PlaybackState,
    pub capabilities: SourceCapabilities,
    /// Unix seconds when the latest pairing window closes; it is open while this is in the
    /// future. Null until a window opens, and again once the Source is switched off.
    pub pairing_until: Option<u64>,
}

/// A phone paired with the Bluetooth Source. Personal data: only behind the Settings session,
/// never in the player state, and never logged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PairedDeviceView {
    /// Opaque, not the Bluetooth address; valid until Cantina restarts. What
    /// `DELETE /api/settings/sources/bluetooth/devices/{id}` takes.
    pub id: String,
    pub name: String,
}

/// Payload of `GET` and `DELETE /api/settings/sources/bluetooth/devices`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct PairedDevicesView {
    /// By name.
    pub devices: Vec<PairedDeviceView>,
}

/// Canonical live player state owned by the Coordinator (transport-agnostic).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerState {
    pub active_source: Option<SourceId>,
    pub playback: PlaybackState,
    pub track: Option<TrackMetadata>,
    pub volume: VolumeState,
    pub sources: BTreeMap<SourceId, SourceStatus>,
}

impl PlayerState {
    /// Creates an idle initial player state with all known sources registered.
    #[must_use]
    pub fn initial(volume: VolumeState) -> Self {
        let mut sources = BTreeMap::new();
        for source in SourceId::ALL {
            sources.insert(source, SourceStatus::default());
        }
        Self {
            active_source: None,
            playback: PlaybackState::Stopped,
            track: None,
            volume,
            sources,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_level_validates_bounds_on_deserialize() {
        assert_eq!(
            serde_json::from_str::<VolumeLevel>("0").unwrap(),
            VolumeLevel::MIN
        );
        assert_eq!(
            serde_json::from_str::<VolumeLevel>("100").unwrap(),
            VolumeLevel::MAX
        );
        assert!(serde_json::from_str::<VolumeLevel>("101").is_err());
        assert!(serde_json::from_str::<VolumeLevel>("-1").is_err());
    }
}
