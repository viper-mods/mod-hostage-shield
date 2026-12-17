//! Hostage Shield (`viper_hostage_shield`) for GTA VI (VIper).
//!
//! Hold any nearby living human ped as a hostage / human shield anywhere in freeroam
//! (outside of robberies), with full **Keyboard** and **PS5 (DualSense) / Xbox Controller**
//! support:
//! - **Grab / Release Hostage (`grab_hostage`, default `2` | Controller: `L1/LB + Triangle/Y` to grab, `D-Pad Right` to release, or `D-Pad Controls` preset)**:
//!   - Grabs the closest eligible living human ped on foot within configurable range
//!     (`2.5m` / `3.5m` / `4.5m`), skipping the player, peds in vehicles, and your partner
//!     (Jason/Lucia) when `Protect Partner` is enabled.
//!   - Attaches the hostage to the player once (`ATTACH_ENTITY_TO_ENTITY`, close in front and a
//!     little left), puts them in the player's relationship group while held (no fleeing from the
//!     player's gun, no fighting back), and gives them a frightened `FacialController` expression.
//!     The hostage keeps one task while held (no re-attaching or task restarts); nothing is teleported per frame.
//!   - Pressing `2` (or `D-Pad Right` / menu row) releases them cleanly
//!     and sends them fleeing in panic (`Ped::flee_from`).
//! - **Shoot at Enemies While Holding Hostage**:
//!   - Full native firearm aiming and shooting over the hostage's shoulder (hostage shifts
//!     slightly left when aiming for a clean sightline).
//!   - **Human Shield Damage Absorption** (toggleable, default On): reduces incoming frontal
//!     bullet damage to the player, transfers a share of incoming hits onto the hostage's
//!     health, and makes nearby cops/hostiles briefly hesitate.
//! - **Throw / Shove Hostage (`throw_hostage`, default `3` | Controller: single-press `R1/RB` or `D-Pad Left`)**:
//!   - Releases the hostage and launches them forward along the camera/facing direction with
//!     a crisp shove velocity impulse + physics force (`Normal` / `Strong` / `Light` presets) — zero `L1` weapon-wheel conflict.
//! - **Knockout / Pistol-Whip Hostage (Non-Lethal) (`knockout_hostage`, default `5` | Controller: `D-Pad Up`)**:
//!   - Winds up a crisp right-arm pistol-whip (when holding a gun) or elbow strike (when unarmed)
//!     directly across the hostage's head, knocking them out cold at your feet with non-lethal blunt
//!     melee damage and a stunned collapse while keeping them alive (`hp >= 15`).
//! - **Execute with Gun (Lethal Headshot) (`execute_hostage`, default `4` | Controller: `D-Pad Down`)**:
//!   - Available whenever carrying or holding any firearm (in hand or holstered): smoothly raises the gun barrel to the hostage's temple via
//!     right-arm IK, fires a real live round through the player's equipped weapon (`Ped::fire_round_at`
//!     + point-blank overshooting headshot bullet via `SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY`
//!     with authentic gunfire audio, muzzle flash, blood impact, directional head-snap impulse, and
//!     crime/wanted attribution), followed by delayed lethal verification and clean multi-grab reset.
//! - **PS5 DualSense & Xbox Controller Support**:
//!   - Reads both `viper::pad::read_game_pad` (XInput Xbox + native PS5 DualSense HID via
//!     `viper_kbm`) and GTA VI's `PAD_DEVICES` / native gameplay pad controls (Darner, LARP,
//!     DS4Windows, Steam Input, raw USB/BT pads), with selectable presets (`Smart Hold (R1/RB + D-Pad)`,
//!     `D-Pad Controls`, or `Off`), edge-triggering + debounce, and automatic menu-open suppression.
//! - **Auto-Release & Clean Unload**:
//!   - Automatically releases if the player enters a vehicle, dies/downed, swims, ragdolls,
//!     enters a cutscene, or the hostage dies. Restores all overrides cleanly on `on_unload`.

#![cfg_attr(not(test), no_std)]
#![cfg_attr(test, allow(dead_code))]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use viper::audio;
use viper::camera;
use viper::controls::{self, Control};
use viper::facial::{
    FacialController, FacialPreset, SkeletonBufferView,
};
use viper::glb::bones as skel_bones;
use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::native_mesh;
use viper::pad::{self, PadButton, PadState};
use viper::query::Force;
use viper::{
    Chord, DamageType, DeathState, Flow, Game, Key, Mod, Model, Ped, RelationshipGroup, Result,
    TaskId, TaskKind, Vec3, Weapon,
};
use viper_rt::command::{self as raw, Args, Handle};
use viper_rt::config::Config;
use viper_rt::link::game_addr;
use viper_rt::math;
#[cfg(not(test))]
use viper_rt::sys;

mod arm_ik;
mod hotkeys;

#[cfg(not(test))]
viper::register!(register);

const MOD_VERSION: &str = env!("CARGO_PKG_VERSION");

// GTA VI native gameplay / frontend pad controls (used alongside `viper::pad::read_game_pad`
// so Darner, LARP, DS4Windows, Steam Input, and raw USB/Bluetooth PS5 & Xbox pads all work).
const CTRL_OPEN_WHEEL_MENU: Control = Control::named("INPUT_OPEN_WHEEL_MENU");
const CTRL_SELECT_WEAPON: Control = Control::named("INPUT_SELECT_WEAPON");
const CTRL_FRONTEND_LB: Control = Control::named("INPUT_FRONTEND_LB");
const CTRL_FRONTEND_RB: Control = Control::named("INPUT_FRONTEND_RB");
// On foot, pad LB drives this one, and it stays held for the whole LB hold, also once the weapon
// wheel is up (the wheel controls above drop out 0.1-0.45 s into the hold).
const CTRL_LB_HELD: Control = Control::named("INPUT_OPEN_VEHICLE_TRUNK_MENU");
const CTRL_FRONTEND_Y: Control = Control::named("INPUT_FRONTEND_Y");
const CTRL_FRONTEND_CANCEL: Control = Control::named("INPUT_FRONTEND_CANCEL");
const CTRL_GAME_MENU_CANCEL: Control = Control::named("INPUT_GAME_MENU_CANCEL");
const CTRL_FRONTEND_X: Control = Control::named("INPUT_FRONTEND_X");
const CTRL_FRONTEND_RIGHT: Control = Control::named("INPUT_FRONTEND_RIGHT");
const CTRL_FRONTEND_LEFT: Control = Control::named("INPUT_FRONTEND_LEFT");
const CTRL_FRONTEND_DOWN: Control = Control::named("INPUT_FRONTEND_DOWN");
const CTRL_FRONTEND_UP: Control = Control::named("INPUT_FRONTEND_UP");
const CTRL_CONTEXT_SECONDARY: Control = Control::named("INPUT_CONTEXT_SECONDARY");
const CTRL_PHONE_UP: Control = Control::named("INPUT_PHONE_UP");
const CTRL_MELEE_ATTACK_LIGHT: Control = Control::named("INPUT_MELEE_ATTACK_LIGHT");
const CTRL_MELEE_ATTACK_HEAVY: Control = Control::named("INPUT_MELEE_ATTACK_HEAVY");
const CTRL_MELEE_ATTACK_ALTERNATE: Control = Control::named("INPUT_MELEE_ATTACK_ALTERNATE");
const CTRL_MELEE_BLOCK: Control = Control::named("INPUT_MELEE_BLOCK");
const CTRL_MELEE_GRAPPLE: Control = Control::named("INPUT_MELEE_GRAPPLE");
const CTRL_ATTACK2: Control = Control::named("INPUT_ATTACK2");
const CTRL_ACCURATE_AIM: Control = Control::named("INPUT_ACCURATE_AIM");
const CTRL_DETONATE: Control = Control::named("INPUT_DETONATE");
const CTRL_CHARACTER_WHEEL: Control = Control::named("INPUT_CHARACTER_WHEEL");
const CTRL_HUD_SPECIAL: Control = Control::named("INPUT_HUD_SPECIAL");

// Default hotkeys seeded into `mods/viper_hostage_shield.toml` under `[keys]`.
// Default hotkeys: plain digit-row keys (see `hotkeys`). Were Alt+H / Alt+J / Alt+X before 0.1.2.
const DEFAULT_KEY_GRAB: &str = "2";
const DEFAULT_KEY_THROW: &str = "3";
const DEFAULT_KEY_EXECUTE: &str = "4";
const DEFAULT_KEY_KNOCKOUT: &str = "5";

// Verified GTA VI 1.0.2.1 protagonist model hashes (`player_story000_01` = Jason, `player_story000_00` = Lucia).
const JASON_MODEL: Model = Model::from_hash(0xFBF1_DAE4_1545_B75D);
const LUCIA_MODEL: Model = Model::from_hash(0x6B13_B6B4_3F95_9856);

// Verified GTA VI 1.0.2.1 native hashes.
const NATIVE_VI_GET_SECONDARY_PLAYER_PED: u64 = 0xDA47_D31E_9BE2_9968;
const NATIVE_IS_PED_HUMAN: u64 = 0x566D_8862_467F_F9E2;
const NATIVE_GET_RELATIONSHIP_BETWEEN_PEDS: u64 = 0xF150_8EDE_145A_52C5;
const HASH_SHOOT_IGNORE_ENTITY: u64 = 0xF485_D074_1C58_8BD1;
const HASH_SHOOT_BASIC: u64 = 0x389F_90D3_7989_AB34;
const HASH_ATTACH_ENTITY_TO_ENTITY: u64 = 0x54F8_6920_9464_42C7;
const HASH_DETACH_ENTITY: u64 = 0x4071_352C_9B32_1629;
const HASH_SET_ENTITY_COLLISION: u64 = 0xF6BA_C473_0990_7DF6;
// Verified GTA VI 1.0.2.1 event-suppression natives:
// - `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS` (RVA 0x03C1_5A50 -> `*(u8*)(PedComp26 + 0xD48) |= 1`)
// - `CLEAR_PED_EVENTS` (RVA 0x04BC_7B60 -> `*(u32*)(PedComp26 + 0xD98) = 0`)
const HASH_SET_BLOCKING_OF_NON_TEMPORARY_EVENTS: u64 = 0xCA1D_D972_6ADF_E8A4;
const HASH_CLEAR_PED_EVENTS: u64 = 0x38CE_207F_D268_9242;

// Verified GTA VI 1.0.2.1 frontend audio hashes.
const MENU_SOUNDS: u32 = 0xC39B_8368;
const SOUND_OK: u32 = 0x2290_93E8;
const SOUND_NO: u32 = 0x9437_2832;

// Verified GTA VI 1.0.2.1 `IS_PED_ARMED` flags (`1 = melee`, `2 = guns`, `4 = thrown`).
const IS_PED_ARMED_MELEE: u32 = 1;
const IS_PED_ARMED_GUNS: u32 = 2;
const IS_PED_ARMED_THROWN: u32 = 4;
// GTA VI's built-in unarmed hashes (`joaat("WEAPON_UNARMED")` and `viper::weapons::HANDS`).
const WEAPON_UNARMED_HASH: u32 = 0xA271_9263;
// GTA VI's real unarmed hands item hash (`viper::weapons::HANDS`, `0x5595_784F`) for blunt melee
// attribution in `APPLY_DAMAGE_TO_PED` (triggers real melee hit reactions & pain).
const WEAPON_HANDS_HASH: u32 = 0x5595_784F;
// How long a recently held firearm stays eligible as a transient-unarmed fallback (e.g. if L1 /
// weapon-wheel / reload / draw briefly cleared `GET_CURRENT_PED_WEAPON`).
const LAST_FIREARM_GRACE_MS: u64 = 3_000;
const INVENTORY_FIREARM_REFRESH_MS: u64 = 1_000;
// Mods that switch controller prompts to PlayStation glyphs (checked via `Game::mods()`).
const PS_PROMPTS_MODS: [&str; 2] = ["viper-dualsense-options", "viper-ps-button-prompts"];

// Finisher & throw sequence timing & tuning constants.
const GUN_EXECUTE_WINDUP_MS: u64 = 140;
const GUN_EXECUTE_DRAW_WINDUP_MS: u64 = 220;
const GUN_EXECUTE_MAX_FIRE_RETRIES: u8 = 3;
const GUN_EXECUTE_VERIFY_DELAY_MS: u64 = 90;
const GUN_EXECUTE_RECOIL_MS: u64 = 150;
const KNOCKOUT_WINDUP_MS: u64 = 85;
const KNOCKOUT_IMPACT_MS: u64 = 120;
const KNOCKOUT_FOLLOWTHROUGH_MS: u64 = 140;
const KNOCKOUT_RAGDOLL_MS: i32 = 2_800;
const KNOCKOUT_MIN_REMAINING_HP: i32 = 15;
const KNOCKOUT_MAX_DAMAGE: i32 = 55;
const KNOCKOUT_STUN_MS: u32 = 6_000;
// Throw / shove launch separation, ragdoll duration, and post-detach velocity sustain window.
const THROW_RELEASE_FORWARD_M: f32 = 0.92;
const THROW_RELEASE_UP_M: f32 = 0.22;
const THROW_RAGDOLL_MS: i32 = 1_450;
const THROW_LAUNCH_SUSTAIN_MS: u64 = 80;
const THROW_SHOVE_DMG_DELAY_MS: u64 = 32;
const THROW_FOLLOWTHROUGH_MS: u64 = 180;
const FINISHER_SAFETY_TIMEOUT_MS: u64 = 900;
const HOLD_PROMPT_TOAST_PAUSE_MS: u64 = 2_400;
const STYLE_REFRESH_INTERVAL_MS: u64 = 2_000;

// Relationship level: Hate (hostile enemies / cops actively attacking).
const REL_HATE: u32 = 5;
// Relationship level: Dislike.
const REL_DISLIKE: u32 = 4;

// Hostage positioning & physics constants.
const HOSTAGE_FORWARD_OFFSET_M: f32 = 0.68;
// Where the hostage rides on the player while held (player space: right, forward, up), attached once:
// snug in front and offset left so Jason's left arm wraps across their neck/chest while his right
// hand aims and shoots freely past bulky police/NPC shoulders without obstruction.
const HOSTAGE_HOLD_OFFSET: Vec3 = Vec3::new(-0.16, 0.34, 0.0);
const WATER_SURFACE_MARGIN_M: f32 = 0.35;
const PLAYER_RAGDOLL_FALL_VEL_Z: f32 = -6.5;
const NEARBY_VEHICLE_ENTER_RADIUS_M: f32 = 3.2;
// Extra reach (m) when chasing down a fleeing/escaped NPC so re-grabbing feels responsive.
const FLEEING_GRAB_BONUS_M: f32 = 0.75;

// Human shield damage absorption & cop hesitation tuning.
const SHIELD_PLAYER_BULLET_MULT: f32 = 0.40;
const SHIELD_ABSORB_FRACTION: f32 = 0.65;
const SHIELD_TRANSFER_FRACTION: f32 = 0.85;
const COP_HESITATION_RADIUS_M: f32 = 26.0;
const COP_HESITATION_SCAN_MS: u64 = 350;
const COP_HESITATION_PER_PED_COOLDOWN_MS: u64 = 3_200;
const COP_HESITATION_PAUSE_MS: u32 = 650;

// Timing constants.
const TICK_INTERVAL_MS: u64 = 16;
const POST_ACTION_COOLDOWN_MS: u64 = 150;
const CONTROLLER_DEBOUNCE_MS: u64 = 180;
const CHORD_SUPPRESS_TAIL_MS: u64 = 350;
const HOLD_ACTION_SUPPRESS_TAIL_MS: u64 = 260;
// A running/crouching police officer drifting beyond this distance (m) from the player's hold
// slot is immediately re-snapped & re-locked without counting as a full break-free tug.
const HOLD_SNAP_DRIFT_M: f32 = 0.85;
// The hostage has genuinely pulled away (detachment / AI tug) beyond this distance (m).
const HOLD_LOST_M: f32 = 1.45;
// Maximum distance at which a native police/AI tug can still be resisted & pulled back into hold;
// beyond this (e.g., teleport/vehicle knockback), release cleanly.
const REATTACH_MAX_DIST_M: f32 = 8.0;
// How often the hold is enforced (100 ms = 10 Hz so police dispatch / cover tasks cannot sprint
// away or crouch behind the player between checks).
const HOLD_CHECK_INTERVAL_MS: u64 = 100;
// Relative ped-vs-player speed (m/s) that indicates residual sprint/locomotion velocity.
const HOSTAGE_MAX_REL_SPEED_MPS: f32 = 1.8;
const MENU_REFRESH_MS: u64 = 250;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoldDriftAction {
    InSlot,
    SnapReattach,
    ResistedTug,
    SeparatedRelease,
}

fn classify_hold_drift(away_m: f32) -> HoldDriftAction {
    if !away_m.is_finite() || away_m > REATTACH_MAX_DIST_M {
        HoldDriftAction::SeparatedRelease
    } else if away_m > HOLD_LOST_M {
        HoldDriftAction::ResistedTug
    } else if away_m > HOLD_SNAP_DRIFT_M {
        HoldDriftAction::SnapReattach
    } else {
        HoldDriftAction::InSlot
    }
}

fn hostage_needs_task_reset(
    stand_still_active: bool,
    hostile_or_move_task: bool,
    rel_speed_mps: f32,
) -> bool {
    hostile_or_move_task
        || !stand_still_active
        || (rel_speed_mps.is_finite() && rel_speed_mps > HOSTAGE_MAX_REL_SPEED_MPS)
}

// Hostage struggle / escape-resistance tuning.
const STRUGGLE_WARN_THRESHOLD: f32 = 0.75;
const RESISTED_TUG_COOLDOWN_MS: u64 = 1_500;
const STRUGGLE_AIMING_RATE_MULT: f32 = 0.65;
const STRUGGLE_SPRINTING_RATE_MULT: f32 = 1.35;
const HARD_TOUGH_HOLD_SECS: f32 = 24.0;
const HARD_CIV_HOLD_SECS: f32 = 45.0;
const CLASSIC_TOUGH_HOLD_SECS: f32 = 11.0;
const CLASSIC_CIV_HOLD_SECS: f32 = 24.0;
const HARD_HIT_STRUGGLE_SPIKE: f32 = 0.08;
const CLASSIC_HIT_STRUGGLE_SPIKE: f32 = 0.16;
const HARD_TUG_STRUGGLE_SPIKE: f32 = 0.12;
const CLASSIC_TUG_STRUGGLE_SPIKE: f32 = 0.25;

// Grab range presets (meters).
const GRAB_RANGE_PRESETS: [f32; 3] = [2.5, 3.5, 4.5];
const GRAB_RANGE_LABELS: [&str; 3] = ["2.5m", "3.5m", "4.5m"];
const DEFAULT_GRAB_RANGE_IDX: usize = 1; // 3.5m

// Store keys (`g.store()`).
const KEY_SHIELD_ABSORB: &str = "hostage_shield.shield_absorb";
const KEY_PROTECT_PARTNER: &str = "hostage_shield.protect_partner";
const KEY_DISARM_ON_GRAB: &str = "hostage_shield.disarm_on_grab";
const KEY_ESCAPE_DIFFICULTY: &str = "hostage_shield.escape_difficulty";
const KEY_GRAB_RANGE_IDX: &str = "hostage_shield.grab_range_idx";
const KEY_THROW_POWER: &str = "hostage_shield.throw_power";
const KEY_CONTROLLER_PRESET: &str = "hostage_shield.controller_preset";

// Menu page & row constants.
const PAGE_MAIN: u32 = 0;

const ROW_STATUS: usize = 0;
const ROW_GRAB_RELEASE: usize = 1;
const ROW_THROW: usize = 2;
const ROW_KNOCKOUT: usize = 3;
const ROW_EXECUTE: usize = 4;
const ROW_DISARM_ON_GRAB: usize = 5;
const ROW_ESCAPE_DIFFICULTY: usize = 6;
const ROW_CONTROLLER_PRESET: usize = 7;
const ROW_SHIELD_ABSORB: usize = 8;
const ROW_PROTECT_PARTNER: usize = 9;
const ROW_GRAB_RANGE: usize = 10;
const ROW_THROW_POWER: usize = 11;

// ---------------------------------------------------------------------------
// Pure testable domain types, math, state machine, damage transfer & TOML seeding
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThrowPower {
    Normal,
    Strong,
    Light,
}

impl ThrowPower {
    fn from_u64(v: u64) -> Self {
        match v {
            1 => Self::Strong,
            2 => Self::Light,
            _ => Self::Normal,
        }
    }

    fn to_u64(self) -> u64 {
        match self {
            Self::Normal => 0,
            Self::Strong => 1,
            Self::Light => 2,
        }
    }

    fn cycle(self) -> Self {
        match self {
            Self::Normal => Self::Strong,
            Self::Strong => Self::Light,
            Self::Light => Self::Normal,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Strong => "Strong",
            Self::Light => "Light",
        }
    }

    /// Returns `(horizontal_speed_mps, upward_speed_mps, impulse_force)` for throwing a hostage.
    fn params(self) -> (f32, f32, f32) {
        match self {
            Self::Light => (7.5, 2.2, 6.0),
            Self::Normal => (11.5, 3.2, 10.5),
            Self::Strong => (16.0, 4.5, 15.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ControllerPreset {
    /// Zero-conflict Smart Hold (Default):
    /// - Grab (on foot): `L1/LB + Tri/Y`
    /// - Hold actions (all single-press, zero `L1` weapon-wheel conflict):
    ///   - Throw: `R1/RB`
    ///   - Release: `D-Pad Right`
    ///   - Knockout: `D-Pad Up`
    ///   - Execute (Gun): `D-Pad Down`
    SmartHold,
    /// Full D-Pad Controls: D-Pad Right (Grab/Release), D-Pad Left (Throw), D-Pad Up (Knockout),
    /// D-Pad Down (Execute).
    Dpad,
    /// Controller shortcuts disabled (keyboard / menu only).
    Off,
}

impl ControllerPreset {
    fn from_u64(v: u64) -> Self {
        match v {
            1 => Self::Dpad,
            2 => Self::Off,
            _ => Self::SmartHold,
        }
    }

    fn to_u64(self) -> u64 {
        match self {
            Self::SmartHold => 0,
            Self::Dpad => 1,
            Self::Off => 2,
        }
    }

    fn cycle(self) -> Self {
        match self {
            Self::SmartHold => Self::Dpad,
            Self::Dpad => Self::Off,
            Self::Off => Self::SmartHold,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::SmartHold => "Smart Hold (R1/RB + D-Pad)",
            Self::Dpad => "D-Pad Controls",
            Self::Off => "Off",
        }
    }

    fn grab_hint(self) -> Option<&'static str> {
        match self {
            Self::SmartHold => Some("L1/LB + Tri/Y"),
            Self::Dpad => Some("D-Pad Right"),
            Self::Off => None,
        }
    }

    fn release_hint(self) -> Option<&'static str> {
        match self {
            Self::SmartHold | Self::Dpad => Some("D-Pad Right"),
            Self::Off => None,
        }
    }

    fn throw_hint(self) -> Option<&'static str> {
        match self {
            Self::SmartHold => Some("R1/RB"),
            Self::Dpad => Some("D-Pad Left"),
            Self::Off => None,
        }
    }

    fn knockout_hint(self) -> Option<&'static str> {
        match self {
            Self::SmartHold | Self::Dpad => Some("D-Pad Up"),
            Self::Off => None,
        }
    }

