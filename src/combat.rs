//! Bounded card-guard encounters and swept weapon contacts; no original AI executes.
use crate::collision::World;
use macroquad::prelude::*;
pub(crate) mod navigation;
pub(crate) mod pathnodes;

/// The original Actor constructor (fgamex86 0x100195e0) sets `max_inactive_time`
/// to 30 s (float at 0x1015ce5c). Per its event text, this is also how long an actor
/// keeps hunting an enemy it can no longer see; `GetCloseToEnemy` heads for the
/// enemy itself, not the last sighting.
pub const MAX_INACTIVE_TIME: f32 = 30.;
#[cfg(test)]
thread_local! { static ALWAYS_FLINCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
/// Tests that exercise the pain pose with small hits make every roll succeed on this thread.
#[cfg(test)]
pub fn always_flinch() {
    ALWAYS_FLINCH.with(|f| f.set(true));
}
thread_local! { static PAIN_RNG: std::cell::Cell<u32> = const { std::cell::Cell::new(0x2545_f491) }; }
/// Native Actor::Pain (fgamex86 0x10021d50): a hit of at least `painthreshold` always flinches;
/// a smaller one flinches with probability damage / painthreshold, from `rand() & 0x7fff` / 32768.
/// The roll uses this hit's damage alone, never a running total.
pub fn pain_roll(damage: f32, threshold: f32) -> bool {
    if damage >= threshold {
        return true;
    }
    #[cfg(test)]
    if ALWAYS_FLINCH.with(|f| f.get()) {
        return true;
    }
    damage / threshold > unit_roll()
}
/// Native pain-restart state, one `u8` per actor: bits 0-2 restart counter (+0x28, starts at 1),
/// bit 3 pain started big (+0x1c), bit 4 last roll-passing hit was big (+0x588), bits 5-6 cap - 4.
const PAIN_LOCKED: u8 = 0x08;
const PAIN_BIG: u8 = 0x10;
fn sword_class(kind: DamageKind) -> bool {
    // Native MODs 0x15 sword, 0x28 axe, 0x2b firesword, 0x2c electricsword.
    matches!(kind, DamageKind::Knife | DamageKind::FireSword)
}
/// Actor::Pain 0x10021d50 `+0x588`: a hit of at least painthreshold is big; a smaller hit that
/// passes its roll is big only for sword-class MODs; a failed roll leaves the type unchanged.
fn pain_type(state: &mut u8, damage: f32, threshold: f32, kind: DamageKind) {
    if damage >= threshold {
        *state |= PAIN_BIG;
    } else if pain_roll(damage, threshold) {
        if sword_class(kind) {
            *state |= PAIN_BIG;
        } else {
            *state &= !PAIN_BIG;
        }
    }
}
/// PainBehavior::Begin 0x1002e8c0: called when a hit that passed its roll starts a flinch.
/// Counter starts at 1, cap = 4 + int(rand * 4) (constants 0x1015ccc8 = -1/32768, 0x1015ca70 = 4.0).
pub fn pain_enter(state: &mut u8, damage: f32, threshold: f32, kind: DamageKind) -> bool {
    let big = damage >= threshold || sword_class(kind);
    let cap = 4 + (unit_roll() * 4.) as u8;
    *state = 1 | ((cap - 4) << 5) | if big { PAIN_BIG | PAIN_LOCKED } else { 0 };
    true
}
/// PainBehavior evaluate 0x1002ea10 on a hit during pain (any roll result), skipped for MOD
/// 0x1f/0x2a/0x20 (fire). Small pain restarts while counter < cap and the flinch started small;
/// big pain restarts on every hit with no cap and locks out later small restarts.
pub fn pain_restart(state: &mut u8, damage: f32, threshold: f32, kind: DamageKind) -> bool {
    pain_type(state, damage, threshold, kind);
    if matches!(kind, DamageKind::Fire | DamageKind::DemonFire) {
        return false;
    }
    let cap = 4 + ((*state >> 5) & 3);
    if *state & PAIN_BIG == 0 && *state & PAIN_LOCKED == 0 && (*state & 7) < cap {
        *state += 1;
        true
    } else if *state & PAIN_BIG != 0 {
        *state |= PAIN_LOCKED;
        true
    } else {
        false
    }
}
/// Native `(rand() & 0x7fff) / 32768`.
pub fn unit_roll() -> f32 {
    PAIN_RNG.with(|r| {
        let next = r.get().wrapping_mul(1664525).wrapping_add(1013904223);
        r.set(next);
        ((next >> 16) & 0x7fff) as f32 / 32768.
    })
}

#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub id: usize,
    pub center: Vec3,
    pub half: Vec3,
}
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub id: usize,
    pub damage: f32,
    pub kind: DamageKind,
    /// Authored knockback amount along the impact direction, before target mass.
    pub knockback: Vec3,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DamageKind {
    Other,
    Blunderbuss,
    EyeStaff,
    Knife,
    Cards,
    Electric,
    Fire,
    FireSword,
    Ice,
    Jacks,
    DemonMelee,
    DemonElectric,
    DemonFire,
    DemonIce,
}
impl DamageKind {
    pub fn is_demon(self) -> bool {
        matches!(
            self,
            Self::DemonMelee | Self::DemonElectric | Self::DemonFire | Self::DemonIce
        )
    }
    pub fn means(self) -> Self {
        match self {
            Self::DemonMelee | Self::EyeStaff => Self::Other,
            Self::DemonElectric => Self::Electric,
            Self::DemonFire => Self::FireSword,
            Self::DemonIce => Self::Ice,
            k => k,
        }
    }
}
/// Velocity imparted by damage, kept independently of AI steering and saved.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Recoil {
    velocity: Vec3,
    /// Time since the last 20 Hz native think (friction is applied once per think).
    #[serde(default)]
    clock: f32,
}
impl Recoil {
    pub fn valid(&self) -> bool {
        self.velocity.is_finite() && self.velocity.length_squared() <= 4000_f32.powi(2)
    }
    pub fn hit(&mut self, impulse: Vec3, mass: f32) {
        if impulse.is_finite() {
            // Sentient damage: 500 * authored knockback / max(mass, 50).
            self.velocity =
                (self.velocity + impulse * (500. / mass.max(50.))).clamp_length_max(4000.);
        }
    }
    pub fn step(&mut self, dt: f32, world: &World, body: Target) -> Vec3 {
        if dt <= 0. {
            return Vec3::ZERO;
        }
        for push in &world.traversal.actor_pushes {
            if push.enabled
                && push
                    .volume
                    .touches(body.center, body.center + self.velocity * dt, body.half)
            {
                self.velocity += push.direction * (push.speed - self.velocity.dot(push.direction));
            }
        }
        if self.velocity.length_squared() < 0.01 {
            self.velocity = Vec3::ZERO;
            return Vec3::ZERO;
        }
        let delta = self.velocity * dt;
        let trace = world.sweep(body.center, body.center + delta, body.half);
        if trace.start_solid {
            self.velocity = Vec3::ZERO;
            return Vec3::ZERO;
        }
        if trace.fraction < 1. {
            self.velocity -= trace.normal * self.velocity.dot(trace.normal).min(0.);
        }
        // G_Physics_Step: once per 0.05 s think, ground friction on x/y only,
        // newspeed = speed - frametime * max(speed, stopspeed 50) * friction 6.
        self.clock += dt;
        while self.clock >= 0.05 {
            self.clock -= 0.05;
            let speed = self.velocity.truncate().length();
            if speed > 0. {
                let scale = ((speed - 0.05 * speed.max(50.) * 6.).max(0.)) / speed;
                self.velocity.x *= scale;
                self.velocity.y *= scale;
            }
        }
        self.velocity.z *= (-6. * dt).exp();
        delta * trace.fraction
    }
}
pub struct Context<'a> {
    pub world: &'a World,
    pub targets: &'a [Target],
}
/// First contact on the actual swept segment, strictly before any solid world hit.
pub fn contact(ctx: &Context<'_>, start: Vec3, end: Vec3, radius: f32) -> Option<(usize, f32)> {
    contact_box(ctx, start, end, Vec3::splat(radius))
}
pub fn contact_box(ctx: &Context<'_>, start: Vec3, end: Vec3, half: Vec3) -> Option<(usize, f32)> {
    let candidate = ctx
        .targets
        .iter()
        .filter_map(|t| segment_box(start, end, t.center, t.half + half).map(|f| (t.id, f)))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    let wall = ctx.world.sweep_except(start, end, half, Some(candidate.0));
    (!wall.start_solid && candidate.1 < wall.fraction).then_some(candidate)
}
pub(crate) fn segment_box(start: Vec3, end: Vec3, center: Vec3, half: Vec3) -> Option<f32> {
    let delta = end - start;
    let mut near: f32 = 0.;
    let mut far: f32 = 1.;
    for i in 0..3 {
        let low = center[i] - half[i];
        let high = center[i] + half[i];
        if delta[i].abs() < 0.00001 {
            if start[i] < low || start[i] > high {
                return None;
            }
        } else {
            let a = (low - start[i]) / delta[i];
            let b = (high - start[i]) / delta[i];
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if near > far {
                return None;
            }
        }
    }
    Some(near)
}
pub fn will_cost(weapon: usize, alternate: bool) -> f32 {
    match (weapon, alternate) {
        (0..=9, _) => crate::weapon_rules::rule(weapon, alternate, 0).cost,
        _ => 0.,
    }
}
pub fn weapon_damage(weapon: usize, alternate: bool) -> f32 {
    match (weapon, alternate) {
        (0, false) => 25.,
        (0, true) => 45.,
        (1, false) => 7.,
        (1, true) => 15., // Carrier only; each of its eight fragments deals seven.
        (2, false) => 24.,
        (2, true) => 30.,
        _ => 0.,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum State {
    Idle,
    Alert,
    Chase,
    Attack,
    Pain,
    Dead,
}
impl State {
    pub fn clip(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Alert => "alert1",
            Self::Chase => "walk",
            Self::Attack => "attack1",
            Self::Pain => "pain1",
            Self::Dead => "death_1",
        }
    }
    pub fn loops(self) -> bool {
        matches!(self, Self::Idle | Self::Chase)
    }
}
#[derive(Clone, Copy)]
pub struct Timing {
    pub sever: Option<&'static [crate::dismember::Recipe; 3]>,
    pub alert: f32,
    pub attack: f32,
    pub hit: f32,
    pub pain: f32,
    pub death: f32,
    /// `run_2walk` (END_CHARGE) duration, 0 when the model has no such clip.
    pub settle: f32,
    /// `walk_2attack` (ATTACK_READY) duration, 0 when absent.
    pub ready: f32,
    /// `staffcock` (READY_STATE) duration, 0 when absent.
    pub cock: f32,
    /// Second variants: the state files ask for `pain` / `attack` and the tikis define
    /// `pain1`/`pain2` and `attack1`/`attack2`; one is picked at random.
    pub pain2: f32,
    pub attack2: f32,
    pub hit2: f32,
    /// `walk_2attack` carries its own server `melee` (club 7 -> 10, diamond 6 -> 1): time and damage.
    pub ready_hit: f32,
    pub ready_damage: f32,
    /// Model-space `tag_barrel` at the ranged attack's fire frame; None spawns from the body centre.
    pub muzzle: Option<Vec3>,
}
/// Co-op keeps the legacy Alice ID for single-player and self-inflicted hits.
pub const COOP_BLUE: usize = 5_000_001;
pub const COOP_RED: usize = 5_000_002;
pub fn player_slot(id: usize) -> Option<usize> {
    match id {
        COOP_BLUE => Some(0),
        COOP_RED => Some(1),
        _ => None,
    }
}
pub fn player_id(id: usize) -> bool {
    id == crate::dice::ALICE || player_slot(id).is_some()
}
pub fn opponent_id(id: usize) -> bool {
    player_id(id) || id == crate::dice::SUMMON
}

#[derive(Clone, Copy, Debug)]
pub struct PlayerTarget {
    pub eye: Vec3,
    pub alive: bool,
    pub hidden: bool,
}
#[derive(Clone, Copy, Default)]
pub struct PlayerFeedback {
    pub damage: f32,
    pub impulse: Vec3,
    pub will_drain: f32,
}
#[derive(Default)]
pub struct Feedback {
    pub players: [PlayerFeedback; 2],
    /// Alice took MOD poison damage this tick (starts the DrugFade view effect).
    pub poison: bool,
    /// Alice took a fireball (MOD firesword) hit: native Sentient_Status_Fire ignites her at 100%.
    pub ignite: f32,
    pub will_drain: f32,
    pub cue_sounds: Vec<(String, Vec3)>,
    pub damage: f32,
    pub impulse: Vec3,
    pub summon_hits: Vec<Hit>,
    pub sounds: Vec<&'static str>,
    pub spatial_sounds: Vec<(&'static str, Vec3)>,
    /// Positional sounds with a tik volume (`sound name channel volume min_distance`).
    pub volume_sounds: Vec<(&'static str, Vec3, f32)>,
    /// Players encased in a Phantasmagoria ice block this tick.
    pub freeze: Vec<usize>,
    /// Velocity added to Alice without the knockback control lock (SuckEnemy).
    pub pull: Vec3,
    /// Alice is held hidden inside an evil mushroom at this origin (Digest).
    pub swallow: Option<Vec3>,
    /// Alice is spat out from this origin with this velocity.
    pub launch: Option<(Vec3, Vec3)>,
    /// DragEnemy: Alice is carried with her eye at this point (IS_GRABBED, `held`).
    pub drag: Option<Vec3>,
    /// `tossplayer`: velocity set on Alice (no position change).
    pub toss: Option<Vec3>,
}
impl Feedback {
    pub fn freeze(&mut self, id: usize) {
        if player_id(id) && !self.freeze.contains(&id) {
            self.freeze.push(id);
        }
    }
    pub fn append(&mut self, other: Self) {
        for id in other.freeze {
            self.freeze(id);
        }
        for (a, b) in self.players.iter_mut().zip(other.players) {
            a.damage += b.damage;
            a.impulse += b.impulse;
            a.will_drain += b.will_drain;
        }
        self.poison |= other.poison;
        self.ignite = self.ignite.max(other.ignite);
        self.damage += other.damage;
        self.impulse += other.impulse;
        self.will_drain += other.will_drain;
        self.pull += other.pull;
        self.swallow = self.swallow.or(other.swallow);
        self.launch = self.launch.or(other.launch);
        self.drag = self.drag.or(other.drag);
        self.toss = self.toss.or(other.toss);
        self.summon_hits.extend(other.summon_hits);
        self.sounds.extend(other.sounds);
        self.spatial_sounds.extend(other.spatial_sounds);
        self.volume_sounds.extend(other.volume_sounds);
        self.cue_sounds.extend(other.cue_sounds);
    }
    pub fn drain_will(&mut self, id: usize, amount: f32) {
        if let Some(slot) = player_slot(id) {
            self.players[slot].will_drain += amount;
        } else if id == crate::dice::ALICE {
            self.will_drain += amount;
        } else {
            self.strike(id, amount, Vec3::ZERO, DamageKind::Other);
        }
    }
    pub fn pull(&mut self, id: usize, velocity: Vec3) {
        if id == crate::dice::ALICE { self.pull += velocity } else { self.strike(id, 0., velocity, DamageKind::Other) }
    }
    pub fn swallow(&mut self, id: usize, at: Vec3) {
        if id == crate::dice::ALICE { self.swallow = Some(at) }
    }
    pub fn drag(&mut self, id: usize, eye: Vec3) {
        if id == crate::dice::ALICE { self.drag = Some(eye) }
    }
    pub fn toss(&mut self, id: usize, velocity: Vec3) {
        if id == crate::dice::ALICE { self.toss = Some(velocity) } else { self.strike(id, 0., velocity, DamageKind::Other) }
    }
    pub fn launch(&mut self, id: usize, from: Vec3, velocity: Vec3) {
        if id == crate::dice::ALICE { self.launch = Some((from, velocity)) } else { self.strike(id, 0., velocity, DamageKind::Other) }
    }
    /// A MOD poison hit: ordinary damage, and on Alice the DrugFade view effect.
    pub fn strike_poison(&mut self, id: usize, damage: f32, impulse: Vec3) {
        self.strike(id, damage, impulse, DamageKind::Other);
        self.poison |= id != crate::dice::SUMMON;
    }
    /// A hit whose native MOD rolls ignition (Sentient_Status_Fire): 0.2 for fire, 0.05 for eyebeam.
    pub fn strike_burning(&mut self, id: usize, damage: f32, impulse: Vec3, kind: DamageKind, chance: f32) {
        self.strike(id, damage, impulse, kind);
        if damage > 0. && player_slot(id).is_none() && id != crate::dice::SUMMON {
            self.ignite = self.ignite.max(chance);
        }
    }
    pub fn strike(&mut self, id: usize, damage: f32, impulse: Vec3, kind: DamageKind) {
        if let Some(slot) = player_slot(id) {
            self.players[slot].damage += damage;
            self.players[slot].impulse += impulse;
        } else if id == crate::dice::SUMMON {
            self.summon_hits.push(Hit {
                id,
                damage,
                kind,
                knockback: impulse / 2.5,
            });
        } else {
            self.damage += damage;
            self.impulse += impulse;
            if damage > 0. && kind == DamageKind::FireSword {
                self.ignite = 1.;
            }
        }
    }
}

/// `Projectile::Seek` (fgamex86 0x100fb4c0) timing: ProjectileAttack posts the first seek 0.2 s after
/// launch, and each seek re-posts itself 0.1 s later. True when a seek falls inside (age, age + dt].
pub fn seek_due(age: f32, dt: f32) -> bool {
    let (a, b) = (age - 0.2, age + dt - 0.2);
    b >= 0. && (a < 0. || (a * 10.).floor() < (b * 10.).floor())
}
/// `Projectile::Seek` turn: yaw and pitch each move toward `to` by at most `max_deg` (tik `seeker N`,
/// default 5), then the velocity is rebuilt along the new heading.
pub fn seek_turn(direction: Vec3, from: Vec3, to: Vec3, max_deg: f32) -> Vec3 {
    let want = (to - from).normalize_or_zero();
    if want.length_squared() < 0.5 {
        return direction;
    }
    let angles = |v: Vec3| (v.y.atan2(v.x).to_degrees(), v.z.clamp(-1., 1.).asin().to_degrees());
    let wrap = |a: f32| (a + 180.).rem_euclid(360.) - 180.;
    let (yaw, pitch) = angles(direction.normalize_or_zero());
    let (want_yaw, want_pitch) = angles(want);
    let yaw = (yaw + wrap(want_yaw - yaw).clamp(-max_deg, max_deg)).to_radians();
    let pitch = (pitch + wrap(want_pitch - pitch).clamp(-max_deg, max_deg)).to_radians();
    vec3(yaw.cos() * pitch.cos(), yaw.sin() * pitch.cos(), pitch.sin())
}
thread_local! { static PLAYER_VELOCITY: std::cell::Cell<Vec3> = const { std::cell::Cell::new(Vec3::ZERO) }; }
/// The local player's velocity, for Actor::FireProjectile lead aiming (enemy->velocity).
pub fn set_player_velocity(v: Vec3) {
    PLAYER_VELOCITY.with(|p| p.set(v));
}
/// Actor::FireProjectile leading: only when the `proj` event passes a speed and
/// `proj_leading_accuracy` > 0. The target moves on by `dist / speed * leading * velocity`; when a
/// point trace from the muzzle to that spot is cut short (fraction < 0.6) the lead is halved.
pub fn lead_target(world: &World, origin: Vec3, centroid: Vec3, speed: f32, leading: f32) -> Vec3 {
    if speed <= 0. || leading <= 0. {
        return centroid;
    }
    let velocity = PLAYER_VELOCITY.with(|p| p.get());
    let time = origin.distance(centroid) / speed * leading;
    let target = centroid + velocity * time;
    if world.sweep(origin, target, Vec3::ZERO).fraction < 0.6 {
        centroid + velocity * time * 0.5
    } else {
        target
    }
}
thread_local! { static SKILL: std::cell::Cell<u8> = const { std::cell::Cell::new(1) }; }
/// The live `skill` cvar (0 easy .. 3 nightmare), set from `Stats::update`.
pub fn set_skill(d: crate::powerups::Difficulty) {
    SKILL.with(|s| s.set(d as u8));
}
/// Actor::SetProjAccuracy (fgamex86 / actor.cpp): the tik value moved by skill (-0.2 at 0, +0.1 at 2,
/// +0.2 at 3) and clamped to 0.2..1.
pub fn proj_accuracy(tik: f32) -> f32 {
    let skill = SKILL.with(|s| s.get());
    (tik + [-0.2, 0., 0.1, 0.2][skill as usize]).clamp(0.2, 1.)
}
/// Actor::FireProjectile aim scatter when accuracy < 1: x and y within +-(1 - a) * 64, z twice that.
/// `unit` are three random numbers in -1..1.
pub fn proj_scatter(accuracy: f32, unit: [f32; 3]) -> Vec3 {
    if accuracy >= 1. {
        return Vec3::ZERO;
    }
    let spread = (1. - accuracy) * 64.;
    vec3(unit[0] * spread, unit[1] * spread, unit[2] * spread * 2.)
}

/// Native MOVETYPE_BOUNCE impact (`G_Physics_Toss`): `G_ClipVelocity` with overbounce 1.5, so the
/// normal component reverses at half speed and the tangential part is kept; components under 0.1
/// are zeroed, and on a floor (normal z > 0.7) with vertical speed under 60 the body stops dead.
pub fn bounce_velocity(velocity: Vec3, normal: Vec3) -> Vec3 {
    let mut out = velocity - normal * velocity.dot(normal) * 1.5;
    for v in [&mut out.x, &mut out.y, &mut out.z] {
        if v.abs() < 0.1 {
            *v = 0.;
        }
    }
    if normal.z > 0.7 && out.z < 60. {
        return Vec3::ZERO;
    }
    out
}
/// Actor::FireProjectile `arc` solve: horizontal speed `speed` (default 500), travel time = xy distance /
/// speed, vertical speed = dz / time + 0.5 * gravity * time. The projectile is launched at the
/// resulting speed (the length of this velocity).
pub fn arc_velocity(dir: Vec3, speed: f32, gravity: f32) -> Vec3 {
    let speed = if speed == 0. { 500. } else { speed };
    let xy = dir.truncate();
    let time = xy.length() / speed;
    if time <= 0. {
        return Vec3::Z * speed;
    }
    (xy.normalize() * speed).extend(dir.z / time + 0.5 * gravity * time)
}

/// Velocity a melee hit adds to a player (Sentient::ArmorDamage, fgamex86): `500 * knockback / mass`
/// with player mass 200, the tik's explicit knockback argument or else `damage * 8`
/// (Actor::MeleeEvent). Along the attack direction.
pub fn melee_push(damage: f32, knockback: Option<f32>) -> f32 {
    500. * knockback.unwrap_or(damage * 8.) / 200.
}

/// Native CAN_JUMP_TO_ENEMY (fgamex86 0x1000cba0 -> 0x1000ae40, non-`0x32` branch): walk from the
/// actor's feet toward the enemy's feet in steps of `max(8, int(maxs.x / 4) * 8)` along the
/// 3D direction. At each sample a solid|monsterclip box is swept from 31 above the last floor to
/// 31 below it; no floor, or a start in solid, fails (after an 8-unit refinement of the step
/// that retraces the same drop). Succeeds when the final floor is within 62 of the enemy's z.
pub fn can_jump_to(world: &World, feet: Vec3, half: Vec3, target: Vec3) -> bool {
    let delta = target - feet;
    let length = delta.length();
    if length <= 0. {
        return (feet.z - target.z).abs() <= 62.;
    }
    let dir = delta / length;
    let step = ((half.x / 4.) as i32 * 8).max(8) as f32;
    let drop = |xy: Vec2, z: f32| {
        let top = xy.extend(z + 31.);
        let bottom = xy.extend(z - 31.);
        let centre = Vec3::Z * half.z;
        let t = world.move_sweep(top + centre, bottom + centre, half);
        (t.fraction < 1. && !t.start_solid).then(|| top.z + (bottom.z - top.z) * t.fraction)
    };
    let mut z = feet.z;
    let mut previous = feet.truncate();
    let mut travelled = 0.;
    while travelled < length {
        let here = feet.truncate() + dir.truncate() * travelled;
        match drop(here, z) {
            Some(floor) => z = floor,
            None => {
                if travelled == 0. || step == 8. {
                    return false;
                }
                let mut sub = 8.;
                while sub < step {
                    match drop(previous + dir.truncate() * sub, z) {
                        Some(floor) => z = floor,
                        None => return false,
                    }
                    sub += 8.;
                }
            }
        }
        previous = here;
        travelled += step;
    }
    (target.z - 62. ..=target.z + 62.).contains(&z)
}

/// Saved hostility, with live bodies supplied by the owning scene each frame.
/// Projectiles always collide with both bodies, independently of current aim.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Opponents {
    /// Live host-owned roster; never persisted into single-player saves.
    #[serde(skip)]
    pub players: Option<[PlayerTarget; 2]>,
    #[serde(skip)]
    pub(crate) selected_player: Option<usize>,
    #[serde(skip)]
    pub summon: Option<Target>,
    pub demon: bool,
}
impl Opponents {
    pub fn bodies(&self, eye: Vec3) -> Vec<Target> {
        if let Some(players) = self.players {
            let mut bodies: Vec<_> = players
                .iter()
                .enumerate()
                .filter(|(_, p)| p.alive)
                .map(|(slot, p)| Target {
                    id: [COOP_BLUE, COOP_RED][slot],
                    center: p.eye - Vec3::Z * 20.,
                    half: crate::collision::PLAYER_HALF,
                })
                .collect();
            bodies.extend(self.summon);
            return bodies;
        }
        let mut bodies = vec![Target {
            id: crate::dice::ALICE,
            center: eye - Vec3::Z * 20.,
            half: crate::collision::PLAYER_HALF,
        }];
        bodies.extend(self.summon);
        bodies
    }
    pub fn aim(
        &mut self,
        world: &World,
        from: Vec3,
        eye: Vec3,
        notarget: bool,
        committed: bool,
    ) -> (Vec3, bool, usize) {
        self.aim_with(world, from, eye, notarget, committed, |_| true)
    }
    /// Preserve enemy-specific sight cones/home limits during co-op selection.
    /// Legacy single-player aiming keeps its existing checks in the caller.
    pub fn aim_with(
        &mut self,
        world: &World,
        from: Vec3,
        eye: Vec3,
        notarget: bool,
        committed: bool,
        can_see: impl Fn(Vec3) -> bool,
    ) -> (Vec3, bool, usize) {
        if let Some(players) = self.players {
            let eligible = |slot: usize| {
                let p = players[slot];
                p.alive && !p.hidden && !notarget
            };
            let visible = |slot: usize| {
                let p = players[slot];
                if !eligible(slot) || !can_see(p.eye) {
                    return false;
                }
                let trace = world.sweep(from, p.eye, Vec3::splat(0.5));
                !trace.start_solid && trace.fraction >= 1.
            };
            let selected = if committed {
                self.selected_player.filter(|&i| visible(i))
            } else {
                None
            }
            .or_else(|| {
                (0..2).filter(|&i| visible(i)).min_by(|&a, &b| {
                    from.distance_squared(players[a].eye)
                        .total_cmp(&from.distance_squared(players[b].eye))
                })
            })
            // Occlusion is not invisibility/death. Let the individual AI
            // retain its normal last-seen pursuit and perform its own LOS
            // check; `notarget` would erase that memory immediately.
            .or_else(|| self.selected_player.filter(|&i| eligible(i)))
            .or_else(|| {
                (0..2).filter(|&i| eligible(i)).min_by(|&a, &b| {
                    from.distance_squared(players[a].eye)
                        .total_cmp(&from.distance_squared(players[b].eye))
                })
            });
            self.selected_player = selected;
            if let Some(slot) = selected {
                return (players[slot].eye, false, [COOP_BLUE, COOP_RED][slot]);
            }
            return (eye, true, COOP_BLUE);
        }
        if self.summon.is_none() {
            self.demon = false;
        }
        if !committed && !self.demon {
            if let Some(d) = self.summon {
                let distance = from.distance_squared(d.center);
                let sight = world.sweep(from, d.center, Vec3::splat(0.5));
                if distance < 1200_f32.powi(2)
                    && (notarget || distance < from.distance_squared(eye))
                    && !sight.start_solid
                    && sight.fraction >= 1.
                {
                    self.demon = true;
                }
            }
        }
        if self.demon {
            if let Some(d) = self.summon {
                return (d.center, false, d.id);
            }
        }
        (eye, notarget, crate::dice::ALICE)
    }
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Guard {
    #[serde(default)]
    pub opponents: Opponents,
    #[serde(default)]
    pub frozen: bool,
    #[serde(default)]
    pub cut: bool,
    #[serde(default, skip_serializing_if = "crate::dismember::Variant::is_default")]
    pub cut_variant: crate::dismember::Variant,
    #[serde(default)]
    pub recoil: Recoil,
    #[serde(default)]
    pub dismember: crate::dismember::State,
    #[serde(default)]
    pub electric: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burst: Option<crate::dismember::burst::State>,
    pub notarget: bool,
    pub ranged: bool,
    pub shots: Vec<Bolt>,
    pub attacks: u32,
    pub feet: Vec3,
    pub yaw: f32,
    pub state: State,
    pub time: f32,
    pub health: f32,
    pub scale: f32,
    home: Vec3,
    cooldown: f32,
    hit: bool,
    accumulator: f64,
    falling: f32,
    #[serde(default)]
    placed: bool,
    /// Running after an enemy still far away (the original's CHARGE state).
    #[serde(default)]
    charging: bool,
    /// Native transition state in progress: 1 END_CHARGE `run_2walk`, 2 ATTACK_READY
    /// `walk_2attack`, 3 READY_STATE `staffcock`. It runs on `time` and holds position.
    #[serde(default)]
    lead: u8,
    #[serde(default)]
    readied: bool,
    /// Random pain/attack variant (0 or 1) chosen when the state is entered.
    #[serde(default)]
    pick: u8,
    #[serde(default)]
    detour: navigation::Detour,
    #[serde(default)]
    roll: f32,
    #[serde(default)]
    lost: f32,
    /// Seconds spent hunting without moving (no path), and whether to stand still.
    #[serde(default)]
    stuck: f32,
    #[serde(default)]
    holding: bool,
    #[serde(default)]
    rng: u32,
}
impl Guard {
    pub fn validate_save(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (0. ..=crate::electric::LIFE).contains(&self.electric),
            "Invalid saved electric hit"
        );
        if let Some(burst) = &self.burst {
            anyhow::ensure!(
                self.health == 0. && !self.frozen && !self.cut,
                "Invalid burst death"
            );
            burst.validate()?;
        }
        self.dismember.validate(self.health == 0.)?;
        anyhow::ensure!(
            (!self.cut || (!self.ranged && !self.frozen && self.health == 0.))
                && (self.cut || self.cut_variant.is_default()),
            "Invalid saved severed guard"
        );
        anyhow::ensure!(
            self.cut || !self.dismember.severed,
            "Detached piece without death recipe"
        );
        anyhow::ensure!(
            (0.0..=1000.).contains(&self.health)
                && (0.01..=10.).contains(&self.scale)
                && self.time >= 0.
                && self.cooldown >= 0.
                && self.accumulator.abs() < 0.01
                && self.shots.len() <= 256
                && self.feet.is_finite()
                && self.recoil.valid()
                && (!self.frozen || self.health == 0.)
                && self.home.is_finite()
                && ((self.state == State::Dead) == (self.health == 0.)),
            "Invalid saved guard"
        );
        anyhow::ensure!(
            self.shots.iter().all(|s| (0.0..=5.).contains(&s.age)
                && s.position.is_finite()
                && s.direction.is_finite()
                && s.direction.length_squared() <= 1.01),
            "Invalid saved Diamond projectile"
        );
        Ok(())
    }
    pub fn new(feet: Vec3, yaw: f32, scale: f32) -> Self {
        Self {
            opponents: Default::default(),
            cut: false,
            cut_variant: Default::default(),
            frozen: false,
            recoil: Recoil::default(),
            dismember: Default::default(),
            electric: 0.,
            burst: None,
            notarget: false,
            ranged: false,
            shots: Vec::new(),
            attacks: 0,
            feet,
            yaw,
            scale,
            home: feet,
            state: State::Idle,
            time: 0.,
            health: 55.,
            cooldown: 0.,
            hit: false,
            accumulator: 0.,
            falling: 0.,
            placed: false,
            charging: false,
            lead: 0,
            readied: false,
            pick: 0,
            detour: Default::default(),
            roll: 0.,
            lost: 0.,
            stuck: 0.,
            holding: false,
            rng: 0x9e37_79b9 ^ (feet.x.to_bits().rotate_left(7) ^ feet.y.to_bits()),
        }
    }
    fn last_known(&self, eye: Vec3) -> Vec3 {
        eye
    }
    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }
    pub fn target(&self, id: usize) -> Target {
        Target {
            id,
            center: self.feet + Vec3::Z * 40. * self.scale,
            half: vec3(24., 24., 40.) * self.scale,
        }
    }
    pub fn diamond(feet: Vec3, yaw: f32, scale: f32) -> Self {
        Self {
            ranged: true,
            ..Self::new(feet, yaw, scale)
        }
    }
    pub fn clip(&self) -> &'static str {
        if self.frozen {
            "death_frozen"
        } else if self.cut {
            self.cut_variant.clip()
        } else if self.ranged && self.state == State::Attack {
            "stand_attack"
        } else if self.holding && self.state == State::Chase {
            // Original HOLD_POSITION / cooldown: stand and watch, never run in place.
            "idle"
        } else if self.state == State::Chase && self.lead == 1 {
            "run_2walk"
        } else if self.state == State::Chase && self.lead == 2 {
            "walk_2attack"
        } else if self.state == State::Chase && self.lead == 3 {
            "staffcock"
        } else if self.charging && self.state == State::Chase {
            "run"
        } else if self.pick == 1 && self.state == State::Pain {
            "pain2"
        } else if self.pick == 1 && self.state == State::Attack {
            "attack2"
        } else {
            self.state.clip()
        }
    }
    fn set_state(&mut self, state: State) {
        if self.state != state {
            self.state = state;
            self.time = 0.;
            self.hit = false;
            if matches!(state, State::Pain | State::Attack) {
                // Resolved in `step`, where the model's variant clips are known.
                self.pick = 2;
            }
        }
    }
    pub fn hit(&mut self, hit: Hit) -> Option<&'static str> {
        if self.health > 0. && hit.damage.is_finite() && hit.damage > 0. {
            self.recoil.hit(hit.knockback, 200.);
        }
        self.hurt_kind(hit.damage, hit.kind)
    }
    pub fn hurt(&mut self, damage: f32) -> Option<&'static str> {
        self.hurt_kind(damage, DamageKind::Other)
    }
    pub fn hurt_kind(&mut self, damage: f32, kind: DamageKind) -> Option<&'static str> {
        if self.health <= 0. || !damage.is_finite() || damage <= 0. {
            return None;
        }
        self.health = (self.health - damage).max(0.);
        if kind.means() == DamageKind::Electric {
            self.electric = crate::electric::LIFE;
        }
        if self.health == 0. {
            self.frozen = kind == DamageKind::Ice;
            self.cut = !self.ranged && kind == DamageKind::Knife;
            if self.cut {
                self.cut_variant = crate::dismember::Variant::choose(self.home, self.attacks);
            }
            let seed = crate::dismember::burst::seed(self.home, self.attacks);
            if !matches!(kind.means(), DamageKind::Knife | DamageKind::Ice) && seed % 10 == 0 {
                self.burst = Some(crate::dismember::burst::State::new(
                    self.feet, self.yaw, self.scale, seed,
                ));
            }
            self.set_state(State::Dead);
            if self.frozen {
                return Some("sound/character/shared/freeze_death.wav");
            }
            if self.cut {
                return None;
            }
            Some(if self.ranged {
                "sound/character/cardguard/diamond/death1.wav"
            } else {
                "sound/character/cardguard/club/death1.wav"
            })
        } else if !pain_roll(damage, if self.ranged { 35. } else { 25. }) {
            // cardguard_club.tik painthreshold 25, cardguard_diamond.tik 35.
            None
        } else {
            // Repeated pellets do not endlessly restart the pain pose.
            self.set_state(State::Pain);
            Some(if self.ranged {
                "sound/character/cardguard/diamond/pain1.wav"
            } else {
                "sound/character/cardguard/club/pain1.wav"
            })
        }
    }
    pub fn advance(&mut self, dt: f32, world: &World, eye: Vec3, timing: Timing) -> Feedback {
        self.place(world);
        let mut out = Feedback::default();
        if !dt.is_finite() || dt <= 0. {
            return out;
        }
        self.accumulator += dt.min(0.1) as f64;
        while self.accumulator + 1e-9 >= 1. / 120. {
            self.accumulator -= 1. / 120.;
            self.step(1. / 120., world, eye, timing, &mut out);
        }
        out
    }
    /// Settle newly spawned/restored editor placements before their first draw,
    /// even if a conversation has paused combat. Later falls retain gravity.
    pub fn place(&mut self, world: &World) {
        if self.placed {
            return;
        }
        let body = self.target(0);
        if let Some(feet) =
            world.actor_footing(self.feet, body.center - self.feet, body.half, 1024.)
        {
            if self.home.distance_squared(self.feet) < 0.01 {
                self.home = feet;
            }
            self.feet = feet;
            self.falling = 0.;
        }
        self.placed = true;
    }
    fn step(&mut self, dt: f32, world: &World, eye: Vec3, timing: Timing, out: &mut Feedback) {
        self.electric = (self.electric - dt).max(0.);
        if let Some(burst) = &mut self.burst {
            burst.step(dt, world);
        }
        self.feet += self.recoil.step(dt, world, self.target(0));
        if self.pick == 2 {
            let has = match self.state {
                State::Pain => timing.pain2 > 0.,
                State::Attack => timing.attack2 > 0.,
                _ => false,
            };
            self.pick = u8::from(has && self.random() < 0.5);
        }
        self.time += dt;
        self.cooldown = (self.cooldown - dt).max(0.);
        let bodies = self.opponents.bodies(eye);
        self.shots
            .retain_mut(|s| s.advance(dt, world, &bodies, out));
        // Authored actor starts can sit above the floor; settle with a swept body,
        // including after a platform moves away, instead of firing while suspended.
        self.falling = (self.falling + 800. * dt).min(800.);
        let body = self.target(0);
        let down = world.sweep(
            body.center,
            body.center - Vec3::Z * self.falling * dt,
            body.half,
        );
        if !down.start_solid {
            self.feet.z -= self.falling * dt * down.fraction;
        }
        if down.start_solid || down.fraction < 1. {
            self.falling = 0.;
        }
        if self.state == State::Dead {
            if self.cut {
                let recipe = timing
                    .sever
                    .map(|recipes| &recipes[self.cut_variant as usize]);
                if let Some(recipe) = recipe {
                    for command in recipe.events.between(
                        self.clip(),
                        crate::animation_events::Span {
                            start: self.time - dt,
                            end: self.time,
                            duration: recipe.duration,
                            frame_time: recipe.frame_time,
                            looping: false,
                            entered: false,
                        },
                    ) {
                        if let crate::animation_events::Command::Sound { path, .. } = command {
                            out.spatial_sounds.push((path.as_str(), self.feet));
                        }
                    }
                }
                self.dismember.update(
                    dt, self.time, self.feet, self.yaw, self.scale, world, recipe,
                );
            }
            self.time = self.time.min(if self.frozen {
                2.5
            } else if self.cut {
                crate::dismember::LIFE + crate::dismember::CUT_FRAME_TIME
            } else {
                timing.death
            });
            return;
        }
        let center = self.target(0).center;
        let home = self.home;
        let ranged = self.ranged;
        let (eye, notarget, victim) = self.opponents.aim_with(
            world,
            self.target(0).center,
            eye,
            self.notarget,
            self.state == State::Attack,
            |eye| {
                eye.distance_squared(center) < 1000. * 1000.
                    && eye.distance_squared(home) < 4000. * 4000.
            },
        );
        let delta = eye - self.target(0).center;
        let reach = if victim == crate::dice::SUMMON {
            self.opponents.summon.map_or(Vec3::ZERO, |t| {
                (t.half - crate::collision::PLAYER_HALF).max(Vec3::ZERO)
            })
        } else {
            Vec3::ZERO
        };
        let distance = delta.truncate().length();
        let aware = !notarget
            // The original's `visiondistance 1000` with no leash to the spawn point.
            && delta.length_squared() < 1000. * 1000.
            && eye.distance_squared(self.home) < 4000. * 4000.;
        // Distant actors should not trace across the entire level at 120 Hz.
        let visible = aware && {
            let sight = world.sweep(self.target(0).center, eye, Vec3::splat(0.5));
            !sight.start_solid && sight.fraction >= 1.
        };
        // Sighted: acquires from Idle. Engaged (in range, even round a corner):
        // keeps hunting like HAVE_ENEMY until the target has been unseen for a while.
        let engaged = aware;
        let aware = aware && visible;
        if visible {
            self.lost = 0.;
        } else {
            self.lost += dt;
        }
        if !matches!(self.state, State::Attack | State::Pain) && aware {
            let angle = delta.y.atan2(delta.x);
            let difference = (angle - self.yaw + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            // cardguard_diamond / club .tik `turnspeed 15` / `12` degrees per 20 Hz think while
            // chasing (GetCloseToEnemy); the club's ALERT is Watch (instant), diamond's is idle.
            let limit = match self.state {
                State::Chase => (if self.ranged { 15_f32 } else { 12. }).to_radians() * 20. * dt,
                State::Alert if !self.ranged => std::f32::consts::PI,
                State::Alert => 0.,
                _ => (if self.ranged { 15_f32 } else { 12. }).to_radians() * 20. * dt,
            };
            self.yaw += difference.clamp(-limit, limit);
        }
        match self.state {
            State::Idle if aware => {
                self.set_state(State::Alert);
                out.sounds.push(if self.ranged {
                    "sound/character/cardguard/diamond/alert1.wav"
                } else {
                    "sound/character/cardguard/club/alert1.wav"
                });
            }
            State::Alert if self.time >= timing.alert => {
                self.set_state(State::Chase);
                // READY_STATE: the diamond guard cocks its staff before approaching.
                if timing.cock > 0. {
                    self.lead = 3;
                }
            }
            State::Pain if self.time >= if self.pick == 1 { timing.pain2 } else { timing.pain } => self.set_state(State::Chase),
            State::Attack => {
                if !self.hit && self.time >= if self.pick == 1 { timing.hit2 } else { timing.hit } {
                    self.hit = true;
                    if self.ranged && visible {
                        let position = match timing.muzzle {
                            Some(m) => {
                                self.feet + Quat::from_rotation_z(self.yaw) * m * self.scale
                            }
                            None => self.target(0).center,
                        };
                        // cardguard_diamond.tik proj_accuracy 0.65 (skill adjusted).
                        let unit = [
                            self.random() * 2. - 1.,
                            self.random() * 2. - 1.,
                            self.random() * 2. - 1.,
                        ];
                        let scatter = proj_scatter(proj_accuracy(0.65), unit);
                        self.shots.push(Bolt {
                            position,
                            direction: (eye - Vec3::Z * 16. + scatter - position).normalize_or_zero(),
                            age: 0.,
                        });
                        self.attacks += 1;
                    }
                    if !self.ranged
                        && visible
                        && distance <= 100. * self.scale + reach.x
                        && delta.z.abs() < 55. * self.scale + reach.z
                        && delta
                            .truncate()
                            .normalize_or_zero()
                            .dot(vec2(self.yaw.cos(), self.yaw.sin()))
                            > 0.5
                    {
                        out.strike(victim, 12., Vec3::ZERO, DamageKind::Other);
                    }
                }
                if self.time >= if self.pick == 1 { timing.attack2 } else { timing.attack } {
                    self.cooldown = 0.65;
                    self.set_state(State::Chase);
                }
            }
            State::Chase => {
                let duration = match self.lead {
                    1 => timing.settle,
                    2 => timing.ready,
                    _ => timing.cock,
                };
                if self.lead != 0 && self.time >= duration {
                    self.lead = 0;
                }
                if self.lead != 0 && engaged && self.lost <= 12. {
                    // Native transition states have no movement behaviour: hold still.
                    if self.lead == 2
                        && !self.hit
                        && timing.ready_damage > 0.
                        && self.time >= timing.ready_hit
                    {
                        self.hit = true;
                        if visible
                            && distance <= 100. * self.scale + reach.x
                            && delta.z.abs() < 55. * self.scale + reach.z
                            && delta
                                .truncate()
                                .normalize_or_zero()
                                .dot(vec2(self.yaw.cos(), self.yaw.sin()))
                                > 0.5
                        {
                            out.strike(victim, timing.ready_damage, Vec3::ZERO, DamageKind::Other);
                        }
                    }
                } else if !engaged || self.lost > 12. {
                    self.lead = 0;
                    self.readied = false;
                    self.holding = false;
                    self.stuck = 0.;
                    self.charging = false;
                    self.detour.clear();
                    self.set_state(State::Idle);
                } else {
                    // CHARGE: run while the enemy is still far off, otherwise APPROACH on foot.
                    let far = if self.ranged { 250. } else { 150. };
                    let was_charging = self.charging;
                    self.charging = visible && distance > far && self.stuck < 0.5;
                    if was_charging && !self.charging && timing.settle > 0. {
                        // END_CHARGE: run_2walk once the enemy is within range.
                        self.lead = 1;
                        self.time = 0.;
                    }
                    let melee = distance < 100. * self.scale + reach.x
                        && delta.z.abs() < 55. * self.scale + reach.z;
                    // WALK_ATTACK/CHARGE_ATTACK: shoot now and then while hunting.
                    self.roll += dt;
                    let shoot = if self.ranged && visible && self.roll >= 0.8 {
                        self.roll = 0.;
                        let chance = if self.stuck >= 0.5 {
                            // NO_PATH + CAN_SHOOT_ENEMY: HOLD_POSITION, shoot at 80 %.
                            0.8
                        } else if self.charging {
                            0.2
                        } else {
                            1. / 3.
                        };
                        self.random() < chance
                    } else {
                        false
                    };
                    self.holding = false;
                    if melee || shoot {
                        // Waiting out the attack cooldown: stand, don't walk on the spot.
                        self.holding = self.cooldown > 0.;
                        self.stuck = 0.;
                        if self.cooldown <= 0. && !self.readied && timing.ready > 0. {
                            // ATTACK_READY: walk_2attack before the attack itself.
                            self.readied = true;
                            self.lead = 2;
                            self.hit = false;
                            self.time = 0.;
                        } else if self.cooldown <= 0. {
                            self.readied = false;
                            self.charging = false;
                            self.detour.clear();
                            self.set_state(State::Attack);
                            out.sounds.push(if self.ranged {
                                "sound/character/cardguard/diamond/stand_attack.wav"
                            } else {
                                "sound/character/cardguard/club/attack1.wav"
                            });
                        }
                    } else {
                        // Root motion of the original walk/run clips (distance per
                        // loop x model scale), from the .ska data.
                        let speed = self.scale
                            * match (self.ranged, self.charging) {
                                (false, false) => 68.7,
                                (false, true) => 224.2,
                                (true, false) => 62.2,
                                (true, true) => 236.6,
                            };
                        let goal = if visible { eye } else { self.last_known(eye) };
                        let before = self.feet;
                        self.feet = self.detour.walk(
                            world,
                            self.feet,
                            goal,
                            vec3(24., 24., 40.) * self.scale,
                            speed * dt,
                            dt,
                        );
                        let step = (self.feet - before).truncate();
                        if step.length() < 0.25 * speed * dt {
                            self.stuck += dt;
                        } else {
                            self.stuck = 0.;
                        }
                        self.holding = self.stuck >= 0.5;
                        if !visible && step.length_squared() > 1e-6 {
                            let want = step.y.atan2(step.x);
                            let d = (want - self.yaw + std::f32::consts::PI)
                                .rem_euclid(std::f32::consts::TAU)
                                - std::f32::consts::PI;
                            self.yaw += d.clamp(-dt * 4., dt * 4.);
                        }
                    }
                }
            }
            _ => (),
        }
    }
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Bolt {
    pub position: Vec3,
    pub direction: Vec3,
    pub age: f32,
}
impl Bolt {
    fn advance(&mut self, dt: f32, world: &World, targets: &[Target], out: &mut Feedback) -> bool {
        let next = self.position + self.direction * 700. * dt;
        if let Some((id, _)) = contact(&Context { world, targets }, self.position, next, 8.) {
            out.strike(id, 7., self.direction * 150., DamageKind::Electric);
            out.sounds
                .push("sound/character/cardguard/diamond/prj_hit_flesh1.wav");
            return false;
        }
        let t = world.sweep(self.position, next, Vec3::splat(8.));
        self.position = self.position.lerp(next, t.fraction);
        self.age += dt;
        !t.start_solid && t.fraction >= 1. && self.age < 5.
    }
}
/// Local steering only: checked headroom, body clearance and support under all four corners.
fn walk(world: &World, feet: Vec3, delta: Vec3, scale: f32) -> Vec3 {
    let half = vec3(24., 24., 40.) * scale;
    walk_body(world, feet, delta, half)
}
/// Native actor step height: fgamex86 Actor::TryMove 0x10017020 raises the move by the
/// static vector (0, 0, 31) (0x1015c370 = 31.0).
pub(crate) const ACTOR_STEP: f32 = 31.;
/// Default tik `fov` is 150 degrees (Actor ctor 0x10019ea0 stores 150 and cos(75 deg) at
/// +0x3a0/+0x3a4); the sight test 0x10002550 only sees targets whose direction dots the
/// actor's forward above that cosine, and skips the test at fov 360.
pub(crate) const DEFAULT_FOV_COS: f32 = 0.258_819;
/// Whether a target at `delta` lies inside the default 150 degree view cone of an actor
/// facing `yaw`. Targets already being hunted bypass the cone, as native HAVE_ENEMY does.
pub(crate) fn in_default_fov(yaw: f32, delta: Vec3, hunting: bool) -> bool {
    hunting
        || vec2(yaw.cos(), yaw.sin()).dot(delta.truncate().normalize_or_zero()) > DEFAULT_FOV_COS
}
thread_local! { static ALERTS: std::cell::RefCell<Vec<(usize, Vec3, f32)>> = const { std::cell::RefCell::new(Vec::new()) }; }
/// Native hurt alert (Actor::Pain 0x10021d50 -> G_MakeNoise 0x1007c9b0, radius 1500.0 at 0x1015d2bc):
/// a damaged actor wakes every allied actor within 1500 units, whose IDLE -> ALERT state widens its
/// view cone to 330 degrees until the `alert` clip ends. The clip length is approximated.
pub const HURT_ALERT_RADIUS: f32 = 1500.;
const HURT_ALERT_WINDOW: f32 = 1.5;
pub fn hurt_alert(source: usize, origin: Vec3) {
    ALERTS.with(|a| {
        let mut a = a.borrow_mut();
        if let Some(e) = a.iter_mut().find(|e| e.0 == source) {
            *e = (source, origin, HURT_ALERT_WINDOW);
        } else {
            a.push((source, origin, HURT_ALERT_WINDOW));
        }
    });
}
pub fn tick_alerts(dt: f32) {
    ALERTS.with(|a| {
        let mut a = a.borrow_mut();
        for e in a.iter_mut() {
            e.2 -= dt;
        }
        a.retain(|e| e.2 > 0.);
    });
}
pub fn clear_alerts() {
    ALERTS.with(|a| a.borrow_mut().clear());
}
/// Whether another actor's hurt alert has reached `feet` (not the hurt actor itself).
pub fn alerted(feet: Vec3) -> bool {
    ALERTS.with(|a| {
        a.borrow().iter().any(|e| {
            let d = e.1.distance(feet);
            d > 1. && d <= HURT_ALERT_RADIUS
        })
    })
}
/// `in_default_fov` for an actor at `feet`: a heard hurt alert widens the 150 degree cone to 330.
pub(crate) fn in_default_fov_at(feet: Vec3, yaw: f32, delta: Vec3, hunting: bool) -> bool {
    if !hunting && alerted(feet) {
        return in_fov(yaw, delta, 330., false);
    }
    in_default_fov(yaw, delta, hunting)
}
/// As `in_default_fov` for a tik `fov` other than 150: native stores cos(fov / 2) at +0x3a4
/// and skips the test at 360 (0x10002550).
pub(crate) fn in_fov(yaw: f32, delta: Vec3, fov_degrees: f32, hunting: bool) -> bool {
    hunting
        || fov_degrees >= 360.
        || vec2(yaw.cos(), yaw.sin()).dot(delta.truncate().normalize_or_zero())
            > (fov_degrees.to_radians() * 0.5).cos()
}
/// Native `Actor::CanSeeFrom` (fgamex86 0x100026d0): a zero-size trace from the actor origin plus
/// its tik `eyeoffset` to the target's origin (feet); when that is blocked, a second one to the
/// point straight above it at the top of the target's box. `target_eye` is the player eye
/// (48 above its feet; box 56 tall). Entities never block, only the world.
pub(crate) fn can_see_from(world: &World, feet: Vec3, eye_offset: f32, target_eye: Vec3) -> bool {
    let start = feet + Vec3::Z * eye_offset;
    let origin = target_eye - Vec3::Z * crate::movement::EYE_HEIGHT;
    let clear = |end: Vec3| {
        let t = world.sweep(start, end, Vec3::ZERO);
        !t.start_solid && t.fraction >= 1.
    };
    clear(origin) || clear(origin + Vec3::Z * (crate::collision::PLAYER_HALF.z * 2.))
}
/// Native actor floor limit: TryMove refuses a landing whose normal.z < 0.7 (0x1015be90).
pub(crate) const ACTOR_FLOOR: f32 = 0.7;
pub(crate) fn walk_body(world: &World, feet: Vec3, delta: Vec3, half: Vec3) -> Vec3 {
    walk_body_liquids(world, feet, delta, half, 0)
}
/// As `walk_body`, for an actor whose tik sets `eyeoffset`: the native water test
/// (fgamex86 0x10002fe0) probes the feet and feet + eyeoffset, so these actors wade into
/// water until it reaches that height. Actors without `eyeoffset` (default 0 0 0, Actor
/// ctor 0x10019ee9) refuse any water at the feet.
pub(crate) fn walk_body_eye(world: &World, feet: Vec3, delta: Vec3, half: Vec3, eye: f32) -> Vec3 {
    step_move(world, feet, delta, half, 0, ACTOR_STEP, true, ACTOR_FLOOR, eye)
}
/// Supported liquid bits only; solid support and cliff checks still apply.
pub(crate) fn walk_body_liquids(
    world: &World,
    feet: Vec3,
    delta: Vec3,
    half: Vec3,
    allowed: i32,
) -> Vec3 {
    walk_body_lift(world, feet, delta, half, allowed, ACTOR_STEP, true)
}
/// As `walk_body_liquids`, with a taller step so a body can climb out of a pit.
pub(crate) fn walk_body_lift(
    world: &World,
    feet: Vec3,
    delta: Vec3,
    half: Vec3,
    allowed: i32,
    step: f32,
    corners: bool,
) -> Vec3 {
    walk_body_slope(world, feet, delta, half, allowed, step, corners, ACTOR_FLOOR)
}
/// As `walk_body_lift`, with the steepest walkable ground normal chosen by the caller.
#[allow(clippy::too_many_arguments)]
pub(crate) fn walk_body_slope(
    world: &World,
    feet: Vec3,
    delta: Vec3,
    half: Vec3,
    allowed: i32,
    step: f32,
    corners: bool,
    min_normal: f32,
) -> Vec3 {
    step_move(world, feet, delta, half, allowed, step, corners, min_normal, 0.)
}
/// fgamex86 Actor::TryMove (0x10017020) with the default flags (usegravity on, allowfall
/// off). The body box is centred `half.z` above the feet, as everywhere in the port.
/// - Move from feet + step to feet + step + delta; when that start is solid, retry from the
///   feet. A move stopped at the start (fraction < 0.0001) fails; a partial move is kept.
/// - Drop 2 * step from the end point: no floor (the floor is more than one step below the
///   start), or a floor with normal.z < `min_normal`, fails.
/// - Liquids at the new feet + 1: lava and slime fail unless `allowed`. An actor that is not
///   already in liquid fails when the liquid also covers feet + `eye` (waterlevel 3).
/// - M_CheckBottom (0x1007b270): the four corners of the half-size footprint each need a
///   floor within 93 units, no more than 31 below the floor under the centre.
#[allow(clippy::too_many_arguments)]
fn step_move_why(
    world: &World,
    feet: Vec3,
    delta: Vec3,
    half: Vec3,
    allowed: i32,
    step: f32,
    corners: bool,
    min_normal: f32,
    eye: f32,
) -> (Vec3, Refusal) {
    let center = feet + Vec3::Z * (half.z + 0.1);
    let mut from = center + Vec3::Z * step;
    let mut across = world.move_sweep(from, from + delta, half);
    if across.start_solid {
        from = center;
        across = world.move_sweep(from, from + delta, half);
        if across.start_solid {
            return (feet, Refusal::Wall);
        }
    }
    if across.fraction < 0.0001 {
        return (feet, Refusal::Wall);
    }
    let end = from + delta * across.fraction;
    let drop = Vec3::Z * (2. * step);
    let down = world.move_sweep(end, end - drop, half);
    if down.fraction >= 1. || down.normal.z < min_normal {
        return (feet, Refusal::Fall);
    }
    let next = end.lerp(end - drop, down.fraction) - Vec3::Z * half.z;
    let liquid = world.liquid_at(next + Vec3::Z);
    // Lava (0x08) and slime (0x10): Actor::TryMove returns 7 / 6 unless the actor is immune.
    if liquid & (0x08 | 0x10) & !allowed != 0 {
        return (feet, Refusal::Liquid);
    }
    // Water: only when it would reach waterlevel 3 from dry ground (TryMove returns 3).
    let wet = liquid & crate::collision::LIQUID_MASK & !allowed;
    if wet != 0
        && world.liquid_at(feet) == 0
        && world.liquid_at(next) & wet != 0
        && world.liquid_at(next + Vec3::Z * eye) & wet != 0
    {
        return (feet, Refusal::Liquid);
    }
    if corners && !check_bottom(world, next, half) {
        return (feet, Refusal::Fall);
    }
    (next, Refusal::None)
}
/// Why `TryMove` refused a step. The native think (0x10022c83) turns the return code into the
/// conditions MOVE_BLOCKED (codes 2, 3, 6, 7: liquid) and MOVE_BLOCKED_FALL (code 4: no floor,
/// slope or ledge); a plain wall (code 9) sets neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Refusal {
    #[default]
    None,
    Wall,
    Fall,
    Liquid,
}
#[allow(clippy::too_many_arguments)]
fn step_move(
    world: &World,
    feet: Vec3,
    delta: Vec3,
    half: Vec3,
    allowed: i32,
    step: f32,
    corners: bool,
    min_normal: f32,
    eye: f32,
) -> Vec3 {
    step_move_why(world, feet, delta, half, allowed, step, corners, min_normal, eye).0
}
/// `walk_body_slope` plus the reason a move was refused (see `Refusal`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn walk_body_full_why(
    world: &World,
    feet: Vec3,
    delta: Vec3,
    half: Vec3,
    allowed: i32,
    step: f32,
    corners: bool,
    min_normal: f32,
) -> (Vec3, Refusal) {
    step_move_why(world, feet, delta, half, allowed, step, corners, min_normal, 0.)
}
/// `walk_body` plus the reason a move was refused (see `Refusal`).
pub(crate) fn walk_body_slope_why(world: &World, feet: Vec3, delta: Vec3, half: Vec3) -> (Vec3, Refusal) {
    step_move_why(world, feet, delta, half, 0, ACTOR_STEP, true, ACTOR_FLOOR, 0.)
}
/// `walk_body_eye` plus the reason a move was refused (see `Refusal`).
pub(crate) fn walk_body_eye_why(
    world: &World,
    feet: Vec3,
    delta: Vec3,
    half: Vec3,
    eye: f32,
) -> (Vec3, Refusal) {
    step_move_why(world, feet, delta, half, 0, ACTOR_STEP, true, ACTOR_FLOOR, eye)
}
/// fgamex86 M_CheckBottom (0x1007b270): point traces with the actor mask at the corners of
/// the box scaled by 0.5 (0x1015be18). All four corners just under the feet inside solid
/// passes at once; otherwise the centre and every corner need a floor within 93 (3 * 31)
/// units and no corner may lie more than 31 below the centre's floor.
fn check_bottom(world: &World, feet: Vec3, half: Vec3) -> bool {
    let corners = [(-1., -1.), (-1., 1.), (1., -1.), (1., 1.)]
        .map(|(x, y)| vec3(feet.x + x * half.x * 0.5, feet.y + y * half.y * 0.5, feet.z));
    if corners.iter().all(|&c| {
        let p = c - Vec3::Z;
        world.move_sweep(p, p, Vec3::ZERO).start_solid
    }) {
        return true;
    }
    let floor = |p: Vec3| {
        let t = world.move_sweep(p, p - Vec3::Z * 93., Vec3::ZERO);
        (t.fraction < 1.).then(|| p.z - 93. * t.fraction)
    };
    let Some(mid) = floor(feet) else { return false };
    corners
        .iter()
        .all(|&c| floor(c).is_some_and(|z| mid - z <= ACTOR_STEP))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair(blue: Vec3, red: Vec3) -> [PlayerTarget; 2] {
        [blue, red].map(|eye| PlayerTarget {
            eye,
            alive: true,
            hidden: false,
        })
    }
    #[test]
    fn coop_each_enemy_selects_its_nearest_visible_living_player() {
        let world = World::fixture(&[(vec3(40., -20., 0.), vec3(60., 20., 100.))]);
        let mut a = Opponents {
            players: Some(pair(vec3(80., 0., 48.), vec3(0., 200., 48.))),
            ..Default::default()
        };
        // Blue is closer, but hidden behind the wall.
        assert_eq!(
            a.aim(&world, Vec3::Z * 48., Vec3::ZERO, false, false).2,
            COOP_RED
        );
        let mut b = a.clone();
        assert_eq!(
            b.aim(&world, vec3(120., 0., 48.), Vec3::ZERO, false, false)
                .2,
            COOP_BLUE
        );
        assert_eq!(a.selected_player, Some(1));
        a.players.as_mut().unwrap()[1].alive = false;
        let occluded = a.aim(&world, Vec3::Z * 48., Vec3::ZERO, false, false);
        assert_eq!(occluded.2, COOP_BLUE);
        assert!(!occluded.1, "Cover must not erase last-seen pursuit");
        a.players.as_mut().unwrap()[0].eye = vec3(0., -50., 48.);
        a.players.as_mut().unwrap()[0].hidden = true;
        assert!(a.aim(&world, Vec3::Z * 48., Vec3::ZERO, false, false).1);
        a.players.as_mut().unwrap()[0].hidden = false;
        assert_eq!(
            a.aim(&world, Vec3::Z * 48., Vec3::ZERO, false, false).2,
            COOP_BLUE
        );
        assert!(a.aim(&world, Vec3::Z * 48., Vec3::ZERO, true, false).1);
    }
    #[test]
    fn coop_committed_attacks_keep_a_live_target_and_roster_is_not_saved() {
        let mut a = Opponents {
            players: Some(pair(vec3(80., 0., 48.), vec3(160., 0., 48.))),
            ..Default::default()
        };
        let from = Vec3::Z * 48.;
        assert_eq!(a.aim(&floor(), from, Vec3::ZERO, false, false).2, COOP_BLUE);
        a.players.as_mut().unwrap()[1].eye.x = 40.;
        assert_eq!(a.aim(&floor(), from, Vec3::ZERO, false, true).2, COOP_BLUE);
        assert_eq!(a.aim(&floor(), from, Vec3::ZERO, false, false).2, COOP_RED);
        a.players.as_mut().unwrap()[1].alive = false;
        assert_eq!(a.aim(&floor(), from, Vec3::ZERO, false, true).2, COOP_BLUE);
        let encoded = serde_json::to_value(&a).unwrap();
        assert_eq!(encoded, serde_json::json!({"demon": false}));
        let restored: Opponents = serde_json::from_value(encoded).unwrap();
        assert!(restored.players.is_none());
        assert!(restored.selected_player.is_none());
    }
    #[test]
    fn coop_guard_hits_only_its_victim_but_old_shots_collide_with_either_body() {
        for slot in 0..2 {
            let mut g = Guard::new(Vec3::Z * 0.1, 0., 1.);
            let mut players = pair(vec3(500., 0., 48.), vec3(500., 0., 48.));
            players[slot].eye = vec3(55., 0., 48.);
            g.opponents.players = Some(players);
            let mut out = Feedback::default();
            for _ in 0..600 {
                out.append(g.advance(1. / 120., &floor(), players[0].eye, timing()));
            }
            assert!(out.players[slot].damage > 0.);
            assert_eq!(out.players[1 - slot].damage, 0.);
            assert_eq!(out.damage, 0.);
            g.validate_save().unwrap();
        }
        let a = Opponents {
            players: Some(pair(vec3(80., 0., 60.), vec3(180., 0., 60.))),
            ..Default::default()
        };
        let mut shot = Bolt {
            position: Vec3::Z * 40.,
            direction: Vec3::X,
            age: 0.,
        };
        let mut out = Feedback::default();
        assert!(!shot.advance(0.3, &floor(), &a.bodies(Vec3::ZERO), &mut out));
        assert_eq!(out.players[0].damage, 7.);
        assert_eq!(out.players[1].damage, 0.);
        assert_eq!(out.damage, 0.);
    }
    #[test]
    fn guards_retaliate_at_demons_without_redirecting_old_shots_to_alice() {
        let world = floor();
        for ranged in [false, true] {
            let mut g = Guard::new(Vec3::Z * 0.1, 0., 1.);
            g.ranged = ranged;
            g.notarget = true;
            g.opponents.summon = Some(Target {
                id: crate::dice::SUMMON,
                center: vec3(if ranged { 300. } else { 55. }, 0., 40.),
                half: vec3(32., 32., 40.),
            });
            let mut damage = 0.;
            for _ in 0..120 * 5 {
                let f = g.advance(1. / 120., &world, vec3(-800., 0., 48.), timing());
                assert_eq!(f.damage, 0.);
                damage += f.summon_hits.iter().map(|h| h.damage).sum::<f32>();
            }
            assert!(damage > 0., "ranged={ranged}");
            let saved = serde_json::to_value(&g).unwrap();
            let restored: Guard = serde_json::from_value(saved).unwrap();
            assert!(restored.opponents.demon);
            assert!(restored.opponents.summon.is_none());
        }
        let opponents = Opponents {
            summon: Some(Target {
                id: crate::dice::SUMMON,
                center: vec3(100., 0., 40.),
                half: Vec3::splat(20.),
            }),
            demon: false,
            ..Default::default()
        };
        let mut bolt = Bolt {
            position: vec3(0., 0., 40.),
            direction: Vec3::X,
            age: 0.,
        };
        let mut f = Feedback::default();
        assert!(!bolt.advance(0.3, &world, &opponents.bodies(vec3(180., 0., 60.)), &mut f));
        assert_eq!(f.damage, 0.);
        assert_eq!(f.summon_hits[0].damage, 7.);
    }
    fn timing() -> Timing {
        Timing {
            sever: None,
            alert: 0.3,
            attack: 0.8,
            hit: 0.4,
            pain: 0.3,
            death: 1.,
            settle: 0.,
            ready: 0.,
            cock: 0.,
            pain2: 0.,
            attack2: 0.,
            hit2: 0.,
            ready_hit: 0.,
            ready_damage: 0.,
            muzzle: None,
        }
    }
    fn floor() -> World {
        World::fixture(&[(vec3(-1000., -1000., -20.), vec3(1000., 1000., 0.))])
    }
    #[test]
    fn cards_recoil_uses_mass_persists_and_cannot_push_through_solid_walls() {
        let world = World::fixture(&[(vec3(30., -100., -100.), vec3(35., 100., 100.))]);
        let mut light = Recoil::default();
        let mut heavy = Recoil::default();
        light.hit(Vec3::X * 60., 150.);
        heavy.hit(Vec3::X * 60., 200.);
        assert_eq!(light.velocity.x, 200.);
        assert_eq!(heavy.velocity.x, 150.);
        let mut restored: Recoil =
            serde_json::from_value(serde_json::to_value(&heavy).unwrap()).unwrap();
        let mut center = Vec3::ZERO;
        for _ in 0..120 {
            let body = Target {
                id: 0,
                center,
                half: Vec3::splat(8.),
            };
            let delta = heavy.step(1. / 120., &world, body);
            assert_eq!(delta, restored.step(1. / 120., &world, body));
            center += delta;
        }
        assert!(center.x > 10. && center.x <= 22.);
        assert!(heavy.valid());
    }
    #[test]
    fn spawn_settles_while_combat_pauses_then_later_falls_use_gravity() {
        let mut g = Guard::new(Vec3::Z * 90., 0., 1.);
        g.advance(0., &floor(), Vec3::X * 100., timing());
        assert!(g.feet.z >= 0. && g.feet.z < 0.2);
        assert_eq!((g.time, g.attacks, g.health), (0., 0, 55.));
        let before = g.feet;
        g.advance(0., &World::fixture(&[]), Vec3::X * 100., timing());
        assert_eq!(g.feet, before);
        g.advance(
            1. / 60.,
            &World::fixture(&[]),
            Vec3::splat(10000.),
            timing(),
        );
        assert!(g.feet.z < before.z && g.feet.z > before.z - 1.);
        let mut old = serde_json::to_value(&g).unwrap();
        old.as_object_mut().unwrap().remove("placed");
        let mut old: Guard = serde_json::from_value(old).unwrap();
        old.place(&floor());
        assert!(old.feet.z >= 0. && old.feet.z < 0.2);
    }
    #[test]
    fn swept_contacts_choose_nearest_and_never_cross_walls() {
        let targets = [
            Target {
                id: 7,
                center: vec3(150., 0., 40.),
                half: Vec3::splat(10.),
            },
            Target {
                id: 2,
                center: vec3(80., 0., 40.),
                half: Vec3::splat(10.),
            },
        ];
        let wall = World::fixture(&[(vec3(100., -50., 0.), vec3(105., 50., 100.))]);
        let ctx = Context {
            world: &wall,
            targets: &targets,
        };
        assert_eq!(
            contact(&ctx, vec3(0., 0., 40.), vec3(500., 0., 40.), 1.)
                .unwrap()
                .0,
            2
        );
        assert!(contact(
            &Context {
                world: &wall,
                targets: &targets[..1]
            },
            vec3(0., 0., 40.),
            vec3(500., 0., 40.),
            1.
        )
        .is_none());
        assert!(contact(&ctx, vec3(102., 0., 40.), vec3(500., 0., 40.), 1.).is_none());
        assert!(contact(&ctx, vec3(0., 80., 40.), vec3(500., 80., 40.), 1.).is_none());
    }
    #[test]
    fn pursuit_attack_and_pause_agree_across_frame_rates() {
        let mut results = vec![];
        for fps in [30, 60, 144] {
            let mut g = Guard::new(Vec3::ZERO, 0., 1.);
            let mut damage = 0.;
            for _ in 0..fps * 5 {
                damage += g
                    .advance(1. / fps as f32, &floor(), vec3(200., 0., 48.), timing())
                    .damage;
            }
            results.push((g.feet, damage));
            let before = (g.time, g.feet, g.health);
            g.advance(0., &floor(), Vec3::ZERO, timing());
            assert_eq!(before, (g.time, g.feet, g.health));
        }
        assert!(results[0].1 > 0.);
        for r in &results[1..] {
            assert!((r.0 - results[0].0).length() < 0.1);
            assert_eq!(r.1, results[0].1);
        }
    }
    #[test]
    fn attack_contact_is_once_and_can_be_dodged_or_blocked() {
        let mut g = Guard::new(Vec3::ZERO, 0., 1.);
        g.set_state(State::Attack);
        let mut damage = 0.;
        for _ in 0..70 {
            damage += g
                .advance(1. / 120., &floor(), vec3(50., 0., 48.), timing())
                .damage;
        }
        assert_eq!(damage, 12.);
        for eye in [
            vec3(-50., 0., 48.),
            vec3(150., 0., 48.),
            vec3(50., 0., 200.),
        ] {
            let mut g = Guard::new(Vec3::ZERO, 0., 1.);
            g.set_state(State::Attack);
            let mut damage = 0.;
            for _ in 0..70 {
                damage += g.advance(1. / 120., &floor(), eye, timing()).damage;
            }
            assert_eq!(damage, 0.);
        }
        let wall = World::fixture(&[(vec3(20., -50., 0.), vec3(25., 50., 100.))]);
        let mut g = Guard::new(Vec3::ZERO, 0., 1.);
        g.set_state(State::Attack);
        for _ in 0..70 {
            assert_eq!(
                g.advance(1. / 120., &wall, vec3(50., 0., 48.), timing())
                    .damage,
                0.
            );
        }
    }
    #[test]
    fn guard_does_not_walk_through_wall_or_off_ledge() {
        let world = World::fixture(&[(vec3(-100., -100., -20.), vec3(60., 100., 0.))]);
        let mut feet = Vec3::ZERO;
        for _ in 0..300 {
            feet = walk(&world, feet, Vec3::X, 1.);
        }
        assert!(feet.x < 49. && feet.x > 25.);
        let wall = World::fixture(&[
            (vec3(-100., -100., -20.), vec3(200., 100., 0.)),
            (vec3(60., -100., 0.), vec3(65., 100., 100.)),
        ]);
        let mut feet = Vec3::ZERO;
        for _ in 0..300 {
            feet = walk(&wall, feet, Vec3::X, 1.);
        }
        assert!(feet.x < 37.);
    }
    #[test]
    fn death_cancels_attack_and_remains_dead_until_reset() {
        let mut g = Guard::new(Vec3::ZERO, 0., 1.);
        g.set_state(State::Attack);
        g.hurt(20.);
        assert_eq!(g.health, 35.);
        assert_eq!(g.state, State::Pain);
        g.hurt(35.);
        assert_eq!(g.state, State::Dead);
        assert!(g.hurt(20.).is_none());
        for _ in 0..600 {
            assert_eq!(
                g.advance(1. / 60., &floor(), vec3(50., 0., 48.), timing())
                    .damage,
                0.
            );
        }
        assert_eq!(g.time, 1.);
    }
    #[test]
    fn diamond_shots_agree_across_frame_rates_and_need_sight() {
        let world = floor();
        let mut results = Vec::new();
        for fps in [30, 60, 144] {
            let mut g = Guard::diamond(Vec3::ZERO, 0., 1.);
            let mut damage = 0.;
            for _ in 0..fps * 5 {
                damage += g
                    .advance(1. / fps as f32, &world, vec3(300., 0., 48.), timing())
                    .damage;
            }
            // Native proj_accuracy scatter means a shot can miss; each hit is 7.
            assert!(g.attacks >= 2 && damage >= 7.);
            results.push((g.attacks, damage));
        }
        assert!(results.iter().all(|r| *r == results[0]));
        let wall = World::fixture(&[
            (vec3(-1000., -1000., -20.), vec3(1000., 1000., 0.)),
            (vec3(120., -100., 0.), vec3(125., 100., 120.)),
        ]);
        let mut g = Guard::diamond(Vec3::ZERO, 0., 1.);
        for _ in 0..600 {
            assert_eq!(
                g.advance(1. / 120., &wall, vec3(300., 0., 48.), timing())
                    .damage,
                0.
            );
        }
        assert_eq!(g.attacks, 0);
    }
    #[test]
    fn diamond_projectile_is_swept_and_can_be_dodged() {
        let shot = Bolt {
            position: vec3(0., 0., 40.),
            direction: Vec3::X,
            age: 0.,
        };
        let mut hit = shot.clone();
        let mut out = Feedback::default();
        assert!(!hit.advance(
            0.5,
            &floor(),
            &Opponents::default().bodies(vec3(250., 0., 48.)),
            &mut out
        ));
        assert_eq!(out.damage, 7.);
        let mut dodge = shot.clone();
        let mut out = Feedback::default();
        assert!(dodge.advance(
            0.5,
            &floor(),
            &Opponents::default().bodies(vec3(250., 100., 48.)),
            &mut out
        ));
        assert_eq!(out.damage, 0.);
        let wall = World::fixture(&[(vec3(120., -100., 0.), vec3(125., 100., 120.))]);
        let mut blocked = shot;
        assert!(!blocked.advance(
            0.5,
            &wall,
            &Opponents::default().bodies(vec3(250., 0., 48.)),
            &mut out
        ));
        assert_eq!(out.damage, 0.);
    }
    #[test]
    fn invisibility_prevents_new_guard_attacks_but_is_not_invulnerability() {
        for ranged in [false, true] {
            let mut g = Guard::new(Vec3::ZERO, 0., 1.);
            g.ranged = ranged;
            g.notarget = true;
            for _ in 0..240 {
                assert_eq!(
                    g.advance(1. / 120., &floor(), vec3(50., 0., 48.), timing())
                        .damage,
                    0.
                );
            }
            assert_eq!(g.state, State::Idle);
            assert_eq!(g.attacks, 0);
            g.notarget = false;
            let mut damage = 0.;
            for _ in 0..240 {
                damage += g
                    .advance(1. / 120., &floor(), vec3(50., 0., 48.), timing())
                    .damage;
            }
            assert!(damage > 0.);
        }
        let mut g = Guard::diamond(Vec3::ZERO, 0., 1.);
        g.notarget = true;
        g.shots.push(Bolt {
            position: vec3(40., 0., 40.),
            direction: Vec3::X,
            age: 0.,
        });
        assert_eq!(
            g.advance(0.05, &floor(), vec3(70., 0., 48.), timing())
                .damage,
            7.
        );
    }
}
