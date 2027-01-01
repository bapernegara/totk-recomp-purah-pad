//! Map icon baking, region mask extraction, cyan borders, and on-demand icon decoding.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use image::imageops::{FilterType, blur, overlay, resize};
use image::{GrayImage, ImageBuffer, Luma, Rgba, RgbaImage};

use super::{AssetError, Singleflight, StatusReporter, pick_latest_product, save_png_atomic};
use crate::formats::bntx::{decode_bntx_image, list_bntx_textures};
use crate::formats::romfs::Romfs;
use crate::formats::sarc::parse_sarc;

/// Tower region bounding box `(col0, row0, width_tiles, height_tiles)`.
pub type MaskBounds = (i32, i32, i32, i32);

/// Tower region bounding boxes.
pub const OPEN_MASK_BOUNDS: &[(&str, MaskBounds)] = &[
    ("Tower01", (4, 3, 3, 3)),
    ("Tower02", (1, 2, 5, 4)),
    ("Tower03", (2, 0, 5, 4)),
    ("Tower04", (6, 0, 5, 5)),
    ("Tower05", (8, 0, 4, 4)),
    ("Tower06", (6, 3, 4, 5)),
    ("Tower07", (7, 2, 5, 4)),
    ("Tower08", (3, 5, 4, 3)),
    ("Tower09", (0, 6, 6, 4)),
    ("Tower10", (0, 4, 5, 4)),
    ("Tower11", (7, 6, 5, 4)),
    ("Tower12", (4, 0, 4, 4)),
    ("Tower13", (4, 5, 5, 5)),
    ("Tower14", (8, 5, 4, 4)),
    ("Tower15", (0, 0, 4, 5)),
];