    fn execute_hint(self) -> Option<&'static str> {
        match self {
            Self::SmartHold | Self::Dpad => Some("D-Pad Down"),
            Self::Off => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ActiveInputDevice {
    #[default]
    Keyboard,
    Controller,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PadGlyphStyle {
    #[default]
    Xbox,
    PlayStation,
}

/// Formats the live context button prompt line shown while holding a hostage, matched to the
/// player's active input device, glyph style, controller preset, rebound keys, and whether a
/// firearm is available (`Execute (Gun)` appears whenever holding or carrying a gun).
fn format_hold_prompt(
    device: ActiveInputDevice,
    glyph_style: PadGlyphStyle,
    preset: ControllerPreset,
    keys: &KeyNames,
    has_firearm: bool,
) -> String {
    let use_pad = device == ActiveInputDevice::Controller && preset != ControllerPreset::Off;
    if !use_pad {
        if has_firearm {
            format!(
                "[{}] Release   [{}] Throw   [{}] Knockout   [{}] Execute (Gun)",
                keys.grab, keys.throw, keys.knockout, keys.execute
            )
        } else {
            format!(
                "[{}] Release   [{}] Throw   [{}] Knockout",
                keys.grab, keys.throw, keys.knockout
            )
        }
    } else {
        match (preset, glyph_style) {
            (ControllerPreset::SmartHold, PadGlyphStyle::PlayStation) => {
                if has_firearm {
                    String::from("(D-Right) Release   (R1) Throw   (D-Up) Knockout   (D-Down) Execute (Gun)")
                } else {
                    String::from("(D-Right) Release   (R1) Throw   (D-Up) Knockout")
                }
            }
            (ControllerPreset::SmartHold, PadGlyphStyle::Xbox) => {
                if has_firearm {
                    String::from("(D-Right) Release   (RB) Throw   (D-Up) Knockout   (D-Down) Execute (Gun)")
                } else {
                    String::from("(D-Right) Release   (RB) Throw   (D-Up) Knockout")
                }
            }
            (ControllerPreset::Dpad, _) => {
                if has_firearm {
                    String::from("(D-Right) Release   (D-Left) Throw   (D-Up) Knockout   (D-Down) Execute (Gun)")
                } else {
                    String::from("(D-Right) Release   (D-Left) Throw   (D-Up) Knockout")
                }
            }
            (ControllerPreset::Off, _) => {
                if has_firearm {
                    format!(
                        "[{}] Release   [{}] Throw   [{}] Knockout   [{}] Execute (Gun)",
                        keys.grab, keys.throw, keys.knockout, keys.execute
                    )
                } else {
                    format!(
                        "[{}] Release   [{}] Throw   [{}] Knockout",
                        keys.grab, keys.throw, keys.knockout
                    )
                }
            }
        }
    }
}

fn format_equip_gun_hint(
    device: ActiveInputDevice,
    _glyph_style: PadGlyphStyle,
    preset: ControllerPreset,
    keys: &KeyNames,
) -> String {
    let ko_bind = if device == ActiveInputDevice::Controller && preset != ControllerPreset::Off {
        match preset {
            ControllerPreset::SmartHold | ControllerPreset::Dpad => String::from("D-Pad Up"),
            ControllerPreset::Off => format!("[{}]", keys.knockout),
        }
    } else {
        format!("[{}]", keys.knockout)
    };
    format!("Equip a gun to execute (press {ko_bind} to knock out).")
}

/// Logical controller buttons merged from `viper::pad::read_game_pad` and GTA VI `PAD_DEVICES`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ControllerInput {
    lb: bool,
    rb: bool,
    face_y: bool,
    face_b: bool,
    face_a: bool,
    face_x: bool,
    dpad_right: bool,
    dpad_left: bool,
    dpad_up: bool,
    dpad_down: bool,
    back: bool,
    start: bool,
}

impl ControllerInput {
    fn from_pad(pad: &PadState) -> Self {
        Self {
            lb: pad.is_button_down(PadButton::Lb),
            rb: pad.is_button_down(PadButton::Rb),
            face_y: pad.is_button_down(PadButton::Y),
            face_b: pad.is_button_down(PadButton::B),
            face_a: pad.is_button_down(PadButton::A),
            face_x: pad.is_button_down(PadButton::X),
            dpad_right: pad.is_button_down(PadButton::Right),
            dpad_left: pad.is_button_down(PadButton::Left),
            dpad_up: pad.is_button_down(PadButton::Up),
            dpad_down: pad.is_button_down(PadButton::Down),
            back: pad.is_button_down(PadButton::Back),
            start: pad.is_button_down(PadButton::Start),
        }
    }

    /// Maps GTA VI's `PAD_DEVICES[i] + 0x4A8` hardware button bitmask (populated from GameInput
    /// before `CControl` disables or weapon-wheel context switches run) to [`ControllerInput`].
    fn from_pad_device_bits(bits: u32) -> Self {
        Self {
            lb: (bits & (1 << 2)) != 0,
            rb: (bits & (1 << 3)) != 0,
            face_y: (bits & (1 << 4)) != 0,
            face_b: (bits & (1 << 5)) != 0,
            face_a: (bits & (1 << 6)) != 0,
            face_x: (bits & (1 << 7)) != 0,
            back: (bits & (1 << 8)) != 0,
            start: (bits & (1 << 11)) != 0,
            dpad_up: (bits & (1 << 12)) != 0,
            dpad_right: (bits & (1 << 13)) != 0,
            dpad_down: (bits & (1 << 14)) != 0,
            dpad_left: (bits & (1 << 15)) != 0,
        }
    }

    fn merge(self, other: Self) -> Self {
        Self {
            lb: self.lb || other.lb,
            rb: self.rb || other.rb,
            face_y: self.face_y || other.face_y,
            face_b: self.face_b || other.face_b,
            face_a: self.face_a || other.face_a,
            face_x: self.face_x || other.face_x,
            dpad_right: self.dpad_right || other.dpad_right,
            dpad_left: self.dpad_left || other.dpad_left,
            dpad_up: self.dpad_up || other.dpad_up,
            dpad_down: self.dpad_down || other.dpad_down,
            back: self.back || other.back,
            start: self.start || other.start,
        }
    }

    fn any_pressed(self) -> bool {
        self.lb
            || self.rb
            || self.face_y
            || self.face_b
            || self.face_a
            || self.face_x
            || self.dpad_right
            || self.dpad_left
            || self.dpad_up
            || self.dpad_down
            || self.back
            || self.start
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ControllerAction {
    GrabOrRelease,
    Throw,
    Knockout,
    Execute,
}

/// Edge-triggered controller action detector with debounce and menu-open suppression.
#[derive(Clone, Copy, Debug, Default)]
struct ControllerPollState {
    prev_grab: bool,
    prev_throw: bool,
    prev_knockout: bool,
    prev_execute: bool,
    last_trigger_ms: u64,
    has_triggered: bool,
}

impl ControllerPollState {
    fn poll(
        &mut self,
        preset: ControllerPreset,
        input: ControllerInput,
        is_holding: bool,
        menu_blocking: bool,
        now_ms: u64,
    ) -> Option<ControllerAction> {
        // Ignore single-press hold shortcuts while `View/Create` (`back`), `Options/Menu`
        // (`start`), or `L1/LB` (weapon wheel) is held so VIper's `Create + D-Pad Down` mod menu
        // chord and weapon-wheel navigation never collide with hostage actions.
        let system_chord = input.back || input.start;
        let clean_single = !input.lb && !system_chord;

        let (raw_grab, raw_throw, raw_ko, raw_exec) = match preset {
            ControllerPreset::Off => {
                self.prev_grab = false;
                self.prev_throw = false;
                self.prev_knockout = false;
                self.prev_execute = false;
                return None;
            }
            ControllerPreset::SmartHold => (
                if is_holding {
                    clean_single && input.dpad_right
                } else {
                    !system_chord && input.lb && input.face_y
                },
                is_holding && clean_single && input.rb,
                is_holding && clean_single && input.dpad_up,
                is_holding && clean_single && input.dpad_down,
            ),
            ControllerPreset::Dpad => (
                clean_single && input.dpad_right,
                is_holding && clean_single && input.dpad_left,
                is_holding && clean_single && input.dpad_up,
                is_holding && clean_single && input.dpad_down,
            ),
        };

        if menu_blocking {
            // Sync held state while any VIper menu is open so closing the menu while a button
            // is still held never fires a spurious edge on the very next tick.
            self.prev_grab = raw_grab;
            self.prev_throw = raw_throw;
            self.prev_knockout = raw_ko;
            self.prev_execute = raw_exec;
            return None;
        }

        let grab_edge = raw_grab && !self.prev_grab;
        let throw_edge = raw_throw && !self.prev_throw;
        let ko_edge = raw_ko && !self.prev_knockout;
        let exec_edge = raw_exec && !self.prev_execute;

        self.prev_grab = raw_grab;
        self.prev_throw = raw_throw;
        self.prev_knockout = raw_ko;
        self.prev_execute = raw_exec;

        if self.has_triggered && now_ms.saturating_sub(self.last_trigger_ms) < CONTROLLER_DEBOUNCE_MS
        {
            return None;
        }

        let action = if grab_edge {
            Some(ControllerAction::GrabOrRelease)
        } else if throw_edge {
            Some(ControllerAction::Throw)
        } else if ko_edge {
            Some(ControllerAction::Knockout)
        } else if exec_edge {
            Some(ControllerAction::Execute)
        } else {
            None
        };

        if action.is_some() {
            self.has_triggered = true;
            self.last_trigger_ms = now_ms;
        }
        action
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EscapeDifficulty {
    /// Much stronger grip (~24s for police/hostiles, ~45s for civilians; aiming slows struggle).
    Hard,
    /// Hostage never breaks free on their own; native AI tugs are resisted and re-locked.
    Off,
    /// Faster struggle (~11s for police/hostiles, ~24s for civilians) for more frequent reversals.
    Classic,
}

impl EscapeDifficulty {
    fn from_u64(v: u64) -> Self {
        match v {
            1 => Self::Off,
            2 => Self::Classic,
            _ => Self::Hard,
        }
    }

    fn to_u64(self) -> u64 {
        match self {
            Self::Hard => 0,
            Self::Off => 1,
            Self::Classic => 2,
        }
    }

    fn cycle(self) -> Self {
        match self {
            Self::Hard => Self::Off,
            Self::Off => Self::Classic,
            Self::Classic => Self::Hard,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Hard => "Hard (Default)",
            Self::Off => "Off (Never Escape)",
            Self::Classic => "Classic",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Hard => {
                "Strong grip: police/hostiles take ~24s of struggle before breaking free & reversing. Aiming slows struggle."
            }
            Self::Off => {
                "Hostages never break free on their own; police/AI escape tugs are resisted until you release, throw, or execute."
            }
            Self::Classic => {
                "Faster struggle (~11s for police/hostiles) for more frequent tense reversals."
            }
        }
    }

    fn base_hold_secs(self, tough_hostage: bool) -> Option<f32> {
        match (self, tough_hostage) {
            (Self::Off, _) => None,
            (Self::Hard, true) => Some(HARD_TOUGH_HOLD_SECS),
            (Self::Hard, false) => Some(HARD_CIV_HOLD_SECS),
            (Self::Classic, true) => Some(CLASSIC_TOUGH_HOLD_SECS),
            (Self::Classic, false) => Some(CLASSIC_CIV_HOLD_SECS),
        }
    }

    fn hit_spike(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Hard => HARD_HIT_STRUGGLE_SPIKE,
            Self::Classic => CLASSIC_HIT_STRUGGLE_SPIKE,
        }
    }

    fn tug_spike(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Hard => HARD_TUG_STRUGGLE_SPIKE,
            Self::Classic => CLASSIC_TUG_STRUGGLE_SPIKE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EscapeOutcome {
    Hold,
    WarnStruggling,
    BreakFreeAndReverse,
}

/// Tracks hostage struggle buildup so police/armed NPCs cannot escape instantly on a single AI
/// frame, while still enabling a dramatic struggle warning and unarmed/hostile reversal when
/// `EscapeDifficulty` is `Hard` or `Classic`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct EscapeResistance {
    struggle: f32,
    tough_hostage: bool,
    warned: bool,
    last_tick_ms: u64,
    last_tug_ms: u64,
    has_tugged: bool,
}

impl EscapeResistance {
    fn reset(&mut self, tough_hostage: bool, now_ms: u64) {
        self.struggle = 0.0;
        self.tough_hostage = tough_hostage;
        self.warned = false;
        self.last_tick_ms = now_ms;
        self.last_tug_ms = 0;
        self.has_tugged = false;
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    fn is_struggling(&self) -> bool {
        self.struggle >= STRUGGLE_WARN_THRESHOLD
    }

    fn evaluate(&mut self, difficulty: EscapeDifficulty) -> EscapeOutcome {
        if difficulty == EscapeDifficulty::Off {
            self.struggle = 0.0;
            self.warned = false;
            return EscapeOutcome::Hold;
        }
        if self.struggle >= 1.0 {
            self.struggle = 1.0;
            return EscapeOutcome::BreakFreeAndReverse;
        }
        if self.struggle >= STRUGGLE_WARN_THRESHOLD && !self.warned {
            self.warned = true;
            return EscapeOutcome::WarnStruggling;
        }
        EscapeOutcome::Hold
    }

    fn advance(
        &mut self,
        now_ms: u64,
        difficulty: EscapeDifficulty,
        player_aiming: bool,
        player_sprinting: bool,
    ) -> EscapeOutcome {
        let dt_ms = now_ms.saturating_sub(self.last_tick_ms).min(500);
        self.last_tick_ms = now_ms;
        let Some(base_secs) = difficulty.base_hold_secs(self.tough_hostage) else {
            return self.evaluate(difficulty);
        };
        if dt_ms == 0 || base_secs <= 0.0 {
            return self.evaluate(difficulty);
        }
        let dt_s = dt_ms as f32 * 0.001;
        let rate_mult = if player_aiming {
            STRUGGLE_AIMING_RATE_MULT
        } else if player_sprinting {
            STRUGGLE_SPRINTING_RATE_MULT
        } else {
            1.0
        };
        self.struggle = (self.struggle + (dt_s / base_secs) * rate_mult).clamp(0.0, 1.0);
        self.evaluate(difficulty)
    }

    fn on_player_hit(&mut self, difficulty: EscapeDifficulty) -> EscapeOutcome {
        let spike = difficulty.hit_spike();
        if spike > 0.0 {
            self.struggle = (self.struggle + spike).clamp(0.0, 1.0);
        }
        self.evaluate(difficulty)
    }

    /// Called when native AI / physics briefly pulls the hostage past `HOLD_LOST_M` while still
    /// close enough to pull back into the hold. Throttled so a stubborn police task cannot drain
    /// the grip instantaneously across consecutive frames.
    fn on_resisted_tug(&mut self, now_ms: u64, difficulty: EscapeDifficulty) -> EscapeOutcome {
        if difficulty == EscapeDifficulty::Off {
            return EscapeOutcome::Hold;
        }
        if !self.has_tugged || now_ms.saturating_sub(self.last_tug_ms) >= RESISTED_TUG_COOLDOWN_MS {
            self.has_tugged = true;
            self.last_tug_ms = now_ms;
            self.struggle = (self.struggle + difficulty.tug_spike()).clamp(0.0, 1.0);
        }
        self.evaluate(difficulty)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HostageConfig {
    human_shield_absorption: bool,
    protect_partner: bool,
    disarm_on_grab: bool,
    escape_difficulty: EscapeDifficulty,
    grab_range_idx: usize,
    throw_power: ThrowPower,
    controller_preset: ControllerPreset,
}

impl Default for HostageConfig {
    fn default() -> Self {
        Self {
            human_shield_absorption: true,
            protect_partner: true,
            disarm_on_grab: true,
            escape_difficulty: EscapeDifficulty::Hard,
            grab_range_idx: DEFAULT_GRAB_RANGE_IDX,
            throw_power: ThrowPower::Normal,
            controller_preset: ControllerPreset::SmartHold,
        }
    }
}

impl HostageConfig {
    fn grab_range_m(self) -> f32 {
        GRAB_RANGE_PRESETS[self.grab_range_idx.min(GRAB_RANGE_PRESETS.len() - 1)]
    }

    fn grab_range_label(self) -> &'static str {
        GRAB_RANGE_LABELS[self.grab_range_idx.min(GRAB_RANGE_LABELS.len() - 1)]
    }

    fn cycle_grab_range(&mut self) {
        self.grab_range_idx = (self.grab_range_idx + 1) % GRAB_RANGE_PRESETS.len();
    }
}

/// Computes the target world-space anchor position for the held hostage relative to the player.
///
/// Uses GTA VI's heading convention (`0 = +Y` North, counter-clockwise via `viper_rt::math::basis`).
/// `forward_offset_m` places the hostage in front of the player (`~0.68m`), `lateral_offset_m`
/// shifts them left/right (e.g. `-0.14m` left while aiming over their right shoulder), and
/// `z_offset_m` adjusts height slightly when crouched/aiming.
fn compute_hostage_anchor(
    player_pos: Vec3,
    heading_rad: f32,
    forward_offset_m: f32,
    lateral_offset_m: f32,
    z_offset_m: f32,
) -> Vec3 {
    let [right, fwd, _] = math::basis(heading_rad);
    Vec3::new(
        player_pos.x + fwd.x * forward_offset_m + right.x * lateral_offset_m,
        player_pos.y + fwd.y * forward_offset_m + right.y * lateral_offset_m,
        player_pos.z + z_offset_m,
    )
}

/// Evaluates whether a ped's `DeathState` and health represent a living, standing ped.
///
/// In GTA VI (`GetPedDeathState`):
/// - `0` (`Alive`): healthy and up.
/// - `1..=3` (`Other(1..=3)`): wounded/injured intermediate states below `Downed` — the ped is
///   still alive and upright (e.g. after absorbing gunfire as a human shield or being thrown).
/// - `4` (`Downed`): incapacitated/downed (not dead).
/// - `5` (`Dying`) / `6` (`Dead`): fatally wounded or dead (`DeathState::is_dead()`).
fn is_ped_death_state_up(ds: DeathState, health: Option<i32>) -> bool {
    if ds.is_dead() || matches!(ds, DeathState::Downed) || matches!(ds, DeathState::Other(v) if v >= 5) {
        return false;
    }
    health.is_none_or(|hp| hp > 0)
}

/// Evaluates whether a target ped can be grabbed or re-grabbed as a hostage.
///
/// Accepts healthy (`Alive`) and wounded-but-standing (`Other(1..=3)`) peds, as well as a
/// `Downed` ped who is back up and moving (`speed_mps > 0.4`) with positive health, while
/// strictly rejecting dying/dead or zero-HP peds.
fn is_ped_death_state_grabbable(ds: DeathState, health: Option<i32>, speed_mps: f32) -> bool {
    if ds.is_dead() || matches!(ds, DeathState::Other(v) if v >= 5) {
        return false;
    }
    if health.is_some_and(|hp| hp <= 0) {
        return false;
    }
    match ds {
        DeathState::Alive | DeathState::Other(1..=3) => true,
        DeathState::Downed => speed_mps.is_finite() && speed_mps > 0.4,
        DeathState::Dying | DeathState::Dead | DeathState::Other(_) => false,
    }
}

/// Evaluates whether a candidate ped is eligible to be grabbed as a hostage.
fn is_ped_eligible_for_grab(
    is_player: bool,
    is_alive: bool,
    is_human: bool,
    in_vehicle: bool,
    is_partner: bool,
    protect_partner: bool,
    distance_m: f32,
    max_range_m: f32,
) -> bool {
    if is_player || !is_alive || !is_human || in_vehicle {
        return false;
    }
    if protect_partner && is_partner {
        return false;
    }
    distance_m.is_finite() && max_range_m.is_finite() && distance_m >= 0.0 && distance_m <= max_range_m
}

/// Result of human-shield damage absorption when the player takes damage while holding a hostage.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ShieldDamageTransfer {
    /// Health to restore back to the player (the absorbed portion).
    restore_player_hp: f32,
    /// Damage to apply onto the hostage ped.
    hostage_damage: i32,
}

/// Computes how much incoming player damage (`player_hp_drop > 0`) is absorbed by the human shield
/// and transferred to the hostage.
fn compute_shield_damage_transfer(
    player_hp_drop: f32,
    shield_enabled: bool,
    hostage_alive: bool,
) -> Option<ShieldDamageTransfer> {
    if !shield_enabled || !hostage_alive || !player_hp_drop.is_finite() || player_hp_drop < 1.0 {
        return None;
    }
    let restore = (player_hp_drop * SHIELD_ABSORB_FRACTION).max(0.0);
    let raw_transfer = restore * SHIELD_TRANSFER_FRACTION;
    let hostage_damage = (raw_transfer + 0.5) as i32;
    if hostage_damage <= 0 && restore <= 0.0 {
        return None;
    }
    Some(ShieldDamageTransfer {
        restore_player_hp: restore,
        hostage_damage: hostage_damage.max(1),
    })
}

/// Computes the world-space launch velocity for throwing/shoving the hostage forward along
/// `look_dir` (camera or player facing vector) combined with a fraction of `player_vel`.
fn compute_throw_velocity(look_dir: Vec3, player_vel: Vec3, power: ThrowPower) -> Vec3 {
    let (horiz_speed, up_speed, _) = power.params();
    let dx = if look_dir.x.is_finite() { look_dir.x } else { 0.0 };
    let dy = if look_dir.y.is_finite() { look_dir.y } else { 1.0 };
    let horiz_len_sq = dx * dx + dy * dy;
    let (nx, ny) = if horiz_len_sq > 1e-6 {
        let len = f32_sqrt_approx(horiz_len_sq);
        (dx / len, dy / len)
    } else {
        (0.0, 1.0)
    };

    let pvx = if player_vel.x.is_finite() { player_vel.x * 0.45 } else { 0.0 };
    let pvy = if player_vel.y.is_finite() { player_vel.y * 0.45 } else { 0.0 };

    let vx = (nx * horiz_speed + pvx).clamp(-45.0, 45.0);
    let vy = (ny * horiz_speed + pvy).clamp(-45.0, 45.0);
    let vz = up_speed.clamp(0.5, 15.0);
    Vec3::new(vx, vy, vz)
}

/// `no_std`-compatible positive square root via IEEE-754 seed + Newton-Raphson (full `f32` precision).
fn f32_sqrt_approx(x: f32) -> f32 {
    if x <= 0.0 || !x.is_finite() {
        return 0.0;
    }
    let mut g = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g
}

/// Weapon category derived from GTA VI's live weapon catalog (`g.weapons()`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WeaponCategory {
    /// Confirmed firearm with sidearm-first draw priority (lower = preferred when drawing from holster).
    Firearm { priority: u8 },
    /// Explicitly melee (knife, bat, crowbar, nightstick, etc.).
    Melee,
    /// Explicitly thrown (grenade, molotov, sticky bomb, etc.).
    Thrown,
    /// Empty hands / unarmed.
    Unarmed,
    /// Unnamed weapon group (e.g. GTA VI `0xDC8F_B3E9` / `0xDCE4_BB7D`) or unlisted weapon hash.
    #[default]
    Unknown,
}

/// Classifies a VIper weapon catalog group name into a [`WeaponCategory`].
fn classify_weapon_group(group: &str) -> WeaponCategory {
    let trimmed = group.trim();
    if trimmed.eq_ignore_ascii_case("Pistol") {
        WeaponCategory::Firearm { priority: 1 }
    } else if trimmed.eq_ignore_ascii_case("Revolver") {
        WeaponCategory::Firearm { priority: 2 }
    } else if trimmed.eq_ignore_ascii_case("SMG") {
        WeaponCategory::Firearm { priority: 3 }
    } else if trimmed.eq_ignore_ascii_case("Shotgun") {
        WeaponCategory::Firearm { priority: 4 }
    } else if trimmed.eq_ignore_ascii_case("Rifle") {
        WeaponCategory::Firearm { priority: 5 }
    } else if trimmed.eq_ignore_ascii_case("Sniper") {
        WeaponCategory::Firearm { priority: 6 }
    } else if trimmed.eq_ignore_ascii_case("Machine gun") {
        WeaponCategory::Firearm { priority: 7 }
    } else if trimmed.eq_ignore_ascii_case("Heavy") {
        WeaponCategory::Firearm { priority: 8 }
    } else if trimmed.eq_ignore_ascii_case("Stun gun") {
        WeaponCategory::Firearm { priority: 9 }
    } else if trimmed.eq_ignore_ascii_case("Melee") {
        WeaponCategory::Melee
    } else if trimmed.eq_ignore_ascii_case("Thrown") {
        WeaponCategory::Thrown
    } else if trimmed.eq_ignore_ascii_case("Unarmed") {
        WeaponCategory::Unarmed
    } else {
        WeaponCategory::Unknown
    }
}

/// Returns `true` if a VIper weapon catalog group name is explicitly a firearm group.
#[cfg(test)]
fn is_weapon_group_firearm(group: &str) -> bool {
    matches!(classify_weapon_group(group), WeaponCategory::Firearm { .. })
}

/// Returns `true` when `hash` represents empty hands / unarmed (`0`, `WEAPON_UNARMED`, `HANDS`).
fn is_unarmed_hash(hash: u32) -> bool {
    hash == 0 || hash == WEAPON_UNARMED_HASH || hash == WEAPON_HANDS_HASH
}

/// Known GTA V / GTA VI melee and thrown weapon hashes rejected even if absent from `g.weapons()`.
/// Never uses a narrow firearm allowlist — any unknown non-zero weapon hash NOT in this denylist
/// (and not flagged melee/thrown by `IS_PED_ARMED` or the weapon catalog) is treated as a firearm.
const KNOWN_NON_FIREARM_HASHES: &[u32] = &[
    // Melee
    0x99B5_07EA, // WEAPON_KNIFE
    0x678B_81B1, // WEAPON_NIGHTSTICK
    0x4E87_5F73, // WEAPON_HAMMER
    0x958A_4A8F, // WEAPON_BAT
    0x84BD_7BFD, // WEAPON_CROWBAR
    0x440E_4788, // WEAPON_GOLFCLUB
    0xD8DF_3C3C, // WEAPON_KNUCKLE
    0xDD5D_F8D9, // WEAPON_MACHETE
    0xDFE3_7640, // WEAPON_SWITCHBLADE
    0x1904_4EE0, // WEAPON_WRENCH
    0xCD27_4149, // WEAPON_BATTLEAXE
    0x9411_7305, // WEAPON_POOLCUE
    0x8BB0_5FD7, // WEAPON_FLASHLIGHT
    0xF9E6_AA4B, // WEAPON_BOTTLE
    0x92A2_7487, // WEAPON_DAGGER
    0xF9DC_BF2D, // WEAPON_HATCHET
    0x3813_FC08, // WEAPON_STONE_HATCHET
    // Thrown / non-ballistic
    0x93E2_20BD, // WEAPON_GRENADE
    0x24B1_7070, // WEAPON_MOLOTOV
    0x2C37_31D9, // WEAPON_STICKYBOMB
    0xFDBC_8A50, // WEAPON_SMOKEGRENADE
    0xA097_3D5E, // WEAPON_BZGAS
    0x497F_ACC3, // WEAPON_FLARE
    0xAB56_4B93, // WEAPON_PROXMINE
    0x787F_0BB0, // WEAPON_SNOWBALL (variant)
    0x0787_F0BB, // WEAPON_SNOWBALL
    0xBA45_E8B8, // WEAPON_PIPEBOMB
    0x23C9_F95C, // WEAPON_BALL
    0x34A6_7B97, // WEAPON_PETROLCAN
    0x060E_C506, // WEAPON_FIREEXTINGUISHER
    0xFBAB_5776, // GADGET_PARACHUTE
];

fn is_known_melee_or_thrown_hash(hash: u32) -> bool {
    KNOWN_NON_FIREARM_HASHES.contains(&hash)
}

/// Pure, testable snapshot of the player's weapon state used to resolve whether they can fire a
/// lethal Gun Execution (including unknown GTA VI firearms, transient `L1`/draw unarmed flickers,
/// and holstered firearms in inventory).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct FirearmProbe {
    /// Raw weapon hash returned by `GET_CURRENT_PED_WEAPON(ped, &out, 0, false)` (0 if none).
    raw_weapon_hash: u32,
    /// Direct right-hand slot hash from `EQUIP_SLOTS_GET_WEAPON_HASH(slots, 0)` (0 if none).
    equip_slot0_hash: u32,
    /// Bitmask of `IS_PED_ARMED`: bit 0 = melee (1), bit 1 = guns (2), bit 2 = thrown (4).
    armed_bits: u32,
    /// Catalog category for the live held weapon hash (if present in `g.weapons()`).
    held_category: WeaponCategory,
    /// Most recently confirmed held firearm `(hash, seen_ms)` tracked before/during the hold.
    last_held_firearm: Option<(u32, u64)>,
    /// Whether `last_held_firearm` is still carried in the player's inventory.
    last_held_still_in_inventory: bool,
    /// Best holstered firearm carried in the player's inventory (sidearms preferred).
    best_inventory_firearm: Option<u32>,
    /// Current game clock timestamp (ms).
    now_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FirearmSource {
    /// Confirmed firearm currently in hand (`IS_PED_ARMED(2)` or catalog firearm group).
    HeldFirearm,
    /// Non-zero GTA VI weapon hash in hand not in any melee/thrown/unarmed denylist.
    UnknownHeldFirearm,
    /// Transient empty-hand fallback to the recently held firearm (e.g. L1 / draw / reload).
    RecentHeldFirearm,
    /// Holstered firearm carried in the player's inventory (will be drawn for execution).
    HolsteredInventory,
    /// Player is actively holding a melee or thrown weapon (never treated as a firearm).
    RejectedMeleeOrThrown,
    /// Empty hands with no recent or carried firearm.
    NoFirearm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FirearmResolution {
    hash: Option<u32>,
    source: FirearmSource,
    /// `true` when the resolved gun was not actively in hand and should be drawn via `select_weapon`.
    needs_draw: bool,
}

/// Picks the best non-unarmed live hash from `GET_CURRENT_PED_WEAPON` and `EQUIP_SLOTS_GET_WEAPON_HASH`.
fn live_held_weapon_hash(raw_weapon_hash: u32, equip_slot0_hash: u32) -> u32 {
    if !is_unarmed_hash(raw_weapon_hash) {
        raw_weapon_hash
    } else if !is_unarmed_hash(equip_slot0_hash) {
        equip_slot0_hash
    } else {
        0
    }
}

/// 4-tier firearm resolver:
/// 1. Live held firearm (`GET_CURRENT_PED_WEAPON` or `EQUIP_SLOTS` slot 0) confirmed by catalog or `IS_PED_ARMED(2)`.
/// 2. Unknown GTA VI weapon hash in hand (rejects ONLY known unarmed/melee/thrown — never a narrow gun allowlist!).
/// 3. Recently held firearm fallback (`last_held_firearm` within `LAST_FIREARM_GRACE_MS` or still in inventory)
///    when `L1` / weapon-wheel / reload / draw transiently reported `HANDS` / `0`.
/// 4. Holstered firearm carried in the player's inventory (`best_inventory_firearm`), flagging `needs_draw = true`.
fn resolve_firearm(p: FirearmProbe) -> FirearmResolution {
    let held_hash = live_held_weapon_hash(p.raw_weapon_hash, p.equip_slot0_hash);
    let armed_melee = (p.armed_bits & IS_PED_ARMED_MELEE) != 0;
    let armed_gun = (p.armed_bits & IS_PED_ARMED_GUNS) != 0;
    let armed_thrown = (p.armed_bits & IS_PED_ARMED_THROWN) != 0;

    if held_hash != 0 {
        if is_known_melee_or_thrown_hash(held_hash) && !armed_gun {
            return FirearmResolution {
                hash: None,
                source: FirearmSource::RejectedMeleeOrThrown,
                needs_draw: false,
            };
        }
        match p.held_category {
            WeaponCategory::Firearm { .. } => {
                return FirearmResolution {
                    hash: Some(held_hash),
                    source: FirearmSource::HeldFirearm,
                    needs_draw: false,
                };
            }
            WeaponCategory::Melee | WeaponCategory::Thrown => {
                if armed_gun {
                    return FirearmResolution {
                        hash: Some(held_hash),
                        source: FirearmSource::HeldFirearm,
                        needs_draw: false,
                    };
                }
                return FirearmResolution {
                    hash: None,
                    source: FirearmSource::RejectedMeleeOrThrown,
                    needs_draw: false,
                };
            }
            WeaponCategory::Unarmed => {
                // Fall through to transient-unarmed & holstered-inventory checks.
            }
            WeaponCategory::Unknown => {
                if armed_gun {
                    return FirearmResolution {
                        hash: Some(held_hash),
                        source: FirearmSource::HeldFirearm,
                        needs_draw: false,
                    };
                }
                if armed_melee || armed_thrown {
                    return FirearmResolution {
                        hash: None,
                        source: FirearmSource::RejectedMeleeOrThrown,
                        needs_draw: false,
                    };
                }
                // Unknown GTA VI firearm hash (e.g. unnamed wheel group `0xDC8F_B3E9`, mission or
                // cop-dropped firearm): never falsely reject as "no gun"!
                return FirearmResolution {
                    hash: Some(held_hash),
                    source: FirearmSource::UnknownHeldFirearm,
                    needs_draw: false,
                };
            }
        }
    }

    // Hands report empty (`0`, `WEAPON_UNARMED`, or `WEAPON_HANDS`):
    // If engine explicitly reports melee or thrown (without gun), respect that it's non-firearm.
    if (armed_melee || armed_thrown) && !armed_gun {
        return FirearmResolution {
            hash: None,
            source: FirearmSource::RejectedMeleeOrThrown,
            needs_draw: false,
        };
    }

    // Tier 3: Recently held firearm (handles transient unarmed during L1 / wheel / reload / draw).
    if let Some((last_hash, seen_ms)) = p.last_held_firearm {
        let valid_hash = !is_unarmed_hash(last_hash) && !is_known_melee_or_thrown_hash(last_hash);
        let within_grace = p.now_ms.saturating_sub(seen_ms) <= LAST_FIREARM_GRACE_MS;
        if valid_hash && (within_grace || p.last_held_still_in_inventory) {
            return FirearmResolution {
                hash: Some(last_hash),
                source: FirearmSource::RecentHeldFirearm,
                needs_draw: true,
            };
        }
    }

    // Tier 4: Holstered firearm carried in inventory.
    if let Some(inv_hash) = p.best_inventory_firearm {
        if !is_unarmed_hash(inv_hash) && !is_known_melee_or_thrown_hash(inv_hash) {
            return FirearmResolution {
                hash: Some(inv_hash),
                source: FirearmSource::HolsteredInventory,
                needs_draw: true,
            };
        }
    }

    FirearmResolution {
        hash: None,
        source: FirearmSource::NoFirearm,
        needs_draw: false,
    }
}

/// Computes `(muzzle_from, through_head, shot_dir)` for a point-blank gun execution headshot.
///
/// Places `muzzle_from` 0.30 m behind the hostage's head along the barrel axis (clear of both
/// the player's torso capsule and the hostage's skull surface) and overshoots `through_head`
/// 0.75 m past `SKEL_HEAD` so the swept bullet ray pierces cleanly through the head hitbox,
/// producing authentic blood splatter and headshot reaction instead of clipping short.
fn compute_gun_execute_ray(hand_pos: Vec3, head_pos: Vec3, player_fwd: Vec3) -> (Vec3, Vec3, Vec3) {
    let raw = head_pos - hand_pos;
    let raw_len = f32_sqrt_approx(raw.x * raw.x + raw.y * raw.y + raw.z * raw.z);
    let dir = if raw_len.is_finite() && raw_len > 0.04 {
        Vec3::new(raw.x / raw_len, raw.y / raw_len, raw.z / raw_len)
    } else {
        let flen = f32_sqrt_approx(
            player_fwd.x * player_fwd.x + player_fwd.y * player_fwd.y + player_fwd.z * player_fwd.z,
        );
        if flen.is_finite() && flen > 1e-4 {
            Vec3::new(player_fwd.x / flen, player_fwd.y / flen, player_fwd.z / flen)
        } else {
            Vec3::new(0.0, 1.0, 0.0)
        }
    };
    let muzzle_from = head_pos - dir * 0.30;
    let through_head = head_pos + dir * 0.75;
    (muzzle_from, through_head, dir)
}

/// Computes `(velocity_kick, head_impulse)` for a lethal headshot execution so the hostage's
/// head and upper body snap dramatically away from the gunshot instead of silently slumping.
fn compute_gun_execute_impulse(shot_dir: Vec3) -> (Vec3, Vec3) {
    let hlen = f32_sqrt_approx(shot_dir.x * shot_dir.x + shot_dir.y * shot_dir.y);
    let (nx, ny) = if hlen.is_finite() && hlen > 1e-4 {
        (shot_dir.x / hlen, shot_dir.y / hlen)
    } else {
        (0.0, 1.0)
    };
    let vel = Vec3::new(nx * 3.8, ny * 3.8, 0.9);
    let imp = Vec3::new(nx * 7.5, ny * 7.5, 1.6);
    (vel, imp)
}

/// Computes strictly non-lethal blunt damage for a Knockout / Pistol-Whip strike.
///
/// Always preserves at least [`KNOCKOUT_MIN_REMAINING_HP`] (15 HP) so the hostage stays alive /
/// unconscious rather than dying, even if they previously absorbed gunfire as a human shield.
/// Returns `None` if the hostage is already at or below the non-lethal floor.
fn compute_knockout_damage(current_hp: i32) -> Option<i32> {
    if current_hp <= KNOCKOUT_MIN_REMAINING_HP {
        return None;
    }
    let headroom = current_hp - KNOCKOUT_MIN_REMAINING_HP;
    let dmg = headroom.min(KNOCKOUT_MAX_DAMAGE);
    (dmg > 0).then_some(dmg)
}

/// Computes `(slump_velocity, head_torque_impulse)` for a non-lethal Knockout / Pistol-Whip.
///
/// Drops the hostage heavily forward-left right at the player's feet (distinct from Throw's
/// high-speed forward launch), applying a high upper-body impulse so their head snaps sideways
/// and their knees buckle cleanly.
fn compute_knockout_impulse(player_fwd: Vec3, player_right: Vec3) -> (Vec3, Vec3) {
    let fx = if player_fwd.x.is_finite() { player_fwd.x } else { 0.0 };
    let fy = if player_fwd.y.is_finite() { player_fwd.y } else { 1.0 };
    let rx = if player_right.x.is_finite() { player_right.x } else { 1.0 };
    let ry = if player_right.y.is_finite() { player_right.y } else { 0.0 };
    // Direction of the right-to-left strike across their head (slightly forward + left).
    let dx = fx * 0.55 - rx * 0.83;
    let dy = fy * 0.55 - ry * 0.83;
    let len = f32_sqrt_approx(dx * dx + dy * dy);
    let (nx, ny) = if len > 1e-4 { (dx / len, dy / len) } else { (-0.83, 0.55) };
    let vel = Vec3::new(nx * 2.4, ny * 2.4, -0.35);
    let imp = Vec3::new(nx * 6.5, ny * 6.5, -0.8);
    (vel, imp)
}

/// Computes a safe world-space launch origin for a thrown hostage cleanly outside the player's
/// collision capsule (`0.92 m` forward along the horizontal throw direction and `0.22 m` above
/// ground) so re-enabling collision never snags on the player or ground friction.
fn compute_throw_release_pos(player_pos: Vec3, throw_vel: Vec3, fallback_fwd: Vec3) -> Vec3 {
    let dx = if throw_vel.x.is_finite() { throw_vel.x } else { 0.0 };
    let dy = if throw_vel.y.is_finite() { throw_vel.y } else { 0.0 };
    let hlen = f32_sqrt_approx(dx * dx + dy * dy);
    let (nx, ny) = if hlen > 1e-3 {
        (dx / hlen, dy / hlen)
    } else {
        let fx = if fallback_fwd.x.is_finite() { fallback_fwd.x } else { 0.0 };
        let fy = if fallback_fwd.y.is_finite() { fallback_fwd.y } else { 1.0 };
        let flen = f32_sqrt_approx(fx * fx + fy * fy);
        if flen > 1e-3 { (fx / flen, fy / flen) } else { (0.0, 1.0) }
    };
    Vec3::new(
        player_pos.x + nx * THROW_RELEASE_FORWARD_M,
        player_pos.y + ny * THROW_RELEASE_FORWARD_M,
        player_pos.z + THROW_RELEASE_UP_M,
    )
}

/// Computes the upper-body impulse vector for a hostage throw so the ped pitches forward cleanly
/// into a NaturalMotion ragdoll tumble.
fn compute_throw_impulse(throw_vel: Vec3, power: ThrowPower) -> Vec3 {
    let (_, _, impulse_mag) = power.params();
    let dx = if throw_vel.x.is_finite() { throw_vel.x } else { 0.0 };
    let dy = if throw_vel.y.is_finite() { throw_vel.y } else { 1.0 };
    let hlen = f32_sqrt_approx(dx * dx + dy * dy);
    let (nx, ny) = if hlen > 1e-3 { (dx / hlen, dy / hlen) } else { (0.0, 1.0) };
    Vec3::new(nx * impulse_mag, ny * impulse_mag, impulse_mag * 0.32)
}

/// Post-detach velocity sustain check for the first ~80 ms of a hostage throw.
///
/// When `DETACH_ENTITY` and `CTask439NMWrapper` initialize the ped's ragdoll body on ticks 1..4,
/// RAGE can damp or zero the initial tick-0 velocity. If the hostage's velocity projection along
/// the horizontal throw direction dropped below `78%` of `target_vel` (or vertical lift dropped
/// below `45%`), returns the corrected launch velocity to re-apply; otherwise returns `None`.
fn compute_throw_sustain_velocity(cur_vel: Vec3, target_vel: Vec3) -> Option<Vec3> {
    if !target_vel.x.is_finite() || !target_vel.y.is_finite() || !target_vel.z.is_finite() {
        return None;
    }
    let target_h = f32_sqrt_approx(target_vel.x * target_vel.x + target_vel.y * target_vel.y);
    if target_h <= 1e-3 {
        return None;
    }
    let nx = target_vel.x / target_h;
    let ny = target_vel.y / target_h;
    let cx = if cur_vel.x.is_finite() { cur_vel.x } else { 0.0 };
    let cy = if cur_vel.y.is_finite() { cur_vel.y } else { 0.0 };
    let cz = if cur_vel.z.is_finite() { cur_vel.z } else { 0.0 };
    let cur_proj = cx * nx + cy * ny;
    if cur_proj < target_h * 0.78 || cz < target_vel.z * 0.45 {
        Some(Vec3::new(
            target_vel.x,
            target_vel.y,
            cz.max(target_vel.z * 0.75),
        ))
    } else {
        None
    }
}

/// Active hostage finisher / launch micro-sequence kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FinisherKind {
    /// Multi-tick ragdoll shove / throw launch (`Normal` / `Strong` / `Light` presets).
    Throw { power: ThrowPower },
    /// Non-lethal pistol-whip (`armed_strike = true`) or elbow strike (`armed_strike = false`).
    Knockout { armed_strike: bool },
    /// Lethal point-blank headshot fired with the player's equipped/holstered firearm.
    GunExecute { weapon_hash: u32, needs_draw: bool },
}

/// Hostage lifecycle state machine
/// (`Idle -> Holding -> Finishing / Thrown / KnockedOut / Executed / Released -> Idle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostagePhase {
    Idle,
    Holding {
        hostage_addr: usize,
        hostage_slot: u32,
        grabbed_ms: u64,
    },
    Finishing {
        hostage_addr: usize,
        hostage_slot: u32,
        kind: FinisherKind,
        started_ms: u64,
        impact_done: bool,
        impact_ms: u64,
        verified_lethal: bool,
        fire_retries: u8,
    },
    Thrown {
        ended_ms: u64,
    },
    KnockedOut {
        ended_ms: u64,
    },
    Executed {
        ended_ms: u64,
    },
    Released {
        ended_ms: u64,
    },
}

impl Default for HostagePhase {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HostageStateMachine {
    phase: HostagePhase,
}

impl HostageStateMachine {
    #[cfg(test)]
    fn phase(&self) -> HostagePhase {
        self.phase
    }

    fn is_holding(&self) -> bool {
        matches!(self.phase, HostagePhase::Holding { .. })
    }

    fn is_finishing(&self) -> bool {
        matches!(self.phase, HostagePhase::Finishing { .. })
    }

    fn held_target(&self) -> Option<(usize, u32, u64)> {
        match self.phase {
            HostagePhase::Holding {
                hostage_addr,
                hostage_slot,
                grabbed_ms,
            } => Some((hostage_addr, hostage_slot, grabbed_ms)),
            _ => None,
        }
    }

    fn status_label(&self) -> &'static str {
        match self.phase {
            HostagePhase::Holding { .. } => "Holding Hostage",
            HostagePhase::Finishing {
                kind: FinisherKind::Throw { .. },
                ..
            } => "Throwing Hostage...",
            HostagePhase::Finishing {
                kind: FinisherKind::Knockout { .. },
                ..
            } => "Knocking Out...",
            HostagePhase::Finishing {
                kind: FinisherKind::GunExecute { .. },
                ..
            } => "Executing (Gun)...",
            HostagePhase::Idle
            | HostagePhase::Thrown { .. }
            | HostagePhase::KnockedOut { .. }
            | HostagePhase::Executed { .. }
            | HostagePhase::Released { .. } => "Ready",
        }
    }

    /// Advances post-action cooldown phases back to `Idle`.
    fn tick(&mut self, now_ms: u64) -> HostagePhase {
        match self.phase {
            HostagePhase::Thrown { ended_ms }
            | HostagePhase::KnockedOut { ended_ms }
            | HostagePhase::Executed { ended_ms }
            | HostagePhase::Released { ended_ms } => {
                if now_ms.saturating_sub(ended_ms) >= POST_ACTION_COOLDOWN_MS {
                    self.phase = HostagePhase::Idle;
                }
            }
            HostagePhase::Idle
            | HostagePhase::Holding { .. }
            | HostagePhase::Finishing { .. } => {}
        }
        self.phase
    }

    /// Returns `true` if the state machine is ready to start a new grab at `now_ms`.
    fn can_grab(&mut self, now_ms: u64) -> bool {
        self.tick(now_ms);
        self.phase == HostagePhase::Idle
    }

    /// Attempts to transition `Idle -> Holding`. Returns `false` if already holding or on cooldown.
    fn grab(&mut self, hostage_addr: usize, hostage_slot: u32, now_ms: u64) -> bool {
        self.tick(now_ms);
        if self.phase != HostagePhase::Idle || hostage_addr == 0 {
            return false;
        }
        self.phase = HostagePhase::Holding {
            hostage_addr,
            hostage_slot,
            grabbed_ms: now_ms,
        };
        true
    }

    /// Transitions `Holding -> Finishing(Throw)` for multi-tick ragdoll launch + velocity sustain.
    fn start_throw(&mut self, power: ThrowPower, now_ms: u64) -> Option<(usize, u32)> {
        match self.phase {
            HostagePhase::Holding {
                hostage_addr,
                hostage_slot,
                ..
            } => {
                self.phase = HostagePhase::Finishing {
                    hostage_addr,
                    hostage_slot,
                    kind: FinisherKind::Throw { power },
                    started_ms: now_ms,
                    impact_done: false,
                    impact_ms: 0,
                    verified_lethal: false,
                    fire_retries: 0,
                };
                Some((hostage_addr, hostage_slot))
            }
            _ => None,
        }
    }

    /// Transitions `Holding -> Thrown` immediately (helper for simple transitions/tests).
    #[cfg(test)]
    fn throw(&mut self, now_ms: u64) -> Option<(usize, u32)> {
        match self.phase {
            HostagePhase::Holding {
                hostage_addr,
                hostage_slot,
                ..
            } => {
                self.phase = HostagePhase::Thrown { ended_ms: now_ms };
                Some((hostage_addr, hostage_slot))
            }
            _ => None,
        }
    }

    /// Transitions `Holding -> Finishing(Knockout)`. Works both armed (pistol-whip) and unarmed.
    fn start_knockout(&mut self, armed_strike: bool, now_ms: u64) -> Option<(usize, u32)> {
        match self.phase {
            HostagePhase::Holding {
                hostage_addr,
                hostage_slot,
                ..
            } => {
                self.phase = HostagePhase::Finishing {
                    hostage_addr,
                    hostage_slot,
                    kind: FinisherKind::Knockout { armed_strike },
                    started_ms: now_ms,
                    impact_done: false,
                    impact_ms: 0,
                    verified_lethal: false,
                    fire_retries: 0,
                };
                Some((hostage_addr, hostage_slot))
            }
            _ => None,
        }
    }

    /// Transitions `Holding -> Finishing(GunExecute)` ONLY when `firearm_hash` is `Some(hash)`.
    /// When `firearm_hash` is `None` (unarmed / melee), leaves `Holding` untouched and returns `None`.
    fn start_gun_execute(
        &mut self,
        firearm_hash: Option<u32>,
        needs_draw: bool,
        now_ms: u64,
    ) -> Option<(usize, u32, u32)> {
        let weapon_hash = firearm_hash?;
        match self.phase {
            HostagePhase::Holding {
                hostage_addr,
                hostage_slot,
                ..
            } => {
                self.phase = HostagePhase::Finishing {
                    hostage_addr,
                    hostage_slot,
                    kind: FinisherKind::GunExecute {
                        weapon_hash,
                        needs_draw,
                    },
                    started_ms: now_ms,
                    impact_done: false,
                    impact_ms: 0,
                    verified_lethal: false,
                    fire_retries: 0,
                };
                Some((hostage_addr, hostage_slot, weapon_hash))
            }
            _ => None,
        }
    }

    /// Completes an active `Finishing` sequence into `Thrown`, `KnockedOut`, or `Executed`.
    fn complete_finisher(&mut self, now_ms: u64) -> Option<(usize, u32, FinisherKind)> {
        match self.phase {
            HostagePhase::Finishing {
                hostage_addr,
                hostage_slot,
                kind,
                ..
            } => {
                self.phase = match kind {
                    FinisherKind::Throw { .. } => HostagePhase::Thrown { ended_ms: now_ms },
                    FinisherKind::Knockout { .. } => HostagePhase::KnockedOut { ended_ms: now_ms },
                    FinisherKind::GunExecute { .. } => HostagePhase::Executed { ended_ms: now_ms },
                };
                Some((hostage_addr, hostage_slot, kind))
            }
            _ => None,
        }
    }

    /// Transitions `Holding` or `Finishing` -> `Released`. Returns `(addr, slot)` if active.
    fn release(&mut self, now_ms: u64) -> Option<(usize, u32)> {
        match self.phase {
            HostagePhase::Holding {
                hostage_addr,
                hostage_slot,
                ..
            }
            | HostagePhase::Finishing {
                hostage_addr,
                hostage_slot,
                ..
            } => {
                self.phase = HostagePhase::Released { ended_ms: now_ms };
                Some((hostage_addr, hostage_slot))
            }
            _ => None,
        }
    }

    /// Immediately resets to `Idle` (used on `on_unload`).
    fn force_reset(&mut self) {
        self.phase = HostagePhase::Idle;
    }
}

// ---------------------------------------------------------------------------
// VIper Launcher Key Bindings TOML seeding (`mods/viper_hostage_shield.toml`)
// ---------------------------------------------------------------------------

/// Seeds missing `[keys]` entries (`grab_hostage = "2"`, `throw_hostage = "3"`,
/// `execute_hostage = "4"`, `knockout_hostage = "5"`) into `mods/viper_hostage_shield.toml`.
/// Never overwrites existing user bindings or `[mod]` settings.
fn seed_missing_keybindings_toml(existing: &str) -> Option<String> {
    let (mut cfg, _) = Config::parse(existing);
    let mut changed = false;
    if cfg.get("keys.grab_hostage").is_none() {
        cfg.set("keys.grab_hostage", DEFAULT_KEY_GRAB);
        changed = true;
    }
    if cfg.get("keys.throw_hostage").is_none() {
        cfg.set("keys.throw_hostage", DEFAULT_KEY_THROW);
        changed = true;
    }
    if cfg.get("keys.execute_hostage").is_none() {
        cfg.set("keys.execute_hostage", DEFAULT_KEY_EXECUTE);
        changed = true;
    }
    if cfg.get("keys.knockout_hostage").is_none() {
        cfg.set("keys.knockout_hostage", DEFAULT_KEY_KNOCKOUT);
        changed = true;
    }
    changed.then(|| cfg.to_toml())
}

#[cfg(not(test))]
fn parent_wide_dir(dir: &[u16]) -> Option<Vec<u16>> {
    let mut len = dir.len();
    while len > 0 && (dir[len - 1] == b'\\' as u16 || dir[len - 1] == b'/' as u16) {
        len -= 1;
    }
    if len == 0 {
        return None;
    }
    let cut = dir[..len]
        .iter()
        .rposition(|&c| c == b'\\' as u16 || c == b'/' as u16)?;
    Some(dir[..=cut].to_vec())
}

#[cfg(not(test))]
fn seed_keybindings_in_dir(base_dir: &[u16]) {
    if base_dir.is_empty() {
        return;
    }
    let mods_dir = sys::WidePath::join(&[base_dir], "mods");
    if sys::file_attributes(&mods_dir).is_none() {
        return;
    }
    let toml_path = sys::WidePath::join(&[base_dir], "mods\\viper_hostage_shield.toml");
    let existing = sys::read_file(&toml_path, 64 * 1024)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default();
    if let Some(updated) = seed_missing_keybindings_toml(&existing) {
        let _ = sys::write_file_atomic(&toml_path, updated.as_bytes());
    }
}

#[cfg(not(test))]
fn ensure_launcher_keybindings_seeded() {
    let dir = sys::exe_dir();
    if dir.is_empty() {
        return;
    }
    seed_keybindings_in_dir(&dir);
    if let Some(parent) = parent_wide_dir(&dir) {
        let parent_dll = sys::WidePath::join(&[&parent], "mods\\viper_hostage_shield.dll");
        if sys::file_attributes(&parent_dll).is_some() {
            seed_keybindings_in_dir(&parent);
        }
    }
}

// ---------------------------------------------------------------------------
// Verified GTA VI 1.0.2.1 native wrappers
// ---------------------------------------------------------------------------

/// Verified GTA VI 1.0.2.1 `CControl` disabled-bypass query (`CTRL_VAL` flag `0x08` reads the raw
/// control action value even while `DISABLE_CONTROL_ACTION` is active, so suppressing `ENTER` /
/// `RELOAD` / `JUMP` while `L1/LB` is held never blinds our own `L1/LB + Face` chord detector).
#[cfg(not(test))]
#[derive(Clone, Copy)]
struct DisabledControlSites {
    get: usize,
    lookup: usize,
    resolve: usize,
    state: usize,
    val: usize,
}

#[cfg(not(test))]
const CTRL_GET_RVA: u32 = 0x00B1_B030;
#[cfg(not(test))]
const CTRL_GET_SIG: [u8; 12] = [
    0x83, 0xF9, 0x01, 0x74, 0x0B, 0x85, 0xC9, 0x75, 0x0E, 0xB1, 0x01, 0xE9,
];
#[cfg(not(test))]
const CTRL_LOOKUP_RVA: u32 = 0x00B1_B050;
#[cfg(not(test))]
const CTRL_LOOKUP_SIG: [u8; 12] = [
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xD6,
];
#[cfg(not(test))]
const CTRL_RESOLVE_RVA: u32 = 0x0501_BDA0;
#[cfg(not(test))]
const CTRL_RESOLVE_SIG: [u8; 12] = [
    0x56, 0x48, 0x83, 0xEC, 0x20, 0x44, 0x89, 0xC8, 0x44, 0x0F, 0xB6, 0x4C,
];
#[cfg(not(test))]
const CTRL_STATE_RVA: u32 = 0x0501_BC50;
#[cfg(not(test))]
const CTRL_STATE_SIG: [u8; 12] = [
    0x48, 0x85, 0xC9, 0x74, 0x0D, 0xF6, 0x81, 0x58, 0x01, 0x00, 0x00, 0x02,
];
#[cfg(not(test))]
const CTRL_VAL_RVA: u32 = 0x04DB_8640;
#[cfg(not(test))]
const CTRL_VAL_SIG: [u8; 12] = [
    0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCF, 0x44, 0x89, 0xC6,
];

#[cfg(not(test))]
fn verify_site(rva: u32, sig: &[u8]) -> Option<usize> {
    let at = game_addr(rva);
    let r = sys::query(at)?;
    if !r.readable() || at.checked_add(sig.len())? > r.base.checked_add(r.size)? {
        return None;
    }
    // SAFETY: committed, readable, and within queried region bounds.
    let code = unsafe { core::slice::from_raw_parts(at as *const u8, sig.len()) };
    (code == sig).then_some(at)
}

#[cfg(not(test))]
fn rd_usize_checked(addr: usize) -> Option<usize> {
    if addr < 0x10000 {
        return None;
    }
    let r = sys::query(addr)?;
    if !r.readable() || addr.checked_add(8)? > r.base.checked_add(r.size)? {
        return None;
    }
    // SAFETY: committed, readable, and within queried region bounds.
    Some(unsafe { (addr as *const usize).read() })
}

#[cfg(not(test))]
fn rd_u8_checked(addr: usize) -> Option<u8> {
    if addr < 0x10000 {
        return None;
    }
    let r = sys::query(addr)?;
    if !r.readable() || addr.checked_add(1)? > r.base.checked_add(r.size)? {
        return None;
    }
    // SAFETY: committed, readable, and within queried region bounds.
    Some(unsafe { (addr as *const u8).read() })
}

#[cfg(not(test))]
fn verify_disabled_control_sites() -> Option<DisabledControlSites> {
    Some(DisabledControlSites {
        get: verify_site(CTRL_GET_RVA, &CTRL_GET_SIG)?,
        lookup: verify_site(CTRL_LOOKUP_RVA, &CTRL_LOOKUP_SIG)?,
        resolve: verify_site(CTRL_RESOLVE_RVA, &CTRL_RESOLVE_SIG)?,
        state: verify_site(CTRL_STATE_RVA, &CTRL_STATE_SIG)?,
        val: verify_site(CTRL_VAL_RVA, &CTRL_VAL_SIG)?,
    })
}

#[cfg(not(test))]
fn read_disabled_control_value_impl(sites: DisabledControlSites, ctrl_hash: u32) -> f32 {
    // SAFETY: all 5 function prologues verified once via `verify_site`; pointers on `CControl`
    // are bounds-checked via `rd_*_checked` before invoking on the game thread.
    unsafe {
        let get_ctrl: extern "C" fn(i32) -> usize = core::mem::transmute(sites.get);
        let c = get_ctrl(0);
        if c < 0x10000 {
            return 0.0;
        }
        let Some(arr_ptr) = rd_usize_checked(c.wrapping_add(0x308)) else {
            return 0.0;
        };
        let Some(arr_flag) = rd_u8_checked(c.wrapping_add(0x2A45)) else {
            return 0.0;
        };
        if arr_ptr < 0x10000 {
            return 0.0;
        }
        let lookup: extern "C" fn(usize, *mut [u8; 4], u32) = core::mem::transmute(sites.lookup);
        let mut slot = [0u8; 4];
        lookup(c.wrapping_add(0x2C0), &mut slot, ctrl_hash);
        let idx = u16::from_le_bytes([slot[0], slot[1]]) as u32;
        let flag = slot[2];

        let resolve: extern "C" fn(usize, u8, *mut usize, u32, u8) =
            core::mem::transmute(sites.resolve);
        let mut action = 0usize;
        resolve(arr_ptr, arr_flag, &mut action, idx, flag);

        let get_state: extern "C" fn(usize) -> usize = core::mem::transmute(sites.state);
        let state = get_state(action);
        if state < 0x10000 {
            return 0.0;
        }
        let get_val: extern "C" fn(usize, u32, u32) -> f32 = core::mem::transmute(sites.val);
        let v = get_val(state, 0, 0x08);
        if v.is_finite() {
            v.abs().clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// Verified GTA VI 1.0.2.1 static `PAD_DEVICES` layout (`PadDevice::Update` at `0x007A_4150`
/// writes hardware buttons at `+0x4A8` before `CControl` action disables or weapon-wheel context
/// switches run, so `L1/LB + Face Buttons` works across every controller runtime).
#[cfg(not(test))]
const PAD_DEVICES_RVA: u32 = 0x09AB_1CE0;
#[cfg(not(test))]
const PAD_DEVICE_COUNT: usize = 4;
#[cfg(not(test))]
const PAD_DEVICE_STRIDE: usize = 0x4B0;
#[cfg(not(test))]
const PAD_DEVICE_VTABLE_RVA: u32 = 0x065F_1CC0;
#[cfg(not(test))]
const PAD_DEVICE_CONNECTED: usize = 0x28;
#[cfg(not(test))]
const PAD_DEVICE_BUTTONS: usize = 0x4A8;

/// Reads live physical pad buttons directly from GTA VI's `PAD_DEVICES` array (vtable-verified
/// and region-checked). Returns `(input, any_connected)`. Works on DualSense/Xbox across every
/// runtime even while `CControl` actions are suppressed or the weapon wheel is active.
#[cfg(not(test))]
fn read_game_pad_devices_input() -> (ControllerInput, bool) {
    let vtable = game_addr(PAD_DEVICE_VTABLE_RVA);
    let base = game_addr(PAD_DEVICES_RVA);
    let mut bits = 0u32;
    let mut connected = false;
    for i in 0..PAD_DEVICE_COUNT {
        let Some(dev) = base.checked_add(i * PAD_DEVICE_STRIDE) else {
            break;
        };
        let Some(r) = sys::query(dev) else {
            continue;
        };
        let Some(end) = dev.checked_add(PAD_DEVICE_STRIDE) else {
            continue;
        };
        let Some(r_end) = r.base.checked_add(r.size) else {
            continue;
        };
        if !r.readable() || end > r_end {
            continue;
        }
        // SAFETY: `dev..dev+0x4B0` is verified committed & readable; vtable check validates the
        // `PadDevice` instance before reading connected and button-mask fields.
        unsafe {
            if core::ptr::read_volatile(dev as *const usize) != vtable {
                continue;
            }
            if core::ptr::read_volatile((dev + PAD_DEVICE_CONNECTED) as *const u8) != 1 {
                continue;
            }
            connected = true;
            bits |= core::ptr::read_volatile((dev + PAD_DEVICE_BUTTONS) as *const u32);
        }
    }
    (ControllerInput::from_pad_device_bits(bits), connected)
}

#[cfg(test)]
fn read_game_pad_devices_input() -> (ControllerInput, bool) {
    (ControllerInput::default(), false)
}

struct Natives {
    resolved: bool,
    shoot_ignore: Option<usize>,
    shoot_basic: Option<usize>,
    attach: Option<usize>,
    detach: Option<usize>,
    collision: Option<usize>,
    block_events: Option<usize>,
    clear_events: Option<usize>,
    #[cfg(not(test))]
    ctrl_sites: Option<DisabledControlSites>,
}

impl Natives {
    const fn new() -> Self {
        Self {
            resolved: false,
            shoot_ignore: None,
            shoot_basic: None,
            attach: None,
            detach: None,
            collision: None,
            block_events: None,
            clear_events: None,
            #[cfg(not(test))]
            ctrl_sites: None,
        }
    }

    fn ensure(&mut self) {
        if self.resolved {
            return;
        }
        self.resolved = true;
        // SAFETY: runs inside VIper's game hook on a verified patched image.
        let idx = unsafe { raw::index_running_game() };
        let find = |h: u64| {
            idx.binary_search_by_key(&h, |e| e.0)
                .ok()
                .map(|i| game_addr(idx[i].1))
        };
        self.shoot_ignore = find(HASH_SHOOT_IGNORE_ENTITY);
        self.shoot_basic = find(HASH_SHOOT_BASIC);
        self.attach = find(HASH_ATTACH_ENTITY_TO_ENTITY);
        self.detach = find(HASH_DETACH_ENTITY);
        self.collision = find(HASH_SET_ENTITY_COLLISION);
        self.block_events = find(HASH_SET_BLOCKING_OF_NON_TEMPORARY_EVENTS);
        self.clear_events = find(HASH_CLEAR_PED_EVENTS);
        #[cfg(not(test))]
        {
            self.ctrl_sites = verify_disabled_control_sites();
        }
        #[cfg(not(test))]
        let dis_ctrl = self.ctrl_sites.is_some();
        #[cfg(test)]
        let dis_ctrl = false;
        viper::log!(
            "hostage-shield v{MOD_VERSION}: resolved shoot_ignore={} shoot_basic={} attach={} detach={} collision={} block_events={} clear_events={} dis_ctrl={dis_ctrl}",
            self.shoot_ignore.is_some(),
            self.shoot_basic.is_some(),
            self.attach.is_some(),
            self.detach.is_some(),
            self.collision.is_some(),
            self.block_events.is_some(),
            self.clear_events.is_some()
        );
    }

    fn read_disabled_control_value(&mut self, ctrl: Control) -> f32 {
        #[cfg(not(test))]
        {
            self.ensure();
            let Some(sites) = self.ctrl_sites else {
                return 0.0;
            };
            read_disabled_control_value_impl(sites, ctrl.hash())
        }
        #[cfg(test)]
        {
            let _ = ctrl;
            0.0
        }
    }

    /// `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS(ped, toggle)`: prevents ambient shocking/agitation/
    /// flee/combat events from preempting the hostage's hold task in tree slot 2.
    fn set_blocking_of_non_temporary_events(&mut self, ped: Handle, block: bool) {
        self.ensure();
        if let Some(f) = self.block_events {
            let mut a = Args::new();
            a.handle(ped).bool(block);
            // SAFETY: verified GTA VI 1.0.2.1 handler (`0x03C1_5A50`, hash `0xCA1D_D972_6ADF_E8A4`).
            unsafe { raw::invoke(f, &a, 0) };
        }
    }

    /// `CLEAR_PED_EVENTS(ped)`: drops any queued pending reactions on the grabbed ped.
    fn clear_ped_events(&mut self, ped: Handle) {
        self.ensure();
        if let Some(f) = self.clear_events {
            let mut a = Args::new();
            a.handle(ped);
            // SAFETY: verified GTA VI 1.0.2.1 handler (`0x04BC_7B60`, hash `0x38CE_207F_D268_9242`).
            unsafe { raw::invoke(f, &a, 0) };
        }
    }

    /// `ATTACH_ENTITY_TO_ENTITY` (verified 14-slot layout): `child` rides `parent`'s bone at a fixed
    /// offset; the game moves it with the parent every frame, so nothing fights over its position.
    fn attach(&mut self, child: Handle, parent: Handle, bone_idx: i32, pos: Vec3, rot_rad: Vec3) -> bool {
        self.ensure();
        let Some(f) = self.attach else { return false };
        let mut a = Args::new();
        a.handle(child)
            .handle(parent)
            .i32(bone_idx)
            .vec3(pos)
            .vec3(rot_rad) // radians (measured live 2026-12-10)
            .bool(false) // useSoftPinning
            .bool(false) // collision
            .bool(true) // isPed
            .bool(true) // fixedRot
            .i32(2); // rotationOrder
        // SAFETY: handler resolved by hash from the running game; 14-slot layout verified.
        unsafe { raw::invoke(f, &a, 0) };
        true
    }

    /// `DETACH_ENTITY(entity, dynamic, collision)`.
    fn detach(&mut self, ent: Handle) {
        self.ensure();
        if let Some(f) = self.detach {
            let mut a = Args::new();
            a.handle(ent).bool(true).bool(true);
            // SAFETY: handler resolved by hash from the running game.
            unsafe { raw::invoke(f, &a, 0) };
        }
    }

    /// `SET_ENTITY_COLLISION(entity, on, keepPhysics)`.
    fn set_collision(&mut self, ent: Handle, on: bool) {
        self.ensure();
        if let Some(f) = self.collision {
            let mut a = Args::new();
            a.handle(ent).bool(on).bool(true).bool(false);
            // SAFETY: handler resolved by hash from the running game.
            unsafe { raw::invoke(f, &a, 0) };
        }
    }

    fn shoot_bullet_ex(
        &mut self,
        from: Vec3,
        to: Vec3,
        damage: i32,
        weapon_hash: u32,
        owner: Handle,
        audible: bool,
    ) -> bool {
        self.ensure();
        if let Some(handler) = self.shoot_ignore {
            let mut a = Args::new();
            // MISC::SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY (16 slots, 0 ret)
            a.vec3(from)
                .vec3(to)
                .i32(damage)
                .bool(true)
                .u32(weapon_hash)
                .handle(owner)
                .bool(audible)
                .f32(-1.0)
                .bool(false)
                .handle(owner)
                .handle(Handle::NONE);
            // SAFETY: handler resolved by hash; 16-slot layout matches verified GTA VI 1.0.2.1 natives.
            unsafe { raw::invoke(handler, &a, 0) };
            return true;
        }
        if let Some(handler) = self.shoot_basic {
            let mut a = Args::new();
            // MISC::SHOOT_SINGLE_BULLET_BETWEEN_COORDS (12 slots, 0 ret)
            a.vec3(from)
                .vec3(to)
                .i32(damage)
                .bool(true)
                .u32(weapon_hash)
                .handle(owner)
                .bool(audible)
                .f32(-1.0)
                .bool(false);
            // SAFETY: handler resolved by hash; 12-slot layout matches verified GTA VI 1.0.2.1 natives.
            unsafe { raw::invoke(handler, &a, 0) };
            return true;
        }
        false
    }
}

/// Reads the raw weapon hash from GTA VI's `GET_CURRENT_PED_WEAPON(handle, &out, 0, false)`
/// directly WITHOUT gating on `IS_PED_ARMED` (so transiently lowered / mid-draw / unknown-group
/// firearms still report their real hash).
fn read_raw_current_weapon_hash(ped: &Ped<'_>) -> u32 {
    let Ok(h) = ped.handle() else {
        return 0;
    };
    let mut out = 0u32;
    let mut a = Args::new();
    a.handle(h).ptr(&mut out).i32(0).bool(false);
    // SAFETY: verified GTA VI 1.0.2.1 `GET_CURRENT_PED_WEAPON` `(Handle, u32*, i32, bool) -> bool`.
    let ok = unsafe { raw::call(&viper_rt::layout::game::GET_CURRENT_PED_WEAPON, &a, 1) }.bool();
    if ok { out } else { 0 }
}

/// Reads GTA VI's `IS_PED_ARMED` flags (`1 = melee`, `2 = guns`, `4 = thrown`) as a 3-bit mask.
fn read_ped_armed_bits(ped: &Ped<'_>) -> u32 {
    let Ok(h) = ped.handle() else {
        return 0;
    };
    let mut bits = 0u32;
    for flag in [IS_PED_ARMED_MELEE, IS_PED_ARMED_GUNS, IS_PED_ARMED_THROWN] {
        let mut a = Args::new();
        a.handle(h).u32(flag);
        // SAFETY: verified GTA VI 1.0.2.1 `IS_PED_ARMED` `(Handle, u32) -> bool`.
        if unsafe { raw::call(&viper_rt::layout::game::IS_PED_ARMED, &a, 1) }.bool() {
            bits |= flag;
        }
    }
    bits
}

/// Prologue-verified direct read of the ped's right-hand weapon hash from `CPedWeaponManager`'s
/// equip slots (`EQUIP_SLOTS_GET_WEAPON_HASH(wm + WEAPON_MGR_EQUIP_SLOTS, 0)`), bypassing script
/// `IS_PED_ARMED` filtering.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn read_equip_slot0_weapon_hash(ped: &Ped<'_>) -> u32 {
    use core::sync::atomic::{AtomicU8, Ordering};
    use viper_rt::engine;
    use viper_rt::layout::game as gl;

    static SITES_OK: AtomicU8 = AtomicU8::new(0); // 0 = unchecked, 1 = ok, 2 = mismatch
    let ok = match SITES_OK.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => {
            let v = verify_site(
                gl::PED_WEAPON_MGR_COMPONENT.rva,
                gl::PED_WEAPON_MGR_COMPONENT.bytes,
            )
            .is_some()
                && verify_site(
                    gl::EQUIP_SLOTS_GET_WEAPON_HASH.rva,
                    gl::EQUIP_SLOTS_GET_WEAPON_HASH.bytes,
                )
                .is_some();
            SITES_OK.store(if v { 1 } else { 2 }, Ordering::Relaxed);
            v
        }
    };
    if !ok {
        return 0;
    }
    let ptr = ped.entity().address();
    if ptr < 0x1_0000 || ptr >= 0x0000_7FFF_FFFF_0000 || (ptr & 3) != 0 {
        return 0;
    }
    // SAFETY: both function prologues verified once via `verify_site`; `ptr` is a live `CPed`.
    unsafe {
        let wm_fn: extern "C" fn(u32) -> usize =
            core::mem::transmute(game_addr(gl::PED_WEAPON_MGR_COMPONENT.rva));
        let wm = wm_fn(engine::entity_id(ptr));
        if wm < 0x1_0000 || wm >= 0x0000_7FFF_FFFF_0000 {
            return 0;
        }
        let get_hash: extern "C" fn(usize, u32) -> u32 =
            core::mem::transmute(game_addr(gl::EQUIP_SLOTS_GET_WEAPON_HASH.rva));
        get_hash(wm + gl::WEAPON_MGR_EQUIP_SLOTS, 0)
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
fn read_equip_slot0_weapon_hash(_ped: &Ped<'_>) -> u32 {
    0
}

/// Session-cached lightweight view of GTA VI's weapon catalog (zero per-tick allocations).
#[derive(Default)]
struct WeaponCatalogCache {
    loaded: bool,
    entries: Vec<(u32, WeaponCategory)>,
    /// Firearm hashes sorted by sidearm-first draw priority `(priority, hash)`.
    firearms_by_priority: Vec<(u8, u32)>,
}

impl WeaponCatalogCache {
    fn ensure_loaded(&mut self, g: &Game<'_>) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        for wm in g.weapons() {
            let h = wm.weapon.hash();
            let cat = classify_weapon_group(&wm.group);
            self.entries.push((h, cat));
            if let WeaponCategory::Firearm { priority } = cat {
                if !is_unarmed_hash(h) && !is_known_melee_or_thrown_hash(h) {
                    self.firearms_by_priority.push((priority, h));
                }
            }
        }
        self.firearms_by_priority.sort_by_key(|&(prio, h)| (prio, h));
    }

    fn category_of(&self, hash: u32) -> WeaponCategory {
        if is_unarmed_hash(hash) {
            return WeaponCategory::Unarmed;
        }
        self.entries
            .iter()
            .find(|&&(h, _)| h == hash)
            .map_or(WeaponCategory::Unknown, |&(_, c)| c)
    }

    fn best_inventory_firearm(&self, me: &Ped<'_>) -> Option<u32> {
        for &(_, h) in &self.firearms_by_priority {
            if me.has_weapon(Weapon::from_hash(h)).unwrap_or(false) {
                return Some(h);
            }
        }
        None
    }
}

/// Probes the player's live weapon, equip slot, recent held firearm, and (optionally fresh)
/// inventory firearms, updating `st.last_held_firearm` whenever a live firearm is observed.
fn probe_and_resolve_player_firearm(
    g: &Game<'_>,
    me: &Ped<'_>,
    st: &mut ModState,
    now: u64,
    force_inventory_scan: bool,
) -> (FirearmResolution, FirearmProbe) {
    st.weapon_cache.ensure_loaded(g);
    let raw_weapon_hash = read_raw_current_weapon_hash(me);
    let equip_slot0_hash = read_equip_slot0_weapon_hash(me);
    let armed_bits = read_ped_armed_bits(me);
    let held_hash = live_held_weapon_hash(raw_weapon_hash, equip_slot0_hash);
    let held_category = if held_hash != 0 {
        st.weapon_cache.category_of(held_hash)
    } else {
        WeaponCategory::Unarmed
    };

    // Check live held firearm first so we avoid touching inventory at 60 Hz when armed in hand.
    let live_only_probe = FirearmProbe {
        raw_weapon_hash,
        equip_slot0_hash,
        armed_bits,
        held_category,
        last_held_firearm: None,
        last_held_still_in_inventory: false,
        best_inventory_firearm: None,
        now_ms: now,
    };
    let live_res = resolve_firearm(live_only_probe);
    if let Some(h) = live_res.hash {
        st.last_held_firearm = Some((h, now));
        return (live_res, live_only_probe);
    }
    if live_res.source == FirearmSource::RejectedMeleeOrThrown {
        return (live_res, live_only_probe);
    }

    // Hands are empty (`HANDS`/`UNARMED`/`0`): check whether last-held firearm is still carried
    // and (at most every 1s, or immediately on Execute press) check holstered inventory firearms.
    let last_held_still_in_inventory = st
        .last_held_firearm
        .is_some_and(|(h, _)| me.has_weapon(Weapon::from_hash(h)).unwrap_or(false));
    let best_inventory_firearm = if force_inventory_scan
        || st
            .cached_inventory_firearm
            .is_none_or(|(_, ts)| now.saturating_sub(ts) >= INVENTORY_FIREARM_REFRESH_MS)
    {
        let found = st.weapon_cache.best_inventory_firearm(me);
        st.cached_inventory_firearm = Some((found, now));
        found
    } else {
        st.cached_inventory_firearm.and_then(|(found, _)| found)
    };

    let full_probe = FirearmProbe {
        raw_weapon_hash,
        equip_slot0_hash,
        armed_bits,
        held_category,
        last_held_firearm: st.last_held_firearm,
        last_held_still_in_inventory,
        best_inventory_firearm,
        now_ms: now,
    };
    (resolve_firearm(full_probe), full_probe)
}

/// Applies `amount` damage to `target` attributed to `source` and `weapon_hash` via GTA VI's
/// verified `APPLY_DAMAGE_TO_PED` command (triggers full hit reactions, pain, blood, and proper
/// crime / wanted attribution).
fn apply_attributed_damage(target: &Ped<'_>, amount: i32, source: &Ped<'_>, weapon_hash: u32) {
    if amount <= 0 {
        return;
    }
    let (Ok(th), Ok(sh)) = (target.handle(), source.handle()) else {
        return;
    };
    let mut a = Args::new();
    a.handle(th)
        .i32(amount)
        .i32(-1)
        .handle(sh)
        .bool(false)
        .u32(weapon_hash);
    // SAFETY: verified GTA VI 1.0.2.1 `APPLY_DAMAGE_TO_PED`
    // `(Handle ped, i32 damage, i32 bone, Handle source, bool, u32 weapon)`.
    unsafe { raw::call(&viper_rt::layout::game::APPLY_DAMAGE_TO_PED, &a, 0) };
}

/// Verified GTA VI 1.0.2.1 direct NaturalMotion ragdoll activation (`CTask439NMWrapper` into
/// primary task tree slot 0, which spawns `TASK_RAGDOLL (319)` immediately so RAGE locomotion
/// does NOT cancel throw or knockout velocity!). Every function prologue is checked once before
/// calling so any mismatched binary safely returns `false`.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod nm_ragdoll {
    use core::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};
    use viper::Ped;
    use viper_rt::engine;
    use viper_rt::layout::game::{self as gl, task_tree as tt};
    use viper_rt::link::game_addr;
    use viper_rt::math::Vec3;

    const TASK439_CTOR_RVA: u32 = 0x0193_4B20;
    const TASK439_CTOR_SIG: [u8; 12] = [
        0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x44, 0x89, 0xC7,
    ];
    const PED_START_RAGDOLL_TIMER_RVA: u32 = 0x058F_FF20;
    const PED_START_RAGDOLL_TIMER_SIG: [u8; 12] = [
        0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x44, 0x89, 0xCB, 0x44, 0x89,
    ];
    const PED_PREPARE_RAGDOLL_RVA: u32 = 0x0462_0600;
    const PED_PREPARE_RAGDOLL_SIG: [u8; 12] = [
        0x48, 0x83, 0xEC, 0x28, 0xE8, 0x27, 0x00, 0x00, 0x00, 0x48, 0x85, 0xC0,
    ];
    const PHYS_SET_ANGVEL_RVA: u32 = 0x016F_F9F0;
    const PHYS_SET_ANGVEL_SIG: [u8; 16] = [
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x48, 0x48, 0x8B, 0x41, 0x08, 0x48, 0x89, 0xCE, 0x48, 0x89,
        0xD7,
    ];

    static RAGDOLL_OK: AtomicU8 = AtomicU8::new(0); // 0 = unchecked, 1 = ok, 2 = mismatch
    static ANGVEL_OK: AtomicU8 = AtomicU8::new(0);

    fn sites_ok() -> bool {
        match RAGDOLL_OK.load(Ordering::Relaxed) {
            1 => return true,
            2 => return false,
            _ => {}
        }
        let ok = super::verify_site(TASK439_CTOR_RVA, &TASK439_CTOR_SIG).is_some()
            && super::verify_site(PED_START_RAGDOLL_TIMER_RVA, &PED_START_RAGDOLL_TIMER_SIG)
                .is_some()
            && super::verify_site(PED_PREPARE_RAGDOLL_RVA, &PED_PREPARE_RAGDOLL_SIG).is_some()
            && super::verify_site(gl::PED_INTELLIGENCE.rva, gl::PED_INTELLIGENCE.bytes).is_some()
            && super::verify_site(gl::TASK_POOL_HOOK.rva, gl::TASK_POOL_HOOK.bytes).is_some()
            && super::verify_site(gl::TASK_TREE_SET_TASK.rva, gl::TASK_TREE_SET_TASK.bytes)
                .is_some()
            && super::verify_site(
                gl::PED_TASK_TREE_SET_TASK.rva,
                gl::PED_TASK_TREE_SET_TASK.bytes,
            )
            .is_some();
        RAGDOLL_OK.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
        viper::log!("hostage-shield: nm_ragdoll task439 sites_ok={ok}");
        ok
    }

    fn angvel_ok() -> bool {
        match ANGVEL_OK.load(Ordering::Relaxed) {
            1 => return true,
            2 => return false,
            _ => {}
        }
        let ok = super::verify_site(PHYS_SET_ANGVEL_RVA, &PHYS_SET_ANGVEL_SIG).is_some()
            && super::verify_site(gl::PHYSICS_COMPONENT.rva, gl::PHYSICS_COMPONENT.bytes).is_some();
        ANGVEL_OK.store(if ok { 1 } else { 2 }, Ordering::Relaxed);
        ok
    }

    fn plausible(p: usize) -> bool {
        p >= 0x1_0000 && p < 0x0000_7FFF_FFFF_0000 && (p & 3) == 0
    }

    /// Installs `CTask439NMWrapper` into `ped`'s primary task tree slot 0 after arming its NM
    /// ragdoll timer for `duration_ms`, immediately entering true NaturalMotion ragdoll!
    pub fn trigger_ragdoll(ped: &Ped<'_>, duration_ms: i32) -> bool {
        let ptr = ped.entity().address();
        if !plausible(ptr) || !sites_ok() {
            return false;
        }
        // SAFETY: all 7 prologues verified once via `sites_ok()`; `ptr` is a live `CPed` on the
        // game thread; task-pool pop and primary-tree slot 0 install match GTA VI 1.0.2.1's own
        // `Ped_TriggerRagdoll439` / `Task_EnterRagdoll439Subtask`.
        unsafe {
            let ecs_id = engine::entity_id(ptr);
            let intel_of: extern "C" fn(u32) -> usize =
                core::mem::transmute(game_addr(gl::PED_INTELLIGENCE.rva));
            let intel = intel_of(ecs_id);
            if !plausible(intel) {
                return false;
            }
            let Some(tree) = super::rd_usize_checked(intel + tt::INTEL_TREE) else {
                return false;
            };
            if !plausible(tree) {
                return false;
            }
            let Some(tvt) = super::rd_usize_checked(tree) else {
                return false;
            };
            if !plausible(tvt) {
                return false;
            }
            let Some(set_task) = super::rd_usize_checked(tvt + tt::VT_SET_TASK) else {
                return false;
            };
            if set_task != game_addr(gl::TASK_TREE_SET_TASK.rva)
                && set_task != game_addr(gl::PED_TASK_TREE_SET_TASK.rva)
            {
                return false;
            }
            let kick_obj = intel + tt::INTEL_KICK;
            let Some(kvt) = super::rd_usize_checked(kick_obj) else {
                return false;
            };
            if !plausible(kvt) {
                return false;
            }
            let Some(kick_fn) = super::rd_usize_checked(kvt + tt::VT_KICK) else {
                return false;
            };
            if !plausible(kick_fn) {
                return false;
            }
            let Some(pool) = super::rd_usize_checked(game_addr(gl::TASK_POOL)) else {
                return false;
            };
            if !plausible(pool) {
                return false;
            }
            let Some(storage) = super::rd_usize_checked(pool + tt::POOL_STORAGE) else {
                return false;
            };
            let Some(next) = super::rd_usize_checked(pool + tt::POOL_NEXT) else {
                return false;
            };
            if !plausible(storage) || !plausible(next) {
                return false;
            }

            let prep: extern "C" fn(u32) -> usize =
                core::mem::transmute(game_addr(PED_PREPARE_RAGDOLL_RVA));
            let start_timer: extern "C" fn(u32, i32, i32, u8) -> usize =
                core::mem::transmute(game_addr(PED_START_RAGDOLL_TIMER_RVA));
            prep(ecs_id);
            start_timer(ecs_id, duration_ms.clamp(400, 6_000), -1, 0);

            let head = &*((pool + tt::POOL_FREE_HEAD) as *const AtomicU64);
            let idx = loop {
                let h = head.load(Ordering::Acquire);
                let i = h as u32;
                if i == tt::POOL_FULL {
                    return false;
                }
                let n = engine::rd::<u32>(next + 4 * i as usize) & 0x1FFFF;
                if head
                    .compare_exchange(
                        h,
                        (h & 0xFFFF_FFFF_0000_0000) | n as u64,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_ok()
                {
                    break i;
                }
            };
            (*((pool + tt::POOL_COUNT) as *const AtomicU32)).fetch_add(1, Ordering::AcqRel);
            let used = engine::rd::<u32>(pool + tt::POOL_USED_BITS);
            (*((next + 4 * idx as usize) as *const AtomicU32)).fetch_or(used, Ordering::AcqRel);
            let stride = engine::rd::<u32>(pool + tt::POOL_STRIDE) as usize;
            let mem = storage + idx as usize * stride;
            if engine::rd::<u64>(pool + tt::POOL_HOOK_FLAG) != 0 {
                let hook: extern "C" fn(usize, usize) =
                    core::mem::transmute(game_addr(gl::TASK_POOL_HOOK.rva));
                hook(pool, mem);
            }

            let ctor: extern "C" fn(usize, i32, i32) -> usize =
                core::mem::transmute(game_addr(TASK439_CTOR_RVA));
            ctor(mem, 3, 0);

            let set: extern "C" fn(usize, usize, u32) = core::mem::transmute(set_task);
            set(tree, mem, 0);

            let kick: extern "C" fn(usize) = core::mem::transmute(kick_fn);
            kick(kick_obj);
            true
        }
    }

    /// Sets world-space angular velocity (rad/s) on a ped's physics body for a crisp tumble spin.
    pub fn set_angular_velocity(ped: &Ped<'_>, w: Vec3) -> bool {
        let ptr = ped.entity().address();
        if !plausible(ptr) || !angvel_ok() {
            return false;
        }
        // SAFETY: `PHYS_SET_ANGVEL_RVA` and `PHYSICS_COMPONENT` prologues verified once.
        unsafe {
            let comp: extern "C" fn(u32) -> usize =
                core::mem::transmute(game_addr(gl::PHYSICS_COMPONENT.rva));
            let phys = comp(engine::entity_id(ptr));
            if !plausible(phys) {
                return false;
            }
            #[repr(C, align(16))]
            struct F4([f32; 4]);
            let v = F4([w.x, w.y, w.z, 0.0]);
            let set: extern "C" fn(usize, *const F4) =
                core::mem::transmute(game_addr(PHYS_SET_ANGVEL_RVA));
            set(phys, &v);
            true
        }
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
mod nm_ragdoll {
    use viper::Ped;
    use viper_rt::math::Vec3;

    pub fn trigger_ragdoll(_ped: &Ped<'_>, _duration_ms: i32) -> bool {
        false
    }

    pub fn set_angular_velocity(_ped: &Ped<'_>, _w: Vec3) -> bool {
        false
    }
}

fn is_ped_human(g: &Game<'_>, ped: &Ped<'_>) -> bool {
    let Ok(h) = ped.handle() else { return false };
    let mut a = Args::new();
    a.handle(h);
    // SAFETY: Verified GTA VI 1.0.2.1 native `IS_PED_HUMAN` `(Handle) -> bool`.
    unsafe { g.call_by_hash(NATIVE_IS_PED_HUMAN, &a, 1) }
        .map(|r| r.bool())
        .unwrap_or(true)
}

fn ped_relationship_to(g: &Game<'_>, ped: &Ped<'_>, other: &Ped<'_>) -> Option<u32> {
    let h1 = ped.handle().ok()?;
    let h2 = other.handle().ok()?;
    let mut a = Args::new();
    a.handle(h1).handle(h2);
    // SAFETY: Verified GTA VI 1.0.2.1 native `GET_RELATIONSHIP_BETWEEN_PEDS` `(Handle, Handle) -> u32`.
    unsafe { g.call_by_hash(NATIVE_GET_RELATIONSHIP_BETWEEN_PEDS, &a, 1) }.map(|r| r.u32())
}

fn secondary_partner_addr(g: &Game<'_>, my_addr: usize) -> Option<usize> {
    // SAFETY: Verified GTA VI 1.0.2.1 native returning secondary protagonist ped handle.
    let res = unsafe { g.call_by_hash(NATIVE_VI_GET_SECONDARY_PLAYER_PED, &Args::new(), 2) }?;
    let ent = g.entity_from_handle(res.handle()).ok()?;
    let ped = ent.as_ped()?;
    let addr = ped.entity().address();
    (addr != 0 && addr != my_addr && ped.is_alive()).then_some(addr)
}

fn is_protagonist_model(m: Model) -> bool {
    m == JASON_MODEL || m == LUCIA_MODEL
}

// ---------------------------------------------------------------------------
// Bone positions (right hand, head) for the execute shot
// ---------------------------------------------------------------------------

fn frac01(x: f32) -> f32 {
    let clamped = if x < 0.0 { 0.0 } else { x };
    clamped - (clamped as i32 as f32)
}

fn smooth_pulse(t: f32) -> f32 {
    let c = t.clamp(0.0, 1.0);
    let s = 4.0 * c * (1.0 - c);
    s * s * (3.0 - 2.0 * s)
}

/// Reads the world-space position of a bone on `ped` (e.g. `SKEL_R_HAND` or `SKEL_HEAD`).
fn bone_world_pos(ped: &Ped<'_>, bone_id: u32) -> Option<Vec3> {
    let skel = native_mesh::ped_skeleton(ped);
    if skel == 0 {
        return None;
    }
    let idx = native_mesh::skeleton_bone_index(skel, bone_id)?;
    if idx < 0 {
        return None;
    }
    // SAFETY: `skel` is a live `crSkeleton` returned by `ped_skeleton(ped)`.
    let view = unsafe { SkeletonBufferView::from_skeleton(skel)? };
    let obj = view.read_object(view.bone_to_slot(idx as usize)?)?;
    if !obj.trans[0].is_finite() || !obj.trans[1].is_finite() || !obj.trans[2].is_finite() {
        return None;
    }
    let ped_pos = ped.position().ok()?;
    let [right, fwd, up] = ped.basis().ok()?;
    Some(ped_pos + right * obj.trans[0] + fwd * obj.trans[1] + up * obj.trans[2])
}

// ---------------------------------------------------------------------------
// Mod runtime state & persistence (`g.store()`)
// ---------------------------------------------------------------------------

struct SavedHostageOverrides {
    hostage_can_ragdoll: bool,
    player_bullet_mult: Option<f32>,
    /// The hostage was hostile to the player (Dislike or Hate) before the grab: the relationship
    /// group they go back to on release.
    hostage_was_hostile: bool,
    /// Whether this hostage had weapons stripped/disarmed during the hold.
    disarmed: bool,
}

/// Summary of disarming a hostage ped on grab (or enforcing disarmament while held).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DisarmReport {
    was_armed: bool,
    dropped_hash: Option<u32>,
    removed_count: u32,
}

/// Drops the hostage's currently held weapon to the ground and strips every remaining weapon from
/// their inventory (holstered sidearms, tasers, rifles, batons) so police/armed NPCs cannot pull
/// a gun during or immediately after a hostage grab.
fn disarm_hostage(ped: &Ped<'_>) -> DisarmReport {
    let held = ped.weapon_in_hand().ok().flatten();
    let armed_in_hand = held.is_some() || ped.is_armed().unwrap_or(false);
    if armed_in_hand {
        let _ = ped.drop_weapon();
        if let Some(w) = held {
            let _ = ped.remove_weapon(w);
        }
    }
    let removed_count = ped.remove_all_weapons().unwrap_or(0);
    let _ = ped.holster_weapon();
    DisarmReport {
        was_armed: armed_in_hand || removed_count > 0,
        dropped_hash: held.map(|w| w.hash()),
        removed_count,
    }
}

/// Neutral non-companion relationship group assigned to the held hostage while grabbed.
///
/// Using a neutral civilian group (`CIVMALE` / `CIVFEMALE`) instead of `RelationshipGroup::PLAYER`
/// removes hostility on police officers WITHOUT triggering RAGE's companion friendly-fire gun
/// lock-out when the player aims and shoots past the hostage at other targets!
/// (`SET_BLOCKING_OF_NON_TEMPORARY_EVENTS` keeps the hostage from fleeing or fighting.)
fn held_hostage_group(g: &Game<'_>) -> Option<RelationshipGroup> {
    ["CIVMALE", "CIVFEMALE"]
        .iter()
        .map(|n| RelationshipGroup::from_name(n))
        .find(|grp| g.has_relationship_group(*grp))
}

/// The relationship group a released hostage goes back to. The game has no way to read a ped's
/// group, so it is picked from how they treated the player before the grab (when the game has the
/// group; otherwise they stay neutral).
fn release_group(g: &Game<'_>, was_hostile: bool) -> Option<RelationshipGroup> {
    let names: &[&str] = if was_hostile { &["HATES_PLAYER", "CIVMALE"] } else { &["CIVMALE"] };
    names.iter().map(|n| RelationshipGroup::from_name(n)).find(|grp| g.has_relationship_group(*grp))
}

/// The hotkeys as the player reads them (their bindings, else the defaults).
struct KeyNames {
    grab: String,
    throw: String,
    knockout: String,
    execute: String,
}

impl Default for KeyNames {
    fn default() -> Self {
        Self {
            grab: String::from(DEFAULT_KEY_GRAB),
            throw: String::from(DEFAULT_KEY_THROW),
            knockout: String::from(DEFAULT_KEY_KNOCKOUT),
            execute: String::from(DEFAULT_KEY_EXECUTE),
        }
    }
}

#[derive(Clone, Copy)]
struct PendingThrow {
    throw_vel: Vec3,
    throw_impulse: Vec3,
    shove_dmg_applied: bool,
    collision_restored: bool,
}

struct ModState {
    keys: KeyNames,
    config: HostageConfig,
    sm: HostageStateMachine,
    pending_throw: Option<PendingThrow>,
    resistance: EscapeResistance,
    pad_poll: ControllerPollState,
    active_device: ActiveInputDevice,
    glyph_style: PadGlyphStyle,
    last_style_check_ms: u64,
    shown_hold_prompt: Option<String>,
    hold_prompt_paused_until_ms: u64,
    chord_suppress_until_ms: u64,
    suppress_lb_until_release: bool,
    hold_suppress_tail_until_ms: u64,
    weapon_cache: WeaponCatalogCache,
    last_held_firearm: Option<(u32, u64)>,
    cached_inventory_firearm: Option<(Option<u32>, u64)>,
    natives: Natives,
    tick_task: Option<TaskId>,
    saved_overrides: Option<SavedHostageOverrides>,
    facial: FacialController,
    last_player_hp: Option<f32>,
    last_hold_check_ms: u64,
    last_hesitation_scan_ms: u64,
    hesitated_peds: BTreeMap<(usize, u32), u64>,
}

impl ModState {
    fn new() -> Self {
        let mut facial = FacialController::new();
        facial.enabled = true;
        facial.set_preset(FacialPreset::Surprised);
        Self {
            keys: KeyNames::default(),
            config: HostageConfig::default(),
            sm: HostageStateMachine::default(),
            pending_throw: None,
            resistance: EscapeResistance::default(),
            pad_poll: ControllerPollState::default(),
            active_device: ActiveInputDevice::Keyboard,
            glyph_style: PadGlyphStyle::Xbox,
            last_style_check_ms: 0,
            shown_hold_prompt: None,
            hold_prompt_paused_until_ms: 0,
            chord_suppress_until_ms: 0,
            suppress_lb_until_release: false,
            hold_suppress_tail_until_ms: 0,
            weapon_cache: WeaponCatalogCache::default(),
            last_held_firearm: None,
            cached_inventory_firearm: None,
            natives: Natives::new(),
            tick_task: None,
            saved_overrides: None,
            facial,
            last_player_hp: None,
            last_hold_check_ms: 0,
            last_hesitation_scan_ms: 0,
            hesitated_peds: BTreeMap::new(),
        }
    }

    fn load_store(&mut self, g: &Game<'_>) {
        let store = g.store();
        if let Some(v) = store.get_bool(KEY_SHIELD_ABSORB) {
            self.config.human_shield_absorption = v;
        }
        if let Some(v) = store.get_bool(KEY_PROTECT_PARTNER) {
            self.config.protect_partner = v;
        }
        if let Some(v) = store.get_bool(KEY_DISARM_ON_GRAB) {
            self.config.disarm_on_grab = v;
        }
        if let Some(v) = store.get_i64(KEY_ESCAPE_DIFFICULTY) {
            self.config.escape_difficulty = EscapeDifficulty::from_u64(v.max(0) as u64);
        }
        if let Some(v) = store.get_i64(KEY_GRAB_RANGE_IDX) {
            if v >= 0 && (v as usize) < GRAB_RANGE_PRESETS.len() {
                self.config.grab_range_idx = v as usize;
            }
        }
        if let Some(v) = store.get_i64(KEY_THROW_POWER) {
            self.config.throw_power = ThrowPower::from_u64(v.max(0) as u64);
        }
        if let Some(v) = store.get_i64(KEY_CONTROLLER_PRESET) {
            self.config.controller_preset = ControllerPreset::from_u64(v.max(0) as u64);
        }
    }

    fn save_store(&self, g: &Game<'_>) {
        let store = g.store();
        let _ = store.set(KEY_SHIELD_ABSORB, self.config.human_shield_absorption);
        let _ = store.set(KEY_PROTECT_PARTNER, self.config.protect_partner);
        let _ = store.set(KEY_DISARM_ON_GRAB, self.config.disarm_on_grab);
        let _ = store.set(KEY_ESCAPE_DIFFICULTY, self.config.escape_difficulty.to_u64());
        let _ = store.set(KEY_GRAB_RANGE_IDX, self.config.grab_range_idx as i64);
        let _ = store.set(KEY_THROW_POWER, self.config.throw_power.to_u64());
        let _ = store.set(KEY_CONTROLLER_PRESET, self.config.controller_preset.to_u64());
        let _ = store.save();
    }
}

type SharedState = Rc<RefCell<ModState>>;

// ---------------------------------------------------------------------------
// Ped lookup & player safety helpers
// ---------------------------------------------------------------------------

fn find_live_ped<'g>(g: &'g Game<'g>, addr: usize, slot: u32) -> Option<Ped<'g>> {
    if addr == 0 {
        return None;
    }
    for ped in g.peds() {
        if ped.entity().address() == addr && ped.entity().slot() == slot && ped.is_alive() {
            return Some(ped);
        }
    }
    None
}

fn find_ped_any_state<'g>(g: &'g Game<'g>, addr: usize, slot: u32) -> Option<Ped<'g>> {
    if addr == 0 {
        return None;
    }
    for ped in g.peds() {
        if ped.entity().address() == addr && ped.entity().slot() == slot {
            return Some(ped);
        }
    }
    None
}

fn is_player_in_water(g: &Game<'_>, pos: Vec3) -> bool {
    g.water_height(pos)
        .ok()
        .flatten()
        .is_some_and(|wz| pos.z <= wz + WATER_SURFACE_MARGIN_M)
}

/// Reason why the player cannot currently hold or grab a hostage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoldBlockReason {
    Cutscene,
    NotAlive,
    InOrEnteringVehicle,
    InWater,
    Falling,
}

/// Pure, testable snapshot of player state relevant to grabbing or continuing to hold a hostage.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PlayerHoldSnapshot {
    cutscene_active: bool,
    is_alive: bool,
    in_vehicle: bool,
    entering_vehicle_task: bool,
    leaving_vehicle_task: bool,
    pending_seat_transition: bool,
    enter_input_near_vehicle: bool,
    in_water: bool,
    vel_z: f32,
}

/// Evaluates whether the player is able to grab or continue holding a hostage.
/// Returns `None` when eligible, or `Some(HoldBlockReason)` when the hold must be blocked/released.
fn check_player_hold_eligibility(s: PlayerHoldSnapshot) -> Option<HoldBlockReason> {
    if s.cutscene_active {
        return Some(HoldBlockReason::Cutscene);
    }
    if !s.is_alive {
        return Some(HoldBlockReason::NotAlive);
    }
    if s.in_vehicle
        || s.entering_vehicle_task
        || s.leaving_vehicle_task
        || s.pending_seat_transition
        || s.enter_input_near_vehicle
    {
        return Some(HoldBlockReason::InOrEnteringVehicle);
    }
    if s.in_water {
        return Some(HoldBlockReason::InWater);
    }
    if s.vel_z.is_finite() && s.vel_z < PLAYER_RAGDOLL_FALL_VEL_Z {
        return Some(HoldBlockReason::Falling);
    }
    None
}

/// Verified GTA VI 1.0.2.1 `PED_COMPONENT_71` (`PedVehicleComponent`) offsets for vehicle entry:
/// - `PED_VEHCOMP_FLAGS` (`+0x10`) bit 11 (`0x0800`): ped is entering / mounting any vehicle,
///   bike, or scooter (checked at RVAs `0x04BE55C7`, `0x04BEC58A`, and `0x04BFCB70`).
/// - `PED_VEHCOMP_ENTERING_PTR` (`+0x8E8`): `CVehicle*` being entered when bit 11 is set.
const PED_VEHCOMP_ENTERING_VEHICLE: u32 = 0x0000_0800;
const PED_VEHCOMP_ENTERING_PTR: usize = 0x8E8;

/// Pure check on `PedVehicleComponent` (`PED_COMPONENT_71`) raw fields: returns `true` when the
/// ped is seated in a vehicle (`flags & 0x20`), actively entering/mounting any car/bike/scooter
/// (`flags & 0x800` with non-null entering pointer), or in a pending seat transition
/// (`pending_seat != u32::MAX`).
fn ped_vehcomp_is_in_or_entering(flags: u32, entering_ptr: usize, pending_seat: u32) -> bool {
    let seated = (flags & viper_rt::layout::game::PED_VEHCOMP_IN_VEHICLE) != 0;
    let entering = (flags & PED_VEHCOMP_ENTERING_VEHICLE) != 0 && entering_ptr != 0;
    let pending = pending_seat != u32::MAX;
    seated || entering || pending
}

/// Reads GTA VI 1.0.2.1's `PED_COMPONENT_71` (`PedVehicleComponent`) to detect an active vehicle
/// entry (`flags & 0x800` + `+0x8E8 != 0`), seat transition (`+0x910 != u32::MAX`), or seated
/// state (`flags & 0x20`) — catching player-initiated `F` / `Triangle` / `Y` mounts onto scooters,
/// bikes, and cars on the very first frame before seating finishes.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn ped_has_pending_seat_transition(ped: &Ped<'_>) -> bool {
    use viper_rt::engine;
    use viper_rt::layout::game as gl;

    let ptr = ped.entity().address();
    if ptr == 0 {
        return false;
    }
    // SAFETY: `ped` is a live player/NPC `CPed` from `Game`; `PED_COMPONENT_71` is a verified
    // GTA VI 1.0.2.1 read-only component lookup that returns 0 when absent.
    unsafe {
        let id = engine::entity_id(ptr);
        let comp_fn: extern "C" fn(u32) -> usize =
            core::mem::transmute(game_addr(gl::PED_COMPONENT_71.rva));
        let vc = comp_fn(id);
        if vc == 0 {
            return false;
        }
        let flags = engine::rd::<u32>(vc + gl::PED_VEHCOMP_FLAGS);
        let entering_ptr = engine::rd::<usize>(vc + PED_VEHCOMP_ENTERING_PTR);
        let pending_seat = engine::rd::<u32>(vc + gl::PED_VEHCOMP_PENDING_SEAT);
        ped_vehcomp_is_in_or_entering(flags, entering_ptr, pending_seat)
    }
}

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
fn ped_has_pending_seat_transition(_ped: &Ped<'_>) -> bool {
    false
}

fn is_ped_in_or_entering_vehicle(g: &Game<'_>, ped: &Ped<'_>) -> bool {
    if ped.vehicle().ok().flatten().is_some() {
        return true;
    }
    if ped
        .task_of(TaskKind::ENTER_VEHICLE)
        .is_ok_and(|t| t.status(g).is_active())
    {
        return true;
    }
    if ped
        .task_of(TaskKind::LEAVE_VEHICLE)
        .is_ok_and(|t| t.status(g).is_active())
    {
        return true;
    }
    ped_has_pending_seat_transition(ped)
}

fn has_nearby_vehicle(g: &Game<'_>, pos: Vec3, max_dist_m: f32) -> bool {
    for veh in g.vehicles() {
        if veh
            .position()
            .is_ok_and(|vp| pos.distance(vp) <= max_dist_m)
        {
            return true;
        }
    }
    false
}

/// Computes effective grab reach: grants a small chase bonus (`+0.75m`) when grabbing an
/// actively fleeing NPC so chasing down an escaped/released hostage and pressing Grab connects.
fn effective_grab_range_m(base_range_m: f32, target_is_fleeing: bool) -> f32 {
    if target_is_fleeing {
        base_range_m + FLEEING_GRAB_BONUS_M
    } else {
        base_range_m
    }
}

fn ctrl_down(g: &Game<'_>, natives: &mut Natives, ctrl: Control) -> bool {
    controls::pressed(g, ctrl) || natives.read_disabled_control_value(ctrl) > 0.25
}

fn player_hold_block_reason(
    g: &Game<'_>,
    me: &Ped<'_>,
    natives: &mut Natives,
    check_enter_input: bool,
) -> Option<HoldBlockReason> {
    let ds = me.death_state().unwrap_or(DeathState::Alive);
    let hp = me.health().ok();
    let alive = me.is_alive() && is_ped_death_state_up(ds, hp);
    let in_vehicle = me.vehicle().ok().flatten().is_some();
    let entering_vehicle_task = me
        .task_of(TaskKind::ENTER_VEHICLE)
        .is_ok_and(|t| t.status(g).is_active());
    let leaving_vehicle_task = me
        .task_of(TaskKind::LEAVE_VEHICLE)
        .is_ok_and(|t| t.status(g).is_active());
    let pending_seat_transition = ped_has_pending_seat_transition(me);
    let pos = me.position().ok();
    let in_water = pos.is_none_or(|p| is_player_in_water(g, p));
    let vel_z = me.velocity().map(|v| v.z).unwrap_or(0.0);

    // If the player presses Enter Vehicle (`F` / `Triangle` / `Y`) without `L1/LB` while standing
    // right next to a car, motorcycle, or scooter, release on that very frame before GTA VI starts
    // the walk-up / mount animation.
    let enter_input_near_vehicle = if check_enter_input && !viper::host::any_menu_blocking() {
        let enter_pressed = controls::pressed(g, controls::ENTER);
        let lb_held = read_game_pad_devices_input().0.lb
            || ctrl_down(g, natives, CTRL_LB_HELD)
            || ctrl_down(g, natives, CTRL_OPEN_WHEEL_MENU)
            || ctrl_down(g, natives, CTRL_SELECT_WEAPON)
            || ctrl_down(g, natives, CTRL_FRONTEND_LB);
        enter_pressed
            && !lb_held
            && pos.is_some_and(|p| has_nearby_vehicle(g, p, NEARBY_VEHICLE_ENTER_RADIUS_M))
    } else {
        false
    };

    check_player_hold_eligibility(PlayerHoldSnapshot {
        cutscene_active: g.cutscene_active(),
        is_alive: alive,
        in_vehicle,
        entering_vehicle_task,
        leaving_vehicle_task,
        pending_seat_transition,
        enter_input_near_vehicle,
        in_water,
        vel_z,
    })
}

fn is_player_able_to_hold(g: &Game<'_>, me: &Ped<'_>, natives: &mut Natives) -> bool {
    player_hold_block_reason(g, me, natives, false).is_none()
}

fn find_closest_grabbable_ped<'g>(
    g: &'g Game<'g>,
    me: &Ped<'g>,
    max_range_m: f32,
    protect_partner: bool,
) -> Option<Ped<'g>> {
    let my_addr = me.entity().address();
    let my_pos = me.position().ok()?;
    let partner_addr = secondary_partner_addr(g, my_addr);
    let search_radius = max_range_m + FLEEING_GRAB_BONUS_M + 1.0;
    let candidates = g
        .nearby_peds(search_radius)
        .unwrap_or_else(|_| g.peds());

    let mut best: Option<(f32, Ped<'g>)> = None;
    let mut closest_skipped: Option<(f32, usize, DeathState, i32, bool, bool, bool)> = None;
    for ped in candidates {
        let addr = ped.entity().address();
        let is_player = addr == my_addr;
        if is_player {
            continue;
        }
        let ds = ped.death_state().unwrap_or(DeathState::Alive);
        let hp = ped.health().ok();
        let speed = ped
            .velocity()
            .map(|v| arm_ik::sqrt_f32(v.x * v.x + v.y * v.y))
            .unwrap_or(0.0);
        let is_alive = ped.is_alive() && is_ped_death_state_grabbable(ds, hp, speed);
        let in_vehicle = ped.vehicle().ok().flatten().is_some();
        let is_partner = partner_addr.is_some_and(|pa| pa == addr)
            || ped.model().ok().is_some_and(is_protagonist_model);
        let dist = ped
            .position()
            .map(|p| my_pos.distance(p))
            .unwrap_or(f32::MAX);
        let is_fleeing = ped
            .task_of(TaskKind::FLEE)
            .is_ok_and(|t| t.status(g).is_active())
            || speed > 1.5;
        let reach = effective_grab_range_m(max_range_m, is_fleeing);

        if !is_ped_eligible_for_grab(
            false,
            is_alive,
            true, // check native IS_PED_HUMAN only on distance-passing candidates
            in_vehicle,
            is_partner,
            protect_partner,
            dist,
            reach,
        ) {
            if dist <= search_radius && closest_skipped.is_none_or(|s| dist < s.0) {
                closest_skipped = Some((dist, addr, ds, hp.unwrap_or(-1), in_vehicle, true, is_partner));
            }
            continue;
        }
        if !is_ped_human(g, &ped) {
            if dist <= search_radius && closest_skipped.is_none_or(|s| dist < s.0) {
                closest_skipped = Some((dist, addr, ds, hp.unwrap_or(-1), in_vehicle, false, is_partner));
            }
            continue;
        }
        if best.as_ref().is_none_or(|(d, _)| dist < *d) {
            best = Some((dist, ped));
        }
    }
    if best.is_none() {
        if let Some((dist, addr, ds, hp, in_veh, human, partner)) = closest_skipped {
            viper::log!(
                "hostage-shield v{MOD_VERSION}: no grabbable ped (closest skipped addr={addr:#x} dist={dist:.2}m ds={ds:?} hp={hp} veh={in_veh} human={human} partner={partner})"
            );
        }
    }
    best.map(|(_, p)| p)
}

// ---------------------------------------------------------------------------
// Override management & hostage actions (Grab, Release, Throw, Execute)
// ---------------------------------------------------------------------------

fn clear_hold_prompt(g: &Game<'_>, st: &mut ModState) {
    if st.shown_hold_prompt.take().is_some() {
        let _ = g.clear_help_text();
    }
}

fn pause_hold_prompt_for_toast(st: &mut ModState, now: u64) {
    st.shown_hold_prompt = None;
    st.hold_prompt_paused_until_ms = now.saturating_add(HOLD_PROMPT_TOAST_PAUSE_MS);
}

fn refresh_glyph_style(g: &Game<'_>, st: &mut ModState, now: u64) {
    if st.last_style_check_ms == 0 || now.saturating_sub(st.last_style_check_ms) >= STYLE_REFRESH_INTERVAL_MS {
        st.last_style_check_ms = now;
        let ps = g
            .mods()
            .iter()
            .any(|(name, _, running)| *running && PS_PROMPTS_MODS.contains(&name.as_str()));
        st.glyph_style = if ps {
            PadGlyphStyle::PlayStation
        } else {
            PadGlyphStyle::Xbox
        };
    }
}

fn update_hold_prompt(g: &Game<'_>, me: &Ped<'_>, st: &mut ModState, now: u64) {
    if viper::host::any_menu_blocking() {
        clear_hold_prompt(g, st);
        return;
    }
    if now < st.hold_prompt_paused_until_ms {
        return;
    }
    refresh_glyph_style(g, st, now);
    let (res, _) = probe_and_resolve_player_firearm(g, me, st, now, false);
    let has_firearm = res.hash.is_some();
    let line = format_hold_prompt(
        st.active_device,
        st.glyph_style,
        st.config.controller_preset,
        &st.keys,
        has_firearm,
    );
    if st.shown_hold_prompt.as_deref() != Some(line.as_str()) {
        let _ = g.clear_help_text();
        if g.help_text_until_cleared(&line).is_ok() {
            st.shown_hold_prompt = Some(line);
        }
    }
}

fn restore_overrides_ex(
    g: &Game<'_>,
    st: &mut ModState,
    hostage: Option<&Ped<'_>>,
    clear_right_ik: bool,
    restore_collision: bool,
) {
    if clear_right_ik {
        arm_ik::clear();
        st.pending_throw = None;
    } else {
        arm_ik::clear_left();
    }
    clear_hold_prompt(g, st);
    st.resistance.clear();
    if let Some(saved) = st.saved_overrides.take() {
        if let Some(h) = hostage {
            if let Ok(hh) = h.handle() {
                st.natives.set_blocking_of_non_temporary_events(hh, false);
                st.natives.detach(hh);
                if restore_collision {
                    st.natives.set_collision(hh, true);
                }
            }
            let _ = h.set_can_ragdoll(saved.hostage_can_ragdoll);
            if let Some(grp) = release_group(g, saved.hostage_was_hostile) {
                let _ = h.set_relationship_group(grp);
            }
        }
        if let Some(orig_mult) = saved.player_bullet_mult {
            if let Ok(me) = g.player() {
                let _ = me.set_damage_multiplier(DamageType::BULLET, orig_mult);
            }
        }
    }
    st.last_player_hp = None;
    st.hesitated_peds.clear();
}

fn restore_overrides(g: &Game<'_>, st: &mut ModState, hostage: Option<&Ped<'_>>) {
    restore_overrides_ex(g, st, hostage, true, true);
}

fn sync_shield_multiplier(me: &Ped<'_>, st: &mut ModState) {
    let want_shield = st.sm.is_holding() && st.config.human_shield_absorption;
    if let Some(saved) = st.saved_overrides.as_mut() {
        if want_shield && saved.player_bullet_mult.is_none() {
            let orig = me.damage_multiplier(DamageType::BULLET).unwrap_or(1.0);
            saved.player_bullet_mult = Some(orig);
            let _ = me.set_damage_multiplier(DamageType::BULLET, orig * SHIELD_PLAYER_BULLET_MULT);
        } else if !want_shield {
            if let Some(orig) = saved.player_bullet_mult.take() {
                let _ = me.set_damage_multiplier(DamageType::BULLET, orig);
            }
        }
    }
}

fn release_hostage_internal(
    g: &Game<'_>,
    state: &SharedState,
    flee_in_panic: bool,
    notify_msg: Option<&str>,
) {
    let now = g.now_ms();
    let held = {
        let mut st = state.borrow_mut();
        st.sm.release(now)
    };
    let hostage = held.and_then(|(addr, slot)| find_live_ped(g, addr, slot));
    {
        let mut st = state.borrow_mut();
        restore_overrides(g, &mut st, hostage.as_ref());
    }
    if let Some(h) = hostage {
        let _ = h.clear_tasks();
        if flee_in_panic {
            if let Ok(me) = g.player() {
                let _ = h.flee_from(&me.entity());
            } else if let Ok(pos) = h.position() {
                let _ = h.flee_from_point(pos);
            }
        }
    }
    if let Some(msg) = notify_msg {
        let _ = g.notify(msg);
    }
}

fn action_grab_or_release(g: &Game<'_>, state: &SharedState) -> Result<()> {
    let is_holding = state.borrow().sm.is_holding();
    if is_holding {
        let frames = arm_ik::applied_count();
        let (elbow, hand) = arm_ik::last_solved_obj();
        release_hostage_internal(g, state, true, Some("Hostage released."));
        let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_OK);
        viper::log!(
            "hostage-shield v{MOD_VERSION}: released hostage (arm_ik_frames={frames}, elbow=[{:.2},{:.2},{:.2}], hand=[{:.2},{:.2},{:.2}])",
            elbow[0], elbow[1], elbow[2], hand[0], hand[1], hand[2]
        );
        return Ok(());
    }

    let me = g.player()?;
    if let Some(reason) = {
        let mut st = state.borrow_mut();
        player_hold_block_reason(g, &me, &mut st.natives, false)
    } {
        viper::log!("hostage-shield v{MOD_VERSION}: grab blocked ({reason:?})");
        let _ = g.notify("Hostage Shield: must be alive and on foot.");
        return Ok(());
    }

    let (range_m, protect_partner, shield_absorb, disarm_on_grab) = {
        let st = state.borrow();
        (
            st.config.grab_range_m(),
            st.config.protect_partner,
            st.config.human_shield_absorption,
            st.config.disarm_on_grab,
        )
    };

    let now = g.now_ms();
    if !state.borrow_mut().sm.can_grab(now) {
        viper::log!(
            "hostage-shield v{MOD_VERSION}: grab skipped by state machine cooldown (phase={:?})",
            state.borrow().sm.phase
        );
        return Ok(());
    }

    let Some(target) = find_closest_grabbable_ped(g, &me, range_m, protect_partner) else {
        let _ = g.notify(&format!("Hostage Shield: no human ped within {:.1}m.", range_m));
        let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_NO);
        return Ok(());
    };

    let addr = target.entity().address();
    let slot = target.entity().slot();
    let hostage_can_ragdoll = target.can_ragdoll().unwrap_or(true);
    let hostage_was_hostile = ped_relationship_to(g, &target, &me).is_some_and(|r| r >= REL_DISLIKE);
    let disarm_report = if disarm_on_grab {
        disarm_hostage(&target)
    } else {
        let held = target.weapon_in_hand().ok().flatten();
        let armed = held.is_some() || target.is_armed().unwrap_or(false);
        DisarmReport {
            was_armed: armed,
            dropped_hash: held.map(|w| w.hash()),
            removed_count: 0,
        }
    };
    let disarmed = disarm_on_grab && disarm_report.was_armed;
    let tough_hostage = hostage_was_hostile || disarm_report.was_armed;
    let player_bullet_mult = if shield_absorb {
        let orig = me.damage_multiplier(DamageType::BULLET).unwrap_or(1.0);
        let _ = me.set_damage_multiplier(DamageType::BULLET, orig * SHIELD_PLAYER_BULLET_MULT);
        Some(orig)
    } else {
        None
    };

    {
        let mut st = state.borrow_mut();
        if !st.sm.grab(addr, slot, now) {
            viper::log!(
                "hostage-shield v{MOD_VERSION}: grab skipped by state machine (phase={:?})",
                st.sm.phase
            );
            if let Some(orig) = player_bullet_mult {
                let _ = me.set_damage_multiplier(DamageType::BULLET, orig);
            }
            return Ok(());
        }
        st.saved_overrides = Some(SavedHostageOverrides {
            hostage_can_ragdoll,
            player_bullet_mult,
            hostage_was_hostile,
            disarmed,
        });
        st.resistance.reset(tough_hostage, now);
        st.last_player_hp = me.entity().health().ok().map(|(hp, _)| hp);
        st.last_hold_check_ms = now;
        st.last_hesitation_scan_ms = 0;
        st.hesitated_peds.clear();
        st.facial.enabled = true;
        st.facial.set_preset(FacialPreset::Surprised);
    }

    // Pacify the hostage once, move them into a neutral non-companion group (`CIVMALE`, NOT
    // `RelationshipGroup::PLAYER`, so aiming/shooting past a police officer never triggers RAGE's
    // friendly-fire gun block!), block non-temporary events (so ambient gunshots, sirens, bumps,
    // and reactions in task tree slot 2 never hijack the hold), flush any queued events, then
    // attach them once in front-left of the player.
    let _ = target.set_can_ragdoll(false);
    if let Some(grp) = held_hostage_group(g) {
        let _ = target.set_relationship_group(grp);
    }
    if let Ok(th) = target.handle() {
        let mut st = state.borrow_mut();
        st.natives.set_blocking_of_non_temporary_events(th, true);
        st.natives.clear_ped_events(th);
    }
    let _ = target.clear_tasks();
    // Kill any residual sprint/flee velocity and snap the target upright into the front-left hold
    // slot BEFORE attaching so a mid-sprint police officer doesn't lag 1 m behind while arm IK
    // blends in.
    let _ = target.entity().set_velocity(Vec3::ZERO);
    if let (Ok(my_pos), Ok(my_heading)) = (me.position(), me.heading()) {
        let snap_pos = compute_hostage_anchor(
            my_pos,
            my_heading,
            HOSTAGE_HOLD_OFFSET.y,
            HOSTAGE_HOLD_OFFSET.x,
            HOSTAGE_HOLD_OFFSET.z,
        );
        let _ = target.entity().set_position(snap_pos);
        let _ = target.entity().set_heading(my_heading);
    }
    let _ = target.stand_still(None);
    let attached = match (target.handle(), me.handle()) {
        (Ok(th), Ok(mh)) => {
            let mut st = state.borrow_mut();
            // Detach first so re-grabbing a previously attached/detached ped never inherits stale
            // attachment state.
            st.natives.detach(th);
            st.natives.set_collision(th, false);
            st.natives.attach(th, mh, 0, HOSTAGE_HOLD_OFFSET, Vec3::ZERO)
        }
        _ => false,
    };
    if !attached {
        if let (Ok(my_pos), Ok(my_heading)) = (me.position(), me.heading()) {
            let anchor = compute_hostage_anchor(my_pos, my_heading, HOSTAGE_FORWARD_OFFSET_M, 0.0, 0.0);
            let _ = target.entity().set_position(anchor);
            let _ = target.entity().set_heading(my_heading);
        }
    }
    arm_ik::clear();
    arm_ik::update(&me, &target, now, 0.0, HOSTAGE_HOLD_OFFSET, bone_world_pos);

    let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_OK);
    {
        let mut st = state.borrow_mut();
        st.hold_prompt_paused_until_ms = 0;
        // Seed live firearm + inventory cache on grab so `Execute (Gun)` works immediately even if
        // `L1` from the grab chord momentarily flickered weapon state.
        let _ = probe_and_resolve_player_firearm(g, &me, &mut st, now, true);
        update_hold_prompt(g, &me, &mut st, now);
    }
    viper::log!(
        "hostage-shield v{MOD_VERSION}: grabbed hostage addr={addr:#x} hostile={hostage_was_hostile} armed={} disarmed={disarmed} dropped={:#x} removed={} tough={tough_hostage}",
        disarm_report.was_armed,
        disarm_report.dropped_hash.unwrap_or(0),
        disarm_report.removed_count
    );

