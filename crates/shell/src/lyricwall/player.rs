//! What the scene is told of the song.

use super::lyrics::Lyrics;
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub track: Option<TrackInfo>,
    pub lyrics: Option<Arc<Lyrics>>,
}