pub const MAP_ICON_RECIPES: &[(&str, &str, &str, Option<[u8; 3]>)] = &[
    (
        "shrine",
        "mask",
        "MapIconDungeon_L_Icon^s",
        Some([62, 232, 200]),
    ),
    (
        "lightroot",
        "mask",
        "MapIconArrivalPoint_L_FrameIcon^s",
        Some([255, 168, 66]),
    ),
    ("tower", "mask", "MapIconTower_00^s", Some([72, 206, 255])),
    ("cave", "ui", "MapIconCaveL_72x72^w", None),
    ("dispenser", "ui", "MapIconRecycleBox_00^w", None),
    (
        "dragon_tear",
        "mask",
        "MapIconDragonTears_00^s",
        Some([130, 235, 195]),
    ),
    ("great_fairy", "ui", "MapIconFairy_72x72^w", None),
    ("korok", "ui", "MapIconKorok^w", None),
    ("carry_korok", "ui", "MapIconKorok_x2^w", None),
    ("armor_chest", "ui", "MapIconShopArmor_58x58^w", None),
    ("treasure_chest", "ui", "MapIconTreasureBox_72x72^w", None),
    ("shop_armor", "ui", "MapIconShopArmor_58x58^w", None),
    ("shop_general", "ui", "MapIconShopGeneral_58x58^w", None),
    ("shop_inn", "ui", "MapIconShopInn_58x58^w", None),
    ("shop_dye", "ui", "MapIconShopDyeing_58x58^w", None),
    ("shop_jewelry", "ui", "MapIconShopJewelery_58x58^w", None),
    ("shop_bar", "ui", "MapIconShopBar_58x58^w", None),
    ("shop_cook", "ui", "MapIconShopCook_58x58^w", None),
    ("shop_etc", "ui", "MapIconShopEtc_58x58^w", None),
    ("shop_treasure", "ui", "MapIconShopTreasure_58x58^w", None),
    (
        "shop_energy",
        "ui",
        "MapIconImportantShopEnergy_58x58^w",
        None,
    ),
    (
        "shop_weapon",
        "ui",
        "MapIconImportantShopWeapon_58x58^w",
        None,
    ),
    ("shop_horse", "ui", "MapIconShopHorse_58x58^w", None),
    ("shop_evil", "ui", "MapIconShopEvil_58x58^w", None),
    ("shop_milk", "ui", "MapIconShopMilk_58x58^w", None),
    ("shop_school", "ui", "MapIconShopSchool_58x58^w", None),
    ("shop_monster", "ui", "MapIconShopMonster_58x58^w", None),
    ("stable", "ui", "MapIconBuildingStableInn_58x58^w", None),
    (
        "entity_npc",
        "badge",
        "MapIconHuman_72x72^w",
        Some([94, 200, 255]),
    ),
    (
        "entity_npc_quest",
        "quest_npc",
        "MapIconHuman_72x72^w",
        Some([255, 210, 64]),
    ),
    (
        "entity_animal",
        "badge",
        "MapIconHorse_66x66^w",
        Some([242, 185, 80]),
    ),
    (
        "entity_plant",
        "badge",
        "MapIconLeaf_72x72^w",
        Some([94, 224, 123]),
    ),
    (
        "entity_monster",
        "badge",
        "MapIconSkull_72x72^w",
        Some([255, 94, 108]),
    ),
    (
        "player",
        "mask",
        "Nt_MapPlayerIconNew_00^s",
        Some([255, 214, 64]),
    ),
    ("death", "ui", "MapIconDead_64x64^w", None),
    ("sky", "mask", "MapTabIcon_Sky^s", Some([240, 240, 240])),
    (
        "surface",
        "mask",
        "MapTabIcon_Ground^s",
        Some([240, 240, 240]),
    ),
    ("depths", "mask", "MapTabIcon_Cave^s", Some([240, 240, 240])),
    (
        "pin_Red",
        "pin",
        "MapPinIconSmall0_00^s",
        Some([255, 77, 90]),
    ),
    (
        "pin_Blue",
        "pin",
        "MapPinIconSmall1_00^s",
        Some([60, 157, 255]),
    ),
    (
        "pin_Yellow",
        "pin",
        "MapPinIconSmall2_00^s",
        Some([255, 214, 56]),
    ),
    (
        "pin_Green",
        "pin",
        "MapPinIconSmall3_00^s",
        Some([76, 230, 124]),
    ),
    (
        "pin_Purple",
        "pin",
        "MapPinIconSmall4_00^s",
        Some([196, 110, 255]),
    ),
    (
        "pin_LightBlue",
        "pin",
        "MapPinIconSmall5_00^s",
        Some([72, 235, 255]),
    ),
    ("stamp_Sword", "ui", "MapIconWeapon_72x72^w", None),
    ("stamp_Pot", "ui", "MapIconCuisine_72x72^w", None),
    ("stamp_Human", "ui", "MapIconHuman_72x72^w", None),
    ("stamp_Rhombus", "ui", "MapIconSquare_72x72^w", None),
    ("stamp_Heart", "ui", "MapIconHeart_72x72^w", None),
    ("stamp_Star", "ui", "MapIconStar_72x72^w", None),
    (
        "stamp_TreasureBox",
        "ui",
        "MapIconTreasureBox_72x72^w",
        None,
    ),
    ("stamp_Skull", "ui", "MapIconSkull_72x72^w", None),
    ("stamp_Leaf", "ui", "MapIconLeaf_72x72^w", None),
    ("stamp_Ore", "ui", "MapIconOre_72x72^w", None),
    ("bubbul", "item", "Item_Enemy_115", None),
    ("sages_will", "item", "Item_SageSoul", None),
    ("old_map", "item", "Obj_TreasureMap_00", None),
    ("schema_stone", "item", "Obj_AutoBuilderDraft_00", None),
    (
        "yiga_schematic",
        "item",
        "Obj_AutoBuilderDraftAssassin_00",
        None,
    ),
    ("hinox", "pb", "Enemy_Giant_Junior", None),
    ("talus", "pb", "Enemy_Golem_Junior", None),
    ("molduga", "pb", "Enemy_Sandworm", None),
    (
        "flux_construct",
        "pb",
        "Enemy_Zonau_BlockMaster_Junior",
        None,
    ),
    ("frox", "pb", "Enemy_Mogurudo_Junior", None),
    ("gleeok", "pb", "Enemy_Drake_Fire", None),
    ("lynel", "pb", "Enemy_Lynel_Junior", None),
];