    ensure_tick_loop(g, state);
    Ok(())
}

fn action_throw_hostage(g: &Game<'_>, state: &SharedState) -> Result<()> {
    let now = g.now_ms();
    let Ok(me) = g.player() else {
        return Ok(());
    };
    let (started, power) = {
        let mut st = state.borrow_mut();
        let p = st.config.throw_power;
        (st.sm.start_throw(p, now), p)
    };
    let Some((addr, slot)) = started else {
        if !state.borrow().sm.is_finishing() {
            let _ = g.notify("Hostage Shield: you are not holding a hostage.");
        }
        return Ok(());
    };

    {
        let mut st = state.borrow_mut();
        clear_hold_prompt(g, &mut st);
        st.pending_throw = None;
    }
    let head = find_live_ped(g, addr, slot).and_then(|h| bone_world_pos(&h, skel_bones::SKEL_HEAD));
    arm_ik::clear_left();
    arm_ik::update_right_arm_finisher(
        &me,
        head,
        arm_ik::RightArmPose::ThrowShove,
        1.0,
        HOSTAGE_HOLD_OFFSET,
    );
    viper::log!("hostage-shield v{MOD_VERSION}: started throw ({})", power.label());
    ensure_tick_loop(g, state);
    // Execute tick-0 detach + NM ragdoll launch immediately so Throw responds with zero frame lag!
    tick_finisher(g, state, now);
    Ok(())
}

