# Changelog

## v0.1.18

- **Fixed: `L1` (`LB`) weapon-wheel conflict with throwing and hostage hold actions on PS5 DualSense / Xbox controllers!**
  - **Root cause**: Previously, all four hold actions (`Release`, `Throw`, `Knockout`, `Execute`) used `L1/LB + Face` chords (including `L1 + Circle` for Throw and `L1 + Square` for Execute), while `L1` in GTA VI opens the weapon wheel and quick-holsters weapons — and `Circle`/`B` is Cancel/Reload! Furthermore, `L1` suppression only triggered after `L1` was already pressed (and was skipped when `physical_pad.lb` was false), allowing `L1` to leak into the weapon wheel and quick-holster right when pressing Throw or Execute.
  - **Zero-Conflict Single-Press Hold Controls (`Smart Hold (R1/RB + D-Pad)` default preset)**:
    - **Grab (on foot)**: `L1/LB + Triangle/Y` (familiar grab chord; now keeps `L1` weapon-wheel & enter-vehicle controls suppressed until `L1` is fully released + 350 ms tail so releasing `L1` after grabbing never flashes the weapon wheel or holsters your gun).
    - **Throw**: single-press **`R1` / `RB`** (cover is cleanly suppressed while holding — zero `L1` weapon-wheel conflict, zero `Circle` reload conflict, and thumb never leaves the sticks!).
    - **Release**: single-press **`D-Pad Right`** (`INPUT_CONTEXT` suppressed while holding).
    - **Knockout (Non-Lethal)**: single-press **`D-Pad Up`** (`INPUT_PHONE` suppressed while holding).
    - **Execute (Gun)**: single-press **`D-Pad Down`** (`INPUT_CHARACTER_WHEEL` / `INPUT_HUD_SPECIAL` suppressed while holding; ignores presses while `Create/View` or `Options/Menu` or `L1` is held so VIper's `Create + D-Pad Down` mod menu chord and weapon-wheel navigation never collide).
    - **Full `D-Pad Controls` preset** also updated with complete 4-way D-Pad suppression + post-action suppression tail and menu-chord guard, and keyboard `Q`/`E`/`Alt` inputs no longer bleed into controller detection when a pad is connected or keyboard is active.
- **Fixed: Gun Execution sometimes falsely reporting `"Equip a gun to execute"` while carrying a firearm!**
  - **Root cause**: `player_held_firearm` previously depended on `Ped::weapon_in_hand()` (which gated on `IS_PED_ARMED(h, 7)`) plus a narrow weapon-group allowlist (`is_weapon_group_firearm`), rejecting GTA VI firearms in unnamed weapon groups (e.g. `0xDC8F_B3E9`) or unlisted/dropped weapon hashes when `IS_PED_ARMED(h, 2)` returned `false`, and failing whenever `L1` weapon-wheel / quick-holster / draw transitions transiently reported `HANDS`/`0` or when the player's gun was holstered.
  - **4-Tier Bulletproof Firearm Detection + Diagnostic Logging**:
    1. Reads raw `GET_CURRENT_PED_WEAPON` (without `IS_PED_ARMED` gate) AND direct `CPedWeaponManager` right-hand `EQUIP_SLOTS_GET_WEAPON_HASH(slots, 0)` + `IS_PED_ARMED` bitmask (`melee | guns | thrown`).
    2. Switches from a narrow allowlist to a **strict non-firearm denylist** (rejecting only unarmed/hands and known `Melee`/`Thrown` weapons, while accepting all GTA VI firearms including unnamed/unknown firearm hashes).
    3. Falls back to the **last-held firearm** (3 s grace window or still in inventory) if `L1`/reload/draw transiently cleared the current weapon, and to any **holstered firearm in inventory** (preferring sidearms/pistols first, automatically calling `select_weapon` to draw it for the shot).
    4. Logs exact `raw_weapon`, `slot0`, `armed_bits`, `category`, `last_gun`, `inv_gun`, `resolved`, and `source` on every Execute press for instant diagnostics.

## v0.1.17

- **Fixed: throwing / shoving a hostage (`3` / `L1+Circle` / `LB+B` / `D-Pad Left`) now genuinely launches and tumbles them through the air!**
  - **Root cause**: Previously, `action_throw_hostage` only called `set_can_ragdoll(true)` (which allows ragdoll without entering it), re-enabled collision while overlapping the player's capsule on the same frame as `DETACH_ENTITY`, applied a single-frame velocity/impulse to a grounded standing ped, and then immediately called `Ped::flee_from` on that exact same frame — causing GTA VI's locomotion controller to instantly cancel the throw velocity so the hostage just walked/jogged away instead of flying forward.
  - **True NaturalMotion Ragdoll Launch (`CTask439NMWrapper` → `TASK_RAGDOLL 319`)**: Throwing now runs a dedicated multi-tick launch sequence (`FinisherKind::Throw`) that detaches the hostage cleanly without capsule snagging, places them `0.92 m` clear in front and `0.22 m` off the ground, directly triggers GTA VI's prologue-verified NaturalMotion ragdoll (`CTask439NMWrapper` + `Ped_StartRagdollTimer` for `1.45 s`), applies forward + upward throw velocity, upper-body tumble impulse, and forward pitch angular velocity, re-enables world collision on tick 1, sustains launch momentum across ticks 1..4 (`80 ms`) so post-detach / NM-body initialization never swallows the throw, and never interrupts mid-air flight with `flee_from`.
  - **Bonus polish**: Non-lethal Knockout (`5` / `L1+Cross` / `LB+A` / `D-Pad Up`) now also triggers true GTA VI NaturalMotion ragdoll (`2.8 s`) with GTA VI's real `WEAPON_HANDS` (`0x5595_784F`) melee attribution, and `D-Pad Controls` preset now suppresses conflicting D-Pad Left/Down gameplay actions while holding a hostage.

## v0.1.16

- **New: Two Distinct Hostage Finishers — Non-Lethal Knockout (Pistol-Whip / Elbow Strike) & Lethal Gun Execution (Real Headshot)!**
  - **Diagnosed why old executions looked like fainting**: Previously, `action_execute_hostage` called `SHOOT_SINGLE_BULLET_BETWEEN_COORDS_IGNORE_ENTITY` from the player's hip directly to `SKEL_HEAD` (stopping at the skull boundary without animating or firing the player's gun) and then immediately called `Ped::kill()` (`SET_ENTITY_HEALTH(0)` with no attacker/weapon/impulse) on the exact same frame, causing the hostage to silently slump like they fainted.
  - **Option 1 — Knockout / Pistol-Whip (Non-Lethal)** (`5` | Controller: `L1/LB + Cross/A` or `D-Pad Up` | Menu row `Knockout Hostage`): Works both armed (pistol-whip) and unarmed (elbow strike). Winds up and snaps a right-arm strike across the hostage's head via frame-synchronized right-arm IK, deals strictly non-lethal player-attributed blunt melee damage (always preserving `>= 15 HP` so they stay alive/unconscious), applies a crisp sideways crumple impulse right at your feet, and stuns them briefly before recovery.
  - **Option 2 — Execute with Gun (Lethal Headshot)** (`4` | Controller: `L1/LB + Square/X` or `D-Pad Down` | Menu row `Execute with Gun`): Available when holding a firearm (verified via `IS_PED_ARMED(player, 2)`; pressing Execute unarmed notifies you to equip a gun or press Knockout instead). Smoothly raises your gun barrel to the hostage's temple via right-arm IK, fires a real live round directly through your equipped weapon (`Ped::fire_round_at` / `CWeapon::Fire` for authentic muzzle flash, gunfire audio, slide recoil, shell casing, blood splatter, and crime/wanted response) paired with an overshooting point-blank headshot ray (`0.30 m` behind head to `0.75 m` past `SKEL_HEAD`), kicks the hostage away with a sharp directional headshot impulse + gun recoil follow-through, and runs delayed (`90 ms`) attributed lethal confirmation instead of a same-frame silent kill.
  - **Live Device-Aware Button Prompts**: While holding a hostage, displays live prompts matched to your active input device (Keyboard keys, PlayStation `L1+...` when DualSense/PS prompts are active, Xbox `LB+...`, or `D-Pad`), showing `Release`, `Throw`, `Knockout`, and `Execute (Gun)` automatically when armed with a firearm.
  - **Clean Multi-Grab Reset**: Keeps `v0.1.15`'s multi-grab fixes 100% intact with a unified finisher state machine and safety watchdog so you can immediately grab another hostage after Release, Throw, Knockout, or Gun Execute.