fn extract_alpha(img: &RgbaImage) -> GrayImage {
    let (w, h) = img.dimensions();
    let mut out = GrayImage::new(w, h);
    for (p, a) in img.pixels().zip(out.pixels_mut()) {
        a.0[0] = p.0[3];
    }
    out
}

fn filter_box_extrema(src: &GrayImage, size: usize, is_max: bool) -> GrayImage {
    let r = (size / 2) as i32;
    let (w, h) = (src.width() as i32, src.height() as i32);
    let mut out = GrayImage::new(src.width(), src.height());
    for y in 0..h {
        for x in 0..w {
            let mut acc = if is_max { 0u8 } else { 255u8 };
            for dy in -r..=r {
                let ny = (y + dy).clamp(0, h - 1) as u32;
                for dx in -r..=r {
                    let nx = (x + dx).clamp(0, w - 1) as u32;
                    let v = src.get_pixel(nx, ny).0[0];
                    acc = if is_max { acc.max(v) } else { acc.min(v) };
                }
            }
            out.put_pixel(x as u32, y as u32, Luma([acc]));
        }
    }
    out
}

fn fit_icon(img: &RgbaImage, size: u32, box_sz: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (w, h, 0u32, 0u32);
    let mut found = false;
    for y in 0..h {
        for x in 0..w {
            if img.get_pixel(x, y).0[3] > 80 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + 1);
                max_y = max_y.max(y + 1);
            }
        }
    }
    let (x0, y0, x1, y1) = if found {
        (
            min_x.saturating_sub(2),
            min_y.saturating_sub(2),
            (max_x + 2).min(w),
            (max_y + 2).min(h),
        )
    } else {
        (0, 0, w, h)
    };
    let cw = (x1 - x0).max(1);
    let ch = (y1 - y0).max(1);
    let cropped = image::imageops::crop_imm(img, x0, y0, cw, ch).to_image();
    let scale = box_sz as f64 / cw.max(ch) as f64;
    let rw = ((cw as f64 * scale).round_ties_even() as u32).max(1);
    let rh = ((ch as f64 * scale).round_ties_even() as u32).max(1);
    let resized = resize(&cropped, rw, rh, FilterType::Lanczos3);
    let mut out = RgbaImage::new(size, size);
    overlay(
        &mut out,
        &resized,
        ((size as i64) - (rw as i64)) / 2,
        ((size as i64) - (rh as i64)) / 2,
    );
    out
}

fn with_outline(img: &RgbaImage, width: usize, opacity: f32) -> RgbaImage {
    let alpha = extract_alpha(img);
    let dilated = filter_box_extrema(&alpha, width, true);
    let blurred = blur(&dilated, 1.4);
    let mut out = ImageBuffer::from_pixel(img.width(), img.height(), Rgba([14, 16, 20, 0]));
    for (dst, a) in out.pixels_mut().zip(blurred.pixels()) {
        dst.0[3] = (a.0[0] as f32 * opacity) as u8;
    }
    overlay(&mut out, img, 0, 0);
    out
}

fn tint_mask(img: &RgbaImage, colour: [u8; 3]) -> RgbaImage {
    let mut out = RgbaImage::new(img.width(), img.height());
    for (src, dst) in img.pixels().zip(out.pixels_mut()) {
        dst.0 = [colour[0], colour[1], colour[2], src.0[3]];
    }
    out
}

fn fill_ellipse(img: &mut RgbaImage, cx: f32, cy: f32, rx: f32, ry: f32, color: Rgba<u8>) {
    let (w, h) = img.dimensions();
    let x0 = (cx - rx - 1.0).max(0.0) as u32;
    let x1 = (cx + rx + 1.0).min((w - 1) as f32) as u32;
    let y0 = (cy - ry - 1.0).max(0.0) as u32;
    let y1 = (cy + ry + 1.0).min((h - 1) as f32) as u32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = (x as f32 - cx) / rx;
            let dy = (y as f32 - cy) / ry;
            if dx * dx + dy * dy <= 1.0 {
                img.put_pixel(x, y, color);
            }
        }
    }
}

