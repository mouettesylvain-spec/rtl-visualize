//! `.rtlvdb` serialization: header + zstd(rkyv archive).
//!
//! Layout: magic[8] | schema_version u32 LE | payload_len u64 LE | blake3(payload)[32] | payload.

use std::io::Read;
use std::path::Path;

use rkyv::rancor::Error as RkyvError;
use rkyv::util::AlignedVec;

use crate::SCHEMA_VERSION;
use crate::model::ModuleDb;

const MAGIC: &[u8; 8] = b"RTLVDB\0\0";
const HEADER_LEN: usize = 8 + 4 + 8 + 32;
const ZSTD_LEVEL: i32 = 1;
/// Upper bound on decompressed size, guards against decompression bombs.
const MAX_DECOMPRESSED: u64 = 1 << 32;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("file too short / truncated")]
    Truncated,
    #[error("bad magic: not an rtlvdb file")]
    BadMagic,
    #[error("schema version mismatch: file has {found}, expected {expected}")]
    SchemaMismatch { found: u32, expected: u32 },
    #[error("payload checksum mismatch (corrupt file)")]
    Checksum,
    #[error("decompression failed: {0}")]
    Decompress(std::io::Error),
    #[error("invalid archive: {0}")]
    Archive(String),
}

pub fn schema_version() -> u32 {
    SCHEMA_VERSION
}

/// Frame an rkyv archive: compress and prepend the header.
pub(crate) fn frame(magic: &[u8; 8], raw: &[u8]) -> Result<Vec<u8>, DbError> {
    let payload = zstd::bulk::compress(raw, ZSTD_LEVEL)?;
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(magic);
    out.extend_from_slice(&SCHEMA_VERSION.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(blake3::hash(&payload).as_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Validate the header and decompress the payload. Never panics on bad input.
pub(crate) fn unframe(magic: &[u8; 8], bytes: &[u8]) -> Result<AlignedVec<16>, DbError> {
    if bytes.len() < 8 {
        return Err(DbError::Truncated);
    }
    if &bytes[..8] != magic {
        return Err(DbError::BadMagic);
    }
    if bytes.len() < HEADER_LEN {
        return Err(DbError::Truncated);
    }
    let found = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    if found != SCHEMA_VERSION {
        return Err(DbError::SchemaMismatch {
            found,
            expected: SCHEMA_VERSION,
        });
    }
    let len = u64::from_le_bytes(bytes[12..20].try_into().unwrap());
    let payload = &bytes[HEADER_LEN..];
    if payload.len() as u64 != len {
        return Err(DbError::Truncated);
    }
    if blake3::hash(payload).as_bytes() != &bytes[20..52] {
        return Err(DbError::Checksum);
    }
    let mut aligned = AlignedVec::<16>::new();
    let mut dec = zstd::Decoder::new(payload).map_err(DbError::Decompress)?;
    let mut limited = (&mut dec).take(MAX_DECOMPRESSED);
    std::io::copy(&mut limited, &mut aligned).map_err(DbError::Decompress)?;
    Ok(aligned)
}

/// Write `bytes` to `path` atomically (temp file + rename).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), DbError> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Memory-map `path` and run `f` on its bytes.
pub(crate) fn with_mapped<T>(
    path: &Path,
    f: impl FnOnce(&[u8]) -> Result<T, DbError>,
) -> Result<T, DbError> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() == 0 {
        return Err(DbError::Truncated);
    }
    // SAFETY: the map is read-only and dropped before returning; files are written
    // atomically via rename, so they are not truncated in place by this crate.
    #[allow(unsafe_code)]
    let map = unsafe { memmap2::Mmap::map(&file)? };
    f(&map)
}

impl ModuleDb {
    /// Serialize to the on-disk byte format.
    pub fn to_bytes(&self) -> Result<Vec<u8>, DbError> {
        let raw = rkyv::to_bytes::<RkyvError>(self).map_err(|e| DbError::Archive(e.to_string()))?;
        frame(MAGIC, &raw)
    }

    /// Parse and validate the on-disk byte format. Never panics on bad input.
    pub fn from_bytes(bytes: &[u8]) -> Result<ModuleDb, DbError> {
        let aligned = unframe(MAGIC, bytes)?;
        rkyv::from_bytes::<ModuleDb, RkyvError>(&aligned)
            .map_err(|e| DbError::Archive(e.to_string()))
    }

    /// Write to `path` atomically (temp file + rename).
    pub fn write_to(&self, path: impl AsRef<Path>) -> Result<(), DbError> {
        write_atomic(path.as_ref(), &self.to_bytes()?)
    }

    /// Memory-map `path` and load it.
    pub fn open(path: impl AsRef<Path>) -> Result<ModuleDb, DbError> {
        with_mapped(path.as_ref(), ModuleDb::from_bytes)
    }
}
