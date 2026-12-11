//! Primitives for the local encrypted archive (ADR 0024).
//!
//! The archive is a folder the user chooses, sealed as a set of [`blob`] chunks. Nothing here
//! touches the filesystem: the engine owns the folder, this module owns the format.
//!
//! An entry is the file's bytes split into [`CHUNK_PAYLOAD_LEN`] slices, each sealed under
//! `BlobAddr(Layer::Media, hmac_id, seq, 0)` with `seq` starting at 0, followed by one terminal
//! manifest chunk at `seq = chunk_count`. The manifest pins the chunk count, the total plaintext
//! length and the SHA-256 of the whole file, so a crash mid-write reads as [`ArchiveError::Absent`]
//! and a truncated file is never served. Names are `HMAC(addr_key(0), media_id)` in hex, sharded
//! by their first two characters, so the folder (and whatever cloud syncs it) reveals no media id,
//! chat or file name.

use std::fmt::Write as _;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::blob::{
    self, BlobAddr, BlobError, Layer, MAX_BLOB_BYTES, MAX_HEADER_LEN, PAD_CLASS, TAG_LEN,
};
use crate::keys::{AddrKey, BlobKeyRing};

/// Plaintext bytes in one data chunk: the largest multiple of [`PAD_CLASS`] whose sealed form
/// (worst-case header + tag + padding) still fits [`MAX_BLOB_BYTES`].
pub const CHUNK_PAYLOAD_LEN: usize =
    (MAX_BLOB_BYTES - MAX_HEADER_LEN - TAG_LEN) / PAD_CLASS * PAD_CLASS;

// A zero-length chunk would make an entry with no data chunks indistinguishable from an absent
// one, and a non-multiple would break the canonical padding the codec enforces.
const _: () = assert!(CHUNK_PAYLOAD_LEN > 0 && CHUNK_PAYLOAD_LEN.is_multiple_of(PAD_CLASS));

/// Split a file into data-chunk payloads. Empty input yields no chunks.
pub fn split_chunks(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.chunks(CHUNK_PAYLOAD_LEN)
}

/// What the terminal manifest chunk pins. Serialized as JSON and sealed by the writer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveManifest {
    pub chunk_count: u64,
    pub total_plaintext_len: u64,
    pub sha256: [u8; 32],
}

/// The manifest's plaintext payload; the caller seals it at `seq = chunk_count`.
pub fn manifest_blob(manifest: &ArchiveManifest) -> Vec<u8> {
    serde_json::to_vec(manifest).expect("an archive manifest is always serializable")
}

/// Whether `m` describes exactly the entry the reader observed.
pub fn verify_manifest(
    m: &ArchiveManifest,
    chunk_count: u64,
    total_len: u64,
    sha256: &[u8; 32],
) -> bool {
    m.chunk_count == chunk_count && m.total_plaintext_len == total_len && &m.sha256 == sha256
}

/// `(2-hex shard, HMAC-SHA256(addr_key, media_id) hex)` — the name an entry has in the folder.
///
/// Stable for the life of the folder: the archive key is fixed at epoch 0, so a master rotation
/// never renames an entry. No plaintext id appears in either part.
pub fn hmac_name(addr_key: &AddrKey, media_id: &str) -> (String, String) {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(addr_key.as_bytes()).expect("HMAC accepts a 32-byte key");
    mac.update(media_id.as_bytes());
    let hex = hex_lower(&mac.finalize().into_bytes());
    let prefix = hex[..2].to_owned();
    (prefix, hex)
}

/// `<hmac-id>.<seq>.blob` — the file name of one chunk, inside the shard directory.
pub fn chunk_name(hmac_id: &str, seq: u64) -> String {
    format!("{hmac_id}.{seq}.blob")
}