fn stroke_ellipse(
    img: &mut RgbaImage,
    cx: f32,
    cy: f32,
    r: f32,
    width: f32,
    fill: Option<Rgba<u8>>,
    outline: Rgba<u8>,
) {
    let (w, h) = img.dimensions();
    let x0 = (cx - r - 1.0).max(0.0) as u32;
    let x1 = (cx + r + 1.0).min((w - 1) as f32) as u32;
    let y0 = (cy - r - 1.0).max(0.0) as u32;
    let y1 = (cy + r + 1.0).min((h - 1) as f32) as u32;
    let inner = (r - width).max(0.0);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            if d <= r {
                if d >= inner {
                    img.put_pixel(x, y, outline);
                } else if let Some(fc) = fill {
                    img.put_pixel(x, y, fc);
                }
            }
        }
    }
}

fn fill_triangle(
    img: &mut RgbaImage,
    a: (f32, f32),
    b: (f32, f32),
    c: (f32, f32),
    color: Rgba<u8>,
) {
    let (w, h) = img.dimensions();
    let min_x = a.0.min(b.0).min(c.0).max(0.0) as u32;
    let max_x = a.0.max(b.0).max(c.0).min((w - 1) as f32) as u32;
    let min_y = a.1.min(b.1).min(c.1).max(0.0) as u32;
    let max_y = a.1.max(b.1).max(c.1).min((h - 1) as f32) as u32;
    let edge = |p0: (f32, f32), p1: (f32, f32), p: (f32, f32)| {
        (p.0 - p0.0) * (p1.1 - p0.1) - (p.1 - p0.1) * (p1.0 - p0.0)
    };
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let p = (x as f32, y as f32);
            let e1 = edge(a, b, p);
            let e2 = edge(b, c, p);
            let e3 = edge(c, a, p);
            if (e1 >= 0.0 && e2 >= 0.0 && e3 >= 0.0) || (e1 <= 0.0 && e2 <= 0.0 && e3 <= 0.0) {
                img.put_pixel(x, y, color);
            }
        }
    }
}

fn photo_badge(img: &RgbaImage, size: u32) -> RgbaImage {
    let side = img.width().min(img.height());
    let left = (img.width() - side) / 2;
    let top = (img.height() - side) / 2;
    let inner = size - 8;
    let mut cropped = resize(
        &image::imageops::crop_imm(img, left, top, side, side).to_image(),
        inner,
        inner,
        FilterType::Lanczos3,
    );
    let r = (inner as f32 - 1.0) / 2.0;
    for y in 0..inner {
        for x in 0..inner {
            let d = ((x as f32 - r).powi(2) + (y as f32 - r).powi(2)).sqrt();
            if d > r + 0.5 {
                cropped.get_pixel_mut(x, y).0[3] = 0;
            }
        }
    }
    let mut out = RgbaImage::new(size, size);
    let c = (size as f32 - 1.0) / 2.0;
    fill_ellipse(&mut out, c, c, c, c, Rgba([16, 18, 22, 255]));
    fill_ellipse(&mut out, c, c, c - 2.0, c - 2.0, Rgba([215, 191, 130, 255]));
    overlay(&mut out, &cropped, 4, 4);
    out
}