fn action_knockout_hostage(g: &Game<'_>, state: &SharedState) -> Result<()> {
    let now = g.now_ms();
    let Ok(me) = g.player() else {
        return Ok(());
    };
    let armed_strike = {
        let mut st = state.borrow_mut();
        let (res, _) = probe_and_resolve_player_firearm(g, &me, &mut st, now, false);
        res.hash.is_some() && !res.needs_draw
    };
    let started = {
        let mut st = state.borrow_mut();
        st.sm.start_knockout(armed_strike, now)
    };
    let Some((addr, slot)) = started else {
        if !state.borrow().sm.is_finishing() {
            let _ = g.notify("Hostage Shield: you are not holding a hostage.");
        }
        return Ok(());
    };

    {
        let mut st = state.borrow_mut();
        clear_hold_prompt(g, &mut st);
    }
    let head = find_live_ped(g, addr, slot).and_then(|h| bone_world_pos(&h, skel_bones::SKEL_HEAD));
    arm_ik::update_right_arm_finisher(
        &me,
        head,
        arm_ik::RightArmPose::KnockoutWindup,
        0.85,
        HOSTAGE_HOLD_OFFSET,
    );
    viper::log!(
        "hostage-shield v{MOD_VERSION}: started knockout finisher (armed_strike={armed_strike})"
    );
    ensure_tick_loop(g, state);
    Ok(())
}