## v0.1.15

- **Fixed: unable to re-grab the same NPC or police officer after they took damage, absorbed gunfire, or were thrown.**
  - In GTA VI, taking any non-lethal hit (gunfire as a human shield, shove/throw damage, or police crossfire) moves a ped's `DeathState` from `Alive (0)` into the wounded-but-upright states `Other(1..=3)` while they still have positive health and remain standing or running. Previously, checking strict `== DeathState::Alive` caused wounded hostages to be dropped prematurely with `"Hostage is down."` and permanently excluded from re-grabbing (`"Hostage Shield: no human ped within 4.5m."`), and could also block wounded players from grabbing.
  - Added dedicated standing/grabbable `DeathState` checks (`Alive` and wounded `Other(1..=3)` with `hp > 0`, plus recovering moving `Downed` peds with `hp > 0`, while strictly rejecting `Dying`/`Dead` and zero-HP corpses), extended the `+0.75m` chase reach bonus to any fleeing or fast-moving ped (`speed > 1.5 m/s`), ensured clean `detach` + `arm_ik::clear` before re-attaching the same ped, checked state-machine cooldown up front before disarming, fixed `action_execute_hostage` kill fallback for wounded hostages, and added diagnostic skip logging when no ped is found.

## v0.1.14

- **Fixed: player arm deformation when grabbing or holding a running police officer.**
  - **Stop running/crouching police mid-hold**: On grab, immediately clears residual sprint velocity and snaps the target upright into the front-left hold slot before attaching. Tightened hold enforcement (`200 ms -> 100 ms`, `HOLD_SNAP_DRIFT_M = 0.85 m`, `HOLD_LOST_M = 1.45 m`) and added a full task/locomotion guard (`!STAND_STILL`, `GO_TO`, `GO_STRAIGHT_TO`, `FOLLOW`, `WANDER`, and relative speed check) so police dispatch/cover AI can no longer crouch-run beside or behind the player while held.
  - **Anatomically-clamped, twist-safe left-arm IK**: Validates that the hostage's live neck sits inside the upright front-left hold envelope (never chasing a lagging/crouching cop behind the player's back), clamps hand/elbow targets relative to the live animated shoulder, adds an anti-flip twist guard on backward arm swings, validates bone lengths and unit quaternions before writing, and smoothly blends left-arm IK out during player sprints, stumbles, or rapid tilts.

