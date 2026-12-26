mod beatmap;
mod lazer;
mod mods;
mod osu_db;
mod reader;
mod replay;
pub mod scores;

pub use beatmap::BeatmapMetadata;
pub use lazer::{LazerMod, LazerScore, Most};
pub use mods::Mods;
pub use osu_db::{DbBeatmap, DbError, OsuDb};
pub use replay::{LAZER_VERSION, Outcome, ReplayError, ReplayHeader};

fn utf8_ignoring_invalid(bytes: &[u8]) -> String {
    bytes.utf8_chunks().map(|chunk| chunk.valid()).collect()
}
