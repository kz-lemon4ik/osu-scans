use std::collections::{BTreeMap, HashSet};

use thiserror::Error;

use crate::reader::{ReadError, Reader};
use crate::{ReplayError, ReplayHeader};

pub const RESTORED: &str = "osu-scans-score-without-frames";
const VERSION: i32 = 20_241_210;

#[derive(Clone, Debug)]
pub struct ClassicScore {
    pub header: ReplayHeader,
    pub legacy_id: i64,
}

#[derive(Debug, Error)]
pub enum DatabaseError {
    #[error("Unsupported or damaged scores.db")]
    Invalid,
    #[error(transparent)]
    Row(#[from] ReplayError),
}

impl From<ReadError> for DatabaseError {
    fn from(_: ReadError) -> Self {
        Self::Invalid
    }
}

fn string(out: &mut Vec<u8>, value: &str) {
    out.push(11);
    let mut len = value.len();
    while len >= 128 {
        out.push(len as u8 | 128);
        len >>= 7;
    }
    out.push(len as u8);
    out.extend(value.as_bytes());
}

impl ClassicScore {
    fn write(&self, out: &mut Vec<u8>, frames: i32) {
        let h = &self.header;
        out.push(0);
        out.extend(VERSION.to_le_bytes());
        for text in [&h.beatmap_md5[..], &h.player_name, RESTORED] {
            string(out, text);
        }
        for hits in [
            h.count_300,
            h.count_100,
            h.count_50,
            h.count_geki,
            h.count_katu,
            h.count_miss,
        ] {
            out.extend(hits.to_le_bytes());
        }
        out.extend(h.score.to_le_bytes());
        out.extend(h.max_combo.to_le_bytes());
        out.push(u8::from(h.perfect));
        out.extend(h.mods.bits().to_le_bytes());
        out.push(0);
        out.extend(h.timestamp_ticks.to_le_bytes());
        out.extend(frames.to_le_bytes());
        out.extend(self.legacy_id.to_le_bytes());
    }

    pub fn for_lazer(&self) -> Vec<u8> {
        let mut bytes = vec![];
        self.write(&mut bytes, 0);
        bytes
    }
}

fn key(h: &ReplayHeader) -> (String, i64, u32, u32) {
    (
        h.player_name.to_lowercase(),
        h.unix_time(),
        h.score,
        h.mods.bits(),
    )
}

pub fn merge(
    data: Option<&[u8]>,
    scores: &[ClassicScore],
) -> Result<(Vec<u8>, usize), DatabaseError> {
    let empty = [VERSION.to_le_bytes(), 0i32.to_le_bytes()].concat();
    let data = data.unwrap_or(&empty);
    let mut r = Reader::new(data, true);
    let version = r.i32()?;
    let groups = r.i32()?;
    if !(20_140_721..30_000_000).contains(&version) || groups < 0 {
        return Err(DatabaseError::Invalid);
    }
    let mut pending = BTreeMap::<&str, Vec<&ClassicScore>>::new();
    let mut incoming = HashSet::new();
    for score in scores {
        if score.legacy_id <= 0 {
            return Err(DatabaseError::Invalid);
        }
        if !incoming.insert(score.legacy_id) {
            continue;
        }
        let h = &score.header;
        if h.mode != 0
            || h.is_lazer()
            || h.beatmap_md5.len() != 32
            || !h.beatmap_md5.bytes().all(|b| b.is_ascii_hexdigit())
            || h.player_name.is_empty()
            || h.mods.bits() & (1 << 23) != 0
        {
            return Err(DatabaseError::Invalid);
        }
        pending.entry(&h.beatmap_md5).or_default().push(score);
    }
    let mut out = data[..8].to_vec();
    let mut seen = HashSet::new();
    let mut added = 0;
    for _ in 0..groups {
        let start = r.position();
        let hash = r.string()?;
        let count = r.i32()?;
        if count < 0 || !seen.insert(hash.clone()) {
            return Err(DatabaseError::Invalid);
        }
        let offset = r.position();
        let mut ids = HashSet::new();
        let mut keys = HashSet::new();
        for _ in 0..count {
            let h = ReplayHeader::read(&mut r)?;
            if r.i32()? != -1 || h.mode > 3 || h.beatmap_md5 != hash {
                return Err(DatabaseError::Invalid);
            }
            let id = r.i64()?;
            if h.mods.bits() & (1 << 23) != 0 {
                r.take(8)?;
            }
            if h.mode == 0 && pending.contains_key(hash.as_str()) {
                ids.insert(id);
                keys.insert(key(&h));
            }
        }
        out.extend(&data[start..offset - 4]);
        let mut rows = pending.remove(hash.as_str()).unwrap_or_default();
        rows.retain(|row| {
            (row.legacy_id <= 0 || ids.insert(row.legacy_id)) && keys.insert(key(&row.header))
        });
        out.extend((count + rows.len() as i32).to_le_bytes());
        out.extend(&data[offset..r.position()]);
        added += rows.len();
        for row in rows {
            row.write(&mut out, -1);
        }
    }
    if r.left() != 0 {
        return Err(DatabaseError::Invalid);
    }
    out[4..8].copy_from_slice(&(groups + pending.len() as i32).to_le_bytes());
    for (hash, rows) in pending {
        string(&mut out, hash);
        out.extend((rows.len() as i32).to_le_bytes());
        added += rows.len();
        for row in rows {
            row.write(&mut out, -1);
        }
    }
    Ok((out, added))
}
