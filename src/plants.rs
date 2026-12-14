//! Stationary plant enemies. Source clips/contact frames; bounded replacement for Digest.
use crate::{
    clockwork::Rig,
    collision::World,
    combat::{self, DamageKind, Feedback, Hit, Opponents, Target},
};
use anyhow::{ensure, Result};
use macroquad::prelude::*;
#[cfg(test)]
mod tests;
pub const ROSE_CLIPS: &[&str] = &[
    "idle_1",
    "idle_2",
    "idle_3",
    "alert_1",
    "alert_2",
    "attack_1",
    "attack_2",
    "attack_3",
    "pain1",
    "pain2",
    "pain3",
    "death2",
    "death3",
    "death_frozen",
];
pub const MUSHROOM_CLIPS: &[&str] = &[
    "idle_base",
    "twitch",
    "ready",
    "alert01",
    "alert02",
    "attack_spit",
    "attack_suffocate_close",
    "digest",
    "spit",
    "pain_center",
    "pain_left",
    "pain_right",
    "death01",
    "death02",
    "death_frozen",
];
const STEP: f32 = 1. / 120.;
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Rose,
    Mushroom,
}
impl Kind {
    pub fn from_model(model: &str) -> Option<Self> {
        match model {
            "c_bloodrose" => Some(Self::Rose),
            "c_evilmushroom" => Some(Self::Mushroom),
            _ => None,
        }
    }
    pub fn model(self) -> &'static str {
        match self {
            Self::Rose => "c_bloodrose",
            Self::Mushroom => "c_evilmushroom",
        }
    }
    pub fn clips(self) -> &'static [&'static str] {
        match self {
            Self::Rose => ROSE_CLIPS,
            Self::Mushroom => MUSHROOM_CLIPS,
        }
    }
    pub fn health(self) -> f32 {
        match self {
            Self::Rose => 70.,
            Self::Mushroom => 125.,
        }
    }
    pub fn tag(self) -> &'static str {
        match self {
            Self::Rose => "tag_barrel",
            Self::Mushroom => "tag_skull",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    Dormant,
    Grow,
    Ready,
    Melee,
    Spit,
    Fan,
    Suck,
    Grab,
    Digest,
    Release,
    Pain,
    Dead,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Shot {
    pub serial: u32,
    pub position: Vec3,
    pub direction: Vec3,
    pub age: f32,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Plant {
    pub kind: Kind,
    pub feet: Vec3,
    pub yaw: f32,
    pub scale: f32,
    pub health: f32,
    pub phase: Phase,
    pub time: f32,
    pub frozen: bool,
    placed: bool,
    pub variant: usize,
    pub opponents: Opponents,
    pub notarget: bool,
    pub shots: Vec<Shot>,
    growth: f32,
    contacts: u8,
    cooldown: f32,
    pain: f32,
    random: u32,
    serial: u32,
    /// Authored `target` the Digest behavior launches its victim at (350 u/s horizontal).
    #[serde(default)]
    pub spit_to: Option<Vec3>,
    #[serde(default)]
    swallowed: bool,
}
/// fgamex86 SuckEnemy: velocity += dir * (448 - dist) / 384 * strength * dt (state arg 1200).
const SUCK_STRENGTH: f32 = 1200.;
/// Digest: victims within 150 are swallowed for health/200 + 1 s (health clamped 50..300,
/// Alice full health 200 → 2 s), then the spit clip starts and the victim is released 0.25 s
/// into it (fgamex86 Digest::Evaluate: `_DAT_1015d2c8` = 0.25) for 24 damage.
const DIGEST_HOLD: f32 = 2.;
const SPIT_DELAY: f32 = 0.25;
impl Plant {
    pub fn new(kind: Kind, feet: Vec3, yaw: f32, scale: f32, seed: usize) -> Self {
        Self {
            kind,
            feet,
            yaw,
            scale,
            health: kind.health(),
            phase: Phase::Dormant,
            time: 0.,
            frozen: false,
            placed: false,
            variant: 0,
            opponents: Default::default(),
            notarget: false,
            shots: Vec::new(),
            growth: 0.,
            contacts: 0,
            cooldown: 0.,
            pain: 0.,
            random: seed as u32,
            serial: 0,
            spit_to: None,
            swallowed: false,
        }
    }
    pub fn grow_for_check(&mut self) {
        self.growth = 0.7;
    }
    pub fn vulnerable(&self) -> bool {
        self.phase != Phase::Dormant && self.health > 0.
    }
    /// Actors fall until their declared box (mins z 8) rests on the floor; editor origins up
    /// to ~54 units above it would otherwise leave the mushroom floating.
    pub fn place(&mut self, world: &World) {
        if self.placed {
            return;
        }
        let b = self.target(0);
        if let Some(feet) = world.actor_footing(self.feet, b.center - self.feet, b.half, 1024.) {
            self.feet = feet;
        }
        self.placed = true;
    }
    pub fn target(&self, id: usize) -> Target {
        let (lo, hi) = if self.kind == Kind::Rose {
            (4., 300.)
        } else {
            (8., 178.)
        };
        let scale = self.scale * self.growth_scale();
        Target {
            id,
            center: self.feet + Vec3::Z * (lo + hi) * 0.5 * scale,
            half: vec3(48., 48., (hi - lo) * 0.5) * scale,
        }
    }
    fn growth_scale(&self) -> f32 {
        if self.kind == Kind::Rose {
            0.2 + 0.8 * (self.growth / 0.7).min(1.)
        } else {
            1.
        }
    }
    pub fn visual_scale(&self, data: &impl Rig) -> f32 {
        let fade = if self.health > 0. {
            1.
        } else if self.frozen {
            (3. - self.time).clamp(0., 1.)
        } else {
            1. - ((self.time - data.duration(self.kind.model(), self.clip())) / 1.4).clamp(0., 1.)
        };
        self.scale * self.growth_scale() * fade
    }
    pub fn sample_time(&self, data: &impl Rig) -> f32 {
        if self.frozen {
            self.time.min(
                data.frame(self.kind.model(), self.clip())
                    * if self.kind == Kind::Rose { 28. } else { 5. },
            )
        } else {
            self.time
        }
    }
    pub fn loops(&self) -> bool {
        matches!(
            self.phase,
            Phase::Dormant | Phase::Ready | Phase::Grow | Phase::Suck | Phase::Digest
        )
    }
    pub fn clip(&self) -> &'static str {
        if self.frozen {
            return "death_frozen";
        }
        match (self.kind, self.phase) {
            (Kind::Rose, Phase::Melee) => "attack_1",
            (Kind::Rose, Phase::Spit) => "attack_2",
            (Kind::Rose, Phase::Fan) => "attack_3",
            (Kind::Rose, Phase::Pain) => ["pain1", "pain2", "pain3"][self.variant],
            (Kind::Rose, Phase::Dead) => ["death2", "death3"][self.variant % 2],
            (Kind::Rose, _) => "idle_1",
            (Kind::Mushroom, Phase::Dormant) => "idle_base",
            (Kind::Mushroom, Phase::Spit) => "attack_spit",
            (Kind::Mushroom, Phase::Suck | Phase::Grab) => "attack_suffocate_close",
            (Kind::Mushroom, Phase::Digest) => "digest",
            (Kind::Mushroom, Phase::Release) => "spit",
            (Kind::Mushroom, Phase::Pain) => {
                ["pain_center", "pain_left", "pain_right"][self.variant]
            }
            (Kind::Mushroom, Phase::Dead) => ["death01", "death02"][self.variant % 2],
            (Kind::Mushroom, _) => "ready",
        }
    }
    pub fn set(&mut self, phase: Phase) {
        self.phase = phase;
        self.time = 0.;
        self.contacts = 0;
    }
    /// crandom(): -1..1.
    fn unit(&mut self) -> f32 {
        ((self.random() >> 8) % 2001) as f32 / 1000. - 1.
    }
    fn random(&mut self) -> u32 {
        self.random = self.random.wrapping_mul(1664525).wrapping_add(1013904223);
        self.random
    }
    pub fn hit(&mut self, hit: Hit) -> Option<&'static str> {
        if !self.vulnerable() || !hit.damage.is_finite() || hit.damage <= 0. {
            return None;
        }
        self.health = (self.health - hit.damage).max(0.);
        self.opponents.demon |= hit.kind.is_demon();
        self.variant = (self.random() >> 16) as usize % 3;
        if self.health == 0. {
            self.frozen = hit.kind.means() == DamageKind::Ice;
            self.set(Phase::Dead);
            return Some(match self.kind {
                Kind::Rose => [
                    "sound/character/blood_rose/blr_death02.wav",
                    "sound/character/blood_rose/blr_death03.wav",
                ][self.variant % 2],
                Kind::Mushroom => [
                    "sound/character/evil_mushroom/death01.wav",
                    "sound/character/evil_mushroom/death02.wav",
                ][self.variant % 2],
            });
        }
        self.pain += hit.damage;
        // c_evilmushroom.tik painthreshold 25; c_bloodrose.tik has none (Actor default 20).
        if self.phase != Phase::Pain
            && crate::combat::pain_roll(hit.damage, if self.kind == Kind::Rose { 20. } else { 25. })
        {
            self.pain = 0.;
            if self.kind == Kind::Mushroom && hit.knockback.truncate().length_squared() > 1e-4 {
                // c_evilmushroom.st PAIN legs: PAIN_YAW is true when (actor yaw - yaw toward the
                // blow) <= n, first listed wins: <= -40 pain_left, <= 40 pain_center, else right.
                let toward = -hit.knockback;
                let rel = (self.yaw - toward.y.atan2(toward.x) + std::f32::consts::PI)
                    .rem_euclid(std::f32::consts::TAU)
                    - std::f32::consts::PI;
                let deg = rel.to_degrees();
                self.variant = if deg <= -40. { 1 } else if deg <= 40. { 0 } else { 2 };
            }
            self.set(Phase::Pain);
            self.cooldown = 0.5;
            return Some(match self.kind {
                Kind::Rose => [
                    "sound/character/blood_rose/blr_pain-01.wav",
                    "sound/character/blood_rose/blr_pain-02.wav",
                    "sound/character/blood_rose/blr_pain-03.wav",
                ][self.variant],
                Kind::Mushroom => [
                    "sound/character/evil_mushroom/pain_center.wav",
                    "sound/character/evil_mushroom/pain_left.wav",
                    "sound/character/evil_mushroom/pain_right.wav",
                ][self.variant],
            });
        }
        None
    }
    fn fire(&mut self, world: &World, data: &impl Rig, aim: Vec3, frame: f32, side: f32, spit: bool) {
        if self.shots.len() >= 12 {
            return;
        }
        let local = data.tag(
            self.clip(),
            data.frame(self.kind.model(), self.clip()) * frame,
            self.kind.tag(),
        );
        let mut position = self.feet
            + Quat::from_rotation_z(self.yaw)
                * local.translation
                * self.scale
                * self.growth_scale();
        // c_bloodrose attack_2: `proj tag_barrel prj_thorn.tik 0 0 600`: zero tags means
        // GetClosestTag finds nothing, so the thorn leaves the centroid, and the speed argument
        // turns on leading (proj_leading_accuracy 0.65).
        let mut aim = aim;
        if spit && self.kind == Kind::Rose {
            position = self.target(0).center;
            aim = crate::combat::lead_target(world, position, aim, 600., 0.65);
        }
        // Actor::FireProjectile: scatter from proj_accuracy (c_bloodrose.tik 0.5, c_evilmushroom.tik
        // 0.65, moved by skill), then the tik's `side` argument shifts the target along the actor's
        // right vector in units (c_bloodrose attack_3: -80, 80, -40, 40, 0), not as an angle.
        let unit = [self.unit(), self.unit(), self.unit()];
        let accuracy = crate::combat::proj_accuracy(if self.kind == Kind::Rose { 0.5 } else { 0.65 });
        let right = vec3(self.yaw.sin(), -self.yaw.cos(), 0.);
        let target = aim + crate::combat::proj_scatter(accuracy, unit) + right * side;
        let direction = (target - position).normalize_or_zero();
        if direction.length_squared() < 0.5 {
            return;
        }
        self.serial = self.serial.wrapping_add(1);
        self.shots.push(Shot {
            serial: self.serial,
            position,
            direction,
            age: 0.,
        });
    }
    fn projectiles(&mut self, world: &World, eye: Vec3, out: &mut Feedback) {
        let targets = self.opponents.bodies(eye);
        self.shots.retain_mut(|s| {
            let end = s.position + s.direction * 600. * STEP;
            let hit = combat::contact(
                &combat::Context {
                    world,
                    targets: &targets,
                },
                s.position,
                end,
                16.,
            );
            let wall = world.sweep(s.position, end, Vec3::splat(16.));
            s.position = s.position.lerp(end, hit.map_or(wall.fraction, |(_, f)| f));
            s.age += STEP;
            if let Some((id, _)) = hit {
                // prj_thorn.tik sets no `knockback` (Projectile default 0).
                out.strike(id, 10., Vec3::ZERO, DamageKind::Other);
            }
            hit.is_none() && !wall.start_solid && wall.fraction >= 1. && s.age < 5.
        });
    }
    pub fn step(&mut self, world: &World, eye: Vec3, data: &impl Rig, out: &mut Feedback) {
        self.projectiles(world, eye, out);
        if self.health <= 0. {
            self.time = (self.time + STEP).min(data.duration(self.kind.model(), self.clip()) + 3.);
            return;
        }
        self.time += STEP;
        if matches!(self.phase, Phase::Dormant | Phase::Ready) && self.time > 3600. {
            self.time = 0.;
        }
        self.cooldown = (self.cooldown - STEP).max(0.);
        if self.phase != Phase::Dormant {
            self.growth = (self.growth + STEP).min(0.7);
        }
        let body = self.target(0);
        let (aim, notarget, victim) = self.opponents.aim(
            world,
            body.center,
            eye,
            self.notarget,
            !matches!(
                self.phase,
                Phase::Dormant | Phase::Grow | Phase::Ready | Phase::Pain
            ),
        );
        let delta = aim - body.center;
        let distance = delta.truncate().length();
        // Native RANGE n is FUN_10006f90, a 3D distance between entity origins. Mushroom origins sit
        // well below the floor Alice walks on, so only the close grab/digest checks use it; the
        // wake and suck gates stay horizontal (a 3D 416 made the suck never start).
        let range = delta.length();
        // c_bloodrose.tik: visiondistance 1024, no fov (Actor default 150 degrees until it has an
        // enemy). c_evilmushroom.tik: visiondistance 1000, fov 360.
        let vision = if self.kind == Kind::Rose { 1024. } else { 1000. };
        let visible = !notarget
            && delta.length_squared() < vision * vision
            && (self.kind != Kind::Rose
                || crate::combat::in_default_fov(self.yaw, delta, self.phase != Phase::Dormant))
            && crate::combat::can_see_from(world, body.center, 0., aim);
        // c_bloodrose.st / c_evilmushroom.st: every active state is `Watch` (turnspeed 360, so the
        // plant faces the enemy on each think); IDLE*, WAIT, TWITCH, ALERT and PAIN are `idle`, and
        // SUCK / ATTACK_DIGEST run their own behaviours that never turn the body.
        let watching = matches!(
            self.phase,
            Phase::Grow | Phase::Ready | Phase::Melee | Phase::Spit | Phase::Fan | Phase::Grab
        );
        if visible && watching {
            let angle = (delta.y.atan2(delta.x) - self.yaw + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            self.yaw += angle;
        }
        let facing =
            vec2(self.yaw.cos(), self.yaw.sin()).dot(delta.truncate().normalize_or_zero()) > 0.6;
        let duration = data.duration(self.kind.model(), self.clip());
        match self.phase {
            Phase::Dormant => {
                if visible
                    && match self.kind {
                        Kind::Rose => (100. ..768.).contains(&distance),
                        Kind::Mushroom => distance < 256.,
                    }
                {
                    self.set(if self.kind == Kind::Rose {
                        Phase::Grow
                    } else {
                        Phase::Ready
                    });
                }
            }
            Phase::Grow => {
                if self.growth >= 0.7 {
                    self.set(Phase::Ready);
                }
            }
            Phase::Ready => {
                // c_evilmushroom.st READY: grab within 100, a 50% suck roll every think within
                // 416 (no facing or cooldown gate), spit only when the ready clip has finished.
                let ready_done = self.time >= duration;
                let next = if self.kind == Kind::Rose {
                    if visible && facing && self.cooldown == 0. {
                        Some(if distance < 225. {
                            Phase::Melee
                        } else if distance < 650. {
                            Phase::Spit
                        } else {
                            Phase::Fan
                        })
                    } else {
                        None
                    }
                } else if visible && range < 100. {
                    Some(Phase::Grab)
                } else if visible && distance < 416. && self.random() & 1 == 0 {
                    Some(Phase::Suck)
                } else if visible && ready_done {
                    Some(Phase::Spit)
                } else {
                    None
                };
                if let Some(phase) = next {
                    self.set(phase);
                    out.sounds.push(match (self.kind, phase) {
                        (Kind::Rose, Phase::Melee) => {
                            "sound/character/blood_rose/blr_attack1-01.wav"
                        }
                        (Kind::Rose, Phase::Spit) => "sound/character/blood_rose/blr_attack2-1.wav",
                        (Kind::Rose, _) => "sound/character/blood_rose/blr_attack3-1.wav",
                        (Kind::Mushroom, Phase::Spit) => {
                            "sound/character/evil_mushroom/attack_spit.wav"
                        }
                        _ => "sound/character/evil_mushroom/attack_suffocate_close.wav",
                    });
                }
            }
            Phase::Melee => {
                if self.contacts == 0
                    && self.time >= 14. * data.frame(self.kind.model(), self.clip())
                {
                    self.contacts = 1;
                    // Actor::MeleeEvent / MeleeAttack with c_bloodrose.tik `melee 25 \"\" \"\" \"10 150 120\"`:
                    // a box of half-width 10 and z -120..120 swept from the centroid forward 150
                    // (end raised 50, no tag) hits whatever it overlaps; no sight or facing test.
                    let dir = vec3(self.yaw.cos(), self.yaw.sin(), 0.);
                    let half = crate::collision::PLAYER_HALF + vec3(10., 10., 120.);
                    let hit = (0..=30).any(|i| {
                        let t = i as f32 / 30.;
                        let p = body.center + dir * 150. * t + Vec3::Z * 50. * t;
                        let d = (aim - p).abs();
                        d.x <= half.x && d.y <= half.y && d.z <= half.z
                    });
                    if hit {
                        out.strike(
                            victim,
                            25.,
                            // knockback 25 * 8 (no arg 5) along the swept box: forward 150, up 50.
                            (dir * 150. + Vec3::Z * 50.).normalize() * crate::combat::melee_push(25., None),
                            DamageKind::Other,
                        );
                    }
                }
                if self.time >= duration {
                    self.set(Phase::Ready);
                    self.cooldown = 0.4;
                }
            }
            Phase::Spit | Phase::Fan => {
                let events: &[(f32, f32)] = if self.phase == Phase::Fan {
                    &[(11., -80.), (14., 80.), (17., -40.), (20., 40.), (23., 0.)]
                } else if self.kind == Kind::Rose {
                    &[(10., 0.)]
                } else {
                    &[(14., 0.)]
                };
                for (i, &(frame, yaw)) in events.iter().enumerate() {
                    if self.contacts & (1 << i) == 0
                        && self.time >= frame * data.frame(self.kind.model(), self.clip())
                    {
                        self.contacts |= 1 << i;
                        if visible {
                            self.fire(world, data, aim, frame, yaw, self.phase == Phase::Spit);
                        }
                    }
                }
                if self.time >= duration {
                    self.set(Phase::Ready);
                    self.cooldown = 0.4;
                }
            }
            Phase::Suck => {
                // c_evilmushroom.st SUCK: no timeout; READY when out of 416, grab within 100.
                // SuckEnemy: velocity += dir * (448 - L) / 384 * 1200 * dt, in 3D, L being the
                // distance from the mushroom's origin to the victim's centre.
                let to = self.feet - aim;
                let length = to.length();
                if !visible || length >= 416. && distance >= 416. {
                    self.set(Phase::Ready);
                } else if range < 100. {
                    self.set(Phase::Grab);
                } else {
                    out.pull(
                        victim,
                        to.normalize_or_zero() * ((448. - length) / 384.) * SUCK_STRENGTH * STEP,
                    );
                }
            }
            Phase::Grab => {
                // ATTACK_GRAB: on ANIM_DONE, DIGEST if still within 100, else READY.
                if self.time >= duration {
                    if visible && range < 100. {
                        self.set(Phase::Digest);
                        self.swallowed = true;
                        out.sounds.push("sound/character/evil_mushroom/digest.wav");
                    } else {
                        self.set(Phase::Ready);
                    }
                }
            }
            Phase::Digest => {
                if !self.swallowed {
                    self.set(Phase::Ready);
                } else if self.time < DIGEST_HOLD {
                    out.swallow(victim, self.feet);
                } else {
                    // Digest::Evaluate: the spit clip starts when the hold ends and the victim is
                    // released a quarter second into it.
                    self.set(Phase::Release);
                }
            }
            Phase::Release if self.swallowed => {
                if self.time < SPIT_DELAY {
                    out.swallow(victim, self.feet);
                } else {
                    self.swallowed = false;
                    // Launch at the authored target (horizontal 350, gravity 800), else upward
                    // with a random horizontal direction.
                    let v = match self.spit_to {
                        Some(to) => {
                            let flat = (to - self.feet).truncate();
                            let t = (flat.length() / 350.).max(0.1);
                            (flat / t).extend((to.z - self.feet.z) / t + 0.5 * 800. * t)
                        }
                        None => {
                            let a = (self.random() % 360) as f32 * std::f32::consts::PI / 180.;
                            vec3(a.cos() * 350., a.sin() * 350., 500.)
                        }
                    };
                    out.strike(victim, 24., Vec3::ZERO, DamageKind::Other);
                    out.launch(victim, self.feet + Vec3::Z * 8., v);
                }
            }
            Phase::Release | Phase::Pain => {
                if self.time >= duration {
                    self.set(Phase::Ready);
                    self.cooldown = 0.75;
                }
            }
            Phase::Dead => {}
        }
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.feet.is_finite()
                && self.yaw.is_finite()
                && (0.01..=10.).contains(&self.scale)
                && (0. ..=self.kind.health()).contains(&self.health)
                && self.time.is_finite()
                && (0. ..=86400.).contains(&self.time)
                && (0. ..=0.7).contains(&self.growth)
                && self.variant < 3
                && (0. ..=1.).contains(&self.cooldown)
                && self.pain.is_finite()
                && self.pain >= 0.
                && self.shots.len() <= 12,
            "Invalid plant state"
        );
        ensure!(
            (self.health == 0.) == (self.phase == Phase::Dead)
                && (!self.frozen || self.health == 0.),
            "Invalid plant death"
        );
        ensure!(
            match self.kind {
                Kind::Rose => !matches!(
                    self.phase,
                    Phase::Suck | Phase::Grab | Phase::Digest | Phase::Release
                ),
                Kind::Mushroom => !matches!(self.phase, Phase::Grow | Phase::Melee | Phase::Fan),
            },
            "Plant family phase mismatch"
        );
        let mut ids = std::collections::BTreeSet::new();
        for s in &self.shots {
            ensure!(
                ids.insert(s.serial)
                    && s.position.is_finite()
                    && s.direction.is_finite()
                    && (s.direction.length() - 1.).abs() < 0.01
                    && (0. ..=5.).contains(&s.age),
                "Invalid plant projectile"
            );
        }
        Ok(())
    }
}