/// Every way an archive entry can fail to be served.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ArchiveError {
    /// The entry is missing or incomplete: a chunk or the manifest is absent, the manifest does
    /// not describe this chunk set, or the reassembled bytes fail the length/hash check.
    #[error("archive entry is absent or incomplete")]
    Absent,
    /// A chunk that exists failed authentication or decoding; never serve a partial file.
    #[error("archive chunk failed authentication: {0}")]
    Corrupt(#[from] BlobError),
}

/// Reassemble one entry from its sealed chunks.
///
/// `last_seq` is the highest sequence number the folder holds for the entry (from listing the
/// `<hmac-id>.<seq>.blob` files); the manifest is expected there. `fetch` returns the sealed
/// bytes at a sequence, or `None` when that file is absent.
pub fn reassemble(
    ring: &BlobKeyRing,
    hmac_id: &str,
    last_seq: u64,
    mut fetch: impl FnMut(u64) -> Option<Vec<u8>>,
) -> Result<Zeroizing<Vec<u8>>, ArchiveError> {
    let sealed_manifest = fetch(last_seq).ok_or(ArchiveError::Absent)?;
    let manifest_addr = BlobAddr::new(Layer::Media, hmac_id, last_seq, 0);
    let manifest_plain = blob::open(ring, &manifest_addr, &sealed_manifest)?;
    let manifest: ArchiveManifest =
        serde_json::from_slice(&manifest_plain).map_err(|_| ArchiveError::Absent)?;
    if manifest.chunk_count != last_seq {
        return Err(ArchiveError::Absent);
    }
    let expected_len =
        usize::try_from(manifest.total_plaintext_len).map_err(|_| ArchiveError::Absent)?;
    let bound = manifest
        .chunk_count
        .checked_mul(CHUNK_PAYLOAD_LEN as u64)
        .ok_or(ArchiveError::Absent)?;
    if manifest.total_plaintext_len > bound {
        return Err(ArchiveError::Absent);
    }

    let mut out = Zeroizing::new(Vec::with_capacity(expected_len));
    for seq in 0..manifest.chunk_count {
        let sealed = fetch(seq).ok_or(ArchiveError::Absent)?;
        let addr = BlobAddr::new(Layer::Media, hmac_id, seq, 0);
        out.extend_from_slice(&blob::open(ring, &addr, &sealed)?);
    }
    if out.len() != expected_len {
        return Err(ArchiveError::Absent);
    }
    let digest: [u8; 32] = Sha256::digest(&out).into();
    if !verify_manifest(&manifest, manifest.chunk_count, out.len() as u64, &digest) {
        return Err(ArchiveError::Absent);
    }
    Ok(out)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(out, "{byte:02x}").expect("writing to a String never fails");
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::keys::MasterKey;

    fn master() -> MasterKey {
        MasterKey::from_bytes([3u8; 32])
    }

    fn name_for(media_id: &str) -> String {
        let master = master();
        hmac_name(&master.addr_key(0), media_id).1
    }

    /// Seal `data` at epoch 0 exactly as the archive writer does.
    fn seal_entry(hmac_id: &str, data: &[u8]) -> BTreeMap<u64, Vec<u8>> {
        let master = master();
        let key = master.blob_key(0);
        let mut files = BTreeMap::new();
        for (seq, payload) in split_chunks(data).enumerate() {
            let addr = BlobAddr::new(Layer::Media, hmac_id, seq as u64, 0);
            files.insert(seq as u64, blob::seal(&key, &addr, payload).unwrap());
        }
        let chunk_count = files.len() as u64;
        let manifest = ArchiveManifest {
            chunk_count,
            total_plaintext_len: data.len() as u64,
            sha256: Sha256::digest(data).into(),
        };
        let addr = BlobAddr::new(Layer::Media, hmac_id, chunk_count, 0);
        files.insert(
            chunk_count,
            blob::seal(&key, &addr, &manifest_blob(&manifest)).unwrap(),
        );
        files
    }

    #[test]
    fn chunk_payload_len_below_cap() {
        let master = master();
        let key = master.blob_key(0);
        let (_, hmac_id) = hmac_name(&master.addr_key(0), "media-1");
        assert_eq!(hmac_id.len(), 64, "a SHA-256 HMAC is 32 bytes of hex");

        let payload = vec![0xa5u8; CHUNK_PAYLOAD_LEN];
        let sealed =
            blob::seal(&key, &BlobAddr::new(Layer::Media, &hmac_id, 0, 0), &payload).unwrap();
        assert!(
            sealed.len() <= MAX_BLOB_BYTES,
            "a full chunk seals to {} bytes, over the {MAX_BLOB_BYTES} cap",
            sealed.len()
        );
    }

    #[test]
    fn roundtrip_across_mib_boundary() {
        let data: Vec<u8> = (0..3 * 1024 * 1024 + 1).map(|i| (i % 251) as u8).collect();
        let hmac_id = name_for("media-1");
        let files = seal_entry(&hmac_id, &data);
        assert_eq!(files.len(), 5, "4 data chunks plus the manifest");

        let master = master();
        let ring = BlobKeyRing::new(&master, [0]);
        let last_seq = *files.keys().next_back().unwrap();
        let out = reassemble(&ring, &hmac_id, last_seq, |seq| files.get(&seq).cloned()).unwrap();
        assert_eq!(&out[..], &data[..]);
    }

    #[test]
    fn manifest_pins_shape() {
        let manifest = ArchiveManifest {
            chunk_count: 4,
            total_plaintext_len: 3 * 1024 * 1024 + 1,
            sha256: [7u8; 32],
        };
        let json = manifest_blob(&manifest);
        let back: ArchiveManifest = serde_json::from_slice(&json).unwrap();
        assert_eq!(back, manifest);
        assert!(verify_manifest(
            &manifest,
            4,
            3 * 1024 * 1024 + 1,
            &[7u8; 32]
        ));
        assert!(!verify_manifest(
            &manifest,
            3,
            3 * 1024 * 1024 + 1,
            &[7u8; 32]
        ));
        assert!(!verify_manifest(&manifest, 4, 0, &[7u8; 32]));
        assert!(!verify_manifest(
            &manifest,
            4,
            3 * 1024 * 1024 + 1,
            &[8u8; 32]
        ));
    }

    #[test]
    fn truncated_entry_reads_absent() {
        let data: Vec<u8> = (0..3 * 1024 * 1024 + 1).map(|i| (i % 251) as u8).collect();
        let hmac_id = name_for("media-1");
        let mut files = seal_entry(&hmac_id, &data);
        let manifest_seq = *files.keys().next_back().unwrap();
        files.remove(&manifest_seq);

        let master = master();
        let ring = BlobKeyRing::new(&master, [0]);
        let last_seq = *files.keys().next_back().unwrap();
        let err =
            reassemble(&ring, &hmac_id, last_seq, |seq| files.get(&seq).cloned()).unwrap_err();
        assert_eq!(err, ArchiveError::Absent);

        let last_seq = 0;
        let missing_data = |_seq: u64| -> Option<Vec<u8>> { None };
        assert_eq!(
            reassemble(&ring, &hmac_id, last_seq, missing_data).unwrap_err(),
            ArchiveError::Absent,
            "a missing data chunk is absent, not partial bytes"
        );
    }

    #[test]
    fn names_are_stable() {
        let master = master();
        let addr_key = master.addr_key(0);
        let first = hmac_name(&addr_key, "media-1");
        assert_eq!(first, hmac_name(&master.addr_key(0), "media-1"));
        assert_eq!(first.0, first.1[..2]);
        assert_eq!(first.1.len(), 64);

        let other = hmac_name(&addr_key, "media-2");
        assert_ne!(first.1, other.1);
        assert!(!first.1.contains("media-1"), "no plaintext id in the name");
        assert_eq!(chunk_name(&first.1, 0), format!("{}.0.blob", first.1));
        assert_ne!(chunk_name(&first.1, 0), chunk_name(&first.1, 1));
    }
}
