//! Pure-Rust read-only parsers for Nintendo Switch / Tears of the Kingdom formats.

pub mod bntx;
pub mod byml;
pub mod mmh3;
pub mod msbt;
pub mod romfs;
pub mod sarc;

use thiserror::Error;

/// Error returned when decoding TotK binary containers, scripts, textures, or RomFS files.
#[derive(Debug, Error)]
pub enum FormatError {
    #[error("invalid format: {0}")]
    Invalid(&'static str),
    #[error("unexpected end of data at offset {offset} (need {need}, len {len})")]
    Truncated {
        offset: usize,
        need: usize,
        len: usize,
    },
    #[error("unsupported {kind}: 0x{value:x}")]
    Unsupported { kind: &'static str, value: u32 },
    #[error("file not found in RomFS: {0}")]
    NotFound(String),
    #[error("zstd decompression failed for {0}")]
    Decompress(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[inline]
pub(crate) fn slice(data: &[u8], off: usize, len: usize) -> Result<&[u8], FormatError> {
    let end = off.checked_add(len).ok_or(FormatError::Truncated {
        offset: off,
        need: len,
        len: data.len(),
    })?;
    data.get(off..end).ok_or(FormatError::Truncated {
        offset: off,
        need: len,
        len: data.len(),
    })
}

#[inline]
pub(crate) fn read_u16(data: &[u8], off: usize, le: bool) -> Result<u16, FormatError> {
    let b: [u8; 2] = slice(data, off, 2)?.try_into().unwrap();
    Ok(if le {
        u16::from_le_bytes(b)
    } else {
        u16::from_be_bytes(b)
    })
}

#[inline]
pub(crate) fn read_u32(data: &[u8], off: usize, le: bool) -> Result<u32, FormatError> {
    let b: [u8; 4] = slice(data, off, 4)?.try_into().unwrap();
    Ok(if le {
        u32::from_le_bytes(b)
    } else {
        u32::from_be_bytes(b)
    })
}

#[inline]
pub(crate) fn read_u64(data: &[u8], off: usize, le: bool) -> Result<u64, FormatError> {
    let b: [u8; 8] = slice(data, off, 8)?.try_into().unwrap();
    Ok(if le {
        u64::from_le_bytes(b)
    } else {
        u64::from_be_bytes(b)
    })
}

#[inline]
pub(crate) fn read_u24(data: &[u8], off: usize, le: bool) -> Result<u32, FormatError> {
    let b = slice(data, off, 3)?;
    Ok(if le {
        u32::from_le_bytes([b[0], b[1], b[2], 0])
    } else {
        u32::from_be_bytes([0, b[0], b[1], b[2]])
    })
}

#[inline]
pub(crate) fn read_cstr(data: &[u8], off: usize) -> Result<&str, FormatError> {
    let rest = data.get(off..).ok_or(FormatError::Truncated {
        offset: off,
        need: 1,
        len: data.len(),
    })?;
    let nul = rest
        .iter()
        .position(|&b| b == 0)
        .ok_or(FormatError::Invalid("unterminated string"))?;
    Ok(std::str::from_utf8(&rest[..nul]).unwrap_or(""))
}