fn pin_badge(glyph_mask: &RgbaImage, colour: [u8; 3], size: u32) -> RgbaImage {
    let mut out = RgbaImage::new(size, size);
    let cx = (size / 2) as f32;
    let cy = (size as f32 * 0.38).floor();
    let r = (size as f32 * 0.30).floor();
    let tip_y = (size as f32 * 0.94).floor();
    let ang = 32.0_f32.to_radians();
    let dx = (r * ang.cos()).floor();
    let dy = (r * ang.sin()).floor();

    let bg = Rgba([12, 16, 22, 240]);
    fill_triangle(
        &mut out,
        (cx - dx - 2.0, cy + dy),
        (cx + dx + 2.0, cy + dy),
        (cx, tip_y + 2.0),
        bg,
    );
    fill_ellipse(&mut out, cx, cy, r + 2.0, r + 2.0, bg);
    let fg = Rgba([colour[0], colour[1], colour[2], 255]);
    fill_triangle(
        &mut out,
        (cx - dx, cy + dy - 1.0),
        (cx + dx, cy + dy - 1.0),
        (cx, tip_y - 2.0),
        fg,
    );
    fill_ellipse(&mut out, cx, cy, r, r, fg);
    stroke_ellipse(
        &mut out,
        cx,
        cy,
        r - 2.0,
        2.0,
        None,
        Rgba([255, 255, 255, 110]),
    );

    let g_box = (size as f32 * 0.42) as u32;
    let glyph_d = fit_icon(&tint_mask(glyph_mask, [18, 22, 28]), size, g_box);
    let glyph_w = fit_icon(&tint_mask(glyph_mask, [255, 255, 255]), size, g_box);
    let shift_y = (cy as i64) - (size / 2) as i64;
    overlay(&mut out, &glyph_d, 0, shift_y + 1);
    overlay(&mut out, &glyph_w, 0, shift_y);
    out
}

fn entity_badge(img: &RgbaImage, border: [u8; 3], size: u32) -> RgbaImage {
    let mut out = RgbaImage::new(size, size);
    let c = (size as f32 - 1.0) / 2.0;
    stroke_ellipse(
        &mut out,
        c,
        c,
        c - 2.0,
        4.0,
        Some(Rgba([14, 20, 26, 238])),
        Rgba([border[0], border[1], border[2], 255]),
    );
    let glyph = fit_icon(img, size, size - 20);
    overlay(&mut out, &glyph, 0, 0);
    out
}

fn quest_npc_badge(img: &RgbaImage, border: [u8; 3], size: u32) -> RgbaImage {
    let mut out = RgbaImage::new(size, size);
    let cx = (size as f32 - 2.0) / 2.0;
    let cy = (size as f32 + 2.0) / 2.0;
    stroke_ellipse(
        &mut out,
        cx,
        cy,
        size as f32 / 2.0 - 4.0,
        4.0,
        Some(Rgba([26, 20, 10, 245])),
        Rgba([border[0], border[1], border[2], 255]),
    );
    let glyph = fit_icon(img, size, size - 22);
    overlay(&mut out, &glyph, -1, 1);

    let (bx, by, br) = ((size - 14) as f32, 13.0f32, 11.0f32);
    stroke_ellipse(
        &mut out,
        bx,
        by,
        br,
        2.0,
        Some(Rgba([255, 210, 64, 255])),
        Rgba([14, 18, 22, 255]),
    );
    let ink = Rgba([18, 22, 28, 255]);
    for y in (by as u32 - 6)..=(by as u32 + 1) {
        for x in (bx as u32 - 2)..=(bx as u32 + 2) {
            out.put_pixel(x, y, ink);
        }
    }
    for y in (by as u32 + 3)..=(by as u32 + 6) {
        for x in (bx as u32 - 2)..=(bx as u32 + 2) {
            out.put_pixel(x, y, ink);
        }
    }
    out
}

