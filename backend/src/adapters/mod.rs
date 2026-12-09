pub mod airplay;
pub mod bluetooth;

use std::time::Duration;

use tokio::sync::watch;

/// Upper bound on artwork images to protect 1 GB `RPi` 2B/3B memory.
pub const MAX_ARTWORK_BYTES: usize = 4 * 1024 * 1024;

/// Identifies a safe raster image MIME type by magic bytes (rejecting HTML/SVG/scripts).
#[must_use]
pub fn detect_image_content_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.len() >= 12
        && bytes.get(0..4) == Some(b"RIFF".as_slice())
        && bytes.get(8..12) == Some(b"WEBP".as_slice())
    {
        return Some("image/webp");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    None
}

/// Sleeps for `duration` unless `shutdown` fires first; returns `false` when shutting down.
pub async fn sleep_or_shutdown(duration: Duration, shutdown: &mut watch::Receiver<bool>) -> bool {
    if *shutdown.borrow() {
        return false;
    }
    tokio::select! {
        changed = shutdown.changed() => !(changed.is_err() || *shutdown.borrow()),
        () = tokio::time::sleep(duration) => !*shutdown.borrow(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_raster_magic_bytes_and_rejects_svg_or_html() {
        assert_eq!(
            detect_image_content_type(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some("image/jpeg")
        );
        assert_eq!(
            detect_image_content_type(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0]),
            Some("image/png")
        );
        assert_eq!(
            detect_image_content_type(b"RIFF\x00\x00\x00\x00WEBP"),
            Some("image/webp")
        );
        assert_eq!(detect_image_content_type(b"<svg></svg>"), None);
        assert_eq!(detect_image_content_type(b"<html></html>"), None);
    }
}
