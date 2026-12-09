# Cantina

A receiver-first audio player appliance that unifies AirPlay playback, master volume, cover art, and automatic source handoff behind a single web interface.

## Language

**Source**:
One of Cantina's receiver audio inputs: `AirPlay`, and `Bluetooth` (a phone playing over A2DP).
_Avoid_: provider, input, receiver daemon

**Enabled**:
Whether a Source may accept audio at all, as chosen by a Settings user and kept across reboots. Owned by the Coordinator. Distinct from **available** (the Source's daemon or hardware can be reached right now). `AirPlay` is always enabled; `Bluetooth` starts disabled.
_Avoid_: active (that is the Source currently playing), on/off, powered

**Player State**:
The canonical live snapshot of the appliance: active Source, playback status, active track, master volume, and per-Source availability and capabilities.
_Avoid_: app state, playback snapshot, UI state

**Artwork Key**:
An opaque identifier (`Source` plus content hash) referencing cached cover art independently of how it is served.
_Avoid_: artwork URL (inside domain or adapters), cover path

**Volume Level**:
Master output loudness expressed as an integer percentage from `0` to `100` inclusive.
_Avoid_: gain, raw `u8`, sink scalar

**Output**:
A place where Cantina's sound leaves the appliance, such as the 3.5 mm jack, HDMI, a USB DAC or an I2S DAC. Exactly one Output is active at a time; every Source plays to it, and each Output remembers its own Volume Level.
_Avoid_: sink, audio device, audio interface

**Server Info**:
Static appliance runtime metadata (such as whether mock sources are enabled) that remains constant across playback ticks.
_Avoid_: boot flags, config fields on Player State

**Theme**:
A named look for the web interface (such as `lounge`, `imperial`, `hifi`): its tokens, label and swatch, defined once for both Modes.
_Avoid_: style, skin

**Mode**:
Whether a Theme renders `light` or `dark`. A browser that has not picked one is **undetermined** and follows the device setting; undetermined is a state, not a menu choice.
_Avoid_: theme (for light/dark), color scheme, system mode

**Appearance**:
The Theme and Mode a browser has stored for itself.
_Avoid_: preferences, settings (those are the appliance's)

**Handoff**:
Automatic promotion of a newly playing Source to active while pausing or dropping the previously active Source.
_Avoid_: manual switch, takeover
