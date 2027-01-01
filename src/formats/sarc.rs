//! SARC archive reader (zero-copy slices, little- and big-endian).

use std::collections::HashMap;

use super::{FormatError, read_cstr, read_u16, read_u32, slice};

/// Unpack a SARC archive into `{name: bytes}` borrowing directly from `data`.
pub fn parse_sarc(data: &[u8]) -> Result<HashMap<String, &[u8]>, FormatError> {
    if slice(data, 0, 4)? != b"SARC" {
        return Err(FormatError::Invalid("missing SARC magic"));
    }
    let bom = slice(data, 6, 2)?;
    let le = match bom {
        b"\xff\xfe" => true,
        b"\xfe\xff" => false,
        _ => return Err(FormatError::Invalid("invalid SARC BOM")),
    };
    let header_size = read_u16(data, 4, le)? as usize;
    let data_start = read_u32(data, 0x0C, le)? as usize;

    let sfat = header_size;
    if slice(data, sfat, 4)? != b"SFAT" {
        return Err(FormatError::Invalid("missing SFAT header in SARC"));
    }
    let count = read_u16(data, sfat + 6, le)? as usize;
    let nodes_off = sfat + 12;
    let sfnt = nodes_off + count * 16;
    if slice(data, sfnt, 4)? != b"SFNT" {
        return Err(FormatError::Invalid("missing SFNT header in SARC"));
    }
    let names_start = sfnt + 8;

    let mut out = HashMap::with_capacity(count);
    for i in 0..count {
        let off = nodes_off + i * 16;
        let hash = read_u32(data, off, le)?;
        let attr = read_u32(data, off + 4, le)?;
        let start = read_u32(data, off + 8, le)? as usize;
        let end = read_u32(data, off + 12, le)? as usize;
        if end < start {
            return Err(FormatError::Invalid("SARC entry end < start"));
        }
        let name = if (attr & 0x0100_0000) != 0 {
            let name_off = ((attr & 0xFFFF) as usize) * 4;
            read_cstr(data, names_start + name_off)?.to_string()
        } else {
            format!("{hash:08x}")
        };
        let entry = slice(data, data_start + start, end - start)?;
        out.insert(name, entry);
    }
    Ok(out)
}
