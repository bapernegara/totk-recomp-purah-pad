//! Local save reader (`progress.sav`, `footprint.sav`, `album/`) and shared progress evaluators.

pub mod boolexp;
pub mod footprint;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::formats::mmh3::mmh3;
pub use boolexp::{
    evaluate_archives_progress, evaluate_boolexp, evaluate_quests_progress, evaluate_world_progress,
};
pub use footprint::{read_album_photos, read_footprint_sav};

pub const HEADER_MAGIC: u32 = 0x0102_0304;
pub const TABLE_START: usize = 0x28;
pub const SAVE_TYPE_HASH: u32 = 0xA3DB_7114;
pub const PLAYTIME_HASH: u32 = 0xE573_F564;
pub const FOOTPRINT_COUNT_HASH: u32 = 0x08E8_C243;

pub const STATUS_CLEAR: u32 = 1_654_019_904; // mmh3("Clear")
pub const STATUS_OPEN: u32 = 404_286_466; // mmh3("Open")
pub const STATUS_ENTER: u32 = 2_121_473_774; // mmh3("Enter")

#[derive(Debug, Error)]
pub enum SaveError {
    #[error("invalid save file: {0}")]
    Invalid(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub const EFFECTS: &[&str] = &[
    "None",
    "AttackUp",
    "AttackUpPlus",
    "DurabilityUp",
    "DurabilityUpPlus",
    "FinishBlow",
    "LongThrow",
    "RapidFire",
    "ThreeWayZoom",
    "FiveWay",
    "GuardUp",
    "GuardUpPlus",
];

pub const FOOD_EFFECTS: &[&str] = &[
    "None",
    "ResistHot",
    "ResistBurn",
    "ResistCold",
    "ResistElectric",
    "ResitLightning",
    "ResistFreeze",
    "ResistAncient",
    "SwimSpeedUp",
    "DecreaseSwimStamina",
    "SpinAttack",
    "ClimbWaterfall",
    "ClimbSpeedUp",
    "ClimbSpeedUpOnlyHorizontaly",
    "AttackUp",
    "AttackUpCold",
    "AttackUpHot",
    "AttackUpThunderstorm",
    "AttackUpDark",
    "AttackUpBone",
    "QuietnessUp",
    "SandMoveUp",
    "SnowMoveUp",
    "WakeWind",
    "TwiceJump",
    "EmergencyAvoid",
    "DefenseUp",
    "AllSpeed",
    "MiasmaGuard",
    "MaskBokoblin",
    "MaskMoriblin",
    "MaskLizalfos",
    "MaskLynel",
    "YigaDisguise",
    "StalDisguise",
    "LifeRecover",
    "LifeMaxUp",
    "StaminaRecover",
    "ExStaminaMaxUp",
    "LifeRepair",
    "DivingMobilityUp",
    "NotSlippy",
    "Moisturizing",
    "LightEmission",
    "RupeeGuard",
    "FallResist",
    "SwordBeamUp",
    "VisualizeLife",
    "NightMoveSpeedUp",
    "NightGlow",
    "DecreaseWallJumpStamina",
    "DecreaseChargeAttackStamina",
    "EmitTerror",
    "NoBurning",
    "NoFallDamage",
    "NoSlip",
    "RupeeGuardRate",
    "MaskAll",
    "DecreaseZonauEnergy",
    "ZonauEnergyHealUp",
    "MaskHorablin",
    "MiasmaDefenseUp",
    "ChargePowerUpCold",
    "ChargePowerUpHot",
    "ChargePowerUpThunderstorm",
    "LightFootprint",
    "SoulPowerUpLightning",
    "SoulPowerUpWater",
    "SoulPowerUpWind",
    "SoulPowerUpFire",
    "SoulPowerUpSpirit",
    "EnableUseSwordBeam",
];

pub const COLORS: &[&str] = &[
    "None",
    "Blue",
    "Red",
    "Yellow",
    "White",
    "Black",
    "Purple",
    "Green",
    "LightBlue",
    "Navy",
    "Orange",
    "Pink",
    "Crimson",
    "LightYellow",
    "Brown",
    "Gray",
];

pub const POWERS: &[&str] = &[
    "None",
    "UltraHand",
    "OneTouchBond",
    "CeilingClipper",
    "ReverseRecorder",
    "AutoBuilder",
    "SheikahCamera",
    "Map",
    "Amiibo",
];

pub const LAYERS: &[&str] = &["Ground", "Sky", "UnderGround", "Underground"];
pub const PINS: &[&str] = &[
    "Invalid",
    "Red",
    "Blue",
    "Yellow",
    "Green",
    "Purple",
    "LightBlue",
];
pub const STAMPS: &[&str] = &[
    "Invalid",
    "Sword",
    "Pot",
    "Human",
    "Rhombus",
    "Heart",
    "Star",
    "TreasureBox",
    "Skull",
    "Leaf",
    "Ore",
];
pub const JOINING: &[&str] = &["Joining", "BreakawayNotice", "Breakaway"];

pub const SAGES_LIST: &[&str] = &["Wind", "Fire", "Water", "Electric", "Soul"];

/// Enum lookup tables keyed by MurmurHash3 x86-32.
pub struct EnumHashMaps {
    pub effect: HashMap<u32, &'static str>,
    pub food: HashMap<u32, &'static str>,
    pub color: HashMap<u32, &'static str>,
    pub power: HashMap<u32, &'static str>,
    pub layer: HashMap<u32, &'static str>,
    pub pin: HashMap<u32, &'static str>,
    pub stamp: HashMap<u32, &'static str>,
    pub joining: HashMap<u32, &'static str>,
}

fn build_enum_map(vals: &[&'static str]) -> HashMap<u32, &'static str> {
    vals.iter().map(|&v| (mmh3(v, 0), v)).collect()
}

pub fn enum_hash_maps() -> &'static EnumHashMaps {
    static MAPS: OnceLock<EnumHashMaps> = OnceLock::new();
    MAPS.get_or_init(|| EnumHashMaps {
        effect: build_enum_map(EFFECTS),
        food: build_enum_map(FOOD_EFFECTS),
        color: build_enum_map(COLORS),
        power: build_enum_map(POWERS),
        layer: build_enum_map(LAYERS),
        pin: build_enum_map(PINS),
        stamp: build_enum_map(STAMPS),
        joining: build_enum_map(JOINING),
    })
}

pub(crate) struct PouchCategorySpec {
    pub key: &'static str,
    pub cat: &'static str,
    pub default_slots: usize,
    pub has_life: bool,
    pub has_fuse: bool,
    pub has_stock: bool,
    pub has_effect: bool,
    pub equip_field: Option<&'static str>,
}

pub(crate) const POUCH_CATEGORIES: &[PouchCategorySpec] = &[
    PouchCategorySpec {
        key: "weapons",
        cat: "Weapon",
        default_slots: 20,
        has_life: true,
        has_fuse: true,
        has_stock: false,
        has_effect: true,
        equip_field: Some("EquipIndex"),
    },
    PouchCategorySpec {
        key: "bows",
        cat: "Bow",
        default_slots: 14,
        has_life: true,
        has_fuse: false,
        has_stock: false,
        has_effect: true,
        equip_field: Some("EquipIndex"),
    },
    PouchCategorySpec {
        key: "shields",
        cat: "Shield",
        default_slots: 20,
        has_life: true,
        has_fuse: true,
        has_stock: false,
        has_effect: true,
        equip_field: Some("EquipIndex"),
    },
    PouchCategorySpec {
        key: "arrows",
        cat: "Arrow",
        default_slots: 1,
        has_life: false,
        has_fuse: false,
        has_stock: true,
        has_effect: false,
        equip_field: Some("EquipIndex"),
    },
    PouchCategorySpec {
        key: "armor",
        cat: "Armor",
        default_slots: 150,
        has_life: false,
        has_fuse: false,
        has_stock: false,
        has_effect: false,
        equip_field: None,
    },
    PouchCategorySpec {
        key: "materials",
        cat: "Material",
        default_slots: 255,
        has_life: false,
        has_fuse: false,
        has_stock: true,
        has_effect: false,
        equip_field: None,
    },
    PouchCategorySpec {
        key: "food",
        cat: "Food",
        default_slots: 60,
        has_life: false,
        has_fuse: false,
        has_stock: true,
        has_effect: false,
        equip_field: None,
    },
    PouchCategorySpec {
        key: "zonai",
        cat: "SpecialParts",
        default_slots: 30,
        has_life: false,
        has_fuse: false,
        has_stock: true,
        has_effect: false,
        equip_field: None,
    },
    PouchCategorySpec {
        key: "keyItems",
        cat: "KeyItem",
        default_slots: 100,
        has_life: false,
        has_fuse: false,
        has_stock: true,
        has_effect: false,
        equip_field: None,
    },
];

/// Compute dynamic pouch slot count per partition (mirrors commit `cc62228`).
pub fn dynamic_pouch_slots(name_count: usize, default_slots: usize) -> usize {
    if name_count >= 2 && name_count.is_multiple_of(2) {
        name_count / 2
    } else {
        default_slots.min(name_count)
    }
}

/// Convert layer from altitude `y` (authoritative) or `MapData.CurrentLayer` enum string.
pub fn normalize_layer_name(raw_layer: Option<&str>, y: Option<f64>) -> &'static str {
    if let Some(alt) = y
        && alt.is_finite()
    {
        if alt < -220.0 {
            return "depths";
        }
        if alt > 680.0 {
            return "sky";
        }
        return "surface";
    }
    match raw_layer {
        Some("Sky") => "sky",
        Some("UnderGround" | "Underground") => "depths",
        _ => "surface",
    }
}

/// Round to 2 decimal places using IEEE-754 ties-to-even (matching Python `round(x, 2)`).
#[inline]
pub fn round_2(val: f64) -> f64 {
    let r = (val * 100.0).round_ties_even() / 100.0;
    if r == 0.0 { 0.0 } else { r }
}

/// Reader for TotK `progress.sav` binary GameData tables.
pub struct SaveProgressReader {
    buf: Vec<u8>,
    pub table: HashMap<u32, u32>,
    pub guids: HashSet<String>,
}

impl SaveProgressReader {
    pub fn open(save_path: &Path) -> Result<Self, SaveError> {
        let buf = fs::read(save_path)?;
        Self::from_bytes(buf)
    }

    pub fn from_bytes(buf: Vec<u8>) -> Result<Self, SaveError> {
        if buf.len() < TABLE_START {
            return Err(SaveError::Invalid("save file shorter than header".into()));
        }
        let magic = u32::from_le_bytes(buf[0..4].try_into().unwrap());
        if magic != HEADER_MAGIC {
            return Err(SaveError::Invalid(format!(
                "unexpected magic 0x{magic:08x}"
            )));
        }
        let mut table = HashMap::new();
        let mut guids = HashSet::new();
        let mut pos = TABLE_START;
        let n = buf.len();
        while pos + 8 <= n {
            let h = u32::from_le_bytes(buf[pos..pos + 4].try_into().unwrap());
            let v = u32::from_le_bytes(buf[pos + 4..pos + 8].try_into().unwrap());
            pos += 8;
            if h == SAVE_TYPE_HASH {
                read_guids(&buf, v as usize, &mut guids);
                break;
            }
            table.insert(h, v);
        }
        Ok(Self { buf, table, guids })
    }

    pub fn get_int(&self, name: &str, default: i32) -> i32 {
        self.table
            .get(&mmh3(name, 0))
            .map_or(default, |&raw| raw as i32)
    }

    pub fn get_float(&self, name: &str, default: f32) -> f32 {
        self.table
            .get(&mmh3(name, 0))
            .map(|&raw| f32::from_bits(raw))
            .filter(|v| v.is_finite())
            .unwrap_or(default)
    }

    pub fn get_bool(&self, name: &str) -> bool {
        self.table.get(&mmh3(name, 0)).is_some_and(|&v| v != 0)
    }

    pub fn get_enum(&self, name: &str, kind: &str) -> Option<&'static str> {
        let raw = *self.table.get(&mmh3(name, 0))?;
        let maps = enum_hash_maps();
        let map = match kind {
            "effect" => &maps.effect,
            "food" => &maps.food,
            "color" => &maps.color,
            "power" => &maps.power,
            "layer" => &maps.layer,
            "pin" => &maps.pin,
            "stamp" => &maps.stamp,
            "joining" => &maps.joining,
            _ => return None,
        };
        map.get(&raw).copied()
    }

    pub fn get_vec3(&self, name: &str) -> Option<[f32; 3]> {
        let off = *self.table.get(&mmh3(name, 0))? as usize;
        if off == 0 || off.checked_add(12)? > self.buf.len() {
            return None;
        }
        let x = f32::from_le_bytes(self.buf[off..off + 4].try_into().unwrap());
        let y = f32::from_le_bytes(self.buf[off + 4..off + 8].try_into().unwrap());
        let z = f32::from_le_bytes(self.buf[off + 8..off + 12].try_into().unwrap());
        if x.is_finite() && y.is_finite() && z.is_finite() {
            Some([x, y, z])
        } else {
            None
        }
    }

    pub fn get_int_array(&self, name: &str) -> Vec<i32> {
        self.get_uint_array(name)
            .into_iter()
            .map(|v| v as i32)
            .collect()
    }

    pub fn get_uint_array(&self, name: &str) -> Vec<u32> {
        let Some(&off_u32) = self.table.get(&mmh3(name, 0)) else {
            return Vec::new();
        };
        let off = off_u32 as usize;
        if off == 0 || off + 4 > self.buf.len() {
            return Vec::new();
        }
        let cnt = u32::from_le_bytes(self.buf[off..off + 4].try_into().unwrap()) as usize;
        let Some(end) = cnt.checked_mul(4).and_then(|n| off.checked_add(4 + n)) else {
            return Vec::new();
        };
        if cnt > 4096 || end > self.buf.len() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(cnt);
        for i in 0..cnt {
            let p = off + 4 + i * 4;
            out.push(u32::from_le_bytes(self.buf[p..p + 4].try_into().unwrap()));
        }
        out
    }

    pub fn get_vec2_array(&self, name: &str) -> Vec<(f32, f32)> {
        let Some(&off_u32) = self.table.get(&mmh3(name, 0)) else {
            return Vec::new();
        };
        let off = off_u32 as usize;
        if off == 0 || off + 4 > self.buf.len() {
            return Vec::new();
        }
        let cnt = u32::from_le_bytes(self.buf[off..off + 4].try_into().unwrap()) as usize;
        let Some(end) = cnt.checked_mul(8).and_then(|n| off.checked_add(4 + n)) else {
            return Vec::new();
        };
        if cnt > 4096 || end > self.buf.len() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(cnt);
        for i in 0..cnt {
            let p = off + 4 + i * 8;
            let x = f32::from_le_bytes(self.buf[p..p + 4].try_into().unwrap());
            let z = f32::from_le_bytes(self.buf[p + 4..p + 8].try_into().unwrap());
            out.push((x, z));
        }
        out
    }

    pub fn get_vec3_array(&self, name: &str) -> Vec<(f32, f32, f32)> {
        let Some(&off_u32) = self.table.get(&mmh3(name, 0)) else {
            return Vec::new();
        };
        let off = off_u32 as usize;
        if off == 0 || off + 4 > self.buf.len() {
            return Vec::new();
        }
        let cnt = u32::from_le_bytes(self.buf[off..off + 4].try_into().unwrap()) as usize;
        let Some(end) = cnt.checked_mul(12).and_then(|n| off.checked_add(4 + n)) else {
            return Vec::new();
        };
        if cnt > 4096 || end > self.buf.len() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(cnt);
        for i in 0..cnt {
            let p = off + 4 + i * 12;
            let x = f32::from_le_bytes(self.buf[p..p + 4].try_into().unwrap());
            let y = f32::from_le_bytes(self.buf[p + 4..p + 8].try_into().unwrap());
            let z = f32::from_le_bytes(self.buf[p + 8..p + 12].try_into().unwrap());
            out.push((x, y, z));
        }
        out
    }

    pub fn get_str64_array(&self, name: &str) -> Vec<String> {
        let Some(&off_u32) = self.table.get(&mmh3(name, 0)) else {
            return Vec::new();
        };
        let off = off_u32 as usize;
        if off == 0 || off + 4 > self.buf.len() {
            return Vec::new();
        }
        let cnt = u32::from_le_bytes(self.buf[off..off + 4].try_into().unwrap()) as usize;
        let Some(end) = cnt.checked_mul(64).and_then(|n| off.checked_add(4 + n)) else {
            return Vec::new();
        };
        if cnt > 4096 || end > self.buf.len() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(cnt);
        let base = off + 4;
        for i in 0..cnt {
            let chunk = &self.buf[base + i * 64..base + (i + 1) * 64];
            let nul = chunk.iter().position(|&b| b == 0).unwrap_or(chunk.len());
            // Match Python `.decode("ascii", "ignore")`: keep only ASCII bytes <= 0x7F.
            let s: String = chunk[..nul]
                .iter()
                .filter(|&&b| b <= 0x7F)
                .map(|&b| b as char)
                .collect();
            out.push(s);
        }
        out
    }

    /// Build the compact live-compatible pose/HUD/pins/stamps JSON object.
    pub fn build_live_pose(&self) -> Value {
        let maps = enum_hash_maps();
        let pos = self.get_vec3("PlayerStatus.SavePos");
        let raw_layer = self.get_enum("MapData.CurrentLayer", "layer");
        let y = pos.map(|p| p[1] as f64);
        let layer = normalize_layer_name(raw_layer, y);

        let buff_id = self.get_int("PlayerStatus.CookBuff", 0);
        let cook_buff = if buff_id > 0 {
            json!({
                "id": buff_id,
                "level": self.get_int("PlayerStatus.CookBuffLv", 0),
                "time": self.get_float("PlayerStatus.CookBuffTime", 0.0) as f64,
            })
        } else {
            Value::Null
        };

        let pos_json = match pos {
            Some([x, y, z]) => json!([round_2(x as f64), round_2(y as f64), round_2(z as f64)]),
            None => Value::Null,
        };

        let player = json!({
            "life": self.get_int("PlayerStatus.Life", 12),
            "maxLife": self.get_int("PlayerStatus.MaxLife", 12),
            "extraLife": self.get_int("PlayerStatus.ExtraLife", 0),
            "breakLife": self.get_int("PlayerStatus.BreakLife", 0),
            "temporaryLife": self.get_int("PlayerStatus.TemporaryLife", 0),
            "rupees": self.get_int("PlayerStatus.CurrentRupee", 0),
            "poes": self.get_int("PlayerStatus.CurrentMamo", 0),
            "maxStamina": self.get_float("PlayerStatus.MaxStamina", 1000.0) as f64,
            "extraStamina": self.get_float("PlayerStatus.ExtraStamina", 0.0) as f64,
            "maxEnergy": self.get_float("PlayerStatus.MaxEnergy", 100.0) as f64,
            "extraEnergy": self.get_float("PlayerStatus.ExtraEnergy", 0.0) as f64,
            "ability": self.get_enum("PlayerStatus.CurrentSpecialPower", "power").unwrap_or("None"),
            "cookBuff": cook_buff,
            "pos": pos_json,
            "heading": Value::Null,
            "layer": layer,
        });

        let mut pins = Vec::new();
        let pin_pos = self.get_vec3_array("MapData.IconData.MapPinData.Pos");
        let pin_type = self.get_uint_array("MapData.IconData.MapPinData.Type");
        for (idx, ((px, py, pz), pt)) in pin_pos.into_iter().zip(pin_type).enumerate() {
            if let Some(&ty) = maps.pin.get(&pt)
                && ty != "Invalid"
                && px.is_finite()
                && py.is_finite()
                && pz.is_finite()
            {
                pins.push(json!({
                    "slot": idx,
                    "x": round_2(px as f64),
                    "y": round_2(py as f64),
                    "z": round_2(pz as f64),
                    "type": ty,
                    "layer": normalize_layer_name(None, Some(py as f64)),
                }));
            }
        }

        let mut stamps = Vec::new();
        let st_pos = self.get_vec2_array("MapData.IconData.StampData.Pos");
        let st_type = self.get_uint_array("MapData.IconData.StampData.Type");
        let st_layer = self.get_uint_array("MapData.IconData.StampData.Layer");
        for (idx, (((sx, sz), st), sl)) in st_pos.into_iter().zip(st_type).zip(st_layer).enumerate()
        {
            if let Some(&ty) = maps.stamp.get(&st)
                && ty != "Invalid"
                && sx.is_finite()
                && sz.is_finite()
            {
                let ly = maps.layer.get(&sl).copied();
                stamps.push(json!({
                    "slot": idx,
                    "x": round_2(sx as f64),
                    "z": round_2(sz as f64),
                    "type": ty,
                    "layer": normalize_layer_name(ly, None),
                }));
            }
        }

        json!({
            "mode": "save",
            "status": "ready",
            "player": player,
            "map": {"pins": pins, "stamps": stamps},
            "pauseMenu": false,
            "playtime": self.table.get(&PLAYTIME_HASH).copied().unwrap_or(0),
        })
    }

    /// Build the full snapshot JSON matching Python `SaveProgressReader.build_full_snapshot`.
    pub fn build_full_snapshot(
        &self,
        map_data: Option<&Value>,
        quests_data: Option<&Value>,
        catalog_data: Option<&Value>,
        album_dir: Option<&Path>,
    ) -> Value {
        let maps = enum_hash_maps();
        let mut root = match self.build_live_pose() {
            Value::Object(m) => m,
            _ => unreachable!(),
        };

        let part = 0usize;
        let armor_head = self
            .get_int_array("Pouch.Armor.EquipIndexes.Head")
            .get(part)
            .copied()
            .unwrap_or(-1);
        let armor_upper = self
            .get_int_array("Pouch.Armor.EquipIndexes.Upper")
            .get(part)
            .copied()
            .unwrap_or(-1);
        let armor_bottom = self
            .get_int_array("Pouch.Armor.EquipIndexes.Bottom")
            .get(part)
            .copied()
            .unwrap_or(-1);

        let mut pouch = Map::new();
        for spec in POUCH_CATEGORIES {
            let names = self.get_str64_array(&format!("Pouch.{}.Content.Name", spec.cat));
            if names.is_empty() {
                pouch.insert(spec.key.to_string(), Value::Array(Vec::new()));
                continue;
            }
            let slots = dynamic_pouch_slots(names.len(), spec.default_slots);
            let off = part * slots;

            let life_arr = if spec.has_life {
                self.get_int_array(&format!("Pouch.{}.Content.Life", spec.cat))
            } else {
                Vec::new()
            };
            let stock_arr = if spec.has_stock {
                self.get_int_array(&format!("Pouch.{}.Content.StockNum", spec.cat))
            } else {
                Vec::new()
            };
            let et_arr = if spec.has_effect {
                self.get_uint_array(&format!("Pouch.{}.Content.Effect.Type", spec.cat))
            } else {
                Vec::new()
            };
            let ev_arr = if spec.has_effect {
                self.get_int_array(&format!("Pouch.{}.Content.Effect.Value", spec.cat))
            } else {
                Vec::new()
            };
            let fuse_arr = if spec.has_fuse {
                self.get_str64_array(&format!("Pouch.{}.Content.Combined.Name", spec.cat))
            } else {
                Vec::new()
            };
            let fl_arr = if spec.has_fuse {
                self.get_int_array(&format!("Pouch.{}.Content.Combined.Life", spec.cat))
            } else {
                Vec::new()
            };
            let col_arr = if spec.key == "armor" {
                self.get_uint_array("Pouch.Armor.Content.ColorVariation")
            } else {
                Vec::new()
            };

            let is_food = spec.key == "food";
            let heal_arr = if is_food {
                self.get_int_array("Pouch.Food.Content.LifeRecover")
            } else {
                Vec::new()
            };
            let fe_arr = if is_food {
                self.get_uint_array("Pouch.Food.Content.Effect.Type")
            } else {
                Vec::new()
            };
            let flv_arr = if is_food {
                self.get_int_array("Pouch.Food.Content.Effect.Level")
            } else {
                Vec::new()
            };
            let ft_arr = if is_food {
                self.get_int_array("Pouch.Food.Content.Effect.Time")
            } else {
                Vec::new()
            };
            let pr_arr = if is_food {
                self.get_int_array("Pouch.Food.Content.Price")
            } else {
                Vec::new()
            };
            let fm_arr = if is_food {
                self.get_str64_array("Pouch.Food.Content.MaterialName")
            } else {
                Vec::new()
            };

            let equipped_idx = spec
                .equip_field
                .and_then(|ef| {
                    self.get_int_array(&format!("Pouch.{}.{ef}", spec.cat))
                        .get(part)
                        .copied()
                })
                .unwrap_or(-1);

            let mut items_out = Vec::new();
            for s in 0..slots {
                let idx = off + s;
                let Some(nm) = names.get(idx).filter(|n| !n.is_empty()) else {
                    continue;
                };
                let mut entry = Map::new();
                entry.insert("name".into(), Value::String(nm.clone()));
                entry.insert("slot".into(), Value::from(s));
                if let Some(&v) = life_arr.get(idx) {
                    entry.insert("life".into(), Value::from(v));
                }
                if let Some(&v) = stock_arr.get(idx) {
                    entry.insert("count".into(), Value::from(v));
                }
                if let Some(&et) = et_arr.get(idx)
                    && let Some(&ef) = maps.effect.get(&et)
                    && ef != "None"
                {
                    let val = ev_arr.get(idx).copied().unwrap_or(0);
                    entry.insert("effect".into(), json!({"type": ef, "value": val}));
                }
                if let Some(fuse) = fuse_arr.get(idx).filter(|f| !f.is_empty()) {
                    entry.insert("fuse".into(), Value::String(fuse.clone()));
                    if let Some(&fl) = fl_arr.get(idx) {
                        entry.insert("fuseLife".into(), Value::from(fl));
                    }
                }
                if let Some(&col) = col_arr.get(idx)
                    && let Some(&cv) = maps.color.get(&col)
                    && cv != "None"
                {
                    entry.insert("color".into(), Value::String(cv.into()));
                }
                if is_food {
                    if let Some(&h) = heal_arr.get(idx) {
                        entry.insert("heal".into(), Value::from(h));
                    }
                    if let Some(&fe) = fe_arr.get(idx)
                        && let Some(&fe_name) = maps.food.get(&fe)
                        && fe_name != "None"
                    {
                        entry.insert("effect".into(), Value::String(fe_name.into()));
                        if let Some(&lv) = flv_arr.get(idx) {
                            entry.insert("level".into(), Value::from(lv));
                        }
                        if let Some(&t) = ft_arr.get(idx) {
                            entry.insert("time".into(), Value::from(t));
                        }
                    }
                    if let Some(&pr) = pr_arr.get(idx) {
                        entry.insert("price".into(), Value::from(pr));
                    }
                    if !fm_arr.is_empty() {
                        let mats: Vec<Value> = (0..5)
                            .filter_map(|m| fm_arr.get(idx * 5 + m))
                            .filter(|s| !s.is_empty())
                            .map(|s| Value::String(s.clone()))
                            .collect();
                        if !mats.is_empty() {
                            entry.insert("materials".into(), Value::Array(mats));
                        }
                    }
                }
                let equipped = if spec.equip_field.is_some() {
                    s as i32 == equipped_idx
                } else if spec.key == "armor" {
                    let si = s as i32;
                    si == armor_head || si == armor_upper || si == armor_bottom
                } else {
                    false
                };
                entry.insert("equipped".into(), Value::Bool(equipped));
                items_out.push(Value::Object(entry));
            }
            pouch.insert(spec.key.to_string(), Value::Array(items_out));
        }

        let mut slots_valid = Map::new();
        for (key, cat) in [
            ("weapons", "Weapon"),
            ("bows", "Bow"),
            ("shields", "Shield"),
        ] {
            if let Some(&v) = self.get_int_array(&format!("Pouch.{cat}.ValidNum")).first() {
                slots_valid.insert(key.into(), Value::from(v));
            }
        }

        let abilities: Vec<Value> = self
            .get_str64_array("Pouch.SpecialPower.Content.Name")
            .into_iter()
            .take(10)
            .filter(|s| !s.is_empty())
            .map(Value::String)
            .collect();

        let sages: Vec<Value> = SAGES_LIST
            .iter()
            .map(|&sname| {
                json!({
                    "id": sname,
                    "joined": self.get_bool(&format!("PlayerStatus.Companion.{sname}.IsGet")),
                    "summoned": self.get_bool(&format!("PlayerStatus.Companion.{sname}.IsSummon")),
                    "condition": self.get_enum(&format!("PlayerStatus.Companion.{sname}.JoiningCondition"), "joining"),
                })
            })
            .collect();

        let (done, found) = match map_data {
            Some(md) => evaluate_world_progress(md, &self.table, &self.guids),
            None => (Map::new(), Map::new()),
        };
        let quests = match quests_data {
            Some(qd) => evaluate_quests_progress(qd, &self.table, &self.table),
            None => Map::new(),
        };
        let archives = match catalog_data {
            Some(cd) => evaluate_archives_progress(cd, &self.table, &self.table),
            None => json!({}),
        };
        let album = read_album_photos(album_dir, Some(self));

        root.insert("pouch".into(), Value::Object(pouch));
        root.insert("slots".into(), Value::Object(slots_valid));
        root.insert("abilities".into(), Value::Array(abilities));
        root.insert("sages".into(), Value::Array(sages));
        root.insert(
            "progress".into(),
            json!({"done": Value::Object(done), "found": Value::Object(found)}),
        );
        root.insert("quests".into(), Value::Object(quests));
        root.insert("archives".into(), archives);
        root.insert("album".into(), album);
        Value::Object(root)
    }
}

fn read_guids(buf: &[u8], mut off: usize, out: &mut HashSet<String>) {
    while off + 8 <= buf.len() {
        let g = u64::from_le_bytes(buf[off..off + 8].try_into().unwrap());
        if g == 0 {
            break;
        }
        out.insert(g.to_string());
        off += 8;
    }
}