pub fn build_open_masks(
    romfs: &Romfs,
    masks_dir: &Path,
    force: bool,
    reporter: &StatusReporter,
) -> Result<(), AssetError> {
    std::fs::create_dir_all(masks_dir)?;
    reporter.update(|s| {
        s.step = "masks".into();
        s.progress = 0;
        s.total = OPEN_MASK_BOUNDS.len();
        s.message = "Extracting region masks...".into();
    });
    for (idx, &(tname, _)) in OPEN_MASK_BOUNDS.iter().enumerate() {
        let num = tname.strip_prefix("Tower").unwrap_or("");
        let reg_path = masks_dir.join(format!("region_{tname}.png"));
        let brd_path = masks_dir.join(format!("border_{tname}.png"));
        if !force && reg_path.is_file() && brd_path.is_file() {
            continue;
        }
        let rpath = format!("UI/Map/MainFieldOpenMask/G_OpenMask_{num}.bntx.zs");
        if !romfs.exists(&rpath) {
            continue;
        }
        let img = decode_bntx_image(&romfs.read(&rpath)?, None)?;
        save_png_atomic(&reg_path, &img)?;

        let alpha = extract_alpha(&img);
        let outer = filter_box_extrema(&alpha, 5, true);
        let inner = filter_box_extrema(&alpha, 3, false);
        let mut diff = GrayImage::new(alpha.width(), alpha.height());
        for ((o, i), d) in outer.pixels().zip(inner.pixels()).zip(diff.pixels_mut()) {
            d.0[0] = o.0[0].saturating_sub(i.0[0]);
        }
        let edge = blur(&diff, 0.8);
        let mut brd = ImageBuffer::from_pixel(img.width(), img.height(), Rgba([56, 206, 255, 0]));
        for (dst, a) in brd.pixels_mut().zip(edge.pixels()) {
            dst.0[3] = a.0[0];
        }
        save_png_atomic(&brd_path, &brd)?;
        reporter.update(|s| s.progress = idx + 1);
    }
    Ok(())
}

pub fn build_map_icons(
    romfs: &Romfs,
    icons_dir: &Path,
    force: bool,
    reporter: &StatusReporter,
) -> Result<(), AssetError> {
    let out_dir = icons_dir.join("map");
    std::fs::create_dir_all(&out_dir)?;
    reporter.update(|s| {
        s.step = "icons".into();
        s.progress = 0;
        s.total = MAP_ICON_RECIPES.len();
        s.message = "Extracting map icons...".into();
    });

    let common_bytes = pick_latest_product(romfs, "UI/LayoutArchive/Common.", ".blarc.zs")
        .and_then(|p| romfs.read(p).ok());
    let ui_data: Option<Vec<u8>> = common_bytes.as_deref().and_then(|b| {
        let sarc = parse_sarc(b).ok()?;
        sarc.get("timg/__Combined.bntx").map(|s| s.to_vec())
    });
    let ui_index: HashMap<String, usize> = ui_data
        .as_deref()
        .map(|d| list_bntx_textures(d).into_iter().collect())
        .unwrap_or_default();

    let size = 64u32;
    for (idx, &(name, kind, src, colour)) in MAP_ICON_RECIPES.iter().enumerate() {
        let out_path = out_dir.join(format!("{name}.png"));
        if !force && out_path.is_file() {
            continue;
        }
        let img = match kind {
            "ui" | "mask" => {
                let (Some(d), Some(&off)) = (ui_data.as_deref(), ui_index.get(src)) else {
                    continue;
                };
                let Ok(mut im) = decode_bntx_image(d, Some(off)) else {
                    continue;
                };
                if kind == "mask"
                    && let Some(c) = colour
                {
                    im = tint_mask(&im, c);
                }
                with_outline(&fit_icon(&im, size, size - 12), 5, 0.85)
            }
            "badge" => {
                let (Some(d), Some(&off), Some(c)) =
                    (ui_data.as_deref(), ui_index.get(src), colour)
                else {
                    continue;
                };
                let Ok(im) = decode_bntx_image(d, Some(off)) else {
                    continue;
                };
                entity_badge(&im, c, size)
            }
            "quest_npc" => {
                let (Some(d), Some(&off), Some(c)) =
                    (ui_data.as_deref(), ui_index.get(src), colour)
                else {
                    continue;
                };
                let Ok(im) = decode_bntx_image(d, Some(off)) else {
                    continue;
                };
                quest_npc_badge(&im, c, size)
            }
            "pin" => {
                let (Some(d), Some(&off), Some(c)) =
                    (ui_data.as_deref(), ui_index.get(src), colour)
                else {
                    continue;
                };
                let Ok(im) = decode_bntx_image(d, Some(off)) else {
                    continue;
                };
                pin_badge(&im, c, size)
            }
            "item" => {
                let rpath = format!("UI/Tex/Icon/{src}.bntx.zs");
                if !romfs.exists(&rpath) {
                    continue;
                }
                let Ok(raw) = romfs.read(&rpath) else {
                    continue;
                };
                let Ok(im) = decode_bntx_image(&raw, None) else {
                    continue;
                };
                with_outline(&fit_icon(&im, size, size - 8), 3, 0.65)
            }
            "pb" => {
                let rpath = format!("UI/Tex/PictureBook/{src}_Icon.bntx.zs");
                if !romfs.exists(&rpath) {
                    continue;
                }
                let Ok(raw) = romfs.read(&rpath) else {
                    continue;
                };
                let Ok(im) = decode_bntx_image(&raw, None) else {
                    continue;
                };
                photo_badge(&im, size)
            }
            _ => continue,
        };
        let _ = save_png_atomic(&out_path, &img);
        if (idx + 1).is_multiple_of(10) {
            reporter.update(|s| s.progress = idx + 1);
        }
    }
    Ok(())
}

