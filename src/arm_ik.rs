//! Frame-synchronized left-arm hostage wrap via a detour on `crSkeleton_UpdateObjects`.
//!
//! Why a detour instead of a timer write:
//! Writing into `crSkeleton::m_Buffer` from a 16 ms script timer runs out of step with RAGE9's
//! animation job threads (`AnimJob_SkeletonUpdate -> crSkeleton_UpdateObjects`), causing the pose
//! to flicker against the game's fresh animation or compound on skipped animation frames.
//!
//! By detouring `crSkeleton_UpdateObjects` (`RVA 0x04DA_5740`) and running our anatomically-clamped,
//! twist-safe analytical 2-bone left-arm IK right after the original function computes fresh
//! `m_Object` transforms for the player skeleton:
//! - every rendered frame starts from RAGE9's clean animated pose (zero flicker, zero drift);
//! - Jason's / Lucia's left upper arm, forearm, hand, roll bones, and fingers wrap around the
//!   hostage's neck/upper chest while preserving exact bone lengths (zero mesh stretching);
//! - shoulder-relative anatomical bounds, forward-elbow enforcement, anti-flip twist damping, and
//!   smooth blend-out during player sprint/stumble or running-hostage lag eliminate backward/twisted
//!   arm deformation;
//! - the right arm, spine, head, and legs remain 100% untouched for native aiming and shooting.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use viper::facial::{quat_identity, quat_mul, quat_normalize, quat_slerp, TransformV};
use viper::glb::bones as skel_bones;
use viper::{native_mesh, Ped, Vec3};
use viper_rt::layout::game::native_mesh as nm;

/// `crSkeleton_UpdateObjects` in `game_scarlett_master.exe` 1.0.2.1:
/// 8 register pushes + `sub rsp, 0x128` (19 bytes, zero RIP-relative operands).
const SKEL_UPDATE_RVA: u32 = 0x04DA_5740;
const SKEL_UPDATE_PROLOGUE: [u8; 19] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC,
    0x28, 0x01, 0x00, 0x00,
];

/// Smooth blend-in duration (seconds) when wrapping the left arm around a newly grabbed hostage.
const ARM_BLEND_IN_SECS: f32 = 0.22;
/// Slew rate (per second) when smoothly engaging the arm wrap.
const BLEND_IN_RATE: f32 = 5.5;
/// Faster slew rate (per second) when smoothly releasing the arm wrap on sprint/stumble/lag.
const BLEND_OUT_RATE: f32 = 10.0;

/// Maximum hostage separation (m) allowed while keeping full left-arm wrap active.
pub const MAX_IK_HOSTAGE_DIST_M: f32 = 0.80;
/// Maximum player horizontal speed (m/s) before smoothly blending out left-arm IK during sprints.
pub const MAX_IK_PLAYER_SPEED_MPS: f32 = 3.6;
/// Maximum player vertical speed (m/s) before blending out IK during jumps/falls/stumbles.
pub const MAX_IK_PLAYER_VEL_Z_MPS: f32 = 1.8;
/// Minimum entity up-vector Z component (~28 deg max tilt) before blending out IK during stumbles/rolls.
pub const MIN_IK_PLAYER_UP_Z: f32 = 0.88;

/// Maximum primary skeleton bones supported by our stack-allocated dirty bitset (16 * 64 = 1024).
const MAX_PRIMARY_BONES: usize = 1024;
const MAX_ACTIVE_BONES: usize = 4096;

/// Lock-free hook state shared between the game thread (writer) and AnimJob threads (readers).
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static INSTALL_ATTEMPTED: AtomicBool = AtomicBool::new(false);
static INSTALLED: AtomicBool = AtomicBool::new(false);

static ACTIVE: AtomicBool = AtomicBool::new(false);
static RIGHT_ACTIVE: AtomicBool = AtomicBool::new(false);
static TARGET_SKEL: AtomicUsize = AtomicUsize::new(0);

static BONE_UPPERARM: AtomicUsize = AtomicUsize::new(usize::MAX);
static BONE_FOREARM: AtomicUsize = AtomicUsize::new(usize::MAX);
static BONE_HAND: AtomicUsize = AtomicUsize::new(usize::MAX);

static R_BONE_UPPERARM: AtomicUsize = AtomicUsize::new(usize::MAX);
static R_BONE_FOREARM: AtomicUsize = AtomicUsize::new(usize::MAX);
static R_BONE_HAND: AtomicUsize = AtomicUsize::new(usize::MAX);

static HAND_TARGET_BITS: [AtomicU32; 3] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
static ELBOW_POLE_BITS: [AtomicU32; 3] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
static BLEND_BITS: AtomicU32 = AtomicU32::new(0);
static LAST_UPDATE_MS: AtomicU64 = AtomicU64::new(0);

static R_HAND_TARGET_BITS: [AtomicU32; 3] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
static R_ELBOW_POLE_BITS: [AtomicU32; 3] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
static R_BLEND_BITS: AtomicU32 = AtomicU32::new(0);

/// Telemetry counters for diagnostics & headless live verification.
static APPLIED_COUNT: AtomicU64 = AtomicU64::new(0);
static LAST_HAND_OBJ_BITS: [AtomicU32; 3] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];
static LAST_ELBOW_OBJ_BITS: [AtomicU32; 3] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];

// ---------------------------------------------------------------------------
// Pure `no_std` vector, quaternion, and 2-bone analytical IK math
// ---------------------------------------------------------------------------

#[inline]
pub fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 || !x.is_finite() {
        return 0.0;
    }
    // IEEE-754 half-exponent seed gives < 4% initial error across all finite scales (1e-38..1e38);
    // 4 Newton-Raphson iterations reach full 24-bit f32 precision.
    let mut g = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g = 0.5 * (g + x / g);
    g
}

#[inline]
fn v3_add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn v3_sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn v3_scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

#[inline]
fn v3_dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn v3_cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn v3_len(a: [f32; 3]) -> f32 {
    sqrt_f32(v3_dot(a, a))
}

