//! LXUD checkpoint serialization: v2 writer + v1/v2 readers.
//!
//! v2 layout — fixed 32-byte header followed by a bincode body:
//!
//! | offset | size | field       | content                                    |
//! |--------|------|-------------|--------------------------------------------|
//! | 0      | 4    | magic       | `LXUD`                                     |
//! | 4      | 1    | version     | `2`                                        |
//! | 5      | 1    | flags       | bit 0: `wipe_pending`; the rest 0/ignored  |
//! | 6      | 2    | reserved    | 0 on write, ignored on read                |
//! | 8      | 8    | applied_seq | u64 LE — last WAL seq covered by the body  |
//! | 16     | 8    | created_at  | u64 LE epoch secs, diagnostics only        |
//! | 24     | 4    | body_len    | u32 LE                                     |
//! | 28     | 4    | crc32       | u32 LE, crc32fast over bytes 0..28 + body  |
//! | 32     | —    | body        | bincode(`UserHistoryData`) — same as v1    |
//!
//! The CRC covers the header prefix as well as the body: `applied_seq`
//! drives the replay filter, and an unprotected bit flip there would
//! silently skip (or re-apply) WAL frames instead of quarantining.
//!
//! `wipe_pending` ([`super::wipe`]) took a reserved byte rather than a version
//! bump: a build that predates it ignores the bit and reads an ordinary
//! checkpoint, where an unknown version would be quarantined whole.
//!
//! v1 (retained reader, ~30 lines): `LXUD` + version byte `1` + bincode body.

use std::fs;
use std::io;
use std::path::Path;

use bincode::Options as _;

use crate::persist::{bincode_reader, bincode_reader_v1, read_regular, write_atomic, Found};

use super::{BigramRecord, HistoryEntry, UnigramRecord, UserHistory, UserHistoryData};

pub(super) const MAGIC: &[u8; 4] = b"LXUD";
pub(super) const VERSION_V1: u8 = 1;
pub(super) const VERSION: u8 = 2;
pub(super) const HEADER_LEN: usize = 32;
/// Header byte 5, bit 0.
const FLAG_WIPE_PENDING: u8 = 1;

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// Result of reading a checkpoint file. Content problems are reported as
/// `Corrupt` so the recovery path can quarantine; environmental read failures
/// (EACCES etc.) surface as the outer `Err`.
pub(super) enum CheckpointLoaded {
    V2(UserHistory),
    V1(UserHistory),
    Missing,
    Corrupt(io::Error),
}