/// Lookup table entry for classifying `(x, z) -> Tower region_id (1..=15)`.
pub struct RegionMaskEntry {
    pub id: i64,
    pub x0: f64,
    pub z0: f64,
    pub w_m: f64,
    pub h_m: f64,
    pub pw: usize,
    pub ph: usize,
    pub alpha: Vec<u8>,
}

pub fn load_region_masks_lookup(romfs: &Romfs, masks_dir: &Path) -> Vec<RegionMaskEntry> {
    let mut entries = Vec::new();
    for i in 1i64..=15 {
        let tname = format!("Tower{i:02}");
        let Some(&(_, (c0, r0, tw, th))) = OPEN_MASK_BOUNDS.iter().find(|&&(n, _)| n == tname)
        else {
            continue;
        };
        let x0 = -6000.0 + f64::from(c0) * 1000.0;
        let z0 = -5000.0 + f64::from(r0) * 1000.0;
        let w_m = f64::from(tw) * 1000.0;
        let h_m = f64::from(th) * 1000.0;
        let reg_path = masks_dir.join(format!("region_{tname}.png"));
        let img = if reg_path.is_file() {
            image::open(&reg_path).ok().map(|im| im.to_rgba8())
        } else {
            let rpath = format!("UI/Map/MainFieldOpenMask/G_OpenMask_{i:02}.bntx.zs");
            if romfs.exists(&rpath) {
                romfs
                    .read(&rpath)
                    .ok()
                    .and_then(|b| decode_bntx_image(&b, None).ok())
            } else {
                None
            }
        };
        if let Some(im) = img {
            let (pw, ph) = im.dimensions();
            let alpha = im.pixels().map(|p| p.0[3]).collect();
            entries.push(RegionMaskEntry {
                id: i,
                x0,
                z0,
                w_m,
                h_m,
                pw: pw as usize,
                ph: ph as usize,
                alpha,
            });
        }
    }
    entries
}

pub fn lookup_region(entries: &[RegionMaskEntry], x: f64, z: f64) -> i64 {
    let mut best_id = 0i64;
    let mut best_a = 0u8;
    for m in entries {
        if x >= m.x0 && x < m.x0 + m.w_m && z >= m.z0 && z < m.z0 + m.h_m {
            let px = (((x - m.x0) / m.w_m * m.pw as f64) as usize).min(m.pw - 1);
            let py = (((z - m.z0) / m.h_m * m.ph as f64) as usize).min(m.ph - 1);
            let a = m.alpha[py * m.pw + px];
            if a > best_a && a > 96 {
                best_a = a;
                best_id = m.id;
            }
        }
    }
    best_id
}

