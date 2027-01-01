//! BNTX / BRTI texture decoder (Tegra X1 block-linear deswizzle + ASTC/BC1-7/RGBA8).

use image::{ImageBuffer, Rgba, RgbaImage};

use super::{FormatError, read_u16, read_u32, read_u64, slice};

#[inline]
const fn div_up(a: usize, b: usize) -> usize {
    a.div_ceil(b)
}

fn astc_block_dims(kind: u32) -> Option<(usize, usize)> {
    match kind {
        0x2D => Some((4, 4)),
        0x2E => Some((5, 4)),
        0x2F => Some((5, 5)),
        0x30 => Some((6, 5)),
        0x31 => Some((6, 6)),
        0x32 => Some((8, 5)),
        0x33 => Some((8, 6)),
        0x34 => Some((8, 8)),
        0x35 => Some((10, 5)),
        0x36 => Some((10, 6)),
        0x37 => Some((10, 8)),
        0x38 => Some((10, 10)),
        0x39 => Some((12, 10)),
        0x3A => Some((12, 12)),
        _ => None,
    }
}

/// Convert Tegra X1 block-linear memory into linear layout (in units of `bpp`-byte blocks).
pub fn deswizzle(
    data: &[u8],
    width_blocks: usize,
    height_blocks: usize,
    bpp: usize,
    block_height_log2: u32,
) -> Vec<u8> {
    let block_height = 1usize << (block_height_log2 & 7);
    let gobs_wide = div_up(width_blocks * bpp, 64);
    let row_bytes = width_blocks * bpp;
    let mut out = vec![0u8; row_bytes * height_blocks];
    let max_len = data.len();

    for y in 0..height_blocks {
        let y_base = (y / (8 * block_height)) * 512 * block_height * gobs_wide
            + ((y % (8 * block_height)) / 8) * 512
            + ((y % 8) / 2) * 64
            + (y % 2) * 16;
        let mut o = y * row_bytes;
        for x in 0..width_blocks {
            let xb = x * bpp;
            let addr = y_base
                + (xb / 64) * 512 * block_height
                + ((xb % 64) / 32) * 256
                + ((xb % 32) / 16) * 32
                + (xb % 16);
            if addr + bpp <= max_len {
                out[o..o + bpp].copy_from_slice(&data[addr..addr + bpp]);
            }
            o += bpp;
        }
    }
    out
}

/// List all BRTI textures in a BNTX buffer as `(name, offset)`.
pub fn list_bntx_textures(data: &[u8]) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = find_bytes(&data[pos..], b"BRTI") {
        let idx = pos + rel;
        if idx + 0x78 <= data.len()
            && let Ok(name_at) = read_u64(data, idx + 0x60, true)
        {
            let name_at = name_at as usize;
            if let Ok(n) = read_u16(data, name_at, true)
                && let Ok(name_bytes) = slice(data, name_at + 2, n as usize)
            {
                out.push((String::from_utf8_lossy(name_bytes).into_owned(), idx));
            }
        }
        pos = idx + 4;
    }
    out
}

/// Decode the BRTI texture at `offset` (or the first BRTI if `None`) into an RGBA8 image.
pub fn decode_bntx_image(data: &[u8], offset: Option<usize>) -> Result<RgbaImage, FormatError> {
    let i = match offset {
        Some(off) => off,
        None => find_bytes(data, b"BRTI")
            .ok_or(FormatError::Invalid("no BRTI texture found in BNTX"))?,
    };
    let fmt = read_u32(data, i + 0x1C, true)?;
    let width = read_u32(data, i + 0x24, true)? as usize;
    let height = read_u32(data, i + 0x28, true)? as usize;
    let layout = read_u32(data, i + 0x34, true)?;
    let image_size = read_u32(data, i + 0x50, true)? as usize;
    let ptrs = read_u64(data, i + 0x70, true)? as usize;
    let mip0 = read_u64(data, ptrs, true)? as usize;
    let src = slice(data, mip0, image_size)?;
    let kind = fmt >> 8;

    let mut rgba = vec![0u32; width * height];

    if let Some((bw, bh)) = astc_block_dims(kind) {
        let raw = deswizzle(src, div_up(width, bw), div_up(height, bh), 16, layout & 7);
        texture2ddecoder::decode_astc(&raw, width, height, bw, bh, &mut rgba)
            .map_err(|_| FormatError::Invalid("ASTC decode failed"))?;
        return Ok(u32_bgra_to_rgba_image(&rgba, width as u32, height as u32));
    }

    match kind {
        0x1A => {
            let raw = deswizzle(src, div_up(width, 4), div_up(height, 4), 8, layout & 7);
            texture2ddecoder::decode_bc1(&raw, width, height, &mut rgba)
                .map_err(|_| FormatError::Invalid("BC1 decode failed"))?;
            Ok(u32_bgra_to_rgba_image(&rgba, width as u32, height as u32))
        }
        0x1C => {
            let raw = deswizzle(src, div_up(width, 4), div_up(height, 4), 16, layout & 7);
            texture2ddecoder::decode_bc3(&raw, width, height, &mut rgba)
                .map_err(|_| FormatError::Invalid("BC3 decode failed"))?;
            Ok(u32_bgra_to_rgba_image(&rgba, width as u32, height as u32))
        }
        0x1D => {
            let raw = deswizzle(src, div_up(width, 4), div_up(height, 4), 8, layout & 7);
            texture2ddecoder::decode_bc4(&raw, width, height, &mut rgba)
                .map_err(|_| FormatError::Invalid("BC4 decode failed"))?;
            // Match totk_formats.py: BC4 mask -> white RGB, red channel moved to alpha.
            let mut buf = Vec::with_capacity(width * height * 4);
            for &px in &rgba {
                let r = ((px >> 16) & 0xFF) as u8;
                buf.extend_from_slice(&[255, 255, 255, r]);
            }
            Ok(ImageBuffer::<Rgba<u8>, _>::from_raw(width as u32, height as u32, buf).unwrap())
        }
        0x1E => {
            let raw = deswizzle(src, div_up(width, 4), div_up(height, 4), 16, layout & 7);
            texture2ddecoder::decode_bc5(&raw, width, height, &mut rgba)
                .map_err(|_| FormatError::Invalid("BC5 decode failed"))?;
            Ok(u32_bgra_to_rgba_image(&rgba, width as u32, height as u32))
        }
        0x20 => {
            let raw = deswizzle(src, div_up(width, 4), div_up(height, 4), 16, layout & 7);
            texture2ddecoder::decode_bc7(&raw, width, height, &mut rgba)
                .map_err(|_| FormatError::Invalid("BC7 decode failed"))?;
            Ok(u32_bgra_to_rgba_image(&rgba, width as u32, height as u32))
        }
        0x0B => {
            let raw = deswizzle(src, width, height, 4, layout & 7);
            Ok(ImageBuffer::<Rgba<u8>, _>::from_raw(width as u32, height as u32, raw).unwrap())
        }
        _ => Err(FormatError::Unsupported {
            kind: "BNTX texture format",
            value: fmt,
        }),
    }
}

/// Convert `texture2ddecoder` `0xAARRGGBB` (`u32` BGRA LE) pixels to `RgbaImage`.
fn u32_bgra_to_rgba_image(pixels: &[u32], width: u32, height: u32) -> RgbaImage {
    let mut buf = Vec::with_capacity(pixels.len() * 4);
    for &px in pixels {
        let [b, g, r, a] = px.to_le_bytes();
        buf.extend_from_slice(&[r, g, b, a]);
    }
    ImageBuffer::<Rgba<u8>, _>::from_raw(width, height, buf).unwrap()
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}