## v0.1.13

- **Fixed: aiming and shooting other targets while holding a police officer as hostage.** Held hostages now use a neutral non-companion relationship group (`CIVMALE`) instead of `RelationshipGroup::PLAYER` (which triggered friendly-fire weapon lock-out in front of the barrel), removed `INPUT_MELEE_ATTACK` (which shares `R2`/`RT` Shoot on controllers!) from both `face_b` and `L1/LB` chord suppression, switched chord suppression to targeted `controls::disable` while keeping `AIM`/`ATTACK` explicitly enabled during holds, and shifted the hold offset slightly left (`-0.16, 0.34, 0.0`) for a clear right-shoulder sightline past bulky police uniforms.
- **Fixed: reliably re-grabbing fleeing NPCs or new hostages after releasing, throwing, or losing a hostage.** Added direct vtable-verified hardware button reads from GTA VI's `PAD_DEVICES` (`+0x4A8`) plus `CControl` disabled-bypass reads so suppressing `Enter Vehicle` / weapon wheel while holding `L1/LB` never blinds `L1/LB + Triangle/Y` on DualSense or Xbox controllers, reduced post-action cooldown (`350ms -> 150ms`) and controller debounce (`250ms -> 180ms`), and added a `+0.75m` chase reach bonus for actively fleeing NPCs.