/// Resolve the real icon filename in `UI/Tex/Icon` for a `PouchActorInfo.__RowId`.
pub fn resolve_item_icon_name(actor_id: &str, icon_set: &HashSet<String>) -> String {
    if icon_set.contains(actor_id) {
        return actor_id.to_string();
    }
    for (old, new) in [
        ("Animal_Fish_", "Item_FishGet_"),
        ("Animal_Insect_", "Item_InsectGet_"),
        ("Item_Plant_", "Item_PlantGet_"),
    ] {
        if let Some(rest) = actor_id.strip_prefix(old) {
            let cand = format!("{new}{rest}");
            if icon_set.contains(&cand) {
                return cand;
            }
        }
    }
    for suffix in ["_B", "_Broken", "_Static", "_Bundle", "_Capsule"] {
        if let Some(base) = actor_id.strip_suffix(suffix) {
            if icon_set.contains(base) {
                return base.to_string();
            }
            if suffix == "_Capsule" {
                let c2 = format!("{base}_Capsule_A_01");
                if icon_set.contains(&c2) {
                    return c2;
                }
                let c3 = format!("{base}_A_01");
                if icon_set.contains(&c3) {
                    return c3;
                }
            }
        }
    }
    if actor_id.starts_with("Obj_TreasureMap") {
        return "Obj_TreasureMap_00".to_string();
    }
    if actor_id.starts_with("Obj_AutoBuilderDraftAssassin") {
        return "Obj_AutoBuilderDraftAssassin_00".to_string();
    }
    if actor_id.starts_with("Obj_AutoBuilderDraft") {
        return "Obj_AutoBuilderDraft_00".to_string();
    }
    if actor_id.starts_with("Armor_") {
        let parts: Vec<&str> = actor_id.split('_').collect();
        if parts.len() >= 3 {
            let c1 = parts[..3].join("_");
            if icon_set.contains(&c1) {
                return c1;
            }
            let c2 = format!("{}_{}_Head", parts[0], parts[1]);
            if icon_set.contains(&c2) {
                return c2;
            }
        }
    }
    actor_id.to_string()
}

/// Validate a safe single-segment asset name (no `/`, `\`, or `..`).
pub fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && Path::new(name).file_name().and_then(|s| s.to_str()) == Some(name)
}

/// Return cached mask/border PNG path safely.
pub fn get_mask_path(masks_dir: &Path, name: &str) -> Option<PathBuf> {
    if !is_safe_asset_name(name) {
        return None;
    }
    let p = masks_dir.join(format!("{name}.png"));
    p.is_file().then_some(p)
}

/// Return cached icon path, decoding on-demand with per-icon singleflight locking.
pub fn get_or_decode_icon(
    romfs: &Romfs,
    icons_dir: &Path,
    sf: &Singleflight,
    kind: &str,
    name: &str,
) -> Option<PathBuf> {
    if !is_safe_asset_name(name) {
        return None;
    }
    let rpath = match kind {
        "map" => {
            let p = icons_dir.join("map").join(format!("{name}.png"));
            return p.is_file().then_some(p);
        }
        "item" => format!("UI/Tex/Icon/{name}.bntx.zs"),
        "picturebook" => format!("UI/Tex/PictureBook/{name}_Icon.bntx.zs"),
        "picturebook_detail" => format!("UI/Tex/PictureBook/{name}_Detail.bntx.zs"),
        "chara" => format!("UI/Tex/CharaDirectory/{name}_Icon.bntx.zs"),
        "chara_pic" => format!("UI/Tex/CharaDirectory/{name}_Picture.bntx.zs"),
        _ => return None,
    };

    let out_path = icons_dir.join(kind).join(format!("{name}.png"));
    if out_path.is_file() {
        return Some(out_path);
    }
    let key = format!("icon:{kind}:{name}");
    let guard_arc = sf.lock_for(&key);
    let _guard = guard_arc.lock().unwrap();
    if out_path.is_file() {
        return Some(out_path);
    }
    if !romfs.exists(&rpath) {
        return None;
    }
    let raw = romfs.read(&rpath).ok()?;
    let img = decode_bntx_image(&raw, None).ok()?;
    save_png_atomic(&out_path, &img).ok()?;
    Some(out_path)
}
