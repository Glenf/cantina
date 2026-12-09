use std::future::Future;
use std::pin::Pin;
use std::time::Instant;

use crate::model::{
    PairedDeviceView, PlaybackState, SourceCapabilities, SourceId, TrackMetadata, VolumeLevel,
};

/// Boxed future helper for object-safe async source adapters.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Normalized events emitted by any receiver adapter to the single Coordinator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceEvent {
    /// Daemon health or transport capability update.
    AvailabilityChanged {
        source: SourceId,
        available: bool,
        capabilities: SourceCapabilities,
    },
    /// Playback state transition (`Stopped` / `Paused` / `Playing`).
    PlaybackChanged {
        source: SourceId,
        state: PlaybackState,
    },
    /// Track metadata update (including local artwork proxy URL if available).
    MetadataChanged {
        source: SourceId,
        track: Option<TrackMetadata>,
    },
    /// Sender-side volume slider position. `initial` marks the first report of a sender session,
    /// which Cantina answers by pushing its own level instead of adopting the sender's.
    VolumeChanged {
        source: SourceId,
        level: VolumeLevel,
        initial: bool,
    },
}

impl SourceEvent {
    /// The Source that reported this event.
    #[must_use]
    pub const fn source(&self) -> SourceId {
        match self {
            Self::AvailabilityChanged { source, .. }
            | Self::PlaybackChanged { source, .. }
            | Self::MetadataChanged { source, .. }
            | Self::VolumeChanged { source, .. } => *source,
        }
    }
}

/// Commands dispatched by the Coordinator down to a specific receiver adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceCommand {
    Play,
    Pause,
    PlayPause,
    Next,
    Previous,
    /// Called during automatic handoff when another source takes over playback.
    PauseOrDrop,
    /// Moves the sender's volume slider to Cantina's master level (no-op where unsupported).
    SetVolume(VolumeLevel),
    /// Desired enabled state, sent at startup and on each change. The adapter keeps its daemon or
    /// hardware matching it; a disabled adapter stops playback and accepts no new audio.
    SetEnabled(bool),
    /// Lets new phones find and pair with the Source until the deadline, while it is enabled.
    /// Switching the Source off closes the window. Only Bluetooth acts on it.
    OpenPairing(Instant),
}

/// Uniform boundary implemented by `AirPlay` and Mock adapters.
pub trait SourceAdapter: Send + Sync + std::fmt::Debug {
    /// Whether a Settings user may disable this Source. One that cannot is always enabled and
    /// never receives [`SourceCommand::SetEnabled`].
    fn can_disable(&self) -> bool {
        false
    }

    /// Dispatches a control command to the underlying receiver daemon.
    fn send_command(&self, command: SourceCommand) -> BoxFuture<'_, Result<(), String>>;

    /// The phones paired with this Source, by name. Only Bluetooth has any.
    fn paired_devices(&self) -> BoxFuture<'_, Result<Vec<PairedDeviceView>, String>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Unpairs the phone `id` from [`Self::paired_devices`], disconnecting it; `Ok(false)` when no
    /// paired phone has that id.
    fn forget_device(&self, id: String) -> BoxFuture<'_, Result<bool, String>> {
        let _ = id;
        Box::pin(async { Ok(false) })
    }
}