## v0.1.12

- **Fixed: automatically releases the hostage cleanly when mounting or entering any vehicle, bike, or scooter.** Previously, climbing onto a parked scooter/motorcycle or starting a vehicle-entry animation could keep the hostage attached to Jason's/Lucia's side until seating finished. The mod now detects vehicle entry immediately across `PED_COMPONENT_71` (`PED_VEHCOMP_ENTERING_VEHICLE` / `PED_VEHCOMP_PENDING_SEAT` / `PED_VEHCOMP_IN_VEHICLE`), `TaskKind::ENTER_VEHICLE` / `TaskKind::LEAVE_VEHICLE`, `Ped::vehicle()`, and pressing Enter Vehicle (`F` / `Triangle` / `Y` without `L1/LB`) beside a nearby vehicle, cleanly releasing the hostage before you mount.

## v0.1.11

- **New: Disarm Hostage on Grab (enabled by default, toggleable in menu).** Grabbing an armed NPC or police officer immediately drops their held weapon and strips any holstered backup weapons from their inventory, keeping them disarmed throughout the hold and even if they later break free so police cannot pull a gun on you during or after a grab.
- **New: Tougher Police & Hostage Escape Resistance (`Escape Difficulty` in menu).** Tightened hold enforcement (5 Hz event/task/relationship-group lock covering combat, shooting, fleeing, and pursuit) and added a configurable struggle/reversal system so police no longer break out instantly on a single AI frame:
  - **Hard (Default)**: Strong grip (~24s for police/armed/hostiles, ~45s for civilians; aiming slows struggle and early AI detach tugs are resisted and pulled back in) with a struggle warning at 75% before a dramatic unarmed/hostile reversal.
  - **Off (Never Escape)**: Hostages stay locked in your hold until you release, throw, or execute them.
  - **Classic**: Faster struggle (~11s for police/hostiles) for more frequent tense reversals.

## v0.1.10

- **Fixed: hostage stays completely locked in the hold (no more twitching, reacting, or fighting out).** Resolves GTA VI's native `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS` (`0xCA1DD9726ADFE8A4`) and `CLEAR_PED_EVENTS` (`0x38CE207FD2689242`) to suppress ambient shocking, flee, and combat events in task tree slot 2 while held, then re-enables events cleanly on release/throw/execute so the hostage flees normally when let go.
- **Fixed: Jason's / Lucia's left arm now wraps around the hostage's neck and upper chest.** Adds a frame-synchronized `crSkeleton_UpdateObjects` detour with analytical 2-bone left-arm IK (plus full descendant roll/wrist/finger propagation) tracking the hostage's live neck and collarbone — zero flicker, zero arm stretching, and right arm stays completely free for aiming and shooting. Tightened hold offset to `(-0.10, 0.36, 0.0)` for a snug shoulder hold.
- Fixed version banner logging to always match `Cargo.toml` (`env!("CARGO_PKG_VERSION")`).

## v0.1.9

- **Fixed: the hostage no longer fights out of the hold.** Up to 0.1.8 a check that misjudged where
  an attached hostage stands (they sit about 0.7 m from the point it compared against) decided the
  hold was broken about once a second, attached the hostage again and restarted their task, which
  looked like them struggling free. The hostage is now attached once and keeps their task;
  measured in game, they stay 0.42-0.48 m in front of you, turned with you, while you walk.
