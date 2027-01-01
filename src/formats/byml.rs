//! BYML (Binary YAML) v2–v7 reader matching `totk_formats.parse_byml`.

use std::collections::HashMap;

use super::{FormatError, read_cstr, read_u24, read_u32, read_u64, slice};

/// Decoded BYML value.
#[derive(Debug, Clone, PartialEq)]
pub enum BymlValue {
    Null,
    Bool(bool),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F32(f32),
    F64(f64),
    String(String),
    Binary(Vec<u8>),
    Array(Vec<BymlValue>),
    Dict(HashMap<String, BymlValue>),
}

impl BymlValue {
    pub fn as_dict(&self) -> Option<&HashMap<String, BymlValue>> {
        match self {
            Self::Dict(d) => Some(d),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[BymlValue]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::F32(v) => Some(*v as f64),
            Self::F64(v) => Some(*v),
            Self::I32(v) => Some(*v as f64),
            Self::U32(v) => Some(*v as f64),
            Self::I64(v) => Some(*v as f64),
            Self::U64(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::I32(v) => Some(*v as i64),
            Self::U32(v) => Some(*v as i64),
            Self::I64(v) => Some(*v),
            Self::U64(v) => i64::try_from(*v).ok(),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::U32(v) => Some(*v as u64),
            Self::U64(v) => Some(*v),
            Self::I32(v) => u64::try_from(*v).ok(),
            Self::I64(v) => u64::try_from(*v).ok(),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&BymlValue> {
        self.as_dict()?.get(key)
    }
}

/// Decode a BYML document (`YB` little-endian or `BY` big-endian, v2–v7).
pub fn parse_byml(data: &[u8]) -> Result<BymlValue, FormatError> {
    let magic = slice(data, 0, 2)?;
    let le = match magic {
        b"YB" => true,
        b"BY" => false,
        _ => return Err(FormatError::Invalid("missing BYML magic")),
    };
    let key_off = read_u32(data, 4, le)? as usize;
    let str_off = read_u32(data, 8, le)? as usize;
    let root_off = read_u32(data, 12, le)? as usize;

    let keys = read_strtab(data, key_off, le)?;
    let strings = read_strtab(data, str_off, le)?;

    if root_off == 0 {
        return Ok(BymlValue::Null);
    }
    read_node(data, root_off, le, &keys, &strings)
}

fn read_strtab(data: &[u8], off: usize, le: bool) -> Result<Vec<&str>, FormatError> {
    if off == 0 {
        return Ok(Vec::new());
    }
    let count = read_u24(data, off + 1, le)? as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let rel = read_u32(data, off + 4 + i * 4, le)? as usize;
        out.push(read_cstr(data, off + rel)?);
    }
    Ok(out)
}

fn read_val(
    data: &[u8],
    ty: u8,
    raw: u32,
    le: bool,
    keys: &[&str],
    strings: &[&str],
) -> Result<BymlValue, FormatError> {
    match ty {
        0xA0 => {
            let s = strings
                .get(raw as usize)
                .ok_or(FormatError::Invalid("BYML string index out of bounds"))?;
            Ok(BymlValue::String((*s).to_string()))
        }
        0xA1 => {
            let off = raw as usize;
            let sz = read_u32(data, off, le)? as usize;
            Ok(BymlValue::Binary(slice(data, off + 4, sz)?.to_vec()))
        }
        0xD0 => Ok(BymlValue::Bool(raw != 0)),
        0xD1 => Ok(BymlValue::I32(raw as i32)),
        0xD2 => Ok(BymlValue::F32(f32::from_bits(raw))),
        0xD3 => Ok(BymlValue::U32(raw)),
        0xD4 => Ok(BymlValue::I64(read_u64(data, raw as usize, le)? as i64)),
        0xD5 => Ok(BymlValue::U64(read_u64(data, raw as usize, le)?)),
        0xD6 => Ok(BymlValue::F64(f64::from_bits(read_u64(
            data,
            raw as usize,
            le,
        )?))),
        0xFF => Ok(BymlValue::Null),
        0xC0 | 0xC1 | 0x20 | 0x21 => read_node(data, raw as usize, le, keys, strings),
        _ => Ok(BymlValue::U32(raw)),
    }
}

fn read_node(
    data: &[u8],
    off: usize,
    le: bool,
    keys: &[&str],
    strings: &[&str],
) -> Result<BymlValue, FormatError> {
    let ty = *slice(data, off, 1)?.first().unwrap();
    let count = read_u24(data, off + 1, le)? as usize;
    match ty {
        0xC0 => {
            let types = slice(data, off + 4, count)?;
            let vals_off = off + 4 + ((count + 3) & !3);
            let mut arr = Vec::with_capacity(count);
            for (i, &vt) in types.iter().enumerate() {
                let raw = read_u32(data, vals_off + i * 4, le)?;
                arr.push(read_val(data, vt, raw, le, keys, strings)?);
            }
            Ok(BymlValue::Array(arr))
        }
        0xC1 => {
            let mut map = HashMap::with_capacity(count);
            for i in 0..count {
                let p = off + 4 + i * 8;
                let k_idx = read_u24(data, p, le)? as usize;
                let vt = *slice(data, p + 3, 1)?.first().unwrap();
                let raw = read_u32(data, p + 4, le)?;
                let key = keys
                    .get(k_idx)
                    .ok_or(FormatError::Invalid("BYML key index out of bounds"))?;
                map.insert(
                    (*key).to_string(),
                    read_val(data, vt, raw, le, keys, strings)?,
                );
            }
            Ok(BymlValue::Dict(map))
        }
        0x20 | 0x21 => {
            let entry_size = if ty == 0x20 { 8 } else { 12 };
            let val_types_off = off + 4 + count * entry_size;
            let mut map = HashMap::with_capacity(count);
            for i in 0..count {
                let p = off + 4 + i * entry_size;
                let (h_key, v_raw) = if ty == 0x20 {
                    (
                        u64::from(read_u32(data, p, le)?),
                        read_u32(data, p + 4, le)?,
                    )
                } else {
                    (read_u64(data, p, le)?, read_u32(data, p + 8, le)?)
                };
                let vt = *slice(data, val_types_off + i, 1)?.first().unwrap();
                map.insert(
                    format!("0x{h_key:x}"),
                    read_val(data, vt, v_raw, le, keys, strings)?,
                );
            }
            Ok(BymlValue::Dict(map))
        }
        _ => Err(FormatError::Unsupported {
            kind: "BYML node type",
            value: ty as u32,
        }),
    }
}
