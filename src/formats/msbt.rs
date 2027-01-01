//! MSBT (Message Studio Binary Text) reader matching `totk_formats.parse_msbt`.

use std::collections::HashMap;

use super::{FormatError, read_u16, read_u32, slice};

/// Parse an MSBT file into `{label: cleaned_text}`.
pub fn parse_msbt(data: &[u8]) -> Result<HashMap<String, String>, FormatError> {
    if slice(data, 0, 8)? != b"MsgStdBn" {
        return Err(FormatError::Invalid("missing MsgStdBn magic"));
    }
    let bom = slice(data, 8, 2)?;
    let le = match bom {
        b"\xff\xfe" => true,
        b"\xfe\xff" => false,
        _ => return Err(FormatError::Invalid("invalid MSBT BOM")),
    };
    let sections = read_u16(data, 0x0E, le)? as usize;
    let mut off = 0x20usize;
    let mut labels: Vec<(String, usize)> = Vec::new();
    let mut texts: Vec<String> = Vec::new();

    for _ in 0..sections {
        if off + 16 > data.len() {
            break;
        }
        let magic = slice(data, off, 4)?;
        let size = read_u32(data, off + 4, le)? as usize;
        let body = off + 16;
        if body + size > data.len() {
            return Err(FormatError::Truncated {
                offset: body,
                need: size,
                len: data.len(),
            });
        }
        match magic {
            b"LBL1" => {
                let groups = read_u32(data, body, le)? as usize;
                for g in 0..groups {
                    let cnt = read_u32(data, body + 4 + g * 8, le)? as usize;
                    let loff = read_u32(data, body + 8 + g * 8, le)? as usize;
                    let mut p = body + loff;
                    for _ in 0..cnt {
                        let ln = *slice(data, p, 1)?.first().unwrap() as usize;
                        let name_bytes = slice(data, p + 1, ln)?;
                        let name = String::from_utf8_lossy(name_bytes).into_owned();
                        let idx = read_u32(data, p + 1 + ln, le)? as usize;
                        labels.push((name, idx));
                        p += 1 + ln + 4;
                    }
                }
            }
            b"TXT2" => {
                let cnt = read_u32(data, body, le)? as usize;
                let mut offs = Vec::with_capacity(cnt + 1);
                for i in 0..cnt {
                    offs.push(read_u32(data, body + 4 + i * 4, le)? as usize);
                }
                offs.push(size);
                texts.reserve(cnt);
                for i in 0..cnt {
                    let start = offs[i].min(size);
                    let end = offs[i + 1].min(size);
                    let raw = if end >= start {
                        &data[body + start..body + end]
                    } else {
                        &[]
                    };
                    texts.push(clean_msbt_text(raw, le));
                }
            }
            _ => {}
        }
        off = (body + size + 15) & !15;
    }

    let mut out = HashMap::with_capacity(labels.len());
    for (name, idx) in labels {
        if let Some(txt) = texts.get(idx) {
            out.insert(name, txt.clone());
        }
    }
    Ok(out)
}

fn clean_msbt_text(raw: &[u8], le: bool) -> String {
    let n = raw.len() / 2;
    if n == 0 {
        return String::new();
    }
    let mut units = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let b = [raw[i * 2], raw[i * 2 + 1]];
        let c = if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        };
        if c == 0 {
            break;
        }
        if c == 0x0E {
            let size = if i + 3 < n {
                let sb = [raw[(i + 3) * 2], raw[(i + 3) * 2 + 1]];
                (if le {
                    u16::from_le_bytes(sb)
                } else {
                    u16::from_be_bytes(sb)
                }) as usize
            } else {
                0
            };
            i += 4 + size / 2;
            continue;
        }
        if c == 0x0F {
            i += 3;
            continue;
        }
        units.push(c);
        i += 1;
    }
    let decoded = String::from_utf16_lossy(&units)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    collapse_blank_lines(&decoded).trim().to_string()
}

fn collapse_blank_lines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut nl_run = 0usize;
    for ch in s.chars() {
        if ch == '\n' {
            nl_run += 1;
            if nl_run <= 2 {
                out.push(ch);
            }
        } else {
            nl_run = 0;
            out.push(ch);
        }
    }
    out
}