- If something really takes the hostage out of your hold (more than 2 m away), they are let go
  with "The hostage broke free." instead of being pulled back.
- Known limits: Jason's arm is not around the hostage's neck yet (the game has no grab-hold
  animation a mod can start yet), and the hostage still plays the game's own frightened reaction.

## v0.1.8

- **Fixed: double presses in mod menus.** With several mods installed, one tap of an arrow key,
  Enter, the D-pad or A / Cross could count twice (moving two rows, or selecting and then closing
  the menu). Built on VIper 08494111, which stops the controller copy that older mods needed from
  being read a second time; one updated mod with a menu fixes it for every mod menu.

## v0.1.7

- **New controller chord: View + D-pad down** (hold it, 600 ms) opens the mod menus, instead of L3 + R3, which also is the game's focus mode. Change it with `pad_menu_chord` under `[viper]` in this mod's settings (for example `"L3+R3"` for the old one), and `pad_menu_hold_ms` for the hold time. Every mod uses the same chord. Arrow keys and controller buttons count once in menus. New: `game_language` under `[viper]` runs the game in any of its 13 languages, Japanese included (VIper 3b3fe10f).

## v0.1.6

- **Controller menus work alongside every other mod**: **L3 + R3** opens the newest mod's "VIper Mods" picker even when older mods are installed, and while any mod menu is open the game gets no controller or menu-key input at all (B no longer punches, D-pad up no longer opens the phone) until you let go of the buttons. Native DualSense under every runtime, LARP included (VIper 707533a1).

## v0.1.5

- **Controller menus**: this mod's menu now works with a controller, a native DualSense included. Press **L3 + R3** to open it (with several mods, pick it in the "VIper Mods" list); the D-pad or left stick moves, A / Cross selects, B / Circle goes back, LB / RB change pages, and L3 + R3 closes it. `[viper] pad_menu = false` in its settings turns this off (VIper aa18256e).

## v0.1.4

- **Fix: the hostage no longer flickers, and the grab holds.** Every frame the mod used to teleport
  the hostage in front of you, and every 0.35 s it cleared all their tasks. That restarted their
  animation each time, while the game kept making them flee from your gun. A hostile NPC could
  also start the game's own melee grab on you and slip out. On top of that, a hands-up pose was
  written into their skeleton out of step with the game's animation, so it alternated with it
  from frame to frame.
- Now the hostage is attached to you once, close in front and a little to your left (aim past
  their right shoulder), and the game carries them with you. While held they count as your
  companion, so they don't flee from your gun or fight back. If something still breaks the hold,
  they are put back. On release, throw or execute they are detached and go back to a civilian
  (or player-hating, if they were hostile) relationship group.
- No more skeleton-written hands-up pose (it was the flicker); the frightened face stays.
- PS5/Xbox controller: L1/LB + Triangle/Y now registers while L1/LB is held. Before, the hold
  could drop out once the weapon wheel came up.
- Keys unchanged: 2 grab/release, 3 throw, 4 execute.

## v0.1.3

- **Fix: no more crash when the menu opens.** The previous release was built on a VIper menu change (text that shrinks to fit) that made the game crash with a "device removed" error whenever this mod's menu opened. The menu is back to the VIper 0.2.24 one; your keys and settings are kept (VIper 8711262f).

## v0.1.2

- Built on VIper framework 9d713180: menu text that is too long now shrinks, then ends in "…".
- New default keys, plain digit-row keys: Grab / Release **2** (was Alt+H), Throw **3** (was
  Alt+J), Execute **4** (was Alt+X). Keyboard and Mouse Settings uses Alt to switch shoulders, so
  the old chords also did that. Keys still on the old defaults (which earlier versions wrote into
  the settings file) move once, in the same game; keys you set yourself stay. The menu rows and the
  "Holding hostage!" hint show the keys you actually have.

## v0.1.1

- Repository created from the VIper monorepo (`mods/examples/hostage-shield`). Same behaviour as the
  store's v0.1.1.
