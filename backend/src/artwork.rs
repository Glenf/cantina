use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, RwLock};

use crate::model::SourceId;

/// Opaque, transport-agnostic identifier for cached track cover art.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArtworkKey {
    source: SourceId,
    hash: String,
}

impl ArtworkKey {
    /// Creates an artwork key from a source and content hash.
    #[must_use]
    pub fn new(source: SourceId, hash: impl Into<String>) -> Self {
        Self {
            source,
            hash: hash.into(),
        }
    }

    /// Source that produced this artwork.
    #[must_use]
    pub const fn source(&self) -> SourceId {
        self.source
    }

    /// Content hash identifying the cached payload.
    #[must_use]
    pub fn hash(&self) -> &str {
        &self.hash
    }
}

/// Cached artwork payload stored in memory behind an [`ArtworkKey`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkAsset {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

/// In-memory artwork cache keyed by transport-agnostic [`ArtworkKey`].
#[derive(Debug, Clone, Default)]
pub struct ArtworkStore {
    inner: Arc<RwLock<HashMap<ArtworkKey, ArtworkAsset>>>,
}

impl ArtworkStore {
    /// Creates an empty artwork store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores artwork bytes for `source` and returns its opaque [`ArtworkKey`].
    #[must_use]
    pub fn put(&self, source: SourceId, content_type: &'static str, bytes: Vec<u8>) -> ArtworkKey {
        let mut hasher = DefaultHasher::new();
        source.hash(&mut hasher);
        content_type.hash(&mut hasher);
        bytes.hash(&mut hasher);
        let key = ArtworkKey::new(source, format!("{:016x}", hasher.finish()));

        if let Ok(mut guard) = self.inner.write() {
            // Keep memory bounded on 1 GB RPi 2B/3B by keeping only recent art per source.
            if guard.len() > 24 {
                guard.retain(|existing_key, _| existing_key.source != source);
            }
            guard.insert(
                key.clone(),
                ArtworkAsset {
                    content_type,
                    bytes,
                },
            );
        }

        key
    }

    /// Looks up cached artwork by [`ArtworkKey`].
    #[must_use]
    pub fn get(&self, key: &ArtworkKey) -> Option<ArtworkAsset> {
        let guard = self.inner.read().ok()?;
        guard.get(key).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_returns_deterministic_key_and_retrieves_bytes() {
        let store = ArtworkStore::new();
        let bytes = vec![0x89, b'P', b'N', b'G'];
        let key_a = store.put(SourceId::Airplay, "image/png", bytes.clone());
        let key_b = store.put(SourceId::Airplay, "image/png", bytes.clone());

        assert_eq!(key_a, key_b);
        assert_eq!(key_a.source(), SourceId::Airplay);
        assert_eq!(key_a.hash().len(), 16);

        let asset = store.get(&key_a).unwrap();
        assert_eq!(asset.content_type, "image/png");
        assert_eq!(asset.bytes, bytes);
    }
}