/// For offline tools: reads whatever the given path leads to.
pub(super) fn load_checkpoint(path: &Path) -> io::Result<CheckpointLoaded> {
    match fs::read(path) {
        Ok(bytes) => Ok(decode_checkpoint(&bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(CheckpointLoaded::Missing),
        Err(e) => Err(e),
    }
}

/// For the engine's start: a name that is not a regular file is `Corrupt`, to
/// be quarantined like bytes nobody can read.
pub(super) fn load_own_checkpoint(path: &Path) -> io::Result<CheckpointLoaded> {
    Ok(match read_regular(path)? {
        Found::Bytes(bytes) => decode_checkpoint(&bytes),
        Found::Missing => CheckpointLoaded::Missing,
        Found::NotRegular(e) => CheckpointLoaded::Corrupt(e),
    })
}

fn decode_checkpoint(bytes: &[u8]) -> CheckpointLoaded {
    if bytes.len() < 5 {
        return CheckpointLoaded::Corrupt(invalid("too short"));
    }
    if &bytes[0..4] != MAGIC {
        return CheckpointLoaded::Corrupt(invalid("bad magic"));
    }
    match bytes[4] {
        VERSION_V1 => match UserHistory::from_bytes_v1(bytes) {
            Ok(h) => CheckpointLoaded::V1(h),
            Err(e) => CheckpointLoaded::Corrupt(e),
        },
        VERSION => match UserHistory::from_bytes_v2(bytes) {
            Ok(h) => CheckpointLoaded::V2(h),
            Err(e) => CheckpointLoaded::Corrupt(e),
        },
        // Unknown versions are "corrupt" (quarantine + fallback), never a
        // hard error: the bytes are preserved by the rename, so a downgrade
        // can still rescue them (§7 version-bump policy).
        v => CheckpointLoaded::Corrupt(invalid(format!("unsupported version {v}"))),
    }
}

impl UserHistory {
    /// Serialize to bytes (LXUD v2 format).
    pub fn to_bytes(&self) -> Result<Vec<u8>, io::Error> {
        self.encode(self.wipe_pending)
    }

    /// This state as a checkpoint *without* the wipe mark, leaving the mark in
    /// memory: it may only go once these bytes are on disk.
    pub fn to_bytes_wipe_finished(&self) -> Result<Vec<u8>, io::Error> {
        self.encode(false)
    }

    fn encode(&self, wipe_pending: bool) -> Result<Vec<u8>, io::Error> {
        let data = self.to_data();
        let body = bincode::serialize(&data).map_err(io::Error::other)?;
        let body_len = u32::try_from(body.len())
            .map_err(|_| io::Error::other("history body too large (>4 GiB)"))?;

        let mut buf = Vec::with_capacity(HEADER_LEN + body.len());
        buf.extend_from_slice(MAGIC);
        buf.push(VERSION);
        buf.push(if wipe_pending { FLAG_WIPE_PENDING } else { 0 });
        buf.extend_from_slice(&[0u8; 2]);
        buf.extend_from_slice(&self.applied_seq.to_le_bytes());
        buf.extend_from_slice(&super::now_epoch().to_le_bytes());
        buf.extend_from_slice(&body_len.to_le_bytes());
        // CRC over the header prefix + body (see module docs: applied_seq
        // must not be trusted unprotected).
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&buf);
        hasher.update(&body);
        buf.extend_from_slice(&hasher.finalize().to_le_bytes());
        buf.extend_from_slice(&body);
        Ok(buf)
    }

    /// Deserialize from bytes (LXUD v1 or v2). Strict: any content problem
    /// is an error — recovery-mode handling lives in [`super::recovery`].
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, io::Error> {
        if bytes.len() < 5 {
            return Err(invalid("too short"));
        }
        if &bytes[0..4] != MAGIC {
            return Err(invalid("bad magic"));
        }
        match bytes[4] {
            VERSION_V1 => Self::from_bytes_v1(bytes),
            VERSION => Self::from_bytes_v2(bytes),
            v => Err(invalid(format!("unsupported version {v}"))),
        }
    }

    pub(super) fn from_bytes_v1(bytes: &[u8]) -> Result<Self, io::Error> {
        let body = &bytes[5..];
        let data: UserHistoryData = bincode_reader_v1(body.len())
            .deserialize(body)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(Self::from_data(data))
    }

    pub(super) fn from_bytes_v2(bytes: &[u8]) -> Result<Self, io::Error> {
        if bytes.len() < HEADER_LEN {
            return Err(invalid("truncated v2 header"));
        }
        let applied_seq = u64::from_le_bytes(bytes[8..16].try_into().expect("8-byte field"));
        // bytes[16..24]: created_at, diagnostics only.
        let body_len = u32::from_le_bytes(bytes[24..28].try_into().expect("4-byte field")) as usize;
        let expected_crc = u32::from_le_bytes(bytes[28..32].try_into().expect("4-byte field"));
        // Strict equality: tmp+rename writes never legitimately leave
        // trailing garbage, so excess length is a bug worth surfacing.
        if bytes.len() != HEADER_LEN + body_len {
            return Err(invalid(format!(
                "body length mismatch: header says {body_len}, file has {}",
                bytes.len() - HEADER_LEN
            )));
        }
        let body = &bytes[HEADER_LEN..];
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(&bytes[0..28]);
        hasher.update(body);
        if hasher.finalize() != expected_crc {
            return Err(invalid("checkpoint CRC mismatch"));
        }
        let data: UserHistoryData = bincode_reader(body_len)
            .deserialize(body)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut history = Self::from_data(data);
        history.applied_seq = applied_seq;
        history.wipe_pending = bytes[5] & FLAG_WIPE_PENDING != 0;
        Ok(history)
    }

    /// Atomic durable write (see [`write_atomic`]).
    pub fn save(&self, path: &Path) -> Result<(), io::Error> {
        let bytes = self.to_bytes()?;
        write_atomic(path, &bytes)
    }

    /// Open from file, returning empty UserHistory if file doesn't exist.
    /// Strict (no side effects, corrupt = `Err`): offline tooling must never
    /// mutate a live user's files. The engine uses
    /// [`super::recovery::open_recovering`] instead.
    pub fn open(path: &Path) -> Result<Self, io::Error> {
        match fs::read(path) {
            Ok(bytes) => Self::from_bytes(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::new()),
            Err(e) => Err(e),
        }
    }

    pub(super) fn to_data(&self) -> UserHistoryData {
        let mut unigrams = Vec::new();
        for (reading, inner) in &self.unigrams {
            for (surface, entry) in inner {
                unigrams.push(UnigramRecord {
                    reading: reading.clone(),
                    surface: surface.clone(),
                    frequency: entry.frequency,
                    last_used: entry.last_used,
                });
            }
        }

        let mut bigrams = Vec::new();
        for (prev, inner) in &self.bigrams {
            for ((next_r, next_s), entry) in inner {
                bigrams.push(BigramRecord {
                    prev_surface: prev.clone(),
                    next_reading: next_r.clone(),
                    next_surface: next_s.clone(),
                    frequency: entry.frequency,
                    last_used: entry.last_used,
                });
            }
        }

        UserHistoryData { unigrams, bigrams }
    }

    pub(super) fn from_data(data: UserHistoryData) -> Self {
        let mut unigrams: std::collections::HashMap<
            String,
            std::collections::HashMap<String, HistoryEntry>,
        > = std::collections::HashMap::new();
        for rec in data.unigrams {
            unigrams.entry(rec.reading).or_default().insert(
                rec.surface,
                HistoryEntry {
                    frequency: rec.frequency,
                    last_used: rec.last_used,
                },
            );
        }

        let mut bigrams: std::collections::HashMap<
            String,
            std::collections::HashMap<(String, String), HistoryEntry>,
        > = std::collections::HashMap::new();
        for rec in data.bigrams {
            bigrams.entry(rec.prev_surface).or_default().insert(
                (rec.next_reading, rec.next_surface),
                HistoryEntry {
                    frequency: rec.frequency,
                    last_used: rec.last_used,
                },
            );
        }

        Self {
            unigrams,
            bigrams,
            applied_seq: 0,
            wipe_pending: false,
            durable_residue: super::DurableResidue::default(),
        }
    }
}