fn action_execute_hostage(g: &Game<'_>, state: &SharedState) -> Result<()> {
    let now = g.now_ms();
    let Ok(me) = g.player() else {
        return Ok(());
    };
    if !state.borrow().sm.is_holding() {
        if !state.borrow().sm.is_finishing() {
            let _ = g.notify("Hostage Shield: you are not holding a hostage.");
        }
        return Ok(());
    }

    let (res, probe) = {
        let mut st = state.borrow_mut();
        probe_and_resolve_player_firearm(g, &me, &mut st, now, true)
    };
    viper::log!(
        "hostage-shield v{MOD_VERSION}: execute pressed (raw_weapon={:#010x} slot0={:#010x} armed_bits={:#x} cat={:?} last_gun={:#010x} inv_gun={:#010x} resolved={:#010x} source={:?} needs_draw={})",
        probe.raw_weapon_hash,
        probe.equip_slot0_hash,
        probe.armed_bits,
        probe.held_category,
        probe.last_held_firearm.map_or(0, |(h, _)| h),
        probe.best_inventory_firearm.unwrap_or(0),
        res.hash.unwrap_or(0),
        res.source,
        res.needs_draw
    );

    let Some(resolved_hash) = res.hash else {
        let hint = {
            let mut st = state.borrow_mut();
            refresh_glyph_style(g, &mut st, now);
            pause_hold_prompt_for_toast(&mut st, now);
            format_equip_gun_hint(
                st.active_device,
                st.glyph_style,
                st.config.controller_preset,
                &st.keys,
            )
        };
        let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_NO);
        let _ = g.notify(&hint);
        return Ok(());
    };

    if res.needs_draw {
        let _ = me.select_weapon(Weapon::from_hash(resolved_hash));
    }

    let started = {
        let mut st = state.borrow_mut();
        st.sm.start_gun_execute(Some(resolved_hash), res.needs_draw, now)
    };
    let Some((addr, slot, weapon_hash)) = started else {
        return Ok(());
    };

    {
        let mut st = state.borrow_mut();
        clear_hold_prompt(g, &mut st);
    }
    let head = find_live_ped(g, addr, slot).and_then(|h| bone_world_pos(&h, skel_bones::SKEL_HEAD));
    arm_ik::update_right_arm_finisher(
        &me,
        head,
        arm_ik::RightArmPose::GunAimAtHead,
        0.95,
        HOSTAGE_HOLD_OFFSET,
    );
    viper::log!(
        "hostage-shield v{MOD_VERSION}: started gun execute finisher (weapon={weapon_hash:#010x} source={:?} needs_draw={})",
        res.source,
        res.needs_draw
    );
    ensure_tick_loop(g, state);
    Ok(())
}