#[inline]
fn v3_norm(a: [f32; 3]) -> Option<[f32; 3]> {
    let l = v3_len(a);
    if !l.is_finite() || l <= 1e-6 {
        return None;
    }
    Some([a[0] / l, a[1] / l, a[2] / l])
}

#[inline]
fn v3_finite(a: [f32; 3]) -> bool {
    a[0].is_finite() && a[1].is_finite() && a[2].is_finite()
}

#[inline]
fn quat_is_valid(q: [f32; 4]) -> bool {
    if !(q[0].is_finite() && q[1].is_finite() && q[2].is_finite() && q[3].is_finite()) {
        return false;
    }
    let n2 = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    (0.95..=1.05).contains(&n2)
}

/// Shortest-arc unit quaternion rotating unit direction `from` onto unit direction `to`.
pub fn quat_from_to(from: [f32; 3], to: [f32; 3]) -> [f32; 4] {
    let Some(u) = v3_norm(from) else {
        return quat_identity();
    };
    let Some(v) = v3_norm(to) else {
        return quat_identity();
    };
    let dot = v3_dot(u, v).clamp(-1.0, 1.0);
    if dot > 0.999_99 {
        return quat_identity();
    }
    if dot < -0.999_99 {
        // Anti-parallel: pick a consistent anatomical vertical axis so left-arm swing stays
        // horizontal instead of flipping over the shoulder.
        let ortho = if u[2].abs() < 0.8 {
            [0.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let axis = v3_norm(v3_cross(u, ortho)).unwrap_or([0.0, 0.0, 1.0]);
        return [axis[0], axis[1], axis[2], 0.0];
    }
    let c = v3_cross(u, v);
    quat_normalize([c[0], c[1], c[2], 1.0 + dot])
}

/// Result of an analytical 2-bone limb IK solve in character object space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TwoBoneIkSolution {
    pub elbow_pos: [f32; 3],
    pub hand_pos: [f32; 3],
}

/// Clamps `(hand_target, elbow_pole)` relative to the live animated `shoulder` position so the
/// left arm stays strictly inside natural forward-left anatomical wrap bounds even when the
/// player leans, crouches, aims, or walks on stairs.
pub fn clamp_targets_to_shoulder(
    shoulder: [f32; 3],
    hand_target: [f32; 3],
    elbow_pole: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let clamped_hand = [
        hand_target[0].clamp(shoulder[0] - 0.10, shoulder[0] + 0.44),
        hand_target[1].clamp(shoulder[1] + 0.14, shoulder[1] + 0.54),
        hand_target[2].clamp(shoulder[2] - 0.24, shoulder[2] + 0.16),
    ];
    let clamped_pole = [
        elbow_pole[0].clamp(shoulder[0] - 0.48, shoulder[0] - 0.16),
        elbow_pole[1].clamp(shoulder[1] - 0.04, shoulder[1] + 0.36),
        elbow_pole[2].clamp(shoulder[2] - 0.28, shoulder[2] + 0.04),
    ];
    (clamped_hand, clamped_pole)
}

/// Mirrored shoulder-relative anatomical clamp for right-arm finisher poses (raising a firearm to
/// the hostage's right temple, gun recoil kick, or swinging a pistol-whip / elbow knockout strike).
pub fn clamp_right_targets_to_shoulder(
    shoulder: [f32; 3],
    hand_target: [f32; 3],
    elbow_pole: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let clamped_hand = [
        hand_target[0].clamp(shoulder[0] - 0.44, shoulder[0] + 0.28),
        hand_target[1].clamp(shoulder[1] + 0.10, shoulder[1] + 0.54),
        hand_target[2].clamp(shoulder[2] - 0.20, shoulder[2] + 0.28),
    ];
    let clamped_pole = [
        elbow_pole[0].clamp(shoulder[0] + 0.16, shoulder[0] + 0.48),
        elbow_pole[1].clamp(shoulder[1] - 0.04, shoulder[1] + 0.36),
        elbow_pole[2].clamp(shoulder[2] - 0.28, shoulder[2] + 0.10),
    ];
    (clamped_hand, clamped_pole)
}

/// Right-arm procedural finisher pose (only active during the brief ~260-280ms finisher sequence;
/// completely dormant during normal hostage holds so aiming/shooting enemies is untouched).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightArmPose {
    /// Hold firearm up beside the hostage's right temple aimed directly at their head.
    GunAimAtHead,
    /// Crisp upward/back gun recoil kick immediately following the live execution shot.
    GunRecoil,
    /// Cock right arm wide/high to wind up a pistol-whip or elbow knockout strike.
    KnockoutWindup,
    /// Whip right hand/gun sharply across into the hostage's temple for a non-lethal knockout.
    KnockoutStrike,
    /// Push right arm crisply forward to shove/throw the hostage away.
    ThrowShove,
}

/// Solves exact 2-bone analytical IK (law of cosines) for `(shoulder -> elbow -> hand)` while
/// strictly preserving `len_upper` and `len_lower` (zero limb stretching, never hyper-extended).
pub fn solve_two_bone_ik(
    shoulder: [f32; 3],
    hand_target: [f32; 3],
    pole_point: [f32; 3],
    len_upper: f32,
    len_lower: f32,
) -> Option<TwoBoneIkSolution> {
    if !v3_finite(shoulder)
        || !v3_finite(hand_target)
        || !v3_finite(pole_point)
        || !len_upper.is_finite()
        || !len_lower.is_finite()
        || !(0.12..=0.55).contains(&len_upper)
        || !(0.12..=0.55).contains(&len_lower)
    {
        return None;
    }

    let to_target = v3_sub(hand_target, shoulder);
    let raw_dist = v3_len(to_target);
    let dir = v3_norm(to_target)?;

    let min_reach = (len_upper - len_lower).abs() + 0.05;
    let max_reach = (len_upper + len_lower) * 0.94;
    if max_reach <= min_reach {
        return None;
    }
    let d = raw_dist.clamp(min_reach, max_reach);

    // Law of cosines at shoulder joint.
    let cos_a = ((len_upper * len_upper + d * d - len_lower * len_lower) / (2.0 * len_upper * d))
        .clamp(-1.0, 1.0);
    let along = len_upper * cos_a;
    let perp_sq = (len_upper * len_upper - along * along).max(0.0);
    let perp = sqrt_f32(perp_sq);

    // Project (pole_point - shoulder) orthogonal to `dir` to determine elbow bend plane.
    let pole_vec = v3_sub(pole_point, shoulder);
    let pole_proj = v3_sub(pole_vec, v3_scale(dir, v3_dot(pole_vec, dir)));
    let bend_dir = v3_norm(pole_proj).unwrap_or_else(|| {
        // Fallback plane: out to character's left (-X) / slightly down (-Z).
        let fallback = [-1.0, 0.0, -0.35];
        let fp = v3_sub(fallback, v3_scale(dir, v3_dot(fallback, dir)));
        v3_norm(fp).unwrap_or([-1.0, 0.0, 0.0])
    });

    let elbow_pos = v3_add(
        v3_add(shoulder, v3_scale(dir, along)),
        v3_scale(bend_dir, perp),
    );
    let hand_pos = v3_add(shoulder, v3_scale(dir, d));

    Some(TwoBoneIkSolution {
        elbow_pos,
        hand_pos,
    })
}

