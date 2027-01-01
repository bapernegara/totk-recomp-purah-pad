//! MurmurHash3 x86 32-bit hash used by TotK for GameData keys and enum values.

/// Compute MurmurHash3 x86 32-bit hash of UTF-8 `text` with `seed` (typically `0`).
pub fn mmh3(text: &str, seed: u32) -> u32 {
    mmh3_bytes(text.as_bytes(), seed)
}

/// Compute MurmurHash3 x86 32-bit hash of raw `key` bytes.
pub fn mmh3_bytes(key: &[u8], seed: u32) -> u32 {
    const C1: u32 = 0xCC9E_2D51;
    const C2: u32 = 0x1B87_3593;

    let mut h = seed;
    let (chunks, tail) = key.as_chunks::<4>();

    for &chunk in chunks {
        let mut k = u32::from_le_bytes(chunk);
        k = k.wrapping_mul(C1).rotate_left(15).wrapping_mul(C2);
        h ^= k;
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xE654_6B64);
    }

    let mut k = 0u32;
    if tail.len() >= 3 {
        k ^= u32::from(tail[2]) << 16;
    }
    if tail.len() >= 2 {
        k ^= u32::from(tail[1]) << 8;
    }
    if !tail.is_empty() {
        k ^= u32::from(tail[0]);
        k = k.wrapping_mul(C1).rotate_left(15).wrapping_mul(C2);
        h ^= k;
    }

    h ^= key.len() as u32;
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h
}