/// Advances an active `HostagePhase::Finishing` micro-sequence (Non-Lethal Knockout or Lethal
/// Gun Execution) across frames so right-arm wind-up, real live gunshot / blunt impact, recoil
/// follow-through, and delayed lethal confirmation all run smoothly without ever stalling.
fn tick_finisher(g: &Game<'_>, state: &SharedState, now: u64) {
    let phase = state.borrow().sm.phase;
    let HostagePhase::Finishing {
        hostage_addr,
        hostage_slot,
        kind,
        started_ms,
        impact_done,
        impact_ms,
        verified_lethal,
        fire_retries,
    } = phase
    else {
        return;
    };

    let elapsed_ms = now.saturating_sub(started_ms);
    let Ok(me) = g.player() else {
        let mut st = state.borrow_mut();
        restore_overrides(g, &mut st, None);
        let _ = st.sm.release(now);
        return;
    };

    // Hard safety watchdog: never stay trapped in `Finishing` under any circumstance.
    if elapsed_ms >= FINISHER_SAFETY_TIMEOUT_MS {
        let hostage = find_ped_any_state(g, hostage_addr, hostage_slot);
        if let Some(h) = hostage.as_ref() {
            if let Ok(hh) = h.handle() {
                state.borrow_mut().natives.set_collision(hh, true);
            }
        }
        let mut st = state.borrow_mut();
        restore_overrides(g, &mut st, hostage.as_ref());
        let _ = st.sm.complete_finisher(now);
        viper::log!("hostage-shield v{MOD_VERSION}: finisher safety timeout completed cleanly");
        return;
    }

    match kind {
        FinisherKind::Throw { power } => {
            if !impact_done {
                let Some(h) = find_live_ped(g, hostage_addr, hostage_slot) else {
                    let mut st = state.borrow_mut();
                    restore_overrides(g, &mut st, None);
                    let _ = st.sm.complete_finisher(now);
                    return;
                };
                let [right, fwd, _] = me.basis().unwrap_or([
                    Vec3::new(1.0, 0.0, 0.0),
                    Vec3::new(0.0, 1.0, 0.0),
                    Vec3::new(0.0, 0.0, 1.0),
                ]);
                let cam = g.gameplay_camera();
                let raw_look = camera::direction(cam.rotation);
                let look_h = f32_sqrt_approx(raw_look.x * raw_look.x + raw_look.y * raw_look.y);
                let look_dir = if look_h > 0.15 { raw_look } else { fwd };
                let player_vel = me.velocity().unwrap_or(Vec3::ZERO);
                let throw_vel = compute_throw_velocity(look_dir, player_vel, power);
                let throw_impulse = compute_throw_impulse(throw_vel, power);

                // 1. Detach hostage while keeping collision OFF for 1 frame so moving them cleanly
                //    out of the player's capsule never snags or bounces backward.
                {
                    let mut st = state.borrow_mut();
                    restore_overrides_ex(g, &mut st, Some(&h), false, false);
                }

                // 2. Place cleanly clear in front of the player and slightly off the ground,
                //    clear STAND_STILL, allow ragdoll, and IMMEDIATELY trigger GTA VI's real
                //    NaturalMotion ragdoll (`CTask439NMWrapper` -> `TASK_RAGDOLL 319`) so RAGE
                //    locomotion CANNOT overwrite our throw velocity! (Never call `flee_from`
                //    during flight!)
                let _ = h.clear_tasks();
                let _ = h.set_can_ragdoll(true);
                if let Ok(my_pos) = me.position() {
                    let release_pos = compute_throw_release_pos(my_pos, throw_vel, fwd);
                    let _ = h.entity().set_position(release_pos);
                }
                let ragdoll_started = nm_ragdoll::trigger_ragdoll(&h, THROW_RAGDOLL_MS);

                // 3. Wake physics and launch forward + upward with slight forward tumble spin!
                let _ = h.entity().activate_physics();
                let _ = h.entity().set_velocity(throw_vel);
                let _ = h.entity().apply_force(
                    Force::Impulse,
                    throw_impulse,
                    Vec3::new(0.0, 0.0, 0.40),
                    false,
                );
                let _ = nm_ragdoll::set_angular_velocity(
                    &h,
                    Vec3::new(right.x * 3.5, right.y * 3.5, 0.0),
                );

                let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_OK);
                let _ = g.notify(&format!("Hostage thrown ({})!", power.label()));
                viper::log!(
                    "hostage-shield v{MOD_VERSION}: launched hostage throw ({}, ragdoll={ragdoll_started}, vel=[{:.1},{:.1},{:.1}])",
                    power.label(),
                    throw_vel.x,
                    throw_vel.y,
                    throw_vel.z
                );

                {
                    let mut st = state.borrow_mut();
                    st.pending_throw = Some(PendingThrow {
                        throw_vel,
                        throw_impulse,
                        shove_dmg_applied: false,
                        collision_restored: false,
                    });
                    if let HostagePhase::Finishing {
                        impact_done: ref mut done,
                        impact_ms: ref mut ims,
                        ..
                    } = st.sm.phase
                    {
                        *done = true;
                        *ims = now;
                    }
                }
            } else {
                let since_launch = now.saturating_sub(impact_ms);
                let hostage = find_ped_any_state(g, hostage_addr, hostage_slot);

                // Re-enable full world collision on tick 1 now that the hostage is cleanly ahead
                // of the player's capsule, and sustain launch velocity across ticks 1..4 (~80 ms)
                // so post-detach / NM-ragdoll initialization never swallows the throw impulse!
                if let Some(h) = hostage.as_ref() {
                    let (need_coll, need_dmg, target_vel, target_imp) = {
                        let st = state.borrow();
                        match st.pending_throw {
                            Some(pt) => (
                                !pt.collision_restored,
                                !pt.shove_dmg_applied && since_launch >= THROW_SHOVE_DMG_DELAY_MS,
                                pt.throw_vel,
                                pt.throw_impulse,
                            ),
                            None => (false, false, Vec3::ZERO, Vec3::ZERO),
                        }
                    };
                    if need_coll {
                        if let Ok(hh) = h.handle() {
                            state.borrow_mut().natives.set_collision(hh, true);
                        }
                        if let Some(pt) = state.borrow_mut().pending_throw.as_mut() {
                            pt.collision_restored = true;
                        }
                    }
                    if since_launch <= THROW_LAUNCH_SUSTAIN_MS {
                        let cur_vel = h.velocity().unwrap_or(Vec3::ZERO);
                        if let Some(boost_vel) = compute_throw_sustain_velocity(cur_vel, target_vel)
                        {
                            let _ = h.entity().activate_physics();
                            let _ = h.entity().set_velocity(boost_vel);
                            let _ = h.entity().apply_force(
                                Force::Impulse,
                                target_imp * 0.45,
                                Vec3::new(0.0, 0.0, 0.40),
                                false,
                            );
                        }
                    }
                    if need_dmg {
                        if h.is_alive() && h.health().unwrap_or(0) > 25 {
                            apply_attributed_damage(h, 5, &me, WEAPON_HANDS_HASH);
                        }
                        if let Some(pt) = state.borrow_mut().pending_throw.as_mut() {
                            pt.shove_dmg_applied = true;
                        }
                    }
                }

                if since_launch >= THROW_FOLLOWTHROUGH_MS {
                    if let Some(h) = hostage.as_ref() {
                        if let Ok(hh) = h.handle() {
                            state.borrow_mut().natives.set_collision(hh, true);
                        }
                    }
                    arm_ik::clear();
                    let mut st = state.borrow_mut();
                    st.pending_throw = None;
                    let _ = st.sm.complete_finisher(now);
                } else {
                    let fade = 1.0 - (since_launch as f32 / THROW_FOLLOWTHROUGH_MS as f32).clamp(0.0, 1.0);
                    arm_ik::update_right_arm_finisher(
                        &me,
                        None,
                        arm_ik::RightArmPose::ThrowShove,
                        fade,
                        HOSTAGE_HOLD_OFFSET,
                    );
                }
            }
        }
        FinisherKind::Knockout { armed_strike } => {
            let hostage = find_live_ped(g, hostage_addr, hostage_slot);
            if !impact_done {
                let Some(h) = hostage else {
                    let mut st = state.borrow_mut();
                    restore_overrides(g, &mut st, None);
                    let _ = st.sm.complete_finisher(now);
                    return;
                };
                let head = bone_world_pos(&h, skel_bones::SKEL_HEAD);
                if elapsed_ms < KNOCKOUT_WINDUP_MS {
                    arm_ik::update(
                        &me,
                        &h,
                        now,
                        1.0,
                        HOSTAGE_HOLD_OFFSET,
                        bone_world_pos,
                    );
                    let t = (elapsed_ms as f32 / KNOCKOUT_WINDUP_MS as f32).clamp(0.25, 1.0);
                    arm_ik::update_right_arm_finisher(
                        &me,
                        head,
                        arm_ik::RightArmPose::KnockoutWindup,
                        t,
                        HOSTAGE_HOLD_OFFSET,
                    );
                    return;
                }
                if elapsed_ms < KNOCKOUT_IMPACT_MS {
                    arm_ik::update_right_arm_finisher(
                        &me,
                        head,
                        arm_ik::RightArmPose::KnockoutStrike,
                        1.0,
                        HOSTAGE_HOLD_OFFSET,
                    );
                    return;
                }

                // Impact frame: detach hostage, keep right-arm strike follow-through, and apply
                // non-lethal blunt melee damage + crisp upper-body knockout crumple!
                {
                    let mut st = state.borrow_mut();
                    restore_overrides_ex(g, &mut st, Some(&h), false, true);
                }
                arm_ik::update_right_arm_finisher(
                    &me,
                    head,
                    arm_ik::RightArmPose::KnockoutStrike,
                    1.0,
                    HOSTAGE_HOLD_OFFSET,
                );

                let _ = h.set_can_ragdoll(true);
                let _ = h.clear_tasks();
                let [right, fwd, _] = me.basis().unwrap_or([
                    Vec3::new(1.0, 0.0, 0.0),
                    Vec3::new(0.0, 1.0, 0.0),
                    Vec3::new(0.0, 0.0, 1.0),
                ]);

                // Nudge slightly out of the player's capsule so the ragdoll crumple doesn't snag.
                if let (Ok(my_pos), Ok(h_pos)) = (me.position(), h.position()) {
                    if my_pos.distance(h_pos) < 0.48 {
                        let sep = Vec3::new(
                            h_pos.x + fwd.x * 0.24 - right.x * 0.16,
                            h_pos.y + fwd.y * 0.24 - right.y * 0.16,
                            h_pos.z + 0.06,
                        );
                        let _ = h.entity().set_position(sep);
                    }
                }

                // Trigger real NaturalMotion ragdoll collapse so the hostage drops limp at your feet!
                let ragdoll_started = nm_ragdoll::trigger_ragdoll(&h, KNOCKOUT_RAGDOLL_MS);

                // Strictly non-lethal blunt melee strike: triggers real melee reaction + stun
                // while guaranteeing remaining HP >= KNOCKOUT_MIN_REMAINING_HP (never kills!).
                let pre_hp = h.health().unwrap_or(100);
                if let Some(dmg) = compute_knockout_damage(pre_hp) {
                    apply_attributed_damage(&h, dmg, &me, WEAPON_HANDS_HASH);
                }
                if h.is_alive() {
                    if let Ok(post_hp) = h.health() {
                        if post_hp > 0 && post_hp < KNOCKOUT_MIN_REMAINING_HP {
                            let _ = h.set_health(KNOCKOUT_MIN_REMAINING_HP);
                        }
                    }
                }

                let (slump_vel, head_imp) = compute_knockout_impulse(fwd, right);
                let _ = h.entity().activate_physics();
                let _ = h.entity().set_velocity(slump_vel);
                let _ = h.entity().apply_force(
                    Force::Impulse,
                    head_imp,
                    Vec3::new(0.0, 0.0, 0.55),
                    false,
                );
                // Keep them dazed/stunned where they drop once ragdoll settles instead of sprinting away.
                let _ = h.stand_still(Some(KNOCKOUT_STUN_MS));

                let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_OK);
                let msg = if armed_strike {
                    "Hostage pistol-whipped (knocked out)."
                } else {
                    "Hostage knocked out."
                };
                let _ = g.notify(msg);
                viper::log!(
                    "hostage-shield v{MOD_VERSION}: knocked out hostage (armed_strike={armed_strike} ragdoll={ragdoll_started} pre_hp={pre_hp} post_hp={:?} ds={:?})",
                    h.health().ok(),
                    h.death_state().ok()
                );

                if let HostagePhase::Finishing {
                    impact_done: ref mut done,
                    impact_ms: ref mut ims,
                    ..
                } = state.borrow_mut().sm.phase
                {
                    *done = true;
                    *ims = now;
                }
            } else {
                let since_impact = now.saturating_sub(impact_ms);
                if since_impact >= KNOCKOUT_FOLLOWTHROUGH_MS {
                    arm_ik::clear();
                    let _ = state.borrow_mut().sm.complete_finisher(now);
                } else {
                    let fade = 1.0 - (since_impact as f32 / KNOCKOUT_FOLLOWTHROUGH_MS as f32).clamp(0.0, 1.0);
                    arm_ik::update_right_arm_finisher(
                        &me,
                        None,
                        arm_ik::RightArmPose::KnockoutStrike,
                        fade,
                        HOSTAGE_HOLD_OFFSET,
                    );
                }
            }
        }
        FinisherKind::GunExecute {
            weapon_hash,
            needs_draw,
        } => {
            if !impact_done {
                // Keep gun triggers suppressed during the brief barrel-raise wind-up.
                controls::disable(g, controls::ATTACK);
                controls::disable(g, CTRL_ATTACK2);

                let Some(h) = find_live_ped(g, hostage_addr, hostage_slot) else {
                    let mut st = state.borrow_mut();
                    restore_overrides(g, &mut st, None);
                    let _ = st.sm.complete_finisher(now);
                    return;
                };
                let head_pos = bone_world_pos(&h, skel_bones::SKEL_HEAD)
                    .or_else(|| h.position().ok().map(|p| Vec3::new(p.x, p.y, p.z + 0.62)))
                    .unwrap_or(Vec3::ZERO);

                let windup_ms = if needs_draw {
                    GUN_EXECUTE_DRAW_WINDUP_MS
                } else {
                    GUN_EXECUTE_WINDUP_MS
                };
                if elapsed_ms < windup_ms {
                    arm_ik::update(
                        &me,
                        &h,
                        now,
                        1.0,
                        HOSTAGE_HOLD_OFFSET,
                        bone_world_pos,
                    );
                    let t = (elapsed_ms as f32 / windup_ms as f32).clamp(0.35, 1.0);
                    arm_ik::update_right_arm_finisher(
                        &me,
                        Some(head_pos),
                        arm_ik::RightArmPose::GunAimAtHead,
                        t,
                        HOSTAGE_HOLD_OFFSET,
                    );
                    let mut st = state.borrow_mut();
                    st.facial.pose.intensity = 1.0;
                    let _ = st.facial.apply_to_ped(&h, 0.5);
                    return;
                }

                // Detach hostage once right before the live gunshot so bullet collision, blood
                // splatter, and ragdoll headshot physics resolve cleanly on a free ped.
                if fire_retries == 0 {
                    {
                        let mut st = state.borrow_mut();
                        restore_overrides_ex(g, &mut st, Some(&h), false, true);
                    }
                    let _ = h.set_can_ragdoll(true);
                    let _ = h.clear_tasks();
                    let _ = h.entity().activate_physics();
                    if let (Ok(my_pos), Ok(h_pos), Ok([_, fwd, _])) =
                        (me.position(), h.position(), me.basis())
                    {
                        if my_pos.distance(h_pos) < 0.34 {
                            let sep = Vec3::new(
                                h_pos.x + fwd.x * 0.14,
                                h_pos.y + fwd.y * 0.14,
                                h_pos.z,
                            );
                            let _ = h.entity().set_position(sep);
                        }
                    }
                }

                let hand_pos = bone_world_pos(&me, skel_bones::SKEL_R_HAND).unwrap_or_else(|| {
                    let [right, fwd, up] = me.basis().unwrap_or([
                        Vec3::new(1.0, 0.0, 0.0),
                        Vec3::new(0.0, 1.0, 0.0),
                        Vec3::new(0.0, 0.0, 1.0),
                    ]);
                    me.position()
                        .map(|p| p + fwd * 0.22 + right * 0.12 + up * 0.54)
                        .unwrap_or(head_pos)
                });
                let player_fwd = me
                    .basis()
                    .map(|b| b[1])
                    .unwrap_or(Vec3::new(0.0, 1.0, 0.0));
                let (muzzle_from, through_head, shot_dir) =
                    compute_gun_execute_ray(hand_pos, head_pos, player_fwd);

                // 1. Fire directly through the player's actual equipped `CWeapon` for authentic
                //    muzzle flash, weapon gunshot report, slide kick, shell casing, and crime/wanted
                //    reaction. Retry up to `GUN_EXECUTE_MAX_FIRE_RETRIES` ticks if world-update is busy.
                let real_gun_fired = match me.fire_round_at(through_head) {
                    Ok(true) => true,
                    Ok(false) if fire_retries < GUN_EXECUTE_MAX_FIRE_RETRIES => {
                        arm_ik::update_right_arm_finisher(
                            &me,
                            Some(head_pos),
                            arm_ik::RightArmPose::GunAimAtHead,
                            1.0,
                            HOSTAGE_HOLD_OFFSET,
                        );
                        if let HostagePhase::Finishing {
                            fire_retries: ref mut retries,
                            ..
                        } = state.borrow_mut().sm.phase
                        {
                            *retries = retries.saturating_add(1);
                        }
                        return;
                    }
                    _ => false,
                };

                // 2. Fire guaranteed point-blank overshooting headshot bullet through `SKEL_HEAD`
                //    (audible when `fire_round_at` wasn't able to fire, silent backup tracer when
                //    the real gun already rang out so audio never doubles!).
                let script_bullet_fired = if let Ok(owner) = me.handle() {
                    state.borrow_mut().natives.shoot_bullet_ex(
                        muzzle_from,
                        through_head,
                        500,
                        weapon_hash,
                        owner,
                        !real_gun_fired,
                    )
                } else {
                    false
                };

                // 3. Apply sharp directional headshot impulse so the hostage snaps violently away
                //    from the shot instead of slumping straight down like a faint!
                let (vel_kick, head_imp) = compute_gun_execute_impulse(shot_dir);
                let _ = h.entity().set_velocity(vel_kick);
                let _ = h.entity().apply_force(
                    Force::Impulse,
                    head_imp,
                    Vec3::new(0.0, 0.0, 0.62),
                    false,
                );

                // 4. Kick right arm upward into gun recoil while releasing left arm cleanly.
                arm_ik::clear_left();
                arm_ik::update_right_arm_finisher(
                    &me,
                    Some(head_pos),
                    arm_ik::RightArmPose::GunRecoil,
                    1.0,
                    HOSTAGE_HOLD_OFFSET,
                );

                let _ = g.notify("Hostage executed.");
                viper::log!(
                    "hostage-shield v{MOD_VERSION}: fired gun execute (weapon={weapon_hash:#010x} real_gun={real_gun_fired} script_bullet={script_bullet_fired} retries={fire_retries})"
                );

                if let HostagePhase::Finishing {
                    impact_done: ref mut done,
                    impact_ms: ref mut ims,
                    ..
                } = state.borrow_mut().sm.phase
                {
                    *done = true;
                    *ims = now;
                }
            } else {
                let since_shot = now.saturating_sub(impact_ms);

                // Delayed lethal verification (90 ms after the live shot so blood, headshot
                // physics, and wanted reaction happen from the real bullet rather than a same-frame
                // silent `kill()`). Only intervenes if a high-HP / armored target somehow survived.
                if !verified_lethal && since_shot >= GUN_EXECUTE_VERIFY_DELAY_MS {
                    if let Some(h) = find_ped_any_state(g, hostage_addr, hostage_slot) {
                        let already_dead = h.death_state().is_ok_and(|d| d.is_dead())
                            || h.health().is_ok_and(|hp| hp <= 0);
                        if !already_dead {
                            apply_attributed_damage(&h, 500, &me, weapon_hash);
                            let still_alive = !h.death_state().is_ok_and(|d| d.is_dead())
                                && h.health().is_ok_and(|hp| hp > 0);
                            if still_alive {
                                let _ = h.kill();
                            }
                        }
                    }
                    if let HostagePhase::Finishing {
                        verified_lethal: ref mut vl,
                        ..
                    } = state.borrow_mut().sm.phase
                    {
                        *vl = true;
                    }
                }

                if since_shot >= GUN_EXECUTE_RECOIL_MS {
                    arm_ik::clear();
                    let _ = state.borrow_mut().sm.complete_finisher(now);
                } else {
                    let fade = 1.0 - (since_shot as f32 / GUN_EXECUTE_RECOIL_MS as f32).clamp(0.0, 1.0);
                    arm_ik::update_right_arm_finisher(
                        &me,
                        None,
                        arm_ik::RightArmPose::GunRecoil,
                        fade,
                        HOSTAGE_HOLD_OFFSET,
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Controller Polling (PS5 DualSense + Xbox XInput + GTA VI Native Controls)
// ---------------------------------------------------------------------------

fn read_native_controller_input(g: &Game<'_>, natives: &mut Natives) -> ControllerInput {
    ControllerInput {
        lb: ctrl_down(g, natives, CTRL_LB_HELD)
            || ctrl_down(g, natives, CTRL_OPEN_WHEEL_MENU)
            || ctrl_down(g, natives, CTRL_SELECT_WEAPON)
            || ctrl_down(g, natives, CTRL_FRONTEND_LB),
        rb: ctrl_down(g, natives, controls::COVER) || ctrl_down(g, natives, CTRL_FRONTEND_RB),
        face_y: ctrl_down(g, natives, controls::ENTER)
            || ctrl_down(g, natives, CTRL_FRONTEND_Y),
        // Note: intentionally excludes `INPUT_MELEE_ATTACK` (which shares R2/RT Shoot on pads!).
        face_b: ctrl_down(g, natives, controls::RELOAD)
            || ctrl_down(g, natives, CTRL_MELEE_ATTACK_LIGHT)
            || ctrl_down(g, natives, CTRL_FRONTEND_CANCEL),
        face_a: ctrl_down(g, natives, controls::SPRINT)
            || ctrl_down(g, natives, controls::FRONTEND_ACCEPT),
        face_x: ctrl_down(g, natives, controls::JUMP)
            || ctrl_down(g, natives, CTRL_MELEE_BLOCK)
            || ctrl_down(g, natives, CTRL_FRONTEND_X),
        dpad_right: ctrl_down(g, natives, controls::CONTEXT)
            || ctrl_down(g, natives, CTRL_FRONTEND_RIGHT),
        dpad_left: ctrl_down(g, natives, CTRL_DETONATE)
            || ctrl_down(g, natives, CTRL_FRONTEND_LEFT),
        dpad_up: ctrl_down(g, natives, controls::PHONE)
            || ctrl_down(g, natives, CTRL_FRONTEND_UP),
        dpad_down: ctrl_down(g, natives, CTRL_CHARACTER_WHEEL)
            || ctrl_down(g, natives, CTRL_HUD_SPECIAL)
            || ctrl_down(g, natives, CTRL_FRONTEND_DOWN),
        back: false,
        start: false,
    }
}

/// Suppresses GTA VI weapon-wheel, quick-holster, enter-vehicle, and cancel/melee controls during
/// `L1/LB + Triangle/Y` grab and its post-grab release tail so lifting `L1/LB` never flashes the
/// weapon wheel or holsters the player's gun. Never touches `INPUT_AIM` (L2/LT) or `INPUT_ATTACK`
/// (R2/RT).
fn suppress_lb_grab_controls(g: &Game<'_>, suppress_wheel: bool) {
    if suppress_wheel {
        controls::disable(g, CTRL_OPEN_WHEEL_MENU);
        controls::disable(g, CTRL_SELECT_WEAPON);
        controls::disable(g, CTRL_LB_HELD);
        controls::disable(g, CTRL_FRONTEND_LB);
    }
    controls::disable(g, controls::ENTER);
    controls::disable(g, CTRL_FRONTEND_Y);
    controls::disable(g, CTRL_FRONTEND_CANCEL);
    controls::disable(g, CTRL_GAME_MENU_CANCEL);
    controls::disable(g, controls::RELOAD);
    controls::disable(g, controls::JUMP);
    controls::disable(g, CTRL_MELEE_ATTACK_LIGHT);
    controls::disable(g, CTRL_MELEE_ATTACK_HEAVY);
    controls::disable(g, CTRL_MELEE_ATTACK_ALTERNATE);
    controls::disable(g, CTRL_MELEE_BLOCK);
    controls::disable(g, CTRL_MELEE_GRAPPLE);
}

/// Continuously suppresses the game's native bindings for our zero-conflict single-press hold
/// actions while holding a hostage (and during the brief post-action release tail) so pressing
/// `R1/RB` (Throw), `D-Pad Right` (Release), `D-Pad Up` (Knockout), or `D-Pad Down` (Execute)
/// never triggers Cover, Context, Phone, or Character Wheel — while leaving `L2` (Aim), `R2`
/// (Shoot), `Circle` (Reload), `Cross` (Sprint), and `L1` (Weapon Wheel) 100% free!
fn suppress_hold_pad_controls(g: &Game<'_>, preset: ControllerPreset) {
    match preset {
        ControllerPreset::SmartHold => {
            controls::disable(g, controls::COVER);
            controls::disable(g, CTRL_FRONTEND_RB);
            controls::disable(g, controls::CONTEXT);
            controls::disable(g, CTRL_CONTEXT_SECONDARY);
            controls::disable(g, CTRL_FRONTEND_RIGHT);
            controls::disable(g, controls::PHONE);
            controls::disable(g, CTRL_PHONE_UP);
            controls::disable(g, CTRL_FRONTEND_UP);
            controls::disable(g, CTRL_CHARACTER_WHEEL);
            controls::disable(g, CTRL_HUD_SPECIAL);
            controls::disable(g, CTRL_FRONTEND_DOWN);
        }
        ControllerPreset::Dpad => {
            controls::disable(g, controls::CONTEXT);
            controls::disable(g, CTRL_CONTEXT_SECONDARY);
            controls::disable(g, CTRL_FRONTEND_RIGHT);
            controls::disable(g, CTRL_DETONATE);
            controls::disable(g, CTRL_FRONTEND_LEFT);
            controls::disable(g, controls::PHONE);
            controls::disable(g, CTRL_PHONE_UP);
            controls::disable(g, CTRL_FRONTEND_UP);
            controls::disable(g, CTRL_CHARACTER_WHEEL);
            controls::disable(g, CTRL_HUD_SPECIAL);
            controls::disable(g, CTRL_FRONTEND_DOWN);
        }
        ControllerPreset::Off => {}
    }
}

fn has_nearby_ped_candidate(g: &Game<'_>, me: &Ped<'_>, max_range_m: f32) -> bool {
    let my_addr = me.entity().address();
    let Ok(my_pos) = me.position() else {
        return false;
    };
    let Ok(nearby) = g.nearby_peds(max_range_m + 0.5) else {
        return false;
    };
    for ped in nearby {
        let addr = ped.entity().address();
        if addr == my_addr || !ped.is_alive() {
            continue;
        }
        if ped.vehicle().ok().flatten().is_some() {
            continue;
        }
        if ped
            .position()
            .is_ok_and(|p| my_pos.distance(p) <= max_range_m)
        {
            return true;
        }
    }
    false
}

fn poll_controller_actions(g: &Game<'_>, state: &SharedState, now: u64) -> Result<()> {
    let (
        preset,
        is_holding,
        grab_range_m,
        suppress_until_ms,
        suppress_lb_until_release,
        hold_suppress_tail_until_ms,
        active_device,
    ) = {
        let st = state.borrow();
        (
            st.config.controller_preset,
            st.sm.is_holding(),
            st.config.grab_range_m(),
            st.chord_suppress_until_ms,
            st.suppress_lb_until_release,
            st.hold_suppress_tail_until_ms,
            st.active_device,
        )
    };

    if preset == ControllerPreset::Off {
        // Keep edge state clean if user disabled controller support.
        let mut st = state.borrow_mut();
        st.suppress_lb_until_release = false;
        st.pad_poll
            .poll(preset, ControllerInput::default(), is_holding, false, now);
        return Ok(());
    }

    let menu_blocking = viper::host::any_menu_blocking();
    let pad = pad::read_game_pad(now);
    let pad_input = ControllerInput::from_pad(&pad);
    let (raw_pad_input, raw_pad_connected) = read_game_pad_devices_input();
    let physical_pad = pad_input.merge(raw_pad_input);
    let pad_connected = pad.connected || raw_pad_connected;
    let pad_stick_or_trig = pad.left_trigger > 40
        || pad.right_trigger > 40
        || pad.left_stick_x.unsigned_abs() > 12_000
        || pad.left_stick_y.unsigned_abs() > 12_000;
    if physical_pad.any_pressed() || pad_stick_or_trig {
        state.borrow_mut().active_device = ActiveInputDevice::Controller;
    }

    // When a physical/game pad device is connected, read exclusively from hardware pad state
    // (`read_game_pad` + `PAD_DEVICES`) so keyboard `Q`/`E`/`Alt` keys never bleed into pad
    // actions and `CControl` disables never blind our button detector. Fall back to native
    // gameplay controls only if no pad device reports connected AND the user is in controller mode.
    let input = if pad_connected {
        physical_pad
    } else if active_device == ActiveInputDevice::Controller {
        let native_input = {
            let mut st = state.borrow_mut();
            read_native_controller_input(g, &mut st.natives)
        };
        physical_pad.merge(native_input)
    } else {
        physical_pad
    };

    // Release post-grab L1 suppression only once L1 is physically lifted AND the tail has elapsed.
    if suppress_lb_until_release && !input.lb && now >= suppress_until_ms {
        state.borrow_mut().suppress_lb_until_release = false;
    }

    // Suppress L1 weapon-wheel / grab controls during the post-grab release tail so lifting L1
    // right after grabbing never flashes the weapon wheel or quick-holsters your gun!
    if !menu_blocking && (now < suppress_until_ms || (suppress_lb_until_release && input.lb)) {
        suppress_lb_grab_controls(g, true);
    }

    // Continuously suppress conflicting single-press hold controls (Cover on R1/RB, Context /
    // Phone / Character Wheel on D-Pad) while holding a hostage and during the post-action tail.
    let suppress_hold_now =
        !menu_blocking && (is_holding || now < hold_suppress_tail_until_ms)
            && (pad_connected || active_device == ActiveInputDevice::Controller);
    if suppress_hold_now {
        suppress_hold_pad_controls(g, preset);
    }

    let action = {
        let mut st = state.borrow_mut();
        st.pad_poll
            .poll(preset, input, is_holding, menu_blocking, now)
    };

    // In `SmartHold` when idle on foot near a grabbable ped, suppress `L1` weapon-wheel &
    // enter-vehicle while holding `L1` so `L1/LB + Tri/Y` grabs cleanly without opening the wheel.
    if !menu_blocking && preset == ControllerPreset::SmartHold && !is_holding && input.lb {
        if let Ok(me) = g.player() {
            let able = {
                let mut st = state.borrow_mut();
                is_player_able_to_hold(g, &me, &mut st.natives)
            };
            if able && has_nearby_ped_candidate(g, &me, grab_range_m + FLEEING_GRAB_BONUS_M) {
                suppress_lb_grab_controls(g, true);
            }
        }
    }

    if let Some(act) = action {
        state.borrow_mut().active_device = ActiveInputDevice::Controller;
        if preset == ControllerPreset::SmartHold && !is_holding && act == ControllerAction::GrabOrRelease {
            let mut st = state.borrow_mut();
            st.chord_suppress_until_ms = now.saturating_add(CHORD_SUPPRESS_TAIL_MS);
            st.suppress_lb_until_release = true;
            suppress_lb_grab_controls(g, true);
        } else {
            state.borrow_mut().hold_suppress_tail_until_ms =
                now.saturating_add(HOLD_ACTION_SUPPRESS_TAIL_MS);
            suppress_hold_pad_controls(g, preset);
        }
        match act {
            ControllerAction::GrabOrRelease => {
                // Only attempt controller grab when on foot (avoid accidental D-Pad Right in cars).
                let can_act = is_holding
                    || g.player().is_ok_and(|me| {
                        let mut st = state.borrow_mut();
                        is_player_able_to_hold(g, &me, &mut st.natives)
                    });
                if can_act {
                    action_grab_or_release(g, state)?;
                }
            }
            ControllerAction::Throw => {
                if is_holding {
                    action_throw_hostage(g, state)?;
                }
            }
            ControllerAction::Knockout => {
                if is_holding {
                    action_knockout_hostage(g, state)?;
                }
            }
            ControllerAction::Execute => {
                if is_holding {
                    action_execute_hostage(g, state)?;
                }
            }
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Real-time 60Hz Hostage Hold & Controller Poll Tick Loop
// ---------------------------------------------------------------------------

fn apply_cop_hesitation(g: &Game<'_>, me: &Ped<'_>, hostage_addr: usize, st: &mut ModState, now: u64) {
    if now.saturating_sub(st.last_hesitation_scan_ms) < COP_HESITATION_SCAN_MS {
        return;
    }
    st.last_hesitation_scan_ms = now;

    let my_addr = me.entity().address();
    let Ok(nearby) = g.nearby_peds(COP_HESITATION_RADIUS_M) else {
        return;
    };

    for ped in nearby {
        let addr = ped.entity().address();
        if addr == my_addr || addr == hostage_addr || !ped.is_alive() {
            continue;
        }
        if ped.vehicle().ok().flatten().is_some() {
            continue;
        }
        let is_fighting = ped
            .task_of(TaskKind::FIGHT)
            .is_ok_and(|t| t.status(g).is_active());
        let is_hostile = is_fighting || ped_relationship_to(g, &ped, me) == Some(REL_HATE);
        if !is_hostile {
            continue;
        }

        let key = (addr, ped.entity().slot());
        if let Some(&last_ms) = st.hesitated_peds.get(&key) {
            if now.saturating_sub(last_ms) < COP_HESITATION_PER_PED_COOLDOWN_MS {
                continue;
            }
        }
        // Brief hesitation: force hostile ped to pause and face player for ~0.65s instead of spraying.
        let _ = ped.face(&me.entity(), Some(COP_HESITATION_PAUSE_MS));
        st.hesitated_peds.insert(key, now);
    }

    // Prune stale entries so map remains bounded.
    st.hesitated_peds
        .retain(|_, &mut ts| now.saturating_sub(ts) < COP_HESITATION_PER_PED_COOLDOWN_MS * 2);
}

/// Executes a clean hostage break-free / reversal once struggle reaches 100%:
/// detaches & restores overrides (keeping disarmed hostages unarmed!), separates the ped cleanly
/// from the player capsule, and makes tough/hostile hostages (such as police) square up to fight
/// back unarmed while civilians flee in panic.
fn trigger_hostage_reversal(
    g: &Game<'_>,
    state: &SharedState,
    me: &Ped<'_>,
    hostage: &Ped<'_>,
    elapsed_s: f32,
) {
    let now = g.now_ms();
    let (tough, disarmed, difficulty) = {
        let mut st = state.borrow_mut();
        let tough = st.resistance.tough_hostage;
        let disarmed = st.saved_overrides.as_ref().is_some_and(|s| s.disarmed);
        let diff = st.config.escape_difficulty;
        let _ = st.sm.release(now);
        restore_overrides(g, &mut st, Some(hostage));
        (tough, disarmed, diff)
    };

    if disarmed {
        // Ensure they remain unarmed on break-free so a disarmed cop reverses hand-to-hand.
        let _ = disarm_hostage(hostage);
    }

    let _ = hostage.clear_tasks();
    if let (Ok(my_pos), Ok(my_heading)) = (me.position(), me.heading()) {
        let sep = compute_hostage_anchor(my_pos, my_heading, 0.95, 0.0, 0.04);
        let _ = hostage.entity().set_position(sep);
        let [_, fwd, _] = math::basis(my_heading);
        let _ = hostage.entity().activate_physics();
        let _ = hostage
            .entity()
            .set_velocity(Vec3::new(fwd.x * 2.4, fwd.y * 2.4, 0.5));
    }

    if tough {
        let _ = hostage.fight(me);
        let _ = g.notify("Hostage broke free and reversed on you!");
    } else {
        let _ = hostage.flee_from(&me.entity());
        let _ = g.notify("The hostage broke free!");
    }
    let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_NO);
    viper::log!(
        "hostage-shield v{MOD_VERSION}: hostage reversed/broke free after {elapsed_s:.2}s (difficulty={}, tough={tough}, disarmed={disarmed})",
        difficulty.label()
    );
}

fn tick_hostage_hold(g: &Game<'_>, state: &SharedState) -> Result<Flow> {
    let now = g.now_ms();

    // Poll PS5 DualSense / Xbox / native gameplay controller shortcuts every frame.
    let _ = poll_controller_actions(g, state, now);

    // Advance any active Knockout / Gun Execution finisher sequence first.
    if state.borrow().sm.is_finishing() {
        tick_finisher(g, state, now);
        return Ok(Flow::Continue);
    }

    let held = {
        let mut st = state.borrow_mut();
        st.sm.tick(now);
        st.sm.held_target()
    };

    let Some((hostage_addr, hostage_slot, grabbed_ms)) = held else {
        let mut st = state.borrow_mut();
        clear_hold_prompt(g, &mut st);
        return Ok(Flow::Continue);
    };

    let Ok(me) = g.player() else {
        release_hostage_internal(g, state, false, None);
        return Ok(Flow::Continue);
    };

    if let Some(reason) = {
        let mut st = state.borrow_mut();
        player_hold_block_reason(g, &me, &mut st.natives, true)
    } {
        if reason == HoldBlockReason::InOrEnteringVehicle {
            viper::log!(
                "hostage-shield v{MOD_VERSION}: auto-released hostage (player entering/in vehicle)"
            );
            release_hostage_internal(g, state, true, Some("Hostage released."));
        } else {
            viper::log!("hostage-shield v{MOD_VERSION}: auto-released hostage ({reason:?})");
            release_hostage_internal(g, state, true, Some("Hostage escaped!"));
        }
        return Ok(Flow::Continue);
    }

    // Explicitly keep Aim (`L2`/`RMB`) and Shoot (`R2`/`LMB`) enabled while holding a hostage
    // (especially a police officer) so close-range cop proximity/surrender never locks out firing!
    if !viper::host::any_menu_blocking() {
        controls::enable(g, controls::AIM);
        controls::enable(g, CTRL_ACCURATE_AIM);
        controls::enable(g, controls::ATTACK);
        controls::enable(g, CTRL_ATTACK2);
    }

    let Some(hostage) = find_live_ped(g, hostage_addr, hostage_slot) else {
        release_hostage_internal(g, state, false, Some("Hostage lost."));
        return Ok(Flow::Continue);
    };

    let h_ds = hostage.death_state().unwrap_or(DeathState::Alive);
    let h_hp = hostage.health().ok();
    let h_in_veh = is_ped_in_or_entering_vehicle(g, &hostage);
    // Keep holding wounded-but-alive hostages (`Other(1..=3)` with `hp > 0`); only drop with
    // "Hostage is down." when they are genuinely downed, dying/dead, zero-HP, or in a vehicle.
    if !is_ped_death_state_up(h_ds, h_hp) || h_in_veh {
        viper::log!(
            "hostage-shield v{MOD_VERSION}: hostage down/unavailable (ds={h_ds:?} hp={:?} in_veh={h_in_veh})",
            h_hp
        );
        release_hostage_internal(g, state, false, Some("Hostage is down."));
        return Ok(Flow::Continue);
    }

    let elapsed_s = now.saturating_sub(grabbed_ms) as f32 * 0.001;
    let player_aiming = controls::pressed(g, controls::AIM);
    let player_sprinting = controls::pressed(g, controls::SPRINT);

    // 1. Advance escape-resistance struggle meter (`Off` never advances; `Hard` holds strong).
    let (difficulty, disarm_on_grab, tick_outcome) = {
        let mut st = state.borrow_mut();
        let diff = st.config.escape_difficulty;
        let disarm = st.config.disarm_on_grab;
        let out = st
            .resistance
            .advance(now, diff, player_aiming, player_sprinting);
        (diff, disarm, out)
    };
    match tick_outcome {
        EscapeOutcome::WarnStruggling => {
            pause_hold_prompt_for_toast(&mut state.borrow_mut(), now);
            let _ = g.notify("Hostage is struggling! Aim steady, throw, knock out, or execute!");
            let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_NO);
        }
        EscapeOutcome::BreakFreeAndReverse => {
            trigger_hostage_reversal(g, state, &me, &hostage, elapsed_s);
            return Ok(Flow::Continue);
        }
        EscapeOutcome::Hold => {}
    }

    // 2. Enforce hold every 200 ms (5 Hz): keep police/hostile AI from hijacking the hold,
    //    keep armed hostages disarmed, and resist premature native detach/tugs according to
    //    `EscapeDifficulty` instead of letting cops walk away on a single AI frame.
    let should_check = {
        let mut st = state.borrow_mut();
        if now.saturating_sub(st.last_hold_check_ms) >= HOLD_CHECK_INTERVAL_MS {
            st.last_hold_check_ms = now;
            true
        } else {
            false
        }
    };
    if should_check {
        let away = match (hostage.position(), me.position()) {
            (Ok(h), Ok(m)) => h.distance(m),
            _ => 0.0,
        };
        let drift = classify_hold_drift(away);
        if drift == HoldDriftAction::SeparatedRelease {
            viper::log!(
                "hostage-shield v{MOD_VERSION}: hostage separated ({away:.2} m away); released"
            );
            release_hostage_internal(g, state, false, Some("The hostage broke free."));
            return Ok(Flow::Continue);
        }

        // Re-assert pacification, neutral non-companion relationship group (`CIVMALE`, NOT
        // `PLAYER` so aiming/shooting other targets past a held cop is never blocked!), and
        // no-ragdoll so police dispatch AI cannot flip the cop hostile mid-hold.
        let _ = hostage.set_can_ragdoll(false);
        if let Some(grp) = held_hostage_group(g) {
            let _ = hostage.set_relationship_group(grp);
        }
        if let Ok(hh) = hostage.handle() {
            state
                .borrow_mut()
                .natives
                .set_blocking_of_non_temporary_events(hh, true);
        }

        // Keep disarmed hostages disarmed if a delayed draw/equip request fired right at grab.
        if disarm_on_grab
            && (hostage.is_armed().unwrap_or(false)
                || hostage.weapon_in_hand().ok().flatten().is_some())
        {
            let rep = disarm_hostage(&hostage);
            if rep.was_armed {
                if let Some(saved) = state.borrow_mut().saved_overrides.as_mut() {
                    saved.disarmed = true;
                }
                viper::log!(
                    "hostage-shield v{MOD_VERSION}: re-disarmed hostage during hold (removed={})",
                    rep.removed_count
                );
            }
        }

        match drift {
            HoldDriftAction::ResistedTug => {
                // Something (e.g. a police melee/arrest/cover task or physics bump) pulled the
                // hostage past `HOLD_LOST_M`. Resist it based on `EscapeDifficulty` and re-lock!
                let tug_outcome = state.borrow_mut().resistance.on_resisted_tug(now, difficulty);
                match tug_outcome {
                    EscapeOutcome::BreakFreeAndReverse => {
                        trigger_hostage_reversal(g, state, &me, &hostage, elapsed_s);
                        return Ok(Flow::Continue);
                    }
                    EscapeOutcome::WarnStruggling => {
                        pause_hold_prompt_for_toast(&mut state.borrow_mut(), now);
                        let _ = g.notify("Hostage is struggling! Aim steady, throw, knock out, or execute!");
                        let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_NO);
                    }
                    EscapeOutcome::Hold => {}
                }
                let _ = hostage.clear_tasks();
                let _ = hostage.entity().set_velocity(Vec3::ZERO);
                if let (Ok(my_pos), Ok(my_heading)) = (me.position(), me.heading()) {
                    let snap_pos = compute_hostage_anchor(
                        my_pos,
                        my_heading,
                        HOSTAGE_HOLD_OFFSET.y,
                        HOSTAGE_HOLD_OFFSET.x,
                        HOSTAGE_HOLD_OFFSET.z,
                    );
                    let _ = hostage.entity().set_position(snap_pos);
                    let _ = hostage.entity().set_heading(my_heading);
                }
                if let (Ok(hh), Ok(mh)) = (hostage.handle(), me.handle()) {
                    let mut st = state.borrow_mut();
                    st.natives.clear_ped_events(hh);
                    st.natives.set_collision(hh, false);
                    st.natives.attach(hh, mh, 0, HOSTAGE_HOLD_OFFSET, Vec3::ZERO);
                }
                let _ = hostage.stand_still(None);
                viper::log!(
                    "hostage-shield v{MOD_VERSION}: resisted hostage tug ({away:.2} m, difficulty={}, struggle={:.2})",
                    difficulty.label(),
                    state.borrow().resistance.struggle
                );
            }
            HoldDriftAction::SnapReattach => {
                // A running/crouching police officer drifted out of the tight hold slot (`0.85..1.45 m`)
                // due to police dispatch/cover locomotion. Immediately zero momentum and re-lock
                // cleanly into the hold slot without penalizing escape resistance.
                let _ = hostage.clear_tasks();
                let _ = hostage.entity().set_velocity(Vec3::ZERO);
                if let (Ok(my_pos), Ok(my_heading)) = (me.position(), me.heading()) {
                    let snap_pos = compute_hostage_anchor(
                        my_pos,
                        my_heading,
                        HOSTAGE_HOLD_OFFSET.y,
                        HOSTAGE_HOLD_OFFSET.x,
                        HOSTAGE_HOLD_OFFSET.z,
                    );
                    let _ = hostage.entity().set_position(snap_pos);
                    let _ = hostage.entity().set_heading(my_heading);
                }
                if let (Ok(hh), Ok(mh)) = (hostage.handle(), me.handle()) {
                    let mut st = state.borrow_mut();
                    st.natives.clear_ped_events(hh);
                    st.natives.set_collision(hh, false);
                    st.natives.attach(hh, mh, 0, HOSTAGE_HOLD_OFFSET, Vec3::ZERO);
                }
                let _ = hostage.stand_still(None);
            }
            HoldDriftAction::InSlot => {
                // Stop ANY police dispatch, cover, crouch, flee, or movement task that preempted
                // `STAND_STILL` (never blindly restart tasks while `STAND_STILL` is cleanly active).
                let stand_still_active = hostage
                    .task_of(TaskKind::STAND_STILL)
                    .is_ok_and(|t| t.status(g).is_active());
                let hostile_or_move_task = hostage
                    .task_of(TaskKind::FIGHT)
                    .is_ok_and(|t| t.status(g).is_active())
                    || hostage
                        .task_of(TaskKind::FLEE)
                        .is_ok_and(|t| t.status(g).is_active())
                    || hostage
                        .task_of(TaskKind::SHOOT)
                        .is_ok_and(|t| t.status(g).is_active())
                    || hostage
                        .task_of(TaskKind::GO_TO_ENTITY)
                        .is_ok_and(|t| t.status(g).is_active())
                    || hostage
                        .task_of(TaskKind::GO_TO)
                        .is_ok_and(|t| t.status(g).is_active())
                    || hostage
                        .task_of(TaskKind::GO_STRAIGHT_TO)
                        .is_ok_and(|t| t.status(g).is_active())
                    || hostage
                        .task_of(TaskKind::FOLLOW)
                        .is_ok_and(|t| t.status(g).is_active())
                    || hostage
                        .task_of(TaskKind::WANDER)
                        .is_ok_and(|t| t.status(g).is_active());
                let rel_speed = match (hostage.velocity(), me.velocity()) {
                    (Ok(hv), Ok(mv)) => {
                        let d = hv - mv;
                        arm_ik::sqrt_f32(d.x * d.x + d.y * d.y)
                    }
                    _ => 0.0,
                };
                if hostage_needs_task_reset(stand_still_active, hostile_or_move_task, rel_speed) {
                    if let Ok(hh) = hostage.handle() {
                        state.borrow_mut().natives.clear_ped_events(hh);
                    }
                    let _ = hostage.clear_tasks();
                    let _ = hostage.entity().set_velocity(Vec3::ZERO);
                    let _ = hostage.stand_still(None);
                }
            }
            HoldDriftAction::SeparatedRelease => {}
        }
    }

    // 3. Wrap Jason's / Lucia's left arm smoothly around the hostage's neck/upper chest via the
    //    frame-synchronized `crSkeleton_UpdateObjects` detour (anatomically clamped & smoothly
    //    blended out on player sprint/stumble or running-hostage lag; right arm untouched).
    arm_ik::update(&me, &hostage, now, elapsed_s, HOSTAGE_HOLD_OFFSET, bone_world_pos);

    // 4. Frightened face on the hostage.
    {
        let mut st = state.borrow_mut();
        st.facial.pose.intensity = 0.85 + 0.15 * smooth_pulse(frac01(elapsed_s * 2.2));
        let _ = st.facial.apply_to_ped(&hostage, elapsed_s);
    }

    // 5. Human shield damage absorption & nearby hostile hesitation.
    let (shield_enabled, transfer, hit_outcome) = {
        let mut st = state.borrow_mut();
        sync_shield_multiplier(&me, &mut st);
        let shield_on = st.config.human_shield_absorption;
        let cur_hp = me.entity().health().ok().map(|(hp, _)| hp);
        let took_hit = matches!((st.last_player_hp, cur_hp), (Some(prev), Some(now_hp)) if now_hp + 1.0 <= prev);
        let transfer = match (st.last_player_hp, cur_hp) {
            (Some(prev), Some(now_hp)) if now_hp < prev => {
                compute_shield_damage_transfer(prev - now_hp, shield_on, true)
            }
            _ => None,
        };
        if let Some(hp) = cur_hp {
            st.last_player_hp = Some(hp);
        }
        let hit_out = if took_hit {
            st.resistance.on_player_hit(difficulty)
        } else {
            EscapeOutcome::Hold
        };
        (shield_on, transfer, hit_out)
    };

    if let Some(t) = transfer {
        if let Ok((cur_hp, max_hp)) = me.entity().health() {
            let restored = (cur_hp + t.restore_player_hp).min(max_hp) as i32;
            let _ = me.set_health(restored);
            state.borrow_mut().last_player_hp = Some(restored as f32);
        }
        let _ = hostage.damage(t.hostage_damage);
    }

    match hit_outcome {
        EscapeOutcome::WarnStruggling => {
            pause_hold_prompt_for_toast(&mut state.borrow_mut(), now);
            let _ = g.notify("Hostage is struggling! Aim steady, throw, knock out, or execute!");
            let _ = audio::play_frontend(g, MENU_SOUNDS, SOUND_NO);
        }
        EscapeOutcome::BreakFreeAndReverse => {
            trigger_hostage_reversal(g, state, &me, &hostage, elapsed_s);
            return Ok(Flow::Continue);
        }
        EscapeOutcome::Hold => {}
    }

    if shield_enabled {
        let mut st = state.borrow_mut();
        apply_cop_hesitation(g, &me, hostage_addr, &mut st, now);
    }

    // 6. Keep the live device-aware button prompt synced (automatically shows `Execute (Gun)`
    //    when a firearm is equipped, and adapts to Keyboard vs PS5/Xbox controller!).
    {
        let mut st = state.borrow_mut();
        update_hold_prompt(g, &me, &mut st, now);
    }

    Ok(Flow::Continue)
}

fn ensure_tick_loop(g: &Game<'_>, state: &SharedState) {
    if state.borrow().tick_task.is_some() {
        return;
    }
    let st_cl = Rc::clone(state);
    let id = g.every(TICK_INTERVAL_MS, move |g| tick_hostage_hold(g, &st_cl));
    state.borrow_mut().tick_task = Some(id);
}

// ---------------------------------------------------------------------------
// Standardized In-Game Mod Menu (`Hostage Shield`)
// ---------------------------------------------------------------------------

struct HostageMenu {
    state: SharedState,
    last_refresh_ms: u64,
}

impl HostageMenu {
    fn new(state: SharedState) -> Self {
        Self {
            state,
            last_refresh_ms: 0,
        }
    }

    fn build_rows(&self) -> Vec<Row> {
        let st = self.state.borrow();
        let cfg = st.config;
        let holding = st.sm.is_holding();

        let status_val = if holding {
            if st.resistance.is_struggling() {
                "Holding (Struggling!)"
            } else if st.saved_overrides.as_ref().is_some_and(|s| s.disarmed) {
                "Holding (Disarmed)"
            } else {
                st.sm.status_label()
            }
        } else {
            st.sm.status_label()
        };
        let KeyNames {
            grab: h,
            throw: j,
            knockout: k,
            execute: x,
        } = &st.keys;
        let grab_label = if holding {
            match cfg.controller_preset.release_hint() {
                Some(pad) => format!("Release Hostage ({h} / {pad})"),
                None => format!("Release Hostage ({h})"),
            }
        } else {
            match cfg.controller_preset.grab_hint() {
                Some(pad) => format!("Grab Hostage ({h} / {pad})"),
                None => format!("Grab Hostage ({h})"),
            }
        };
        let throw_label = match cfg.controller_preset.throw_hint() {
            Some(pad) => format!("Throw Hostage ({j} / {pad})"),
            None => format!("Throw Hostage ({j})"),
        };
        let knockout_label = match cfg.controller_preset.knockout_hint() {
            Some(pad) => format!("Knockout Hostage ({k} / {pad})"),
            None => format!("Knockout Hostage ({k})"),
        };
        let execute_label = match cfg.controller_preset.execute_hint() {
            Some(pad) => format!("Execute with Gun ({x} / {pad})"),
            None => format!("Execute with Gun ({x})"),
        };
        let controller_desc = match cfg.controller_preset {
            ControllerPreset::SmartHold => {
                "PS5 & Xbox: L1/LB + Tri/Y (Grab), R1/RB (Throw), D-Right (Release), D-Up (Knockout), D-Down (Execute Gun). Zero L1 weapon-wheel conflict."
            }
            ControllerPreset::Dpad => {
                "PS5 & Xbox: D-Right (Grab/Release), D-Left (Throw), D-Up (Knockout), D-Down (Execute Gun)."
            }
            ControllerPreset::Off => {
                "Controller shortcuts disabled. Cycle to enable PS5 / Xbox presets."
            }
        };

        alloc::vec![
            Row::action("Status")
                .detail(status_val)
                .description("Live hostage shield state. Works anywhere in freeroam."),
            Row::action(grab_label)
                .description("Grab the closest human ped on foot, or release your current hostage."),
            Row::action(throw_label)
                .description("Shove and launch your held hostage forward into enemies or out of the way."),
            Row::action(knockout_label)
                .description("Non-lethal pistol-whip or elbow strike to knock your hostage out cold while keeping them alive."),
            Row::action(execute_label)
                .description("Requires a gun: raises your barrel to the hostage's head and fires a lethal headshot."),
            Row::toggle("Disarm Hostage on Grab", cfg.disarm_on_grab)
                .description("Drops and strips an armed hostage's weapons on grab so police cannot pull a gun on you."),
            Row::action("Escape Difficulty")
                .detail(cfg.escape_difficulty.label())
                .description(cfg.escape_difficulty.description()),
            Row::action("Controller Controls")
                .detail(cfg.controller_preset.label())
                .description(controller_desc),
            Row::toggle("Human Shield Damage Absorption", cfg.human_shield_absorption)
                .description("Transfers frontal bullet hits onto your hostage and makes nearby cops hesitate."),
            Row::toggle("Protect Partner (Jason/Lucia)", cfg.protect_partner)
                .description("Never accidentally grab your partner Jason or Lucia as a hostage."),
            Row::action("Grab Range")
                .detail(cfg.grab_range_label())
                .description("Maximum distance to grab a nearby human ped (2.5m / 3.5m / 4.5m)."),
            Row::action("Throw Power")
                .detail(cfg.throw_power.label())
                .description("Shove velocity when throwing a hostage (Normal / Strong / Light)."),
        ]
    }
}

impl MenuHandler for HostageMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        self.last_refresh_ms = g.now_ms();
        let title = format!("Hostage Shield v{MOD_VERSION}");
        Ok(Page::new(PAGE_MAIN, title, self.build_rows()))
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, ev: Event) -> Result<()> {
        let Event::Selected {
            page: PAGE_MAIN,
            row,
        } = ev
        else {
            return Ok(());
        };

        match row {
            ROW_STATUS => {}
            ROW_GRAB_RELEASE => {
                action_grab_or_release(g, &self.state)?;
            }
            ROW_THROW => {
                action_throw_hostage(g, &self.state)?;
            }
            ROW_KNOCKOUT => {
                action_knockout_hostage(g, &self.state)?;
            }
            ROW_EXECUTE => {
                action_execute_hostage(g, &self.state)?;
            }
            ROW_DISARM_ON_GRAB => {
                let mut st = self.state.borrow_mut();
                st.config.disarm_on_grab = !st.config.disarm_on_grab;
                st.save_store(g);
            }
            ROW_ESCAPE_DIFFICULTY => {
                let mut st = self.state.borrow_mut();
                st.config.escape_difficulty = st.config.escape_difficulty.cycle();
                if st.config.escape_difficulty == EscapeDifficulty::Off {
                    st.resistance.struggle = 0.0;
                    st.resistance.warned = false;
                }
                st.save_store(g);
            }
            ROW_CONTROLLER_PRESET => {
                let mut st = self.state.borrow_mut();
                st.config.controller_preset = st.config.controller_preset.cycle();
                st.save_store(g);
            }
            ROW_SHIELD_ABSORB => {
                let mut st = self.state.borrow_mut();
                st.config.human_shield_absorption = !st.config.human_shield_absorption;
                if let Ok(me) = g.player() {
                    sync_shield_multiplier(&me, &mut st);
                }
                st.save_store(g);
            }
            ROW_PROTECT_PARTNER => {
                let mut st = self.state.borrow_mut();
                st.config.protect_partner = !st.config.protect_partner;
                st.save_store(g);
            }
            ROW_GRAB_RANGE => {
                let mut st = self.state.borrow_mut();
                st.config.cycle_grab_range();
                st.save_store(g);
            }
            ROW_THROW_POWER => {
                let mut st = self.state.borrow_mut();
                st.config.throw_power = st.config.throw_power.cycle();
                st.save_store(g);
            }
            _ => {}
        }

        if let Some(p) = menu.page_mut() {
            p.set_rows(self.build_rows());
        }
        Ok(())
    }

    fn tick(&mut self, g: &Game<'_>, menu: &mut Menu) {
        let now = g.now_ms();
        if now.saturating_sub(self.last_refresh_ms) >= MENU_REFRESH_MS {
            self.last_refresh_ms = now;
            if let Some(p) = menu.page_mut() {
                p.set_rows(self.build_rows());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// VIper Mod Registration
// ---------------------------------------------------------------------------

fn register(m: &mut Mod) {
    let state: SharedState = Rc::new(RefCell::new(ModState::new()));

    // Standardized Mod Menu (auto-assigned free F5–F12 key by VIper Launcher).
    m.mod_menu(HostageMenu::new(Rc::clone(&state)));

    // Dedicated rebindable hotkeys (auto-seeded into `mods/viper_hostage_shield.toml`). The
    // one-time move off the old Alt+H / Alt+J / Alt+X defaults runs first, so a moved key works
    // from this start on.
    let keys = hotkeys::load_and_migrate();
    {
        let label = |a: &str, d: &str| hotkeys::key_label(hotkeys::key_now(m, keys.as_ref(), a), d);
        state.borrow_mut().keys = KeyNames {
            grab: label("grab_hostage", DEFAULT_KEY_GRAB),
            throw: label("throw_hostage", DEFAULT_KEY_THROW),
            knockout: label("knockout_hostage", DEFAULT_KEY_KNOCKOUT),
            execute: label("execute_hostage", DEFAULT_KEY_EXECUTE),
        };
    }
    {
        let st = Rc::clone(&state);
        hotkeys::action_now(m, keys.as_ref(), "grab_hostage", Chord::new(Key::D2), move |g| {
            st.borrow_mut().active_device = ActiveInputDevice::Keyboard;
            action_grab_or_release(g, &st)
        });
    }
    {
        let st = Rc::clone(&state);
        hotkeys::action_now(m, keys.as_ref(), "throw_hostage", Chord::new(Key::D3), move |g| {
            st.borrow_mut().active_device = ActiveInputDevice::Keyboard;
            action_throw_hostage(g, &st)
        });
    }
    {
        let st = Rc::clone(&state);
        hotkeys::action_now(m, keys.as_ref(), "execute_hostage", Chord::new(Key::D4), move |g| {
            st.borrow_mut().active_device = ActiveInputDevice::Keyboard;
            action_execute_hostage(g, &st)
        });
    }
    {
        let st = Rc::clone(&state);
        hotkeys::action_now(m, keys.as_ref(), "knockout_hostage", Chord::new(Key::D5), move |g| {
            st.borrow_mut().active_device = ActiveInputDevice::Keyboard;
            action_knockout_hostage(g, &st)
        });
    }

    // On world entry: seed default keybindings into TOML, load persisted settings, and start poll loop.
    {
        let st = Rc::clone(&state);
        m.on_start(move |g| {
            #[cfg(not(test))]
            ensure_launcher_keybindings_seeded();
            st.borrow_mut().load_store(g);
            ensure_tick_loop(g, &st);
            let preset = st.borrow().config.controller_preset.label();
            let k = &st.borrow().keys;
            viper::log!(
                "hostage-shield v{MOD_VERSION}: ready ({} grab/release, {} throw, {} knockout, {} execute gun; controller={preset})",
                k.grab,
                k.throw,
                k.knockout,
                k.execute
            );
            Ok(())
        });
    }

    // On hot-reload unload: cleanly release hostage and restore all ped/player overrides.
    {
        let st = Rc::clone(&state);
        m.on_unload(move |g| {
            release_hostage_internal(g, &st, true, None);
            let mut s = st.borrow_mut();
            s.sm.force_reset();
            s.tick_task = None;
            viper::log!("hostage-shield v{MOD_VERSION}: unloaded cleanly");
            Ok(())
        });
    }
}

// ---------------------------------------------------------------------------
// Host Unit Tests (`cargo test --lib --target aarch64-apple-darwin`)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use core::f32::consts::{FRAC_PI_2, PI};

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn hostage_anchor_north_and_rotated_headings() {
        let origin = Vec3::new(10.0, 20.0, 5.0);

        // Heading 0 = North (+Y), right = +X.
        let north = compute_hostage_anchor(origin, 0.0, 0.68, 0.0, 0.0);
        assert!(approx(north.x, 10.0, 1e-4));
        assert!(approx(north.y, 20.68, 1e-4));
        assert!(approx(north.z, 5.0, 1e-4));

        // Heading +PI/2 = West (-X), right = +Y.
        let west = compute_hostage_anchor(origin, FRAC_PI_2, 0.68, 0.0, 0.0);
        assert!(approx(west.x, 9.32, 1e-4));
        assert!(approx(west.y, 20.0, 1e-4));

        // Heading PI = South (-Y).
        let south = compute_hostage_anchor(origin, PI, 0.68, 0.0, 0.0);
        assert!(approx(south.x, 10.0, 1e-4));
        assert!(approx(south.y, 19.32, 1e-4));

        // A lateral and a height offset move along right and up.
        let off = compute_hostage_anchor(origin, 0.0, HOSTAGE_FORWARD_OFFSET_M, -0.14, -0.05);
        assert!(approx(off.x, 9.86, 1e-4));
        assert!(approx(off.y, 20.68, 1e-4));
        assert!(approx(off.z, 4.95, 1e-4));
    }

    #[test]
    fn state_machine_full_lifecycle_transitions() {
        let mut sm = HostageStateMachine::default();
        assert_eq!(sm.phase(), HostagePhase::Idle);
        assert_eq!(sm.status_label(), "Ready");
        assert!(!sm.is_holding());

        // Idle -> Holding
        assert!(sm.grab(0x1234, 7, 1000));
        assert!(sm.is_holding());
        assert_eq!(sm.status_label(), "Holding Hostage");
        assert_eq!(sm.held_target(), Some((0x1234, 7, 1000)));
        // Cannot double-grab while holding
        assert!(!sm.grab(0x5678, 8, 1050));

        // Holding -> Thrown -> Idle after cooldown
        assert_eq!(sm.throw(1500), Some((0x1234, 7)));
        assert_eq!(sm.phase(), HostagePhase::Thrown { ended_ms: 1500 });
        assert!(!sm.is_holding());
        assert!(!sm.grab(0x5678, 8, 1600)); // still in 350ms post-action cooldown
        assert_eq!(sm.tick(1850), HostagePhase::Idle);

        // Idle -> Holding -> Finishing(GunExecute) -> Executed -> Idle
        assert!(sm.grab(0x2222, 9, 1900));
        // Unarmed gun execute is strictly rejected and keeps Holding intact.
        assert_eq!(sm.start_gun_execute(None, false, 2000), None);
        assert!(sm.is_holding());
        // Armed gun execute transitions cleanly through Finishing -> Executed -> Idle.
        assert_eq!(
            sm.start_gun_execute(Some(0x1B06_D571), false, 2100),
            Some((0x2222, 9, 0x1B06_D571))
        );
        assert!(sm.is_finishing());
        assert!(!sm.is_holding());
        assert_eq!(sm.status_label(), "Executing (Gun)...");
        assert_eq!(
            sm.complete_finisher(2380),
            Some((
                0x2222,
                9,
                FinisherKind::GunExecute {
                    weapon_hash: 0x1B06_D571,
                    needs_draw: false,
                }
            ))
        );
        assert_eq!(sm.phase(), HostagePhase::Executed { ended_ms: 2380 });
        assert_eq!(sm.tick(2550), HostagePhase::Idle);

        // Idle -> Holding -> Finishing(Knockout) -> KnockedOut -> Idle
        assert!(sm.grab(0x2555, 12, 2600));
        assert_eq!(sm.start_knockout(true, 2700), Some((0x2555, 12)));
        assert!(sm.is_finishing());
        assert_eq!(sm.status_label(), "Knocking Out...");
        assert_eq!(
            sm.complete_finisher(2960),
            Some((0x2555, 12, FinisherKind::Knockout { armed_strike: true }))
        );
        assert_eq!(sm.phase(), HostagePhase::KnockedOut { ended_ms: 2960 });
        assert!(!sm.can_grab(3050)); // still in 150ms post-action cooldown
        assert_eq!(sm.tick(3120), HostagePhase::Idle);

        // Idle -> Holding -> Released -> Idle
        assert!(sm.grab(0x3333, 10, 3200));
        assert_eq!(sm.release(3500), Some((0x3333, 10)));
        assert_eq!(sm.phase(), HostagePhase::Released { ended_ms: 3500 });
        assert_eq!(sm.tick(3900), HostagePhase::Idle);

        // Force reset from Holding
        assert!(sm.grab(0x4444, 11, 4000));
        sm.force_reset();
        assert_eq!(sm.phase(), HostagePhase::Idle);
    }

    #[test]
    fn partner_protection_and_eligibility_filtering() {
        // Eligible human ped within range.
        assert!(is_ped_eligible_for_grab(
            false, true, true, false, false, true, 2.2, 3.5
        ));
        // Player itself rejected.
        assert!(!is_ped_eligible_for_grab(
            true, true, true, false, false, true, 0.0, 3.5
        ));
        // Dead ped rejected.
        assert!(!is_ped_eligible_for_grab(
            false, false, true, false, false, true, 1.5, 3.5
        ));
        // Animal / non-human rejected.
        assert!(!is_ped_eligible_for_grab(
            false, true, false, false, false, true, 1.5, 3.5
        ));
        // Ped in vehicle rejected.
        assert!(!is_ped_eligible_for_grab(
            false, true, true, true, false, true, 1.5, 3.5
        ));
        // Out of range rejected.
        assert!(!is_ped_eligible_for_grab(
            false, true, true, false, false, true, 3.6, 3.5
        ));
        // Partner rejected when protect_partner is On.
        assert!(!is_ped_eligible_for_grab(
            false, true, true, false, true, true, 1.8, 3.5
        ));
        // Partner allowed when protect_partner is Off.
        assert!(is_ped_eligible_for_grab(
            false, true, true, false, true, false, 1.8, 3.5
        ));
    }

    #[test]
    fn human_shield_damage_transfer_math() {
        // Disabled or dead hostage -> no transfer.
        assert_eq!(compute_shield_damage_transfer(20.0, false, true), None);
        assert_eq!(compute_shield_damage_transfer(20.0, true, false), None);
        assert_eq!(compute_shield_damage_transfer(0.0, true, true), None);

        // 20 HP drop with shield on: 65% restored to player (13.0), 85% of that transferred (~11 HP).
        let t = compute_shield_damage_transfer(20.0, true, true).expect("should transfer");
        assert!(approx(t.restore_player_hp, 13.0, 1e-4));
        assert_eq!(t.hostage_damage, 11);

        // Small grazing hit still transfers at least 1 HP.
        let small = compute_shield_damage_transfer(1.5, true, true).expect("small transfer");
        assert!(small.restore_player_hp > 0.9);
        assert!(small.hostage_damage >= 1);
    }

    #[test]
    fn throw_velocity_presets_and_direction() {
        let dir_north = Vec3::new(0.0, 1.0, -0.3);
        let stationary = Vec3::ZERO;

        let light = compute_throw_velocity(dir_north, stationary, ThrowPower::Light);
        let normal = compute_throw_velocity(dir_north, stationary, ThrowPower::Normal);
        let strong = compute_throw_velocity(dir_north, stationary, ThrowPower::Strong);

        assert!(approx(light.x, 0.0, 1e-4));
        assert!(approx(light.y, 7.5, 1e-3));
        assert!(approx(light.z, 2.2, 1e-3));

        assert!(normal.y > light.y && strong.y > normal.y);
        assert!(normal.z > light.z && strong.z > normal.z);

        // Diagonal look direction gets normalized horizontally + inherits 45% of player velocity.
        let diag = Vec3::new(3.0, 4.0, 0.0); // (0.6, 0.8)
        let running = Vec3::new(2.0, 0.0, 0.0);
        let vel = compute_throw_velocity(diag, running, ThrowPower::Normal);
        assert!(approx(vel.x, 0.6 * 11.5 + 0.9, 1e-2));
        assert!(approx(vel.y, 0.8 * 11.5, 1e-2));
    }

    #[test]
    fn toml_keybind_seeding_preserves_user_rebinds() {
        // Fresh empty file seeds all 4 hotkeys.
        let seeded = seed_missing_keybindings_toml("").expect("should seed fresh file");
        let (cfg, _) = Config::parse(&seeded);
        assert_eq!(cfg.get("keys.grab_hostage"), Some("2"));
        assert_eq!(cfg.get("keys.throw_hostage"), Some("3"));
        assert_eq!(cfg.get("keys.execute_hostage"), Some("4"));
        assert_eq!(cfg.get("keys.knockout_hostage"), Some("5"));

        // Re-running on already seeded file is a no-op.
        assert!(seed_missing_keybindings_toml(&seeded).is_none());

        // Existing user rebind + menu key + [mod] settings are preserved verbatim.
        let custom = "[keys]\nmenu = \"F7\"\ngrab_hostage = \"Ctrl+G\"\n\n[mod]\nfoo = \"bar\"\n";
        let updated = seed_missing_keybindings_toml(custom).expect("should fill missing keys");
        let (cfg2, _) = Config::parse(&updated);
        assert_eq!(cfg2.get("keys.menu"), Some("F7"));
        assert_eq!(cfg2.get("keys.grab_hostage"), Some("Ctrl+G"));
        assert_eq!(cfg2.get("keys.throw_hostage"), Some(DEFAULT_KEY_THROW));
        assert_eq!(cfg2.get("keys.execute_hostage"), Some(DEFAULT_KEY_EXECUTE));
        assert_eq!(cfg2.get("keys.knockout_hostage"), Some(DEFAULT_KEY_KNOCKOUT));
        assert_eq!(cfg2.get("mod.foo"), Some("bar"));
    }

    #[test]
    fn controller_preset_smart_hold_actions_and_holding_gating() {
        let mut poll = ControllerPollState::default();
        let none = ControllerInput::default();

        // Face buttons alone without L1/LB never grab when idle.
        let y_only = ControllerInput {
            face_y: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, y_only, false, false, 1000),
            None
        );

        // L1/LB + Triangle/Y grabs when idle.
        let lb_y = ControllerInput {
            lb: true,
            face_y: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, false, false, 1100),
            Some(ControllerAction::GrabOrRelease)
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, true, false, 1200),
            None
        );

        // Single-press R1/RB does nothing when NOT holding, throws immediately when holding (no L1!).
        let rb_only = ControllerInput {
            rb: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, rb_only, false, false, 1500),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 1520),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, rb_only, true, false, 1600),
            Some(ControllerAction::Throw)
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 1700),
            None
        );

        // Single-press D-Pad Down does nothing when NOT holding, executes when holding (no L1!).
        let dpad_down = ControllerInput {
            dpad_down: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, dpad_down, false, false, 2000),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 2020),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, dpad_down, true, false, 2100),
            Some(ControllerAction::Execute)
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 2200),
            None
        );

        // Single-press D-Pad Right releases when holding, but does NOT grab when idle in SmartHold.
        let dpad_right = ControllerInput {
            dpad_right: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, dpad_right, false, false, 2400),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 2420),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, dpad_right, true, false, 2500),
            Some(ControllerAction::GrabOrRelease)
        );
    }

    #[test]
    fn controller_preset_dpad_controls() {
        let mut poll = ControllerPollState::default();
        let none = ControllerInput::default();

        // D-Pad Right grabs/releases on foot.
        let right = ControllerInput {
            dpad_right: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, right, false, false, 1000),
            Some(ControllerAction::GrabOrRelease)
        );
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, none, true, false, 1050),
            None
        );

        // D-Pad Left throws only while holding.
        let left = ControllerInput {
            dpad_left: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, left, false, false, 1300),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, none, false, false, 1320),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, left, true, false, 1400),
            Some(ControllerAction::Throw)
        );
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, none, false, false, 1450),
            None
        );

        // D-Pad Down executes only while holding.
        let down = ControllerInput {
            dpad_down: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, down, false, false, 1700),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, none, false, false, 1720),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, down, true, false, 1800),
            Some(ControllerAction::Execute)
        );

        // L1/LB + Face Buttons are ignored in D-Pad preset.
        let lb_y = ControllerInput {
            lb: true,
            face_y: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, lb_y, true, false, 2200),
            None
        );
    }

    #[test]
    fn controller_edge_trigger_no_repeat_while_held_and_debounce() {
        let mut poll = ControllerPollState::default();
        let lb_y = ControllerInput {
            lb: true,
            face_y: true,
            ..Default::default()
        };
        let none = ControllerInput::default();

        // First press at t=100 fires once.
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, false, false, 100),
            Some(ControllerAction::GrabOrRelease)
        );
        // Holding continuously (even past debounce) NEVER re-triggers grab+release!
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, true, false, 116),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, true, false, 500),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, true, false, 2000),
            None
        );

        // Release via D-Pad Right, then rapid re-press within debounce window is ignored.
        let dpad_right = ControllerInput {
            dpad_right: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, true, false, 2100),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, dpad_right, true, false, 2150),
            Some(ControllerAction::GrabOrRelease)
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 2200),
            None
        );
        assert_eq!(
            poll.poll(
                ControllerPreset::SmartHold,
                lb_y,
                false,
                false,
                2150 + CONTROLLER_DEBOUNCE_MS - 1
            ),
            None
        );
        // Release and press at/after debounce fires cleanly.
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 2410),
            None
        );
        assert_eq!(
            poll.poll(
                ControllerPreset::SmartHold,
                lb_y,
                false,
                false,
                2150 + CONTROLLER_DEBOUNCE_MS + 20
            ),
            Some(ControllerAction::GrabOrRelease)
        );
    }

    #[test]
    fn controller_off_preset_and_menu_open_suppression() {
        let mut poll = ControllerPollState::default();
        let all_down = ControllerInput {
            lb: true,
            rb: true,
            face_y: true,
            face_b: true,
            face_a: true,
            face_x: true,
            dpad_right: true,
            dpad_left: true,
            dpad_up: true,
            dpad_down: true,
            back: false,
            start: false,
        };
        let none = ControllerInput::default();

        // Off preset never triggers anything.
        assert_eq!(
            poll.poll(ControllerPreset::Off, all_down, false, false, 100),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::Off, all_down, true, false, 500),
            None
        );

        // Menu open (`menu_blocking = true`) suppresses all controller actions.
        let lb_y = ControllerInput {
            lb: true,
            face_y: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, false, true, 1000),
            None
        );
        // Still held on the first frame after menu closes -> still suppressed until released!
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, false, false, 1050),
            None
        );
        // After releasing and pressing fresh with menu closed -> triggers cleanly.
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 1100),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, false, false, 1400),
            Some(ControllerAction::GrabOrRelease)
        );
    }

    #[test]
    fn controller_preset_persistence_and_pad_state_merge() {
        assert_eq!(HostageConfig::default().controller_preset, ControllerPreset::SmartHold);
        assert_eq!(ControllerPreset::from_u64(0), ControllerPreset::SmartHold);
        assert_eq!(ControllerPreset::from_u64(1), ControllerPreset::Dpad);
        assert_eq!(ControllerPreset::from_u64(2), ControllerPreset::Off);
        assert_eq!(ControllerPreset::from_u64(99), ControllerPreset::SmartHold);

        assert_eq!(ControllerPreset::SmartHold.cycle(), ControllerPreset::Dpad);
        assert_eq!(ControllerPreset::Dpad.cycle(), ControllerPreset::Off);
        assert_eq!(ControllerPreset::Off.cycle(), ControllerPreset::SmartHold);

        let pad = PadState {
            buttons: pad::BTN_LB | pad::BTN_RB | pad::BTN_Y,
            connected: true,
            ..Default::default()
        };
        let native = ControllerInput {
            dpad_right: true,
            ..Default::default()
        };
        let merged = ControllerInput::from_pad(&pad).merge(native);
        assert!(merged.lb);
        assert!(merged.rb);
        assert!(merged.face_y);
        assert!(merged.dpad_right);
        assert!(!merged.face_b);
        assert!(!merged.face_x);
    }

    #[test]
    fn arm_ik_two_bone_solver_preserves_lengths_and_pole_side() {
        let shoulder = [-0.18, 0.0, 0.42];
        let target = [0.02, 0.40, 0.40];
        let pole = [-0.45, 0.25, 0.28];
        let len_u = 0.30;
        let len_l = 0.28;

        let sol = arm_ik::solve_two_bone_ik(shoulder, target, pole, len_u, len_l)
            .expect("valid reachable 2-bone target");

        let dist = |a: [f32; 3], b: [f32; 3]| {
            f32_sqrt_approx(
                (a[0] - b[0]) * (a[0] - b[0])
                    + (a[1] - b[1]) * (a[1] - b[1])
                    + (a[2] - b[2]) * (a[2] - b[2]),
            )
        };
        // Exact limb lengths preserved (zero arm stretching).
        assert!(approx(dist(shoulder, sol.elbow_pos), len_u, 1e-3));
        assert!(approx(dist(sol.elbow_pos, sol.hand_pos), len_l, 1e-3));
        // Reachable target reached cleanly.
        assert!(dist(sol.hand_pos, target) < 1e-3);
        // Elbow bends outward to Jason's left (-X) toward the pole point.
        assert!(sol.elbow_pos[0] < shoulder[0]);
        assert!(sol.elbow_pos[0] < sol.hand_pos[0]);

        // Over-extended target clamps cleanly without NaN or stretching.
        let far = [0.0, 2.0, 0.4];
        let sol_far = arm_ik::solve_two_bone_ik(shoulder, far, pole, len_u, len_l)
            .expect("far target should clamp cleanly");
        assert!(approx(dist(shoulder, sol_far.elbow_pos), len_u, 1e-3));
        assert!(approx(dist(sol_far.elbow_pos, sol_far.hand_pos), len_l, 1e-3));
        assert!(dist(shoulder, sol_far.hand_pos) <= (len_u + len_l) * 0.99);
    }

    #[test]
    fn arm_ik_quat_from_to_handles_orthogonal_parallel_and_opposite() {
        use viper::facial::quat_rotate_vec3;

        let cases: &[([f32; 3], [f32; 3])] = &[
            ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
            ([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
            ([0.0, 0.0, -1.0], [0.0, 0.0, 1.0]),
            ([-0.6, 0.8, 0.0], [0.2, 0.9, -0.387_298_3]),
        ];
        for &(from, to) in cases {
            let q = arm_ik::quat_from_to(from, to);
            let rot = quat_rotate_vec3(q, from);
            let dot = rot[0] * to[0] + rot[1] * to[1] + rot[2] * to[2];
            assert!(dot > 0.995, "from={from:?} to={to:?} rot={rot:?} dot={dot}");
        }
    }

    #[test]
    fn arm_ik_buffer_applier_moves_left_arm_and_fingers_leaves_right_arm_untouched() {
        use viper::facial::{quat_identity, TransformV};

        // Synthetic 6-bone hierarchy:
        // 0: Spine3 (root)
        // 1: L_UpperArm (parent 0)
        // 2: L_Forearm (parent 1)
        // 3: L_Hand (parent 2)
        // 4: L_Finger (parent 3)
        // 5: R_UpperArm (parent 0) - must NOT be modified
        const N: usize = 6;
        let parents: [i16; N] = [-1, 0, 1, 2, 3, 0];
        let mut locals = [TransformV::IDENTITY; N];
        locals[0].trans = [0.0, 0.0, 0.42, 0.0];
        locals[1].trans = [-0.18, 0.0, 0.0, 0.0];
        locals[2].trans = [0.0, 0.0, -0.30, 0.0]; // hanging straight down
        locals[3].trans = [0.0, 0.0, -0.28, 0.0];
        locals[4].trans = [0.0, 0.0, -0.08, 0.0];
        locals[5].trans = [0.18, 0.0, 0.0, 0.0];

        let mut objs = [TransformV::IDENTITY; N];
        objs[0] = locals[0];
        for i in 1..N {
            objs[i] = TransformV::compose(objs[parents[i] as usize], locals[i]);
        }
        let r_arm_before = objs[5];

        let byte_len = SkeletonBufferView::required_buffer_bytes(N, N);
        let mut raw = alloc::vec![0u8; byte_len];
        let stride = viper_rt::layout::game::native_mesh::TRANSFORM_V_SIZE;
        unsafe {
            for i in 0..N {
                core::ptr::write_unaligned(raw.as_mut_ptr().add(i * stride) as *mut TransformV, locals[i]);
                core::ptr::write_unaligned(
                    raw.as_mut_ptr().add((N + 1 + i) * stride) as *mut TransformV,
                    objs[i],
                );
                let slot_off = (2 * N + 1) * stride + i * 2;
                core::ptr::write_unaligned(raw.as_mut_ptr().add(slot_off) as *mut i16, i as i16);
            }
        }

        let target = [0.02, 0.38, 0.40];
        let pole = [-0.45, 0.25, 0.28];
        let (elbow, hand) = unsafe {
            arm_ik::apply_left_arm_ik_to_buffer(
                raw.as_mut_ptr() as usize,
                N,
                N,
                parents.as_ptr(),
                N,
                1,
                2,
                3,
                target,
                pole,
                1.0,
            )
        }
        .expect("IK should apply cleanly");

        let read_obj = |i: usize| unsafe {
            core::ptr::read_unaligned(raw.as_ptr().add((N + 1 + i) * stride) as *const TransformV)
        };
        let finger_obj = read_obj(4);
        let r_arm_after = read_obj(5);

        // Hand reaches the hostage neck/chest target in front of Jason (+Y).
        assert!(approx(hand[0], target[0], 5e-3));
        assert!(approx(hand[1], target[1], 5e-3));
        assert!(approx(hand[2], target[2], 5e-3));
        // Elbow wraps out to the left of the shoulder (-X < -0.18) and forward (+Y > 0.05).
        assert!(elbow[0] < -0.20, "elbow={elbow:?}");
        assert!(elbow[1] > 0.05, "elbow={elbow:?}");
        // Finger propagated smoothly with hand (~0.08 m from hand).
        let fdist = f32_sqrt_approx(
            (finger_obj.trans[0] - hand[0]) * (finger_obj.trans[0] - hand[0])
                + (finger_obj.trans[1] - hand[1]) * (finger_obj.trans[1] - hand[1])
                + (finger_obj.trans[2] - hand[2]) * (finger_obj.trans[2] - hand[2]),
        );
        assert!(approx(fdist, 0.08, 1e-3));
        // Right arm completely untouched!
        assert_eq!(r_arm_after.rot, r_arm_before.rot);
        assert_eq!(r_arm_after.trans, r_arm_before.trans);
        assert_eq!(r_arm_before.rot, quat_identity());
    }

    #[test]
    fn arm_ik_hostage_targets_rotate_with_player_heading() {
        let player_pos = Vec3::new(100.0, 200.0, 10.0);
        // Heading West (+PI/2): fwd = (-1, 0, 0), right = (0, 1, 0), up = (0, 0, 1).
        let basis = math::basis(FRAC_PI_2);
        // Hostage neck is 0.36 m ahead (-X), 0.10 m left (-Y), +0.46 m up (+Z).
        let neck_world = Vec3::new(99.64, 199.90, 10.46);
        let r_clav_world = Vec3::new(99.64, 200.04, 10.42);

        let (hand_t, pole_t, in_env) = arm_ik::compute_hostage_arm_targets(
            player_pos,
            basis,
            Some(neck_world),
            Some(r_clav_world),
            HOSTAGE_HOLD_OFFSET,
        );
        assert!(in_env);
        // In player object space, hand target sits forward (+Y > 0.35) and slightly right of hostage neck.
        assert!(hand_t[1] > 0.35 && hand_t[1] < 0.55);
        assert!(hand_t[0] > -0.10 && hand_t[0] < 0.20);
        assert!(hand_t[2] > 0.30 && hand_t[2] < 0.50);
        // Elbow pole sits out to player's left (-X < -0.22).
        assert!(pole_t[0] < -0.22);
    }

    #[test]
    fn disarm_and_escape_difficulty_defaults_and_cycling() {
        let cfg = HostageConfig::default();
        assert!(cfg.disarm_on_grab);
        assert_eq!(cfg.escape_difficulty, EscapeDifficulty::Hard);

        assert_eq!(EscapeDifficulty::from_u64(0), EscapeDifficulty::Hard);
        assert_eq!(EscapeDifficulty::from_u64(1), EscapeDifficulty::Off);
        assert_eq!(EscapeDifficulty::from_u64(2), EscapeDifficulty::Classic);
        assert_eq!(EscapeDifficulty::from_u64(99), EscapeDifficulty::Hard);

        assert_eq!(EscapeDifficulty::Hard.cycle(), EscapeDifficulty::Off);
        assert_eq!(EscapeDifficulty::Off.cycle(), EscapeDifficulty::Classic);
        assert_eq!(EscapeDifficulty::Classic.cycle(), EscapeDifficulty::Hard);
    }

    #[test]
    fn escape_resistance_off_never_breaks_free() {
        let mut r = EscapeResistance::default();
        r.reset(true, 1_000);
        let mut t = 1_000;
        for _ in 0..400 {
            t += 250;
            assert_eq!(
                r.advance(t, EscapeDifficulty::Off, false, true),
                EscapeOutcome::Hold
            );
            assert_eq!(r.on_player_hit(EscapeDifficulty::Off), EscapeOutcome::Hold);
            assert_eq!(
                r.on_resisted_tug(t, EscapeDifficulty::Off),
                EscapeOutcome::Hold
            );
        }
        assert_eq!(r.struggle, 0.0);
        assert!(!r.is_struggling());
    }

    #[test]
    fn escape_resistance_hard_holds_much_longer_than_classic_and_warns_before_reversal() {
        let simulate_to_break = |diff: EscapeDifficulty, tough: bool, aiming: bool| -> (u64, bool) {
            let mut r = EscapeResistance::default();
            r.reset(tough, 0);
            let mut t = 0u64;
            let mut warned = false;
            for _ in 0..5_000 {
                t += 100;
                match r.advance(t, diff, aiming, false) {
                    EscapeOutcome::WarnStruggling => warned = true,
                    EscapeOutcome::BreakFreeAndReverse => return (t, warned),
                    EscapeOutcome::Hold => {}
                }
            }
            panic!("did not break free within 500s");
        };

        let (hard_cop_ms, hard_warned) = simulate_to_break(EscapeDifficulty::Hard, true, false);
        let (hard_cop_aim_ms, _) = simulate_to_break(EscapeDifficulty::Hard, true, true);
        let (classic_cop_ms, classic_warned) =
            simulate_to_break(EscapeDifficulty::Classic, true, false);
        let (hard_civ_ms, _) = simulate_to_break(EscapeDifficulty::Hard, false, false);

        assert!(hard_warned);
        assert!(classic_warned);
        // Hard cop hold (~24s) is >2x longer than Classic cop hold (~11s).
        assert!(
            hard_cop_ms >= 23_000 && hard_cop_ms <= 25_000,
            "hard_cop_ms={hard_cop_ms}"
        );
        assert!(
            classic_cop_ms >= 10_000 && classic_cop_ms <= 12_000,
            "classic_cop_ms={classic_cop_ms}"
        );
        assert!(hard_cop_ms > classic_cop_ms * 2);
        // Aiming slows struggle substantially (~37s on Hard).
        assert!(
            hard_cop_aim_ms > 34_000,
            "hard_cop_aim_ms={hard_cop_aim_ms}"
        );
        // Unarmed civilians hold much longer than cops/hostiles (~45s on Hard).
        assert!(hard_civ_ms >= 44_000, "hard_civ_ms={hard_civ_ms}");
    }

    #[test]
    fn escape_resistance_resisted_tug_is_throttled_and_never_insta_breaks_on_hard() {
        let mut r = EscapeResistance::default();
        r.reset(true, 1_000);

        // Rapid consecutive tug checks within cooldown (1500ms) only count once (+0.12 on Hard).
        assert_eq!(
            r.on_resisted_tug(1_200, EscapeDifficulty::Hard),
            EscapeOutcome::Hold
        );
        let after_first = r.struggle;
        assert!(approx(after_first, HARD_TUG_STRUGGLE_SPIKE, 1e-4));

        for dt in [1_400, 1_600, 2_000, 2_600] {
            assert_eq!(
                r.on_resisted_tug(dt, EscapeDifficulty::Hard),
                EscapeOutcome::Hold
            );
            assert!(approx(r.struggle, after_first, 1e-4));
        }

        // After the 1500ms cooldown expires, the next tug registers cleanly.
        assert_eq!(
            r.on_resisted_tug(2_750, EscapeDifficulty::Hard),
            EscapeOutcome::Hold
        );
        assert!(approx(r.struggle, HARD_TUG_STRUGGLE_SPIKE * 2.0, 1e-4));
    }

    #[test]
    fn player_hold_eligibility_blocks_entering_leaving_or_seated_in_any_vehicle() {
        let on_foot = PlayerHoldSnapshot {
            cutscene_active: false,
            is_alive: true,
            in_vehicle: false,
            entering_vehicle_task: false,
            leaving_vehicle_task: false,
            pending_seat_transition: false,
            enter_input_near_vehicle: false,
            in_water: false,
            vel_z: 0.0,
        };
        assert_eq!(check_player_hold_eligibility(on_foot), None);

        // Pressing Enter Vehicle (`F`/`Triangle`/`Y`) beside a parked scooter/bike/car -> releases immediately.
        assert_eq!(
            check_player_hold_eligibility(PlayerHoldSnapshot {
                enter_input_near_vehicle: true,
                ..on_foot
            }),
            Some(HoldBlockReason::InOrEnteringVehicle)
        );

        // Seated in any car/bike/scooter -> blocked & auto-releases.
        assert_eq!(
            check_player_hold_eligibility(PlayerHoldSnapshot {
                in_vehicle: true,
                ..on_foot
            }),
            Some(HoldBlockReason::InOrEnteringVehicle)
        );
        // Starting to enter / mount a scooter or car (`TaskKind::ENTER_VEHICLE`) -> releases immediately.
        assert_eq!(
            check_player_hold_eligibility(PlayerHoldSnapshot {
                entering_vehicle_task: true,
                ..on_foot
            }),
            Some(HoldBlockReason::InOrEnteringVehicle)
        );
        // Active seat transition (`PED_VEHCOMP_PENDING_SEAT`) -> releases immediately.
        assert_eq!(
            check_player_hold_eligibility(PlayerHoldSnapshot {
                pending_seat_transition: true,
                ..on_foot
            }),
            Some(HoldBlockReason::InOrEnteringVehicle)
        );
        // Exiting / dismounting a vehicle -> blocked.
        assert_eq!(
            check_player_hold_eligibility(PlayerHoldSnapshot {
                leaving_vehicle_task: true,
                ..on_foot
            }),
            Some(HoldBlockReason::InOrEnteringVehicle)
        );
        // Other safety guards still report their distinct reasons.
        assert_eq!(
            check_player_hold_eligibility(PlayerHoldSnapshot {
                cutscene_active: true,
                ..on_foot
            }),
            Some(HoldBlockReason::Cutscene)
        );
        assert_eq!(
            check_player_hold_eligibility(PlayerHoldSnapshot {
                is_alive: false,
                ..on_foot
            }),
            Some(HoldBlockReason::NotAlive)
        );
        assert_eq!(
            check_player_hold_eligibility(PlayerHoldSnapshot {
                in_water: true,
                ..on_foot
            }),
            Some(HoldBlockReason::InWater)
        );
        assert_eq!(
            check_player_hold_eligibility(PlayerHoldSnapshot {
                vel_z: -8.0,
                ..on_foot
            }),
            Some(HoldBlockReason::Falling)
        );
    }

    #[test]
    fn ped_vehcomp_flags_detect_entering_seated_and_pending_seat() {
        // On foot: flags=0, entering_ptr=0, pending_seat=u32::MAX -> false.
        assert!(!ped_vehcomp_is_in_or_entering(0, 0, u32::MAX));
        // Entering bit set without a vehicle pointer -> still false (guards stale flag).
        assert!(!ped_vehcomp_is_in_or_entering(
            PED_VEHCOMP_ENTERING_VEHICLE,
            0,
            u32::MAX
        ));
        // Entering bit set WITH a live entering vehicle pointer -> true immediately!
        assert!(ped_vehcomp_is_in_or_entering(
            PED_VEHCOMP_ENTERING_VEHICLE,
            0x7FF0_1234_0000,
            u32::MAX
        ));
        // Seated flag (bit 5 = 0x20) -> true.
        assert!(ped_vehcomp_is_in_or_entering(
            viper_rt::layout::game::PED_VEHCOMP_IN_VEHICLE,
            0,
            u32::MAX
        ));
        // Pending seat transition (e.g. driver seat 0) -> true.
        assert!(ped_vehcomp_is_in_or_entering(0, 0, 0));
    }

    #[test]
    fn fleeing_npc_gets_chase_grab_reach_bonus() {
        assert!(approx(effective_grab_range_m(3.5, false), 3.5, 1e-4));
        assert!(approx(
            effective_grab_range_m(3.5, true),
            3.5 + FLEEING_GRAB_BONUS_M,
            1e-4
        ));
        // A fleeing ped at 4.0m is grabbable with default 3.5m range thanks to the chase bonus.
        let reach = effective_grab_range_m(3.5, true);
        assert!(is_ped_eligible_for_grab(
            false, true, true, false, false, true, 4.0, reach
        ));
        // Stationary ped at 4.0m still respects strict 3.5m range.
        assert!(!is_ped_eligible_for_grab(
            false,
            true,
            true,
            false,
            false,
            true,
            4.0,
            effective_grab_range_m(3.5, false)
        ));
    }

    #[test]
    fn rapid_regrab_after_release_and_escape_works_within_200ms() {
        let mut sm = HostageStateMachine::default();
        let mut poll = ControllerPollState::default();
        let lb_y = ControllerInput {
            lb: true,
            face_y: true,
            ..Default::default()
        };
        let none = ControllerInput::default();

        // Grab first hostage.
        let dpad_right = ControllerInput {
            dpad_right: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, false, false, 1_000),
            Some(ControllerAction::GrabOrRelease)
        );
        assert!(sm.grab(0x1111, 1, 1_000));
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, true, false, 1_050),
            None
        );

        // Release hostage at t=2_000 via single-press D-Pad Right.
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, dpad_right, true, false, 2_000),
            Some(ControllerAction::GrabOrRelease)
        );
        assert_eq!(sm.release(2_000), Some((0x1111, 1)));
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 2_050),
            None
        );

        // Re-grab fleeing/same ped just 200ms later (past 150ms cooldown & 180ms debounce)!
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, lb_y, false, false, 2_200),
            Some(ControllerAction::GrabOrRelease)
        );
        assert!(sm.grab(0x1111, 1, 2_200));
        assert!(sm.is_holding());
    }

    #[test]
    fn pad_device_button_bits_map_all_hostage_chords() {
        let lb_y = ControllerInput::from_pad_device_bits((1 << 2) | (1 << 4));
        assert!(lb_y.lb && lb_y.face_y && !lb_y.rb && !lb_y.face_b && !lb_y.face_x);

        let rb_only = ControllerInput::from_pad_device_bits(1 << 3);
        assert!(rb_only.rb && !rb_only.lb && !rb_only.face_b);

        let lb_b = ControllerInput::from_pad_device_bits((1 << 2) | (1 << 5));
        assert!(lb_b.lb && lb_b.face_b && !lb_b.face_y);

        let lb_x = ControllerInput::from_pad_device_bits((1 << 2) | (1 << 7));
        assert!(lb_x.lb && lb_x.face_x && !lb_x.face_b);

        let lb_a = ControllerInput::from_pad_device_bits((1 << 2) | (1 << 6));
        assert!(lb_a.lb && lb_a.face_a && !lb_a.face_x);

        let sys = ControllerInput::from_pad_device_bits((1 << 8) | (1 << 11));
        assert!(sys.back && sys.start && !sys.rb && !sys.lb);

        let dpad = ControllerInput::from_pad_device_bits((1 << 12) | (1 << 13) | (1 << 14) | (1 << 15));
        assert!(dpad.dpad_up && dpad.dpad_right && dpad.dpad_down && dpad.dpad_left && !dpad.lb && !dpad.rb);
    }

    #[test]
    fn arm_ik_rejects_running_or_behind_cop_and_blends_out_on_sprint_or_stumble() {
        let player_pos = Vec3::new(0.0, 0.0, 10.0);
        let basis = math::basis(0.0); // Facing North (+Y), right = +X, up = +Z.

        // Running/crouching cop lagging 1.1 m left and 0.4 m behind player's back.
        let behind_neck = Vec3::new(-1.10, -0.40, 10.05);
        let (hand_t, pole_t, in_env) = arm_ik::compute_hostage_arm_targets(
            player_pos,
            basis,
            Some(behind_neck),
            None,
            HOSTAGE_HOLD_OFFSET,
        );
        assert!(!in_env, "cop behind player must be flagged out-of-envelope");
        // Must fall back to clean front-left hold slot rather than pulling behind player's back.
        assert!(hand_t[1] >= 0.24, "hand_t.y={} must stay in front", hand_t[1]);
        assert!(pole_t[1] >= 0.14, "pole_t.y={} must stay forward", pole_t[1]);

        // Smooth blend-out when hostage is out-of-envelope or > 0.80 m away.
        let b_lag = arm_ik::compute_arm_ik_blend(1.0, 0.05, 1.0, 1.15, false, 0.5, 0.0, 1.0);
        assert!(b_lag < 0.6, "IK must rapidly blend out when cop lags (got {b_lag})");

        // Smooth blend-out when player sprints (> 3.6 m/s) or stumbles/tilts (up_z < 0.88).
        let b_sprint = arm_ik::compute_arm_ik_blend(1.0, 0.10, 1.0, 0.40, true, 5.2, 0.0, 1.0);
        assert!(b_sprint <= 0.01, "IK must blend out during player sprint (got {b_sprint})");
        let b_tilt = arm_ik::compute_arm_ik_blend(1.0, 0.10, 1.0, 0.40, true, 1.0, 0.0, 0.72);
        assert!(b_tilt <= 0.01, "IK must blend out during stumble/tilt (got {b_tilt})");

        // Smooth blend back in once player steadies and hostage is settled in front hold slot.
        let b_steady = arm_ik::compute_arm_ik_blend(0.0, 0.10, 0.5, 0.40, true, 1.2, 0.0, 0.99);
        assert!(b_steady > 0.4, "IK must blend back in smoothly once settled (got {b_steady})");
    }

    #[test]
    fn arm_ik_shoulder_clamping_and_anti_flip_prevent_backward_twist() {
        let shoulder = [-0.20, 0.02, 0.42];
        // Even an extreme backward/low target gets clamped strictly in front of live shoulder.
        let (ch, cp) = arm_ik::clamp_targets_to_shoulder(
            shoulder,
            [-0.90, -0.80, -0.50],
            [-1.20, -0.90, -0.60],
        );
        assert!(ch[1] >= shoulder[1] + 0.14);
        assert!(cp[0] <= shoulder[0] - 0.16);
        assert!(cp[1] >= shoulder[1] - 0.04);

        let sol = arm_ik::solve_two_bone_ik(shoulder, ch, cp, 0.30, 0.28).expect("valid solve");
        let du = arm_ik::sqrt_f32(
            (sol.elbow_pos[0] - shoulder[0]) * (sol.elbow_pos[0] - shoulder[0])
                + (sol.elbow_pos[1] - shoulder[1]) * (sol.elbow_pos[1] - shoulder[1])
                + (sol.elbow_pos[2] - shoulder[2]) * (sol.elbow_pos[2] - shoulder[2]),
        );
        let dl = arm_ik::sqrt_f32(
            (sol.hand_pos[0] - sol.elbow_pos[0]) * (sol.hand_pos[0] - sol.elbow_pos[0])
                + (sol.hand_pos[1] - sol.elbow_pos[1]) * (sol.hand_pos[1] - sol.elbow_pos[1])
                + (sol.hand_pos[2] - sol.elbow_pos[2]) * (sol.hand_pos[2] - sol.elbow_pos[2]),
        );
        assert!(approx(du, 0.30, 1e-3), "upper bone length must stay exact");
        assert!(approx(dl, 0.28, 1e-3), "lower bone length must stay exact");
        assert!(sol.elbow_pos[1] >= shoulder[1] - 0.14, "elbow must never bend behind torso");
    }

    #[test]
    fn running_cop_drift_classification_and_task_reset_guard() {
        assert_eq!(classify_hold_drift(0.42), HoldDriftAction::InSlot);
        assert_eq!(classify_hold_drift(1.10), HoldDriftAction::SnapReattach);
        assert_eq!(classify_hold_drift(1.80), HoldDriftAction::ResistedTug);
        assert_eq!(classify_hold_drift(9.50), HoldDriftAction::SeparatedRelease);

        // Clean stand_still with low relative speed -> no task reset spam.
        assert!(!hostage_needs_task_reset(true, false, 0.2));
        // Police dispatch cover/crouch task preempted stand_still -> immediate reset!
        assert!(hostage_needs_task_reset(false, false, 0.3));
        // Explicit hostile/locomotion task -> immediate reset!
        assert!(hostage_needs_task_reset(true, true, 0.0));
        // Residual sprint speed vs player -> immediate reset!
        assert!(hostage_needs_task_reset(true, false, 3.4));
    }

    #[test]
    fn wounded_ped_death_states_remain_grabbable_and_held_while_dead_rejected() {
        // Healthy (`Alive`) and intermediate wounded states (`Other(1..=3)`) with positive HP are
        // up and grabbable (so a hostage who absorbs gunfire or gets thrown can be held/re-grabbed).
        for ds in [
            DeathState::Alive,
            DeathState::Other(1),
            DeathState::Other(2),
            DeathState::Other(3),
        ] {
            assert!(is_ped_death_state_up(ds, Some(120)), "ds={ds:?} should be up");
            assert!(
                is_ped_death_state_grabbable(ds, Some(120), 0.0),
                "ds={ds:?} should be grabbable"
            );
            // Zero-HP corpses are never up or grabbable even before death_state flips.
            assert!(!is_ped_death_state_up(ds, Some(0)));
            assert!(!is_ped_death_state_grabbable(ds, Some(0), 0.0));
        }

        // Motionless `Downed` is not up/grabbable, while a downed ped who stood back up and is
        // jogging away with positive HP (`speed > 0.4`) can still be re-grabbed.
        assert!(!is_ped_death_state_up(DeathState::Downed, Some(40)));
        assert!(!is_ped_death_state_grabbable(DeathState::Downed, Some(40), 0.0));
        assert!(is_ped_death_state_grabbable(DeathState::Downed, Some(40), 1.8));
        assert!(!is_ped_death_state_grabbable(DeathState::Downed, Some(0), 1.8));

        // Dying, Dead, and high unknown death states are strictly rejected.
        for ds in [DeathState::Dying, DeathState::Dead, DeathState::Other(7)] {
            assert!(!is_ped_death_state_up(ds, Some(100)));
            assert!(!is_ped_death_state_grabbable(ds, Some(100), 2.0));
        }
    }

    #[test]
    fn regrab_same_ped_multiple_times_in_a_row() {
        let mut sm = HostageStateMachine::default();
        let same_addr = 0x2222_0000usize;
        let same_slot = 42u32;

        // 1st grab -> release
        assert!(sm.can_grab(1_000));
        assert!(sm.grab(same_addr, same_slot, 1_000));
        assert_eq!(sm.release(2_000), Some((same_addr, same_slot)));
        assert!(!sm.can_grab(2_050)); // within 100ms cooldown

        // 2nd grab of the EXACT same ped -> throw
        assert!(sm.can_grab(2_160));
        assert!(sm.grab(same_addr, same_slot, 2_160));
        assert_eq!(sm.throw(3_000), Some((same_addr, same_slot)));

        // 3rd grab of the EXACT same ped -> release
        assert!(sm.can_grab(3_160));
        assert!(sm.grab(same_addr, same_slot, 3_160));
        assert!(sm.is_holding());
        assert_eq!(sm.release(4_000), Some((same_addr, same_slot)));

        // 4th grab of the EXACT same ped succeeds cleanly
        assert!(sm.can_grab(4_160));
        assert!(sm.grab(same_addr, same_slot, 4_160));
        assert!(sm.is_holding());
    }

    #[test]
    fn knockout_and_gun_execute_controller_bindings_and_holding_gating() {
        let mut poll = ControllerPollState::default();
        let none = ControllerInput::default();

        // SmartHold: D-Pad Up does nothing when NOT holding, triggers Knockout when holding (no L1!).
        let dpad_up = ControllerInput {
            dpad_up: true,
            ..Default::default()
        };
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, dpad_up, false, false, 1_000),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 1_050),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, dpad_up, true, false, 1_200),
            Some(ControllerAction::Knockout)
        );
        assert_eq!(
            poll.poll(ControllerPreset::SmartHold, none, false, false, 1_300),
            None
        );

        // Dpad: D-Pad Up does nothing when NOT holding, triggers Knockout when holding.
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, dpad_up, false, false, 1_600),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, none, false, false, 1_650),
            None
        );
        assert_eq!(
            poll.poll(ControllerPreset::Dpad, dpad_up, true, false, 1_800),
            Some(ControllerAction::Knockout)
        );
    }

    #[test]
    fn multi_grab_resets_cleanly_after_release_throw_knockout_and_gun_execute() {
        let mut sm = HostageStateMachine::default();

        // 1. Grab -> Release -> ready
        assert!(sm.grab(0x1001, 1, 1_000));
        assert_eq!(sm.release(1_500), Some((0x1001, 1)));
        assert!(sm.can_grab(1_660));

        // 2. Grab -> Non-Lethal Knockout (unarmed) -> ready
        assert!(sm.grab(0x1002, 2, 1_700));
        assert_eq!(sm.start_knockout(false, 2_000), Some((0x1002, 2)));
        assert!(sm.is_finishing());
        // Cannot double-trigger Throw, Knockout, or Gun Execute while mid-finisher!
        assert_eq!(sm.throw(2_050), None);
        assert_eq!(sm.start_knockout(false, 2_050), None);
        assert_eq!(sm.start_gun_execute(Some(0x1B06_D571), false, 2_050), None);
        assert_eq!(
            sm.complete_finisher(2_260),
            Some((0x1002, 2, FinisherKind::Knockout { armed_strike: false }))
        );
        assert_eq!(sm.phase(), HostagePhase::KnockedOut { ended_ms: 2_260 });
        assert!(!sm.can_grab(2_350)); // inside cooldown
        assert!(sm.can_grab(2_420)); // clean reset!

        // 3. Grab -> Armed Gun Execute (unarmed gated first, then armed succeeds) -> ready
        assert!(sm.grab(0x1003, 3, 2_500));
        assert_eq!(sm.start_gun_execute(None, false, 2_600), None);
        assert!(sm.is_holding()); // stayed cleanly in Holding!
        assert_eq!(
            sm.start_gun_execute(Some(0x1B06_D571), true, 2_700),
            Some((0x1003, 3, 0x1B06_D571))
        );
        assert!(sm.is_finishing());
        assert_eq!(
            sm.complete_finisher(2_990),
            Some((
                0x1003,
                3,
                FinisherKind::GunExecute {
                    weapon_hash: 0x1B06_D571,
                    needs_draw: true,
                }
            ))
        );
        assert_eq!(sm.phase(), HostagePhase::Executed { ended_ms: 2_990 });
        assert!(!sm.can_grab(3_080)); // inside cooldown
        assert!(sm.can_grab(3_150)); // clean reset!

        // 4. Immediately grab another hostage right after Gun Execute!
        assert!(sm.grab(0x1004, 4, 3_150));
        assert!(sm.is_holding());
        // Unload/release mid-finisher cleans up immediately too.
        assert_eq!(sm.start_knockout(true, 3_300), Some((0x1004, 4)));
        assert_eq!(sm.release(3_350), Some((0x1004, 4)));
        assert_eq!(sm.phase(), HostagePhase::Released { ended_ms: 3_350 });
        assert!(sm.can_grab(3_510));
    }

    #[test]
    fn non_lethal_knockout_damage_always_preserves_min_hp_and_distinct_impulse() {
        // Full health (200 HP) -> capped at KNOCKOUT_MAX_DAMAGE (55), leaves 145 HP alive.
        assert_eq!(compute_knockout_damage(200), Some(KNOCKOUT_MAX_DAMAGE));
        // Standard civilian (100 HP) -> 55 dmg, leaves 45 HP alive.
        assert_eq!(compute_knockout_damage(100), Some(55));
        // Already wounded hostage (30 HP) -> clamped to 15 dmg so 15 HP remains!
        assert_eq!(compute_knockout_damage(30), Some(15));
        // Badly wounded hostage (16 HP) -> 1 dmg, leaves 15 HP alive!
        assert_eq!(compute_knockout_damage(16), Some(1));
        // At or below floor (15 HP / 10 HP / 0 HP) -> 0 damage (None), NEVER kills!
        assert_eq!(compute_knockout_damage(15), None);
        assert_eq!(compute_knockout_damage(10), None);
        assert_eq!(compute_knockout_damage(0), None);

        // Knockout crumple velocity is much lower than Throw and angled sideways-downward.
        let fwd = Vec3::new(0.0, 1.0, 0.0);
        let right = Vec3::new(1.0, 0.0, 0.0);
        let (vel, imp) = compute_knockout_impulse(fwd, right);
        let horiz_speed = f32_sqrt_approx(vel.x * vel.x + vel.y * vel.y);
        assert!(approx(horiz_speed, 2.4, 1e-2));
        assert!(vel.x < -1.0, "must snap left across the head: {vel:?}");
        assert!(vel.z < 0.0, "must crumple downward rather than launch upward: {vel:?}");
        assert!(imp.x < -3.0 && imp.z < 0.0);
    }

    #[test]
    fn gun_execute_ray_overshoots_through_head_and_impulse_kicks_away() {
        let hand = Vec3::new(0.10, 0.25, 1.50);
        let head = Vec3::new(-0.14, 0.35, 1.52);
        let fwd = Vec3::new(0.0, 1.0, 0.0);

        let (from, to, dir) = compute_gun_execute_ray(hand, head, fwd);
        let d_from_head = from.distance(head);
        let d_to_head = to.distance(head);
        assert!(approx(d_from_head, 0.30, 1e-3), "d_from_head={d_from_head}");
        assert!(approx(d_to_head, 0.75, 1e-3), "d_to_head={d_to_head}");
        assert!(approx(from.distance(to), 1.05, 1e-3));
        // Head lies strictly on the ray between `from` and `to` (ray passes clean through skull!).
        let seg = to - from;
        let dot = (head.x - from.x) * dir.x + (head.y - from.y) * dir.y + (head.z - from.z) * dir.z;
        assert!(approx(dot, 0.30, 1e-3));
        assert!(seg.x * dir.x + seg.y * dir.y + seg.z * dir.z > 1.0);

        // Degenerate identical hand/head falls back cleanly to player forward direction.
        let (f2, t2, d2) = compute_gun_execute_ray(head, head, fwd);
        assert!(approx(d2.y, 1.0, 1e-4));
        assert!(approx(f2.distance(t2), 1.05, 1e-3));

        // Impulse kicks firmly along `dir` with slight upward snap.
        let (vel, imp) = compute_gun_execute_impulse(dir);
        assert!(vel.x * dir.x + vel.y * dir.y > 3.0);
        assert!(imp.x * dir.x + imp.y * dir.y > 6.0);
        assert!(vel.z > 0.0 && imp.z > 0.0);
    }

    #[test]
    fn device_aware_prompts_show_both_finishers_when_armed_and_hide_gun_when_unarmed() {
        let keys = KeyNames {
            grab: String::from("2"),
            throw: String::from("3"),
            knockout: String::from("5"),
            execute: String::from("4"),
        };

        // Keyboard armed vs unarmed:
        let kb_armed = format_hold_prompt(
            ActiveInputDevice::Keyboard,
            PadGlyphStyle::Xbox,
            ControllerPreset::SmartHold,
            &keys,
            true,
        );
        assert!(kb_armed.contains("[2] Release"));
        assert!(kb_armed.contains("[5] Knockout"));
        assert!(kb_armed.contains("[4] Execute (Gun)"));

        let kb_unarmed = format_hold_prompt(
            ActiveInputDevice::Keyboard,
            PadGlyphStyle::Xbox,
            ControllerPreset::SmartHold,
            &keys,
            false,
        );
        assert!(kb_unarmed.contains("[2] Release"));
        assert!(kb_unarmed.contains("[5] Knockout"));
        assert!(!kb_unarmed.contains("Execute (Gun)"));

        // Controller SmartHold PlayStation vs Xbox (zero L1 in hold prompt!):
        let ps_armed = format_hold_prompt(
            ActiveInputDevice::Controller,
            PadGlyphStyle::PlayStation,
            ControllerPreset::SmartHold,
            &keys,
            true,
        );
        assert!(ps_armed.contains("(D-Right) Release"));
        assert!(ps_armed.contains("(R1) Throw"));
        assert!(ps_armed.contains("(D-Up) Knockout"));
        assert!(ps_armed.contains("(D-Down) Execute (Gun)"));
        assert!(!ps_armed.contains("L1"));

        let xb_unarmed = format_hold_prompt(
            ActiveInputDevice::Controller,
            PadGlyphStyle::Xbox,
            ControllerPreset::SmartHold,
            &keys,
            false,
        );
        assert!(xb_unarmed.contains("(D-Right) Release"));
        assert!(xb_unarmed.contains("(RB) Throw"));
        assert!(xb_unarmed.contains("(D-Up) Knockout"));
        assert!(!xb_unarmed.contains("Execute (Gun)"));
        assert!(!xb_unarmed.contains("LB"));

        // Controller D-Pad preset:
        let dpad_armed = format_hold_prompt(
            ActiveInputDevice::Controller,
            PadGlyphStyle::PlayStation,
            ControllerPreset::Dpad,
            &keys,
            true,
        );
        assert!(dpad_armed.contains("(D-Left) Throw"));
        assert!(dpad_armed.contains("(D-Up) Knockout"));
        assert!(dpad_armed.contains("(D-Down) Execute (Gun)"));

        // Equip-gun hint matches active device:
        let hint_ps = format_equip_gun_hint(
            ActiveInputDevice::Controller,
            PadGlyphStyle::PlayStation,
            ControllerPreset::SmartHold,
            &keys,
        );
        assert!(hint_ps.contains("D-Pad Up"));
        let hint_kb = format_equip_gun_hint(
            ActiveInputDevice::Keyboard,
            PadGlyphStyle::PlayStation,
            ControllerPreset::SmartHold,
            &keys,
        );
        assert!(hint_kb.contains("[5]"));
    }

    #[test]
    fn weapon_group_firearm_classification_gates_melee_and_thrown() {
        for gun in [
            "Pistol",
            "Revolver",
            "SMG",
            "Shotgun",
            "Rifle",
            "Sniper",
            "Machine gun",
            "Heavy",
            "Stun gun",
        ] {
            assert!(is_weapon_group_firearm(gun), "{gun} should be firearm");
        }
        for non_gun in ["Melee", "Thrown", "", "Unarmed"] {
            assert!(!is_weapon_group_firearm(non_gun), "{non_gun} must not be firearm");
        }
    }

    #[test]
    fn right_arm_finisher_ik_raises_gun_to_head_and_preserves_bone_lengths() {
        use viper::facial::{quat_identity, TransformV};

        let player_pos = Vec3::new(0.0, 0.0, 10.0);
        let basis = math::basis(0.0); // North (+Y), right = +X, up = +Z
        let head_world = Vec3::new(-0.16, 0.34, 10.58);

        let (aim_h, aim_p) = arm_ik::compute_right_arm_finisher_targets(
            player_pos,
            basis,
            Some(head_world),
            arm_ik::RightArmPose::GunAimAtHead,
            HOSTAGE_HOLD_OFFSET,
        );
        let (recoil_h, _) = arm_ik::compute_right_arm_finisher_targets(
            player_pos,
            basis,
            Some(head_world),
            arm_ik::RightArmPose::GunRecoil,
            HOSTAGE_HOLD_OFFSET,
        );
        let (wind_h, _) = arm_ik::compute_right_arm_finisher_targets(
            player_pos,
            basis,
            Some(head_world),
            arm_ik::RightArmPose::KnockoutWindup,
            HOSTAGE_HOLD_OFFSET,
        );
        let (strike_h, _) = arm_ik::compute_right_arm_finisher_targets(
            player_pos,
            basis,
            Some(head_world),
            arm_ik::RightArmPose::KnockoutStrike,
            HOSTAGE_HOLD_OFFSET,
        );

        // Gun recoil lifts higher than aim; knockout sweeps sharply right-to-left across head.
        assert!(recoil_h[2] > aim_h[2] + 0.05);
        assert!(wind_h[0] > strike_h[0] + 0.35);
        assert!(aim_p[0] > 0.30, "right elbow pole must sit out to the right (+X)");

        // Synthetic 6-bone hierarchy: right arm + untouched left arm.
        const N: usize = 6;
        let parents: [i16; N] = [-1, 0, 1, 2, 3, 0];
        let mut locals = [TransformV::IDENTITY; N];
        locals[0].trans = [0.0, 0.0, 0.42, 0.0];
        locals[1].trans = [0.18, 0.0, 0.0, 0.0]; // R_UpperArm
        locals[2].trans = [0.0, 0.0, -0.30, 0.0]; // R_Forearm
        locals[3].trans = [0.0, 0.0, -0.28, 0.0]; // R_Hand
        locals[4].trans = [0.0, 0.0, -0.08, 0.0]; // PH_R_Hand / weapon mount
        locals[5].trans = [-0.18, 0.0, 0.0, 0.0]; // L_UpperArm - untouched

        let mut objs = [TransformV::IDENTITY; N];
        objs[0] = locals[0];
        for i in 1..N {
            objs[i] = TransformV::compose(objs[parents[i] as usize], locals[i]);
        }
        let l_arm_before = objs[5];

        let byte_len = SkeletonBufferView::required_buffer_bytes(N, N);
        let mut raw = alloc::vec![0u8; byte_len];
        let stride = viper_rt::layout::game::native_mesh::TRANSFORM_V_SIZE;
        unsafe {
            for i in 0..N {
                core::ptr::write_unaligned(raw.as_mut_ptr().add(i * stride) as *mut TransformV, locals[i]);
                core::ptr::write_unaligned(
                    raw.as_mut_ptr().add((N + 1 + i) * stride) as *mut TransformV,
                    objs[i],
                );
                let slot_off = (2 * N + 1) * stride + i * 2;
                core::ptr::write_unaligned(raw.as_mut_ptr().add(slot_off) as *mut i16, i as i16);
            }
        }

        let (elbow, hand) = unsafe {
            arm_ik::apply_arm_ik_to_buffer(
                raw.as_mut_ptr() as usize,
                N,
                N,
                parents.as_ptr(),
                N,
                1,
                2,
                3,
                aim_h,
                aim_p,
                1.0,
                true,
            )
        }
        .expect("right-arm finisher IK should solve cleanly");

        let read_obj = |i: usize| unsafe {
            core::ptr::read_unaligned(raw.as_ptr().add((N + 1 + i) * stride) as *const TransformV)
        };
        let weapon_mount = read_obj(4);
        let l_arm_after = read_obj(5);

        // Right hand reaches beside the hostage's head; right elbow bends outward (+X > 0.18).
        assert!(approx(hand[0], aim_h[0], 5e-3));
        assert!(approx(hand[1], aim_h[1], 5e-3));
        assert!(approx(hand[2], aim_h[2], 5e-3));
        assert!(elbow[0] > 0.20, "right elbow must stay outward (+X): {elbow:?}");
        // Weapon mount / fingers propagate cleanly (~0.08 m from hand).
        let wdist = f32_sqrt_approx(
            (weapon_mount.trans[0] - hand[0]) * (weapon_mount.trans[0] - hand[0])
                + (weapon_mount.trans[1] - hand[1]) * (weapon_mount.trans[1] - hand[1])
                + (weapon_mount.trans[2] - hand[2]) * (weapon_mount.trans[2] - hand[2]),
        );
        assert!(approx(wdist, 0.08, 1e-3));
        // Left arm untouched by right-arm pass!
        assert_eq!(l_arm_after.rot, l_arm_before.rot);
        assert_eq!(l_arm_after.trans, l_arm_before.trans);
        assert_eq!(l_arm_before.rot, quat_identity());
    }

    #[test]
    fn throw_finisher_state_machine_and_multi_grab_reset() {
        let mut sm = HostageStateMachine::default();

        assert!(sm.grab(0x7001, 5, 1_000));
        assert!(sm.is_holding());

        // Holding -> Finishing(Throw)
        assert_eq!(sm.start_throw(ThrowPower::Strong, 1_400), Some((0x7001, 5)));
        assert!(sm.is_finishing());
        assert!(!sm.is_holding());
        assert_eq!(sm.status_label(), "Throwing Hostage...");
        // Cannot double-trigger Throw, Knockout, or Gun Execute while launch sequence is active.
        assert_eq!(sm.start_throw(ThrowPower::Normal, 1_420), None);
        assert_eq!(sm.start_knockout(false, 1_420), None);
        assert_eq!(sm.start_gun_execute(Some(0x1B06_D571), false, 1_420), None);

        // Finishing(Throw) -> Thrown -> Idle after POST_ACTION_COOLDOWN_MS (150ms).
        assert_eq!(
            sm.complete_finisher(1_580),
            Some((0x7001, 5, FinisherKind::Throw { power: ThrowPower::Strong }))
        );
        assert_eq!(sm.phase(), HostagePhase::Thrown { ended_ms: 1_580 });
        assert!(!sm.can_grab(1_700)); // still inside 150ms cooldown
        assert!(sm.can_grab(1_740)); // clean reset!

        // Immediate re-grab of same or next ped works cleanly!
        assert!(sm.grab(0x7001, 5, 1_740));
        assert!(sm.is_holding());
    }

    #[test]
    fn throw_release_clearance_sustain_velocity_and_impulse_scaling() {
        let player_pos = Vec3::new(10.0, 20.0, 5.0);
        let fwd = Vec3::new(0.0, 1.0, 0.0);
        let normal_vel = compute_throw_velocity(Vec3::new(1.0, 0.0, 0.0), Vec3::ZERO, ThrowPower::Normal);

        // Release point sits cleanly outside combined ped capsules (0.92m ahead, +0.22m off ground).
        let rel = compute_throw_release_pos(player_pos, normal_vel, fwd);
        assert!(approx(rel.x, 10.0 + THROW_RELEASE_FORWARD_M, 1e-3));
        assert!(approx(rel.y, 20.0, 1e-3));
        assert!(approx(rel.z, 5.0 + THROW_RELEASE_UP_M, 1e-3));

        // Zero/degenerate throw_vel falls back to player forward cleanly.
        let rel_fb = compute_throw_release_pos(player_pos, Vec3::ZERO, fwd);
        assert!(approx(rel_fb.x, 10.0, 1e-3));
        assert!(approx(rel_fb.y, 20.0 + THROW_RELEASE_FORWARD_M, 1e-3));

        // Post-detach sustain catches zeroed/damped velocity on ticks 1..4 and boosts back up!
        let boosted_zero = compute_throw_sustain_velocity(Vec3::ZERO, normal_vel)
            .expect("zeroed post-detach velocity must be re-boosted");
        assert!(approx(boosted_zero.x, normal_vel.x, 1e-3));
        assert!(boosted_zero.z >= normal_vel.z * 0.70);

        let damped = Vec3::new(3.0, 0.0, 0.2);
        assert!(compute_throw_sustain_velocity(damped, normal_vel).is_some());

        // Already flying at >= 78% horizontal & >= 45% vertical -> no redundant overwrite.
        let flying = Vec3::new(normal_vel.x * 0.90, 0.0, normal_vel.z * 0.80);
        assert_eq!(compute_throw_sustain_velocity(flying, normal_vel), None);

        // Impulse scales cleanly across Light < Normal < Strong along throw direction.
        let imp_l = compute_throw_impulse(normal_vel, ThrowPower::Light);
        let imp_n = compute_throw_impulse(normal_vel, ThrowPower::Normal);
        let imp_s = compute_throw_impulse(normal_vel, ThrowPower::Strong);
        assert!(imp_l.x > 0.0 && imp_n.x > imp_l.x && imp_s.x > imp_n.x);
        assert!(imp_n.z > imp_l.z && imp_s.z > imp_n.z);

        // RightArmPose::ThrowShove extends forward cleanly at chest height.
        let (shove_h, shove_p) = arm_ik::compute_right_arm_finisher_targets(
            player_pos,
            math::basis(0.0),
            None,
            arm_ik::RightArmPose::ThrowShove,
            HOSTAGE_HOLD_OFFSET,
        );
        assert!(shove_h[1] > 0.45 && shove_p[0] > 0.30);
    }

    #[test]
    fn controller_smart_hold_zero_l1_or_button_collisions() {
        let mut poll = ControllerPollState::default();
        let none = ControllerInput::default();

        // While holding, ALL 4 actions use distinct single-press buttons with L1 = false:
        let actions: &[(ControllerInput, ControllerAction)] = &[
            (ControllerInput { rb: true, ..Default::default() }, ControllerAction::Throw),
            (ControllerInput { dpad_right: true, ..Default::default() }, ControllerAction::GrabOrRelease),
            (ControllerInput { dpad_up: true, ..Default::default() }, ControllerAction::Knockout),
            (ControllerInput { dpad_down: true, ..Default::default() }, ControllerAction::Execute),
        ];
        let mut t = 1_000u64;
        for &(inp, expected) in actions {
            assert!(!inp.lb, "hold actions must never require L1");
            assert_eq!(
                poll.poll(ControllerPreset::SmartHold, inp, true, false, t),
                Some(expected)
            );
            t += 50;
            assert_eq!(poll.poll(ControllerPreset::SmartHold, none, true, false, t), None);
            t += 250;
        }

        // Pressing L1 + Circle/Square/Cross/Triangle or L1 + R1/D-Pad while holding NEVER fires a
        // conflicting hostage action (keeps L1 weapon wheel 100% isolated from hold actions!).
        for conflict in [
            ControllerInput { lb: true, face_b: true, ..Default::default() },
            ControllerInput { lb: true, face_x: true, ..Default::default() },
            ControllerInput { lb: true, face_a: true, ..Default::default() },
            ControllerInput { lb: true, face_y: true, ..Default::default() },
            ControllerInput { lb: true, rb: true, ..Default::default() },
            ControllerInput { lb: true, dpad_down: true, ..Default::default() },
            // VIper's Create/View + D-Pad Down mod menu chord must NEVER execute the hostage!
            ControllerInput { back: true, dpad_down: true, ..Default::default() },
            ControllerInput { start: true, rb: true, ..Default::default() },
        ] {
            assert_eq!(
                poll.poll(ControllerPreset::SmartHold, conflict, true, false, t),
                None,
                "input {conflict:?} must not trigger a hostage hold action"
            );
            assert_eq!(
                poll.poll(ControllerPreset::Dpad, conflict, true, false, t + 10),
                None,
                "input {conflict:?} must not trigger a D-Pad hold action"
            );
            t += 250;
        }

        // Hint labels for all 4 hold actions in both presets are distinct and never mention L1/LB.
        for preset in [ControllerPreset::SmartHold, ControllerPreset::Dpad] {
            let hints = [
                preset.release_hint().unwrap(),
                preset.throw_hint().unwrap(),
                preset.knockout_hint().unwrap(),
                preset.execute_hint().unwrap(),
            ];
            for (i, a) in hints.iter().enumerate() {
                assert!(!a.contains("L1") && !a.contains("LB"), "{preset:?} hold hint {a} uses L1/LB");
                for (j, b) in hints.iter().enumerate() {
                    if i != j {
                        assert_ne!(a, b, "{preset:?} hold hints collide: {a}");
                    }
                }
            }
        }
    }

    #[test]
    fn firearm_resolution_accepts_known_and_unknown_gtavi_firearms() {
        let pistol_hash = 0x1B06_D571;
        let unknown_vi_gun_hash = 0xCAFE_BEEF;

        // 1. Confirmed catalog firearm in hand (even if IS_PED_ARMED transiently returned 0).
        let r1 = resolve_firearm(FirearmProbe {
            raw_weapon_hash: pistol_hash,
            armed_bits: 0,
            held_category: classify_weapon_group("Pistol"),
            now_ms: 5_000,
            ..Default::default()
        });
        assert_eq!(r1.hash, Some(pistol_hash));
        assert_eq!(r1.source, FirearmSource::HeldFirearm);
        assert!(!r1.needs_draw);

        // 2. Unknown GTA VI firearm hash (e.g., unnamed group `0xDC8F_B3E9` -> `""` or cop-dropped
        //    weapon not in catalog) with `IS_PED_ARMED(2) == false`: MUST NOT be falsely rejected!
        let r2 = resolve_firearm(FirearmProbe {
            raw_weapon_hash: unknown_vi_gun_hash,
            armed_bits: 0,
            held_category: classify_weapon_group(""),
            now_ms: 5_000,
            ..Default::default()
        });
        assert_eq!(r2.hash, Some(unknown_vi_gun_hash));
        assert_eq!(r2.source, FirearmSource::UnknownHeldFirearm);
        assert!(!r2.needs_draw);

        // 3. Unknown hash WITH `IS_PED_ARMED(2)` set -> confirmed HeldFirearm.
        let r3 = resolve_firearm(FirearmProbe {
            raw_weapon_hash: unknown_vi_gun_hash,
            armed_bits: IS_PED_ARMED_GUNS,
            held_category: WeaponCategory::Unknown,
            now_ms: 5_000,
            ..Default::default()
        });
        assert_eq!(r3.hash, Some(unknown_vi_gun_hash));
        assert_eq!(r3.source, FirearmSource::HeldFirearm);
        assert!(!r3.needs_draw);
    }

    #[test]
    fn firearm_resolution_handles_equip_slot_transient_l1_unarmed_and_holstered_gun() {
        let smg_hash = 0x2BE6_766B;
        let pistol_hash = 0x1B06_D571;

        // 1. `GET_CURRENT_PED_WEAPON` returned `HANDS`, but direct `EQUIP_SLOTS` slot 0 has the SMG.
        let r_slot = resolve_firearm(FirearmProbe {
            raw_weapon_hash: WEAPON_HANDS_HASH,
            equip_slot0_hash: smg_hash,
            armed_bits: 0,
            held_category: classify_weapon_group("SMG"),
            now_ms: 10_000,
            ..Default::default()
        });
        assert_eq!(r_slot.hash, Some(smg_hash));
        assert_eq!(r_slot.source, FirearmSource::HeldFirearm);
        assert!(!r_slot.needs_draw);

        // 2. `L1` weapon-wheel / quick-holster transiently cleared both `raw_weapon` and `slot0`
        //    to `UNARMED`/`0` 600ms ago -> recovers `last_held_firearm` within grace window!
        let r_recent = resolve_firearm(FirearmProbe {
            raw_weapon_hash: WEAPON_UNARMED_HASH,
            equip_slot0_hash: 0,
            armed_bits: 0,
            held_category: WeaponCategory::Unarmed,
            last_held_firearm: Some((smg_hash, 9_400)),
            last_held_still_in_inventory: false,
            best_inventory_firearm: None,
            now_ms: 10_000,
        });
        assert_eq!(r_recent.hash, Some(smg_hash));
        assert_eq!(r_recent.source, FirearmSource::RecentHeldFirearm);
        assert!(r_recent.needs_draw);

        // 3. `last_held_firearm` older than grace window STILL works if still in inventory!
        let r_still_inv = resolve_firearm(FirearmProbe {
            raw_weapon_hash: WEAPON_HANDS_HASH,
            equip_slot0_hash: 0,
            armed_bits: 0,
            held_category: WeaponCategory::Unarmed,
            last_held_firearm: Some((smg_hash, 1_000)),
            last_held_still_in_inventory: true,
            best_inventory_firearm: Some(pistol_hash),
            now_ms: 20_000,
        });
        assert_eq!(r_still_inv.hash, Some(smg_hash));
        assert_eq!(r_still_inv.source, FirearmSource::RecentHeldFirearm);
        assert!(r_still_inv.needs_draw);

        // 4. Player grabbed hostage with gun holstered (empty hands, no recent gun) -> draws best
        //    inventory firearm!
        let r_holstered = resolve_firearm(FirearmProbe {
            raw_weapon_hash: 0,
            equip_slot0_hash: 0,
            armed_bits: 0,
            held_category: WeaponCategory::Unarmed,
            last_held_firearm: None,
            last_held_still_in_inventory: false,
            best_inventory_firearm: Some(pistol_hash),
            now_ms: 20_000,
        });
        assert_eq!(r_holstered.hash, Some(pistol_hash));
        assert_eq!(r_holstered.source, FirearmSource::HolsteredInventory);
        assert!(r_holstered.needs_draw);
    }

    #[test]
    fn firearm_resolution_strictly_rejects_melee_thrown_and_true_unarmed() {
        let pistol_hash = 0x1B06_D571;
        let knife_hash = 0x99B5_07EA;
        let custom_melee_hash = 0xDEAD_0001;
        let grenade_hash = 0x93E2_20BD;

        // 1. Known melee hash (knife) is rejected even if a holstered pistol exists in inventory.
        let r_knife = resolve_firearm(FirearmProbe {
            raw_weapon_hash: knife_hash,
            armed_bits: IS_PED_ARMED_MELEE,
            held_category: WeaponCategory::Unknown,
            best_inventory_firearm: Some(pistol_hash),
            now_ms: 10_000,
            ..Default::default()
        });
        assert_eq!(r_knife.hash, None);
        assert_eq!(r_knife.source, FirearmSource::RejectedMeleeOrThrown);

        // 2. Unlisted GTA VI melee weapon flagged by catalog `Melee` or `IS_PED_ARMED(1)` is rejected.
        let r_melee_cat = resolve_firearm(FirearmProbe {
            raw_weapon_hash: custom_melee_hash,
            armed_bits: 0,
            held_category: classify_weapon_group("Melee"),
            best_inventory_firearm: Some(pistol_hash),
            now_ms: 10_000,
            ..Default::default()
        });
        assert_eq!(r_melee_cat.hash, None);
        assert_eq!(r_melee_cat.source, FirearmSource::RejectedMeleeOrThrown);

        let r_melee_flag = resolve_firearm(FirearmProbe {
            raw_weapon_hash: custom_melee_hash,
            armed_bits: IS_PED_ARMED_MELEE,
            held_category: WeaponCategory::Unknown,
            best_inventory_firearm: Some(pistol_hash),
            now_ms: 10_000,
            ..Default::default()
        });
        assert_eq!(r_melee_flag.hash, None);
        assert_eq!(r_melee_flag.source, FirearmSource::RejectedMeleeOrThrown);

        // 3. Thrown weapon (grenade) is rejected.
        let r_thrown = resolve_firearm(FirearmProbe {
            raw_weapon_hash: grenade_hash,
            armed_bits: IS_PED_ARMED_THROWN,
            held_category: classify_weapon_group("Thrown"),
            best_inventory_firearm: Some(pistol_hash),
            now_ms: 10_000,
            ..Default::default()
        });
        assert_eq!(r_thrown.hash, None);
        assert_eq!(r_thrown.source, FirearmSource::RejectedMeleeOrThrown);

        // 4. Truly unarmed with expired last gun (dropped/not in inventory) & no inventory guns -> None.
        let r_unarmed = resolve_firearm(FirearmProbe {
            raw_weapon_hash: WEAPON_HANDS_HASH,
            equip_slot0_hash: 0,
            armed_bits: 0,
            held_category: WeaponCategory::Unarmed,
            last_held_firearm: Some((pistol_hash, 1_000)),
            last_held_still_in_inventory: false,
            best_inventory_firearm: None,
            now_ms: 10_000,
        });
        assert_eq!(r_unarmed.hash, None);
        assert_eq!(r_unarmed.source, FirearmSource::NoFirearm);
    }
}