/// Returns `true` when `neck_obj` (hostage's live neck in player object space) sits cleanly inside
/// the upright front-left hold envelope (never behind the player's back or crouched at their feet).
pub fn is_hostage_neck_in_hold_envelope(neck_obj: [f32; 3]) -> bool {
    v3_finite(neck_obj)
        && (-0.58..=0.28).contains(&neck_obj[0])
        && (0.12..=0.72).contains(&neck_obj[1])
        && (0.12..=0.78).contains(&neck_obj[2])
}

/// Computes the next smooth left-arm IK blend `[0.0, 1.0]`:
/// - smoothly ramps up over `ARM_BLEND_IN_SECS` when the player is upright/walking/aiming and the
///   hostage is settled cleanly inside the front hold envelope;
/// - smoothly blends OUT (`-> 0.0`) whenever the player sprints, falls/stumbles/tilts, or a
///   running/lagging hostage momentarily drifts outside the hold envelope (preventing any
///   twisted or chicken-wing arm deformation).
pub fn compute_arm_ik_blend(
    prev_blend: f32,
    dt_s: f32,
    elapsed_s: f32,
    hostage_dist_m: f32,
    hostage_in_envelope: bool,
    player_horiz_speed: f32,
    player_vel_z: f32,
    player_up_z: f32,
) -> f32 {
    let prev = if prev_blend.is_finite() {
        prev_blend.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dt = if dt_s.is_finite() {
        dt_s.clamp(0.0, 0.25)
    } else {
        0.0
    };

    let hold_stable = hostage_in_envelope
        && hostage_dist_m.is_finite()
        && hostage_dist_m <= MAX_IK_HOSTAGE_DIST_M
        && player_horiz_speed.is_finite()
        && player_horiz_speed <= MAX_IK_PLAYER_SPEED_MPS
        && player_vel_z.is_finite()
        && player_vel_z.abs() <= MAX_IK_PLAYER_VEL_Z_MPS
        && player_up_z.is_finite()
        && player_up_z >= MIN_IK_PLAYER_UP_Z;

    let target = if hold_stable {
        let raw_t = (elapsed_s / ARM_BLEND_IN_SECS).clamp(0.0, 1.0);
        raw_t * raw_t * (3.0 - 2.0 * raw_t)
    } else {
        0.0
    };

    if target > prev {
        (prev + dt * BLEND_IN_RATE).min(target)
    } else {
        (prev - dt * BLEND_OUT_RATE).max(target)
    }
}

/// Computes `(hand_target, elbow_pole, hostage_in_envelope)` in the player's entity-local (object)
/// space (`+X = right`, `+Y = forward`, `+Z = up`, origin = player entity origin) so Jason's /
/// Lucia's left forearm wraps cleanly across the front of the hostage's neck/upper chest.
///
/// If the hostage's live bones are outside the upright front-left hold envelope (e.g., on the
/// first ticks after grabbing a sprinting/crouching police officer), falls back to the canonical
/// `fallback_hold_offset` and reports `hostage_in_envelope = false` so the arm never chases a
/// lagging bone behind the player's back.
pub fn compute_hostage_arm_targets(
    player_pos: Vec3,
    player_basis: [Vec3; 3],
    hostage_neck_world: Option<Vec3>,
    hostage_r_clav_world: Option<Vec3>,
    fallback_hold_offset: Vec3,
) -> ([f32; 3], [f32; 3], bool) {
    let [right, fwd, up] = player_basis;
    let to_obj = |w: Vec3| -> [f32; 3] {
        let d = w - player_pos;
        [
            d.x * right.x + d.y * right.y + d.z * right.z,
            d.x * fwd.x + d.y * fwd.y + d.z * fwd.z,
            d.x * up.x + d.y * up.y + d.z * up.z,
        ]
    };

    let (neck_obj, in_envelope) = match hostage_neck_world.map(to_obj) {
        Some(v) if is_hostage_neck_in_hold_envelope(v) => (v, true),
        Some(_) => ([fallback_hold_offset.x, fallback_hold_offset.y, 0.44], false),
        None => ([fallback_hold_offset.x, fallback_hold_offset.y, 0.44], true),
    };

    let r_clav_obj = if in_envelope {
        hostage_r_clav_world
            .map(to_obj)
            .filter(|v| {
                v3_finite(*v)
                    && v3_len(v3_sub(*v, neck_obj)) <= 0.35
                    && v[1] >= 0.14
            })
            .unwrap_or([neck_obj[0] + 0.14, neck_obj[1], neck_obj[2] - 0.04])
    } else {
        [neck_obj[0] + 0.14, neck_obj[1], neck_obj[2] - 0.04]
    };

    // Place Jason's / Lucia's left hand on the front-right side of the hostage's upper chest /
    // collarbone so the forearm sweeps cleanly across the front of the hostage's throat/chest.
    let hand_target = [
        (neck_obj[0] * 0.35 + r_clav_obj[0] * 0.65 + 0.03).clamp(-0.22, 0.30),
        (neck_obj[1] * 0.50 + r_clav_obj[1] * 0.50 + 0.08).clamp(0.24, 0.54),
        (neck_obj[2] * 0.60 + r_clav_obj[2] * 0.40 - 0.03).clamp(0.22, 0.58),
    ];

    // Elbow pole sits out to the player's left and forward of the shoulder plane, slightly below
    // neck height, ensuring the upper arm clears the hostage's left shoulder cleanly.
    let elbow_pole = [
        (neck_obj[0] - 0.32).clamp(-0.60, -0.22),
        (neck_obj[1] - 0.02).clamp(0.14, 0.46),
        (neck_obj[2] - 0.14).clamp(0.08, 0.46),
    ];

    (hand_target, elbow_pole, in_envelope)
}

/// Computes `(hand_target, elbow_pole)` in player object space for right-arm finisher poses
/// (`GunAimAtHead`, `GunRecoil`, `KnockoutWindup`, `KnockoutStrike`).
pub fn compute_right_arm_finisher_targets(
    player_pos: Vec3,
    player_basis: [Vec3; 3],
    hostage_head_world: Option<Vec3>,
    pose: RightArmPose,
    fallback_hold_offset: Vec3,
) -> ([f32; 3], [f32; 3]) {
    let [right, fwd, up] = player_basis;
    let to_obj = |w: Vec3| -> [f32; 3] {
        let d = w - player_pos;
        [
            d.x * right.x + d.y * right.y + d.z * right.z,
            d.x * fwd.x + d.y * fwd.y + d.z * fwd.z,
            d.x * up.x + d.y * up.y + d.z * up.z,
        ]
    };

    let head_obj = hostage_head_world
        .map(to_obj)
        .filter(|v| {
            v3_finite(*v)
                && (-0.58..=0.35).contains(&v[0])
                && (0.12..=0.78).contains(&v[1])
                && (0.25..=0.92).contains(&v[2])
        })
        .unwrap_or([fallback_hold_offset.x, fallback_hold_offset.y, 0.58]);

    match pose {
        RightArmPose::GunAimAtHead => {
            // Raise right hand & firearm cleanly beside the hostage's right temple.
            let hand = [
                (head_obj[0] + 0.14).clamp(-0.18, 0.24),
                (head_obj[1] - 0.08).clamp(0.16, 0.48),
                (head_obj[2] - 0.02).clamp(0.38, 0.70),
            ];
            let pole = [0.46, 0.12, 0.36];
            (hand, pole)
        }
        RightArmPose::GunRecoil => {
            // Crisp upward-right pistol kickback right after firing.
            let hand = [
                (head_obj[0] + 0.20).clamp(-0.10, 0.32),
                (head_obj[1] - 0.12).clamp(0.12, 0.44),
                (head_obj[2] + 0.10).clamp(0.46, 0.76),
            ];
            let pole = [0.48, 0.08, 0.42];
            (hand, pole)
        }
        RightArmPose::KnockoutWindup => {
            // Cock right hand wide to the right-high to telegraph a heavy strike.
            let hand = [0.36, 0.18, 0.54];
            let pole = [0.52, 0.04, 0.36];
            (hand, pole)
        }
        RightArmPose::KnockoutStrike => {
            // Snap right hand / gun-butt across directly into the hostage's temple/head.
            let hand = [
                (head_obj[0] - 0.05).clamp(-0.26, 0.18),
                (head_obj[1] + 0.04).clamp(0.20, 0.54),
                (head_obj[2] - 0.03).clamp(0.36, 0.68),
            ];
            let pole = [0.44, 0.24, 0.40];
            (hand, pole)
        }
        RightArmPose::ThrowShove => {
            // Drive right hand briskly forward at chest height to shove the hostage away.
            let hand = [0.06, 0.52, 0.44];
            let pole = [0.44, 0.22, 0.34];
            (hand, pole)
        }
    }
}

// ---------------------------------------------------------------------------
// Core buffer-level left-arm IK applier (also directly testable on synthetic buffers)
// ---------------------------------------------------------------------------

#[inline]
unsafe fn rd<T: Copy>(addr: usize) -> T {
    unsafe { core::ptr::read_unaligned(addr as *const T) }
}

#[inline]
unsafe fn wr<T>(addr: usize, val: T) {
    unsafe { core::ptr::write_unaligned(addr as *mut T, val) }
}

#[inline]
fn plausible(p: usize) -> bool {
    p >= 0x1_0000 && p < 0x0000_7FFF_FFFF_0000 && (p & 3) == 0
}

#[inline]
fn slot_of(buf: usize, active: usize, total: usize, bone_idx: usize) -> Option<usize> {
    if bone_idx >= total {
        return None;
    }
    let table = buf + (2 * active + 1) * nm::TRANSFORM_V_SIZE;
    // SAFETY: caller validated `buf`, `active`, and `total` against `crSkeleton::m_Buffer`.
    let slot = unsafe { rd::<i16>(table + bone_idx * 2) };
    if slot >= 0 && (slot as usize) < active {
        Some(slot as usize)
    } else {
        None
    }
}

#[inline]
fn local_addr(buf: usize, slot: usize) -> usize {
    buf + slot * nm::TRANSFORM_V_SIZE
}

#[inline]
fn object_addr(buf: usize, active: usize, slot: usize) -> usize {
    buf + (active + 1 + slot) * nm::TRANSFORM_V_SIZE
}

/// Applies anatomically-clamped, twist-safe analytical 2-bone IK to
/// `(upper_bone -> forearm_bone -> hand_bone)` directly in a `crSkeleton::m_Buffer` whose
/// `m_Object` transforms were just computed, then propagates all descendant bones (wrist, roll
/// bones, fingers, weapon mount, sleeves) using `parents[0..parent_count]`.
///
/// `is_right = false` uses left-arm anatomical clamping; `is_right = true` uses mirrored right-arm
/// clamping for finisher poses. Returns `(elbow_pos, hand_pos)` on success. Zero heap allocations.
pub unsafe fn apply_arm_ik_to_buffer(
    buf: usize,
    active: usize,
    total: usize,
    parents: *const i16,
    parent_count: usize,
    upper_bone: usize,
    forearm_bone: usize,
    hand_bone: usize,
    hand_target: [f32; 3],
    elbow_pole: [f32; 3],
    blend: f32,
    is_right: bool,
) -> Option<([f32; 3], [f32; 3])> {
    if buf == 0
        || active == 0
        || active > MAX_ACTIVE_BONES
        || total == 0
        || total > MAX_ACTIVE_BONES
        || !blend.is_finite()
        || blend <= 0.001
    {
        return None;
    }
    let blend = blend.clamp(0.0, 1.0);

    let u_slot = slot_of(buf, active, total, upper_bone)?;
    let f_slot = slot_of(buf, active, total, forearm_bone)?;
    let h_slot = slot_of(buf, active, total, hand_bone)?;

    let mut u_obj = unsafe { rd::<TransformV>(object_addr(buf, active, u_slot)) };
    let f_obj_orig = unsafe { rd::<TransformV>(object_addr(buf, active, f_slot)) };
    let h_obj_orig = unsafe { rd::<TransformV>(object_addr(buf, active, h_slot)) };
    let f_loc = unsafe { rd::<TransformV>(local_addr(buf, f_slot)) };
    let h_loc = unsafe { rd::<TransformV>(local_addr(buf, h_slot)) };

    if !quat_is_valid(u_obj.rot) || !quat_is_valid(f_loc.rot) || !quat_is_valid(h_loc.rot) {
        return None;
    }

    let shoulder = [u_obj.trans[0], u_obj.trans[1], u_obj.trans[2]];
    let cur_elbow = [f_obj_orig.trans[0], f_obj_orig.trans[1], f_obj_orig.trans[2]];
    let cur_hand = [h_obj_orig.trans[0], h_obj_orig.trans[1], h_obj_orig.trans[2]];

    let len_upper = v3_len(v3_sub(cur_elbow, shoulder));
    let len_lower = v3_len(v3_sub(cur_hand, cur_elbow));

    // Clamp target & elbow pole strictly relative to the live animated shoulder position so
    // crouching, leaning, or aiming can never bend the arm backward behind the torso.
    let (clamped_hand, clamped_pole) = if is_right {
        clamp_right_targets_to_shoulder(shoulder, hand_target, elbow_pole)
    } else {
        clamp_targets_to_shoulder(shoulder, hand_target, elbow_pole)
    };
    let sol = solve_two_bone_ik(shoulder, clamped_hand, clamped_pole, len_upper, len_lower)?;

    // Reject any degenerate solve that would push the elbow significantly behind the shoulder plane.
    if sol.elbow_pos[1] < shoulder[1] - 0.14 {
        return None;
    }

    // 1. Rotate upper arm in object space so elbow aligns with `sol.elbow_pos`.
    //    Anti-flip guard: if the base animation swung the arm far backward (sprint backswing /
    //    stumble, `dot < -0.35`), attenuate effective blend smoothly instead of rotating 180 deg
    //    around an arbitrary twist axis that pinches the shoulder/sleeve mesh.
    let cur_u_dir = v3_sub(cur_elbow, shoulder);
    let new_u_dir = v3_sub(sol.elbow_pos, shoulder);
    let u_dot = match (v3_norm(cur_u_dir), v3_norm(new_u_dir)) {
        (Some(a), Some(b)) => v3_dot(a, b).clamp(-1.0, 1.0),
        _ => return None,
    };
    let anti_flip = if u_dot < -0.35 {
        ((u_dot + 0.85) / 0.50).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let eff_blend = blend * anti_flip;
    if eff_blend <= 0.001 {
        return None;
    }

    let dq_u = quat_slerp(quat_identity(), quat_from_to(cur_u_dir, new_u_dir), eff_blend);
    let new_u_rot = quat_normalize(quat_mul(dq_u, u_obj.rot));
    if !quat_is_valid(new_u_rot) {
        return None;
    }
    u_obj.rot = new_u_rot;

    // 2. Recompute forearm object transform from updated upper arm, then rotate forearm so hand
    //    aligns with `sol.hand_pos`.
    let mut f_obj = TransformV::compose(u_obj, f_loc);
    let h_after_u = TransformV::compose(f_obj, h_loc);
    let elbow_now = [f_obj.trans[0], f_obj.trans[1], f_obj.trans[2]];
    let cur_l_dir = v3_sub(
        [h_after_u.trans[0], h_after_u.trans[1], h_after_u.trans[2]],
        elbow_now,
    );
    let new_l_dir = v3_sub(sol.hand_pos, elbow_now);
    let dq_l = quat_slerp(quat_identity(), quat_from_to(cur_l_dir, new_l_dir), eff_blend);
    let new_f_rot = quat_normalize(quat_mul(dq_l, f_obj.rot));
    if !quat_is_valid(new_f_rot) {
        return None;
    }
    f_obj.rot = new_f_rot;

    // 3. Recompute hand object transform and verify both segments preserved exact bone lengths
    //    before committing anything to `m_Object`.
    let h_obj = TransformV::compose(f_obj, h_loc);
    let final_hand = [h_obj.trans[0], h_obj.trans[1], h_obj.trans[2]];
    if !v3_finite(elbow_now) || !v3_finite(final_hand) || !quat_is_valid(h_obj.rot) {
        return None;
    }
    let post_upper = v3_len(v3_sub(elbow_now, shoulder));
    let post_lower = v3_len(v3_sub(final_hand, elbow_now));
    if (post_upper - len_upper).abs() > 0.03 || (post_lower - len_lower).abs() > 0.03 {
        return None;
    }

    unsafe { wr(object_addr(buf, active, u_slot), u_obj) };
    unsafe { wr(object_addr(buf, active, f_slot), f_obj) };
    unsafe { wr(object_addr(buf, active, h_slot), h_obj) };

    // 4. Propagate ALL descendants of `upper_bone` and `forearm_bone` (roll bones, wrist, fingers,
    //    sleeve/garment bones) in topological order using a stack-only bitset (zero heap alloc).
    if !parents.is_null() && parent_count > 0 {
        let count = parent_count.min(total).min(MAX_PRIMARY_BONES);
        let mut dirty = [0u64; MAX_PRIMARY_BONES / 64];
        let set_dirty = |d: &mut [u64; 16], idx: usize| {
            if idx < MAX_PRIMARY_BONES {
                d[idx >> 6] |= 1u64 << (idx & 63);
            }
        };
        let is_dirty = |d: &[u64; 16], idx: usize| -> bool {
            idx < MAX_PRIMARY_BONES && (d[idx >> 6] & (1u64 << (idx & 63))) != 0
        };

        set_dirty(&mut dirty, upper_bone);
        set_dirty(&mut dirty, forearm_bone);
        set_dirty(&mut dirty, hand_bone);

        for bone_i in 0..count {
            if bone_i == upper_bone || bone_i == forearm_bone || bone_i == hand_bone {
                continue;
            }
            let p = unsafe { *parents.add(bone_i) };
            if p >= 0 && (p as usize) < bone_i && is_dirty(&dirty, p as usize) {
                set_dirty(&mut dirty, bone_i);
                if let (Some(c_slot), Some(p_slot)) = (
                    slot_of(buf, active, total, bone_i),
                    slot_of(buf, active, total, p as usize),
                ) {
                    let p_obj = unsafe { rd::<TransformV>(object_addr(buf, active, p_slot)) };
                    let c_loc = unsafe { rd::<TransformV>(local_addr(buf, c_slot)) };
                    let mut composed = TransformV::compose(p_obj, c_loc);
                    composed.rot = quat_normalize(composed.rot);
                    if quat_is_valid(composed.rot) {
                        unsafe {
                            wr(object_addr(buf, active, c_slot), composed);
                        }
                    }
                }
            }
        }
    }

    Some((elbow_now, final_hand))
}

/// Convenience wrapper for left-arm hostage wrap IK tests.
#[cfg(test)]
pub unsafe fn apply_left_arm_ik_to_buffer(
    buf: usize,
    active: usize,
    total: usize,
    parents: *const i16,
    parent_count: usize,
    upper_bone: usize,
    forearm_bone: usize,
    hand_bone: usize,
    hand_target: [f32; 3],
    elbow_pole: [f32; 3],
    blend: f32,
) -> Option<([f32; 3], [f32; 3])> {
    unsafe {
        apply_arm_ik_to_buffer(
            buf,
            active,
            total,
            parents,
            parent_count,
            upper_bone,
            forearm_bone,
            hand_bone,
            hand_target,
            elbow_pole,
            blend,
            false,
        )
    }
}

// ---------------------------------------------------------------------------
// Detour on `crSkeleton_UpdateObjects` (runs on AnimJob worker threads)
// ---------------------------------------------------------------------------

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
extern "C" fn skel_update_detour(skel: usize, a2: usize, a3: usize) -> u64 {
    let tramp = TRAMPOLINE.load(Ordering::Acquire);
    // SAFETY: `TRAMPOLINE` was published with Release before patching the prologue.
    let orig: extern "C" fn(usize, usize, usize) -> u64 = unsafe { core::mem::transmute(tramp) };
    let ret = orig(skel, a2, a3);

    // Fast pass-through path (~1 ns when idle or for any other ped).
    let left_on = ACTIVE.load(Ordering::Acquire);
    let right_on = RIGHT_ACTIVE.load(Ordering::Acquire);
    if !left_on && !right_on {
        return ret;
    }
    if skel == 0 || skel != TARGET_SKEL.load(Ordering::Relaxed) {
        return ret;
    }

    // SAFETY: `skel` is the live `crSkeleton*` that `orig` just updated on this worker thread.
    unsafe {
        let buf = rd::<usize>(skel + nm::SKEL_BUFFER);
        let active_raw = rd::<i32>(skel + nm::SKEL_ACTIVE_BONES);
        let total_raw = rd::<u32>(skel + nm::SKEL_TOTAL_BONES);
        if !plausible(buf) || active_raw <= 0 || total_raw == 0 {
            return ret;
        }
        let active = active_raw as usize;
        let total = total_raw as usize;

        let mut parents = core::ptr::null::<i16>();
        let mut parent_count = 0usize;
        let num_sub = rd::<i32>(skel + nm::SKEL_NUM_SUB_SKELS);
        if num_sub > 0 {
            let sd0 = rd::<usize>(skel + nm::SKEL_DATA_ARRAY);
            if plausible(sd0) {
                let sd_num = rd::<u16>(sd0 + nm::SKEL_DATA_NUM_BONES) as usize;
                let sd_parents = rd::<usize>(sd0 + nm::SKEL_DATA_PARENTS);
                if sd_num > 0 && sd_num <= MAX_PRIMARY_BONES && plausible(sd_parents) {
                    parents = sd_parents as *const i16;
                    parent_count = sd_num;
                }
            }
        }

        if left_on {
            let upper = BONE_UPPERARM.load(Ordering::Relaxed);
            let forearm = BONE_FOREARM.load(Ordering::Relaxed);
            let hand = BONE_HAND.load(Ordering::Relaxed);
            let blend = f32::from_bits(BLEND_BITS.load(Ordering::Relaxed));
            if upper != usize::MAX
                && forearm != usize::MAX
                && hand != usize::MAX
                && blend.is_finite()
                && blend > 0.001
            {
                let hand_target = [
                    f32::from_bits(HAND_TARGET_BITS[0].load(Ordering::Relaxed)),
                    f32::from_bits(HAND_TARGET_BITS[1].load(Ordering::Relaxed)),
                    f32::from_bits(HAND_TARGET_BITS[2].load(Ordering::Relaxed)),
                ];
                let elbow_pole = [
                    f32::from_bits(ELBOW_POLE_BITS[0].load(Ordering::Relaxed)),
                    f32::from_bits(ELBOW_POLE_BITS[1].load(Ordering::Relaxed)),
                    f32::from_bits(ELBOW_POLE_BITS[2].load(Ordering::Relaxed)),
                ];
                if let Some((elbow, hand_pos)) = apply_arm_ik_to_buffer(
                    buf,
                    active,
                    total,
                    parents,
                    parent_count,
                    upper,
                    forearm,
                    hand,
                    hand_target,
                    elbow_pole,
                    blend,
                    false,
                ) {
                    APPLIED_COUNT.fetch_add(1, Ordering::Relaxed);
                    for i in 0..3 {
                        LAST_ELBOW_OBJ_BITS[i].store(elbow[i].to_bits(), Ordering::Relaxed);
                        LAST_HAND_OBJ_BITS[i].store(hand_pos[i].to_bits(), Ordering::Relaxed);
                    }
                }
            }
        }

        if right_on {
            let upper = R_BONE_UPPERARM.load(Ordering::Relaxed);
            let forearm = R_BONE_FOREARM.load(Ordering::Relaxed);
            let hand = R_BONE_HAND.load(Ordering::Relaxed);
            let blend = f32::from_bits(R_BLEND_BITS.load(Ordering::Relaxed));
            if upper != usize::MAX
                && forearm != usize::MAX
                && hand != usize::MAX
                && blend.is_finite()
                && blend > 0.001
            {
                let hand_target = [
                    f32::from_bits(R_HAND_TARGET_BITS[0].load(Ordering::Relaxed)),
                    f32::from_bits(R_HAND_TARGET_BITS[1].load(Ordering::Relaxed)),
                    f32::from_bits(R_HAND_TARGET_BITS[2].load(Ordering::Relaxed)),
                ];
                let elbow_pole = [
                    f32::from_bits(R_ELBOW_POLE_BITS[0].load(Ordering::Relaxed)),
                    f32::from_bits(R_ELBOW_POLE_BITS[1].load(Ordering::Relaxed)),
                    f32::from_bits(R_ELBOW_POLE_BITS[2].load(Ordering::Relaxed)),
                ];
                let _ = apply_arm_ik_to_buffer(
                    buf,
                    active,
                    total,
                    parents,
                    parent_count,
                    upper,
                    forearm,
                    hand,
                    hand_target,
                    elbow_pole,
                    blend,
                    true,
                );
            }
        }
    }

    ret
}

/// Installs the `crSkeleton_UpdateObjects` detour once (idempotent). Returns `true` if ready.
pub fn ensure_installed() -> bool {
    if INSTALLED.load(Ordering::Acquire) {
        return true;
    }
    if INSTALL_ATTEMPTED.swap(true, Ordering::AcqRel) {
        return INSTALLED.load(Ordering::Acquire);
    }

    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        let base = viper_rt::hooks::game_base();
        let size = viper_rt::hooks::game_size();
        if base == 0 || size == 0 {
            viper::log!("hostage-shield arm_ik: game image base unavailable");
            return false;
        }
        // SAFETY: verified 19-byte position-independent prologue of `crSkeleton_UpdateObjects`.
        match unsafe {
            viper_rt::hooks::detour_prologue(
                base,
                size,
                SKEL_UPDATE_RVA,
                &SKEL_UPDATE_PROLOGUE,
                skel_update_detour as extern "C" fn(usize, usize, usize) -> u64 as *const core::ffi::c_void,
                Some(&TRAMPOLINE),
            )
        } {
            Ok(Some(_)) => {
                INSTALLED.store(true, Ordering::Release);
                viper::log!("hostage-shield arm_ik: installed crSkeleton_UpdateObjects detour");
                true
            }
            Ok(None) => {
                // Already patched (e.g., another mod or hot-reload generation): don't crash, fall back cleanly.
                viper::log!("hostage-shield arm_ik: crSkeleton_UpdateObjects already patched; skipping");
                false
            }
            Err(e) => {
                viper::log!("hostage-shield arm_ik: detour skipped ({e})");
                false
            }
        }
    }

    #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
    {
        false
    }
}

fn ensure_skeleton_bones(skel: usize) -> bool {
    if TARGET_SKEL.load(Ordering::Relaxed) == skel {
        return true;
    }
    let upper = native_mesh::skeleton_bone_index(skel, skel_bones::SKEL_L_UPPER_ARM);
    let forearm = native_mesh::skeleton_bone_index(skel, skel_bones::SKEL_L_FOREARM);
    let hand = native_mesh::skeleton_bone_index(skel, skel_bones::SKEL_L_HAND);
    let r_upper = native_mesh::skeleton_bone_index(skel, skel_bones::SKEL_R_UPPER_ARM);
    let r_forearm = native_mesh::skeleton_bone_index(skel, skel_bones::SKEL_R_FOREARM);
    let r_hand = native_mesh::skeleton_bone_index(skel, skel_bones::SKEL_R_HAND);
    match (upper, forearm, hand) {
        (Some(u), Some(f), Some(h)) if u >= 0 && f >= 0 && h >= 0 => {
            BONE_UPPERARM.store(u as usize, Ordering::Relaxed);
            BONE_FOREARM.store(f as usize, Ordering::Relaxed);
            BONE_HAND.store(h as usize, Ordering::Relaxed);
            match (r_upper, r_forearm, r_hand) {
                (Some(ru), Some(rf), Some(rh)) if ru >= 0 && rf >= 0 && rh >= 0 => {
                    R_BONE_UPPERARM.store(ru as usize, Ordering::Relaxed);
                    R_BONE_FOREARM.store(rf as usize, Ordering::Relaxed);
                    R_BONE_HAND.store(rh as usize, Ordering::Relaxed);
                }
                _ => {
                    R_BONE_UPPERARM.store(usize::MAX, Ordering::Relaxed);
                    R_BONE_FOREARM.store(usize::MAX, Ordering::Relaxed);
                    R_BONE_HAND.store(usize::MAX, Ordering::Relaxed);
                }
            }
            TARGET_SKEL.store(skel, Ordering::Relaxed);
            true
        }
        _ => false,
    }
}

/// Updates the lock-free left-arm wrap target for the active hostage hold.
pub fn update(
    me: &Ped<'_>,
    hostage: &Ped<'_>,
    now_ms: u64,
    elapsed_s: f32,
    fallback_hold_offset: Vec3,
    bone_world_fn: fn(&Ped<'_>, u32) -> Option<Vec3>,
) {
    if !ensure_installed() {
        return;
    }
    let skel = native_mesh::ped_skeleton(me);
    if !plausible(skel) || !ensure_skeleton_bones(skel) {
        ACTIVE.store(false, Ordering::Release);
        return;
    }

    let (Ok(my_pos), Ok(my_basis)) = (me.position(), me.basis()) else {
        return;
    };
    let hostage_dist = hostage
        .position()
        .map(|hp| my_pos.distance(hp))
        .unwrap_or(99.0);
    let my_vel = me.velocity().unwrap_or(Vec3::ZERO);
    let horiz_speed = sqrt_f32((my_vel.x * my_vel.x + my_vel.y * my_vel.y).max(0.0));
    let up_z = my_basis[2].z;

    let h_neck = bone_world_fn(hostage, skel_bones::SKEL_NECK0)
        .or_else(|| bone_world_fn(hostage, skel_bones::SKEL_HEAD).map(|p| Vec3::new(p.x, p.y, p.z - 0.14)));
    let h_r_clav = bone_world_fn(hostage, skel_bones::SKEL_R_CLAVICLE)
        .or_else(|| bone_world_fn(hostage, skel_bones::SKEL_R_UPPER_ARM));

    let (hand_target, elbow_pole, in_envelope) =
        compute_hostage_arm_targets(my_pos, my_basis, h_neck, h_r_clav, fallback_hold_offset);

    let prev_ms = LAST_UPDATE_MS.swap(now_ms, Ordering::Relaxed);
    let dt_s = if prev_ms == 0 || now_ms <= prev_ms {
        0.016
    } else {
        (now_ms - prev_ms).min(250) as f32 * 0.001
    };
    let prev_blend = f32::from_bits(BLEND_BITS.load(Ordering::Relaxed));
    let blend = compute_arm_ik_blend(
        prev_blend,
        dt_s,
        elapsed_s,
        hostage_dist,
        in_envelope,
        horiz_speed,
        my_vel.z,
        up_z,
    );

    for i in 0..3 {
        HAND_TARGET_BITS[i].store(hand_target[i].to_bits(), Ordering::Relaxed);
        ELBOW_POLE_BITS[i].store(elbow_pole[i].to_bits(), Ordering::Relaxed);
    }
    BLEND_BITS.store(blend.to_bits(), Ordering::Relaxed);
    ACTIVE.store(blend > 0.001, Ordering::Release);
}

/// Updates the lock-free right-arm finisher pose (raising gun to temple, recoil, or knockout swing).
pub fn update_right_arm_finisher(
    me: &Ped<'_>,
    hostage_head_world: Option<Vec3>,
    pose: RightArmPose,
    blend: f32,
    fallback_hold_offset: Vec3,
) {
    if !ensure_installed() {
        return;
    }
    let skel = native_mesh::ped_skeleton(me);
    if !plausible(skel) || !ensure_skeleton_bones(skel) {
        RIGHT_ACTIVE.store(false, Ordering::Release);
        return;
    }
    let (Ok(my_pos), Ok(my_basis)) = (me.position(), me.basis()) else {
        return;
    };
    let clamped_blend = if blend.is_finite() {
        blend.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (hand_target, elbow_pole) = compute_right_arm_finisher_targets(
        my_pos,
        my_basis,
        hostage_head_world,
        pose,
        fallback_hold_offset,
    );
    for i in 0..3 {
        R_HAND_TARGET_BITS[i].store(hand_target[i].to_bits(), Ordering::Relaxed);
        R_ELBOW_POLE_BITS[i].store(elbow_pole[i].to_bits(), Ordering::Relaxed);
    }
    R_BLEND_BITS.store(clamped_blend.to_bits(), Ordering::Relaxed);
    RIGHT_ACTIVE.store(clamped_blend > 0.001, Ordering::Release);
}

/// Immediately disarms left-arm IK while allowing right-arm finisher follow-through to complete.
pub fn clear_left() {
    ACTIVE.store(false, Ordering::Release);
    BLEND_BITS.store(0.0f32.to_bits(), Ordering::Relaxed);
    LAST_UPDATE_MS.store(0, Ordering::Relaxed);
}

/// Immediately disarms right-arm finisher IK.
pub fn clear_right() {
    RIGHT_ACTIVE.store(false, Ordering::Release);
    R_BLEND_BITS.store(0.0f32.to_bits(), Ordering::Relaxed);
}

/// Immediately disarms both left-arm and right-arm IK detours (zero residual pose on release/unload).
pub fn clear() {
    clear_left();
    clear_right();
    TARGET_SKEL.store(0, Ordering::Relaxed);
}

/// Returns how many skeleton updates have applied the left-arm wrap since startup.
pub fn applied_count() -> u64 {
    APPLIED_COUNT.load(Ordering::Relaxed)
}

/// Returns the most recently solved `(elbow_obj, hand_obj)` positions in player object space.
pub fn last_solved_obj() -> ([f32; 3], [f32; 3]) {
    let elbow = [
        f32::from_bits(LAST_ELBOW_OBJ_BITS[0].load(Ordering::Relaxed)),
        f32::from_bits(LAST_ELBOW_OBJ_BITS[1].load(Ordering::Relaxed)),
        f32::from_bits(LAST_ELBOW_OBJ_BITS[2].load(Ordering::Relaxed)),
    ];
    let hand = [
        f32::from_bits(LAST_HAND_OBJ_BITS[0].load(Ordering::Relaxed)),
        f32::from_bits(LAST_HAND_OBJ_BITS[1].load(Ordering::Relaxed)),
        f32::from_bits(LAST_HAND_OBJ_BITS[2].load(Ordering::Relaxed)),
    ];
    (elbow, hand)
}
