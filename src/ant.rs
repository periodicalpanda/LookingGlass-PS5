//! Shared soldier/Corporal combat. Scene controllers retain ownership and stable hit IDs.
use crate::collision::World;
use crate::combat::{DamageKind, Feedback, Hit, Opponents, Recoil, Target};
use anyhow::{ensure, Result};
use macroquad::prelude::*;
pub trait Timing {
    fn duration(&self, model: &str, clip: &str) -> f32;
    fn frame(&self, model: &str, clip: &str) -> f32;
    fn speed(&self, model: &str, clip: &str) -> f32;
    /// `tag_bayonet` at `time` in `clip`, in the ant's local frame (already scaled by the model).
    /// None where the host has no skeleton: the soldier then keeps only the mandible attack.
    fn bayonet(&self, _clip: &str, _time: f32) -> Option<Vec3> {
        None
    }
}
fn unit_scale() -> f32 {
    1.
}
pub fn is_ant(model: &str) -> bool {
    matches!(model, "c_armyant" | "c_armyantcorp")
}
/// Placed actors whose source scene owns AI activation. They remain damageable.
pub fn script_wait(map: &str, name: &str) -> bool {
    match map {
        "garden1" => matches!(
            name,
            "ant_nearstart1" | "ant_corner1" | "ant_run1" | "ant_run2" | "ant_run10" | "ant_run11"
        ),
        "centipede1" => matches!(name, "ant_runner1" | "ant_runner2" | "ant_runner3"),
        "centipede2" => matches!(
            name,
            "ant_guard1" | "ant_guard2" | "ant_guard3" | "ant_guard4" | "ant1" | "ant2"
        ),
        _ => false,
    }
}

pub const CORPORAL: &[&str] = &[
    "idle",
    "walk_medium",
    "retreat_1",
    "retreat_2",
    "attack_1",
    "attack_2",
    "attack_3",
    "pain1",
    "pain2",
    "pain3",
    "death_11",
    "death_12",
    "death_13",
    "death_frozen",
];
pub const REGULAR: &[&str] = &[
    "idle",
    "push",
    "walk_medium",
    "walk_fast",
    "retreat_1",
    "retreat_2",
    "attack_1",
    "attack_2_start",
    "raise",
    "attack_2_2idle",
    "attack_3_idle_2fire",
    "attack_3_fire",
    "attack_3_fire_2idle",
    "pain1",
    "pain2",
    "pain3",
    "death_11",
    "death_12",
    "death_13",
    "death_frozen",
];
const HALF: Vec3 = Vec3::new(36., 36., 36.);
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    Idle,
    Chase,
    Retreat,
    /// c_armyant.st RETREAT_LOOK (`retreat_2`): alternates with RETREAT.
    RetreatLook,
    Melee,
    /// Corporal c_armyantcorp.st SABER_ATTACK (`attack_2`).
    Saber,
    /// Soldier c_armyant.st STAB_ATTACK (`attack_2_start`).
    Stab,
    /// STAB_FLING: `raise` with DragEnemy "tag_bayonet" "tag_gut" 5.
    Fling,
    /// END_STAB (`attack_2_2idle`).
    StabEnd,
    Ready,
    Fire,
    Recover,
    Pain,
    Dead,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Bullet {
    pub at: Vec3,
    #[serde(default)]
    pub grenade: bool,
    pub direction: Vec3,
    pub age: f32,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Blast {
    pub at: Vec3,
    pub time: f32,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Ant {
    #[serde(default, skip_serializing_if = "crate::electric::inactive")]
    pub electric: f32,
    #[serde(default)]
    pub script_wait: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sight_range: Option<f32>,
    #[serde(default)]
    pub blasts: Vec<Blast>,
    #[serde(default)]
    pub variant: usize,
    /// c_armyant.st / c_armyantcorp.st GIB: 10% when not killed by knife, ice wand or freezing.
    #[serde(default)]
    pub gibbed: bool,
    /// Weapon first, then the bloody chunks (`spawnbloodygibs` 5, or 6 for the Corporal).
    #[serde(default)]
    pub fragments: Option<Vec<crate::fire_imp::Fragment>>,
    #[serde(default = "unit_scale")]
    pub scale: f32,
    #[serde(default)]
    last_seen: Option<Vec3>,
    #[serde(default)]
    memory: f32,
    #[serde(default)]
    detour: crate::combat::navigation::Detour,
    /// HOLD_POSITION entered through the native NO_PATH condition.
    #[serde(default)]
    hold: bool,
    #[serde(default)]
    retreat_for: f32,
    /// Native Flee::FindFleeNode target (a neighbour path node), not saved.
    #[serde(skip)]
    flee_node: Option<Vec3>,
    #[serde(skip)]
    solids: Vec<crate::combat::Target>,
    /// Melee events already applied in the current attack clip.
    #[serde(default)]
    hits: u8,
    /// DragEnemy: Alice's eye relative to tag_bayonet, in the ant's frame, captured once.
    #[serde(default)]
    drag: Option<Vec3>,
    #[serde(skip)]
    pub notarget: bool,
    #[serde(default)]
    pub id: usize,
    #[serde(default)]
    pub corporal: bool,
    pub enabled: bool,
    pub feet: Vec3,
    pub yaw: f32,
    pub health: f32,
    pub phase: Phase,
    pub time: f32,
    pub fired: bool,
    pub frozen: bool,
    pub shots: Vec<Bullet>,
    pub opponents: Opponents,
    recoil: Recoil,
    falling: f32,
    accumulator: f32,
    random: u32,
}
impl Ant {
    pub fn new(id: usize, corporal: bool, feet: Vec3, yaw: f32) -> Self {
        Self {
            script_wait: false,
            sight_range: None,
            blasts: Vec::new(),
            variant: 0,
            gibbed: false,
            fragments: None,
            scale: 1.,
            last_seen: None,
            memory: 0.,
            detour: Default::default(),
            hold: false,
            retreat_for: 0.,
            flee_node: None,
            solids: Vec::new(),
            hits: 0,
            drag: None,
            notarget: false,
            id,
            corporal,
            enabled: true,
            feet,
            yaw,
            health: if corporal { 160. } else { 100. },
            phase: Phase::Idle,
            time: 0.,
            fired: false,
            frozen: false,
            shots: Vec::new(),
            opponents: Opponents::default(),
            recoil: Recoil::default(),
            electric: 0.,
            falling: 0.,
            accumulator: 0.,
            random: id as u32,
        }
    }
    pub fn pusher(feet: Vec3, yaw: f32, seed: u32) -> Self {
        let mut ant = Self::new(seed as usize, false, feet, yaw);
        ant.enabled = false;
        ant
    }
    /// crandom(): -1..1.
    fn unit(&mut self) -> f32 {
        (self.random() % 2001) as f32 / 1000. - 1.
    }
    fn random(&mut self) -> u32 {
        self.random = self.random.wrapping_mul(1664525).wrapping_add(1013904223);
        self.random
    }
    /// Start the thrown weapon at the actual tag_weapon attachment at the lethal hit.
    pub fn weapon_origin(&mut self, transform: crate::skeletal::Transform) {
        if let Some(parts) = &mut self.fragments {
            parts[0].position = transform.translation;
            parts[0].rotation = transform.rotation;
        }
    }
    pub fn loops(&self) -> bool {
        matches!(self.phase, Phase::Idle | Phase::Chase | Phase::Retreat | Phase::RetreatLook)
    }
    pub fn visual_scale(&self, timing: &impl Timing) -> f32 {
        // GIB entry commands: `surface all +nodraw`.
        if self.gibbed {
            return 0.;
        }
        if self.health > 0. {
            return self.scale;
        }
        let settle = timing.duration(self.model(), self.clip());
        self.scale * (1. - (self.time - settle - 5.).max(0.) / 2.).clamp(0., 1.)
    }
    /// Length of the death clip this ant plays (death_1/2/3.ska, 1.4/1.2/3.05 s): native spawns the
    /// essence in `Actor::Dead`, which runs when that clip ends.
    pub fn death_seconds(&self) -> f32 {
        if self.frozen {
            1.4
        } else {
            [1.4, 1.2, 3.05][self.variant.min(2)]
        }
    }
    pub fn grade(&self) -> crate::loot::Grade {
        if self.corporal {
            crate::loot::Grade::Large
        } else {
            crate::loot::Grade::Medium
        }
    }
    pub fn model(&self) -> &'static str {
        if self.corporal {
            "c_armyantcorp"
        } else {
            "c_armyant"
        }
    }
    pub fn target(&self, id: usize) -> Target {
        Target {
            id,
            center: self.feet + Vec3::Z * HALF.z * self.scale,
            half: HALF * self.scale,
        }
    }
    pub fn clip(&self) -> &'static str {
        match self.phase {
            Phase::Idle => "idle",
            Phase::Chase => "walk_medium",
            Phase::Retreat => "retreat_1",
            Phase::RetreatLook => "retreat_2",
            Phase::Melee => "attack_1",
            Phase::Saber => "attack_2",
            Phase::Stab => "attack_2_start",
            Phase::Fling => "raise",
            Phase::StabEnd => "attack_2_2idle",
            Phase::Ready if self.corporal => "attack_3",
            Phase::Ready => "attack_3_idle_2fire",
            Phase::Fire if self.corporal => "attack_3",
            Phase::Fire => "attack_3_fire",
            Phase::Recover if self.corporal => "idle",
            Phase::Recover => "attack_3_fire_2idle",
            Phase::Pain => ["pain1", "pain2", "pain3"][self.variant.min(2)],
            Phase::Dead if self.frozen => "death_frozen",
            Phase::Dead => ["death_11", "death_12", "death_13"][self.variant.min(2)],
        }
    }
    fn set(&mut self, phase: Phase) {
        self.phase = phase;
        self.time = 0.;
        self.fired = false;
        self.hits = 0;
        self.drag = None;
    }
    pub fn hit(&mut self, hit: Hit) -> Option<&'static str> {
        if !self.enabled || self.health <= 0. || !hit.damage.is_finite() || hit.damage <= 0. {
            return None;
        }
        self.opponents.demon |= hit.kind.is_demon();
        self.health = (self.health - hit.damage).max(0.);
        self.recoil.hit(hit.knockback, 100.);
        crate::electric::hit(&mut self.electric, hit);
        // Repeated damage does not restart pain every frame and stunlock forever.
        if self.phase != Phase::Pain || self.health == 0. {
            self.random = self.random.wrapping_mul(1664525).wrapping_add(1013904223);
            self.variant = self.random as usize % 3;
        }
        if self.health == 0. {
            self.frozen = hit.kind.means() == DamageKind::Ice;
            self.gibbed = !matches!(hit.kind.means(), DamageKind::Ice | DamageKind::Knife)
                && self.random() % 100 < 10;
            if self.gibbed {
                let chunks = if self.corporal { 6 } else { 5 };
                self.fragments = Some(
                    (0..=chunks)
                        .map(|i| {
                            let angle = (self.random() % 6283) as f32 / 1000.;
                            crate::fire_imp::Fragment {
                                position: self.feet + Vec3::Z * (20. + i as f32 * 3.) * self.scale,
                                velocity: vec3(
                                    angle.cos() * 100.,
                                    angle.sin() * 100.,
                                    160. + (self.random() % 220) as f32,
                                ),
                                rotation: Quat::from_rotation_z(angle),
                                spin: vec3(1.2, 2.1, angle - 3.),
                            }
                        })
                        .collect(),
                );
            }
            self.set(Phase::Dead);
            Some(self.sound(true))
        } else if self.phase != Phase::Pain && crate::combat::pain_roll(hit.damage, 20.) {
            // Pain sound belongs to the pain clip's frame-0 event: silent while it plays.
            self.set(Phase::Pain);
            Some(self.sound(false))
        } else {
            None
        }
    }
    fn sound(&self, death: bool) -> &'static str {
        (match (self.corporal, death) {
            (false, false) => [
                "sound/character/army_ant/pain1.wav",
                "sound/character/army_ant/pain2.wav",
                "sound/character/army_ant/pain3.wav",
            ],
            (false, true) => [
                "sound/character/army_ant/death1.wav",
                "sound/character/army_ant/death2.wav",
                "sound/character/army_ant/death3.wav",
            ],
            (true, false) => [
                "sound/character/army_ant_corp/pain1.wav",
                "sound/character/army_ant_corp/pain2.wav",
                "sound/character/army_ant_corp/pain3.wav",
            ],
            (true, true) => [
                "sound/character/army_ant_corp/death1.wav",
                "sound/character/army_ant_corp/death2.wav",
                "sound/character/army_ant_corp/death3.wav",
            ],
        })[self.variant.min(2)]
    }
    fn chance_of(&mut self, p: f32) -> bool {
        self.random = self.random.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.random >> 8) as f32 / 16777216. < p
    }
    fn chance(&mut self) -> bool {
        self.random = self.random.wrapping_mul(1664525).wrapping_add(1013904223);
        self.random % 10 < 4
    }
    pub fn advance(
        &mut self,
        ctx: &crate::level::Combat<'_>,
        data: &impl Timing,
        out: &mut Feedback,
    ) {
        self.opponents.summon = ctx.summon;
        self.notarget = ctx.notarget;
        self.update(ctx.dt, ctx.world, ctx.player.eye(), data, out);
    }
    pub fn update(
        &mut self,
        dt: f32,
        world: &World,
        eye: Vec3,
        data: &impl Timing,
        out: &mut Feedback,
    ) {
        if !self.enabled || !dt.is_finite() || dt <= 0. {
            return;
        }
        self.accumulator += dt.min(0.1);
        while self.accumulator + 0.000001 >= 1. / 120. {
            self.accumulator = (self.accumulator - 1. / 120.).max(0.);
            self.step(world, eye, data, out);
        }
    }
    fn step(&mut self, world: &World, player_eye: Vec3, data: &impl Timing, out: &mut Feedback) {
        self.electric = (self.electric - 1. / 120.).max(0.);
        let dt = 1. / 120.;
        let half = HALF * self.scale;
        self.feet += self.recoil.step(dt, world, self.target(0));
        self.time += dt;
        self.falling = (self.falling + 800. * dt).min(800.);
        let body = self.target(0);
        let down = world.sweep(body.center, body.center - Vec3::Z * self.falling * dt, half);
        if !down.start_solid {
            self.feet.z -= self.falling * dt * down.fraction;
        }
        if down.start_solid || down.fraction < 1. {
            self.falling = 0.;
        }
        let bodies = self.opponents.bodies(player_eye);
        self.blasts.retain_mut(|b| {
            b.time += dt;
            b.time < 0.6
        });
        self.shots.retain_mut(|b| {
            b.age += dt;
            if b.grenade {
                b.direction.z -= 800. * dt;
            }
            let end = b.at + b.direction * (if b.grenade { dt } else { 1500. * dt });
            let hit = crate::combat::contact(
                &crate::combat::Context {
                    world,
                    targets: &bodies,
                },
                b.at,
                end,
                if b.grenade { 8. } else { 1. },
            );
            if let Some((id, _)) = hit {
                out.strike(
                    id,
                    if b.grenade { 5. } else { 10. },
                    b.direction.normalize_or_zero() * 25.,
                    DamageKind::Other,
                );
                if !b.grenade {
                    return false;
                }
            }
            let wall = world.sweep(b.at, end, Vec3::splat(if b.grenade { 8. } else { 1. }));
            if b.grenade && (hit.is_some() || b.age >= 2.) {
                if self.blasts.len() < 32 {
                    self.blasts.push(Blast { at: b.at, time: 0. });
                }
                out.spatial_sounds
                    .push(("sound/character/army_ant_corp/grenade.wav", b.at));
                for body in &bodies {
                    let distance = body.center.distance(b.at);
                    let sight = world.sweep(b.at, body.center, Vec3::splat(0.5));
                    if distance < 160. && !sight.start_solid && sight.fraction == 1. {
                        let direction = (body.center - b.at).normalize_or_zero();
                        out.strike(
                            body.id,
                            80. * (1. - distance / 160.),
                            direction * 100.,
                            DamageKind::Other,
                        );
                    }
                }
                return false;
            }
            if b.grenade && wall.fraction < 1. {
                b.at = b.at.lerp(end, wall.fraction) + wall.normal * 0.1;
                b.direction = crate::combat::bounce_velocity(b.direction, wall.normal);
            } else {
                b.at = end;
            }
            !wall.start_solid && (b.grenade || wall.fraction == 1.) && b.age < 5.
        });
        if self.phase == Phase::Dead {
            if self.time >= 5. {
                self.fragments = None;
            }
            if let Some(parts) = &mut self.fragments {
                for part in parts {
                    part.velocity.z -= 650. * dt;
                    let end = part.position + part.velocity * dt;
                    let trace = world.sweep(part.position, end, Vec3::splat(2. * self.scale));
                    if trace.start_solid {
                        part.velocity = Vec3::ZERO;
                        continue;
                    }
                    part.position = part.position.lerp(end, trace.fraction);
                    if trace.fraction < 1. {
                        part.velocity -= trace.normal * 1.6 * part.velocity.dot(trace.normal).min(0.);
                        part.velocity *= 0.8;
                    }
                    part.rotation = (part.rotation
                        * Quat::from_euler(
                            EulerRot::XYZ,
                            part.spin.x * dt,
                            part.spin.y * dt,
                            part.spin.z * dt,
                        ))
                    .normalize();
                }
            }
            self.time = self.time.min(data.duration(self.model(), self.clip()) + 7.);
            return;
        }
        if self.script_wait {
            if self.phase == Phase::Pain && self.time >= data.duration(self.model(), self.clip()) {
                self.set(Phase::Idle);
            }
            // Keep the existing ambient look response without starting an encounter.
            let delta = player_eye - self.target(0).center;
            let sight = world.sweep(self.target(0).center, player_eye, Vec3::splat(0.5));
            if self.phase == Phase::Idle
                && delta.length() < 400.
                && !sight.start_solid
                && sight.fraction == 1.
            {
                let turn = (delta.y.atan2(delta.x) - self.yaw + std::f32::consts::PI)
                    .rem_euclid(std::f32::consts::TAU)
                    - std::f32::consts::PI;
                self.yaw += turn.clamp(-dt * 1.8, dt * 1.8);
            }
            return;
        }
        let (eye, notarget, victim) = self.opponents.aim(
            world,
            self.target(0).center,
            player_eye,
            self.notarget,
            matches!(self.phase, Phase::Melee | Phase::Saber | Phase::Stab | Phase::Ready | Phase::Fire),
        );
        let mut delta = eye - self.target(0).center;
        let distance = delta.truncate().length();
        // c_armyant*.tik eyeoffset 64: Actor::CanSeeFrom starts there (feet + eyeoffset).
        let seen = crate::combat::can_see_from(world, self.feet, 64. * self.scale, eye);
        let visible = !notarget
            && delta.length() < self.sight_range.unwrap_or(if self.corporal { 1200. } else { 1000. })
            && seen
            && crate::combat::in_default_fov_at(self.feet, self.yaw, delta, self.memory > 0.);
        if visible {
            self.last_seen = Some(eye);
            self.memory = 3.;
        } else {
            self.memory = (self.memory - dt).max(0.);
            if self.notarget {
                self.memory = 0.;
            }
        }
        let pursuing = visible || self.memory > 0.;
        if !visible && pursuing {
            delta = self.last_seen.unwrap_or(eye) - self.target(0).center;
        }
        // c_armyant.st / c_armyantcorp.st: APPROACH and CHARGE are GetCloseToEnemy (tik `turnspeed` 10
        // degrees per 20 Hz think); HOLD_POSITION is Watch ("5" for the soldier, 360 for the
        // corporal); MELEE_READY, the attacks, MUSKET_READY and END_ATTACK are Watch (face every
        // think); PAIN, END_STAB and STAB_FLING (DragEnemy) never turn. Retreat is Flee, unchanged.
        let turn_limit = match self.phase {
            Phase::Chase if self.hold && !self.corporal => Some(5_f32.to_radians() * dt / 0.05),
            Phase::Chase if self.hold => Some(std::f32::consts::PI),
            Phase::Chase => Some(10_f32.to_radians() * dt / 0.05),
            Phase::Melee | Phase::Saber | Phase::Stab | Phase::Ready | Phase::Fire | Phase::Recover => {
                Some(std::f32::consts::PI)
            }
            Phase::Retreat | Phase::RetreatLook => Some(10. * dt),
            _ => None,
        };
        if let (true, Some(limit)) = (pursuing, turn_limit) {
            let difference = (delta.y.atan2(delta.x) - self.yaw + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            self.yaw += difference.clamp(-limit, limit);
        }
        let facing =
            vec2(self.yaw.cos(), self.yaw.sin()).dot(delta.truncate().normalize_or_zero()) > 0.7;
        let duration = data.duration(self.model(), self.clip());
        match self.phase {
            Phase::Melee | Phase::Saber => {
                // c_armyantcorp.tik attack_1: `12 damage_once_start`, `melee 20` at frames 13, 14
                // and 15, `16 damage_once_stop`. The melee handler (0x10015440) skips events while
                // flag 0xd (damage once) and flag 0xe (already hit) are both set, so the window
                // deals ONE hit; a miss leaves later frames free to connect. Soldier attack_1
                // frame 15; corporal attack_2: `9 melee 15`. Each event reaches 100 units.
                // Knockback args: corporal attack_2 50, attack_1 150 (armyantcorp.tik), soldier none.
                let (frames, damage, knockback): (&[f32], f32, Option<f32>) =
                    match (self.phase, self.corporal) {
                        (Phase::Saber, _) => (&[9.], 15., Some(50.)),
                        (_, true) => (&[13., 14., 15.], 20., Some(150.)),
                        _ => (&[15.], 20., None),
                    };
                let frame = data.frame(self.model(), self.clip());
                while (self.hits as usize) < frames.len()
                    && self.time >= frame * frames[self.hits as usize]
                {
                    self.hits += 1;
                    self.fired = true;
                    if visible
                        && distance < 120. * self.scale
                        && delta.z.abs() < 72. * self.scale
                        && vec2(self.yaw.cos(), self.yaw.sin())
                            .dot(delta.truncate().normalize_or_zero())
                            > 0.5
                    {
                        out.strike(
                            victim,
                            damage,
                            delta.normalize_or_zero() * crate::combat::melee_push(damage, knockback),
                            DamageKind::Other,
                        );
                        self.hits = frames.len() as u8;
                    }
                }
                if self.time >= duration {
                    self.set(Phase::Chase);
                }
            }
            Phase::Stab => {
                // STAB_ATTACK: attack_2_start (its `melee` is commented out), then STAB_FLING when
                // the enemy is within RANGE 110, else END_STAB.
                if self.time >= duration {
                    if visible && distance < 110. * self.scale && delta.z.abs() < 72. * self.scale {
                        self.set(Phase::Fling);
                    } else {
                        self.set(Phase::StabEnd);
                    }
                }
            }
            Phase::Fling => {
                // DragEnemy "tag_bayonet" "tag_gut" 5: Begin deals 5 once; Evaluate attaches the
                // enemy to tag_bayonet at its current offset (0x10042e30, runs once). The clip's
                // `13 letgo` and `14 tossplayer "-240 -240 350"` end the hold.
                let frame = data.frame(self.model(), "raise");
                let tag = data.bayonet("raise", self.time);
                let rotation = Quat::from_rotation_z(self.yaw);
                if self.time < 13. * frame {
                    if let Some(tag) = tag {
                        let point = self.feet + rotation * tag * self.scale;
                        if self.drag.is_none() {
                            self.drag = Some(rotation.inverse() * (eye - point));
                            out.strike(victim, 5., Vec3::ZERO, DamageKind::Other);
                        }
                        let offset = self.drag.unwrap_or(Vec3::ZERO);
                        out.drag(victim, point + rotation * offset);
                    }
                } else if self.drag.is_some() && self.hits == 0 && self.time >= 14. * frame {
                    self.hits = 1;
                    let front = vec2(self.yaw.cos(), self.yaw.sin());
                    out.toss(
                        victim,
                        front.extend(0.) * -240. + vec3(-front.y, front.x, 0.) * -240. + Vec3::Z * 350.,
                    );
                }
                if self.time >= duration {
                    self.set(Phase::Chase);
                }
            }
            Phase::StabEnd => {
                if self.time >= duration {
                    self.set(Phase::Chase);
                }
            }
            Phase::Ready if self.time >= duration => self.set(Phase::Fire),
            Phase::Fire => {
                if !self.fired
                    && self.time
                        >= data.frame(self.model(), self.clip())
                            * if self.corporal { 25. } else { 2. }
                {
                    self.fired = true;
                    if visible && self.shots.len() < 32 {
                        let at = self.feet + Vec3::Z * 54. * self.scale;
                        // proj_accuracy 0.5 (c_armyant.tik) / 0.6 (c_armyantcorp.tik), moved by skill.
                        let unit = [self.unit(), self.unit(), self.unit()];
                        let eye = eye
                            + crate::combat::proj_scatter(
                                crate::combat::proj_accuracy(if self.corporal { 0.6 } else { 0.5 }),
                                unit,
                            );
                        self.shots.push(Bullet {
                            at,
                            grenade: self.corporal,
                            direction: if self.corporal {
                                // `proj tag_grenade prj_grenade.tik 1 1`: native arc solve at 500.
                                crate::combat::arc_velocity(eye - at, 0., crate::movement::GRAVITY)
                            } else {
                                (eye - at).normalize_or_zero()
                            },
                            age: 0.,
                        });
                        if !self.corporal {
                            out.spatial_sounds
                                .push(("sound/character/army_ant/gunshot2.wav", at));
                        }
                    }
                }
                if self.time >= duration {
                    self.set(Phase::Recover);
                }
            }
            Phase::Recover | Phase::Pain if self.time >= duration => self.set(Phase::Chase),
            Phase::Retreat | Phase::RetreatLook => {
                // c_armyant.st RETREAT/RETREAT_LOOK: Flee with `time "2" "5"` / `time "1" "2"`;
                // MELEE_READY after 1 s within 120; !RANGE 475 CHANCE 0.666 -> HOLD_POSITION;
                // TIME_DONE swaps the two states.
                let fleeing = self.phase == Phase::Retreat;
                if pursuing && fleeing {
                    // Flee::FindFleeNode: of the nearest node's neighbours, the one farthest from the
                    // enemy; re-picked on arrival (Flee::Evaluate). Without a graph, straight away.
                    let reached = self
                        .flee_node
                        .is_some_and(|n| (n - self.feet).truncate().length() < 24.);
                    if self.flee_node.is_none() || reached {
                        let enemy = self.feet + delta;
                        self.flee_node = world.paths.as_ref().and_then(|g| {
                            let start = g.nearest(world, self.feet, HALF * self.scale)?;
                            let mut best: Option<(usize, f32)> = None;
                            for l in &g.links[start] {
                                let d = (g.pos[l.to] - enemy).length();
                                if l.to != start && best.is_none_or(|(_, b)| d > b) {
                                    best = Some((l.to, d));
                                }
                            }
                            best.map(|(i, _)| g.pos[i])
                        });
                    }
                    let goal = self.flee_node.map_or(-delta, |n| n - self.feet);
                    self.walk(world, goal, data.speed(self.model(), "walk_medium") * dt);
                }
                if self.time >= 1. && visible && distance < 120. * self.scale {
                    self.set(Phase::Melee);
                } else if distance >= 475. && self.chance_of(0.666) {
                    self.hold = true;
                    self.set(Phase::Idle);
                } else if self.time >= self.retreat_for && !visible {
                    // Flee ends (BEHAVIOR_DONE -> IDLE) once the enemy is out of sight.
                    self.set(Phase::Chase);
                } else if self.time >= self.retreat_for {
                    let (next, lo, hi) = if fleeing {
                        (Phase::RetreatLook, 1., 2.)
                    } else {
                        (Phase::Retreat, 2., 5.)
                    };
                    self.set(next);
                    self.retreat_for = lo + (self.random() % 1000) as f32 / 1000. * (hi - lo);
                }
            }
            Phase::Idle | Phase::Chase if pursuing => {
                if visible && self.health < 45. && distance < 400. && self.time > 0.5 {
                    self.retreat_for = 2. + (self.random() % 1000) as f32 / 1000. * 3.;
                    self.flee_node = None;
                    self.set(Phase::Retreat);
                } else if visible
                    && facing
                    && distance < 110. * self.scale
                    && delta.z.abs() < 72. * self.scale
                {
                    // c_armyantcorp.st MELEE_READY: MANDIBLE_ATTACK CHANCE 0.5, else SABER_ATTACK.
                    let saber = self.corporal && self.chance_of(0.5);
                    // c_armyant.st MELEE_READY: MANDIBLE_ATTACK CHANCE 0.6, else STAB_ATTACK.
                    let stab = !self.corporal && data.bayonet("raise", 0.).is_some() && !self.chance_of(0.6);
                    self.set(if saber {
                        Phase::Saber
                    } else if stab {
                        Phase::Stab
                    } else {
                        Phase::Melee
                    });
                } else if visible
                    && facing
                    && (self.phase == Phase::Idle || self.time >= duration)
                    && self.chance()
                {
                    self.set(if self.corporal {
                        Phase::Fire
                    } else {
                        Phase::Ready
                    });
                } else if self.hold && visible {
                    // HOLD_POSITION (c_armyant.st): Watch with the idle clip while NO_PATH and the
                    // enemy is shootable; APPROACH again only once it is out of sight.
                    if self.phase != Phase::Idle {
                        self.set(Phase::Idle);
                    }
                } else {
                    self.hold = false;
                    if self.phase == Phase::Idle || self.time >= duration {
                        self.set(Phase::Chase);
                    }
                    if delta.truncate().length() > 24. {
                        self.walk(world, delta, data.speed(self.model(), "walk_medium") * dt);
                        // APPROACH/CHARGE: NO_PATH CAN_SHOOT_ENEMY -> HOLD_POSITION.
                        if visible && self.detour.no_path() {
                            self.hold = true;
                            self.set(Phase::Idle);
                        }
                    } else if !visible {
                        self.memory = 0.;
                    }
                }
            }
            Phase::Chase if !pursuing => self.set(Phase::Idle),
            _ => {}
        }
    }
    /// Other live ants' hulls, for native ObstacleAvoidance (steering.cpp, 0x100eb820).
    pub fn set_solids(ants: &mut [&mut Ant]) {
        let bodies: Vec<_> = ants
            .iter()
            .map(|a| (a.enabled && a.health > 0.).then(|| a.target(0)))
            .collect();
        for (i, a) in ants.iter_mut().enumerate() {
            a.solids = bodies
                .iter()
                .enumerate()
                .filter_map(|(j, b)| if j == i { None } else { *b })
                .collect();
        }
    }
    /// Native ObstacleAvoidance yaw force (radians): sweep the hull ahead 2 x speed along the
    /// heading; a hit on another actor steers +-90 deg x (1 - fraction) away from it.
    fn avoid_force(&self, dir: Vec2, speed: f32) -> f32 {
        let half = HALF * self.scale;
        let center = self.feet + Vec3::Z * (half.z + 1.);
        let length = speed * 2.;
        if length <= 0. || dir.length_squared() < 1e-9 {
            return 0.;
        }
        let dir = dir.normalize();
        let mut best: Option<(f32, f32)> = None;
        for o in &self.solids {
            let rel = center - o.center;
            if rel.z.abs() >= o.half.z + half.z {
                continue;
            }
            let (hx, hy) = (o.half.x + half.x, o.half.y + half.y);
            let (mut t0, mut t1) = (0f32, length);
            let mut hit = true;
            for (p, d, h) in [(rel.x, dir.x, hx), (rel.y, dir.y, hy)] {
                if d.abs() < 1e-6 {
                    hit &= p.abs() < h;
                } else {
                    let (a, b) = ((-h - p) / d, (h - p) / d);
                    t0 = t0.max(a.min(b));
                    t1 = t1.min(a.max(b));
                }
            }
            if hit && t0 < t1 && best.is_none_or(|(f, _)| t0 / length < f) {
                let left = Vec2::new(-dir.y, dir.x);
                best = Some((t0 / length, left.dot((o.center - center).truncate())));
            }
        }
        best.map_or(0., |(fraction, side)| {
            (if side < 0. { 90f32 } else { -90f32 }).to_radians() * (1. - fraction)
        })
    }
    fn walk(&mut self, world: &World, delta: Vec3, step: f32) {
        // ObstacleAvoidance is added to the seek force and Actor::Accelerate limits the turn to the
        // tik's `turnspeed` (c_armyant / c_armyantcorp 10) degrees per 20 Hz think.
        let speed = step * 120.;
        let force = self.avoid_force(delta.truncate(), speed);
        let delta = if force != 0. {
            let limit = 10f32.to_radians();
            let a = force.clamp(-limit, limit);
            let (c, sn) = (a.cos(), a.sin());
            Vec3::new(delta.x * c - delta.y * sn, delta.x * sn + delta.y * c, delta.z)
        } else {
            delta
        };
        // Native c_armyant `eyeoffset "0 0 64"` (fgamex86 TryMove water rule 0x10002fe0).
        self.feet = self.detour.walk_path(world, self.feet, self.feet + delta,
            HALF * self.scale, step * self.scale, 1. / 120., 64. * self.scale);
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.detour.valid() && self.variant < 3
                && (!self.gibbed || (self.health == 0. && !self.frozen))
                && self.fragments.as_ref().is_none_or(|f| {
                    self.gibbed
                        && f.len() <= 7
                        && f.iter().all(|p| {
                            p.position.is_finite()
                                && p.position.abs().max_element() < 100000.
                                && p.velocity.is_finite()
                                && p.velocity.length() < 4000.
                                && p.rotation.is_finite()
                                && (p.rotation.length_squared() - 1.).abs() < 0.01
                                && p.spin.is_finite()
                                && p.spin.length() < 10.
                        })
                })
                && self.scale.is_finite()
                && self.sight_range.is_none_or(|r| r.is_finite() && (1. ..=10000.).contains(&r))
                && (0.01..=10.).contains(&self.scale)
                && self.memory.is_finite()
                && (0. ..=3.).contains(&self.memory)
                && self
                    .last_seen
                    .is_none_or(|p| p.is_finite() && p.abs().max_element() < 100_000.)
                && self.feet.is_finite()
                && self.feet.abs().max_element() < 100_000.
                && self.yaw.is_finite()
                && (0. ..=if self.corporal { 160. } else { 100. }).contains(&self.health)
                && (self.health == 0.) == (self.phase == Phase::Dead)
                && [self.time, self.falling, self.accumulator]
                    .iter()
                    .all(|t| t.is_finite() && (0. ..=1e6).contains(t))
                && self.recoil.valid()
                && (0. ..=crate::electric::LIFE).contains(&self.electric)
                && self.blasts.len() <= 32
                && self
                    .blasts
                    .iter()
                    .all(|b| b.at.is_finite() && (0. ..=0.6).contains(&b.time))
                && self.shots.len() <= 32
                && self.shots.iter().all(|b| b.grenade == self.corporal
                    && b.at.is_finite()
                    && b.direction.is_finite()
                    && if b.grenade {
                        b.direction.length() <= 2000.
                    } else {
                        (b.direction.length_squared() - 1.).abs() < 0.01
                    }
                    && (0. ..=5.).contains(&b.age)),
            "Invalid Ant save"
        );
        Ok(())
    }
}

pub fn draw_shot(props: &mut [crate::weapons::Prop; 2], shot: &Bullet, fullbright: bool) {
    let rotation = if shot.grenade {
        Quat::from_euler(
            EulerRot::XYZ,
            (100. * shot.age).to_radians(),
            (200. * shot.age).to_radians(),
            (300. * shot.age).to_radians(),
        )
    } else {
        Quat::from_rotation_arc(Vec3::X, shot.direction)
    };
    props[usize::from(shot.grenade)].draw_frame(
        crate::skeletal::Transform {
            translation: shot.at,
            rotation,
        },
        1.,
        fullbright,
        shot.age,
        true,
    );
}

/// A bounded, depth-tested flash marks grenade damage while the original nested
/// explosion emitters await shared projectile-event support.
pub fn draw_blasts(ant: &Ant) {
    if ant.blasts.is_empty() {
        return;
    }
    crate::render::depth_read_only(|| {
        gl_use_default_material();
        for b in &ant.blasts {
            let f = b.time / 0.6;
            draw_sphere(
                b.at,
                6. + 50. * f,
                None,
                Color::new(1., 0.5, 0.12, (1. - f) * 0.65),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Clips;
    impl Timing for Clips {
        fn duration(&self, _: &str, _: &str) -> f32 {
            1.
        }
        fn frame(&self, _: &str, _: &str) -> f32 {
            0.03
        }
        fn speed(&self, _: &str, _: &str) -> f32 {
            100.
        }
    }
    fn floor() -> World {
        World::fixture(&[(vec3(-2000., -2000., -20.), vec3(2000., 2000., 0.))])
    }
    #[test]
    fn ant_detours_without_oscillating_at_obstacle_corners() {
        let world=World::fixture(&[(vec3(-500.,-500.,-20.),vec3(500.,500.,0.)),(vec3(90.,-65.,0.),vec3(150.,65.,120.))]);
        let mut a=Ant::new(1,false,Vec3::Z*0.1,0.);
        let goal=vec3(330.,0.,0.1);
        for _ in 0..900 { a.walk(&world,goal-a.feet,1.); }
        assert!(a.feet.distance(goal)<3.,"{:?}",a.feet);
        a.validate().unwrap();
        let mut old=serde_json::to_value(a).unwrap();old.as_object_mut().unwrap().remove("detour");
        serde_json::from_value::<Ant>(old).unwrap().validate().unwrap();
    }
    #[test]
    fn scripted_ants_take_damage_without_starting_their_encounter() {
        crate::combat::always_flinch();
        let mut a = Ant::new(1, false, Vec3::Z * 0.1, 0.);
        a.script_wait = script_wait("centipede1", "ant_runner1");
        assert!(a.script_wait);
        assert_eq!(tick(&mut a, &floor(), vec3(75., 0., 48.), 5, 60).damage, 0.);
        assert!(a.hit(hit(10., DamageKind::Other)).is_some());
        assert_eq!(a.phase, Phase::Pain);
        let mut restored: Ant = serde_json::from_value(serde_json::to_value(&a).unwrap()).unwrap();
        assert_eq!(
            tick(&mut restored, &floor(), vec3(75., 0., 48.), 5, 60).damage,
            0.
        );
        assert_eq!(restored.phase, Phase::Idle);
        restored.hit(hit(1000., DamageKind::Other));
        tick(&mut restored, &floor(), vec3(75., 0., 48.), 10, 60);
        assert_eq!(restored.visual_scale(&Clips), 0.);
        assert!(script_wait("centipede2", "ant_guard2"));
        assert!(script_wait("garden1", "ant_nearstart1"));
        assert!(!script_wait("potears2", "antguards"));
    }
    fn hit(damage: f32, kind: DamageKind) -> Hit {
        Hit {
            id: 0,
            damage,
            kind,
            knockback: Vec3::ZERO,
        }
    }
    fn tick(a: &mut Ant, world: &World, eye: Vec3, seconds: u32, fps: u32) -> Feedback {
        let mut out = Feedback::default();
        for _ in 0..seconds * fps {
            a.update(1. / fps as f32, world, eye, &Clips, &mut out);
        }
        out
    }
    #[test]
    fn melee_uses_authored_frame_once_and_pause_is_exact() {
        for corporal in [false, true] {
            let mut a = Ant::new(7, corporal, Vec3::Z * 0.1, 0.);
            let eye = vec3(75., 0., 48.);
            a.set(Phase::Melee);
            let mut out = Feedback::default();
            for _ in 0..20 {
                a.update(1. / 120., &floor(), eye, &Clips, &mut out);
            }
            assert_eq!(out.damage, 0.);
            let saved = serde_json::to_value(&a).unwrap();
            for dt in [0., -1., f32::NAN] {
                a.update(dt, &floor(), eye, &Clips, &mut out);
            }
            assert_eq!(saved, serde_json::to_value(&a).unwrap());
            for _ in 0..85 {
                a.update(1. / 120., &floor(), eye, &Clips, &mut out);
            }
            // c_armyantcorp.tik attack_1 has three `melee 20` events (13/14/15); soldier has one.
            assert_eq!(out.damage, 20.);
            a.validate().unwrap();
        }
    }
    struct Bayonet;
    impl Timing for Bayonet {
        fn duration(&self, _: &str, _: &str) -> f32 {
            1.
        }
        fn frame(&self, _: &str, _: &str) -> f32 {
            0.03
        }
        fn speed(&self, _: &str, _: &str) -> f32 {
            100.
        }
        fn bayonet(&self, _: &str, _: f32) -> Option<Vec3> {
            Some(vec3(60., 0., 40.))
        }
    }
    #[test]
    fn soldier_stab_drags_alice_on_the_bayonet_then_lets_go_and_tosses() {
        let mut a = Ant::new(3, false, Vec3::Z * 0.1, 0.);
        let eye = vec3(70., 0., 48.);
        a.set(Phase::Fling);
        let (mut dragged, mut damage, mut toss) = (0, 0., None);
        for _ in 0..120 {
            let mut out = Feedback::default();
            a.update(1. / 120., &floor(), eye, &Bayonet, &mut out);
            if out.drag.is_some() {
                dragged += 1;
                assert!(toss.is_none(), "dragging after the toss");
            }
            damage += out.damage;
            toss = toss.or(out.toss);
        }
        assert!(dragged > 20, "never carried: {dragged}");
        assert_eq!(damage, 5.);
        assert_eq!(toss, Some(vec3(-240., -240., 350.) * vec3(1., 1., 1.) * vec3(1., -1., 1.) * vec3(1., -1., 1.) - Vec3::ZERO));
        a.validate().unwrap();
    }
    #[test]
    fn pursuit_and_attacks_match_at_30_60_144_hz() {
        for corporal in [false, true] {
            let mut values = Vec::new();
            for fps in [30, 60, 144] {
                let mut a = Ant::new(11, corporal, Vec3::Z * 0.1, 0.);
                let out = tick(&mut a, &floor(), vec3(500., 0., 48.), 12, fps);
                assert!(a.feet.x > 100. && out.damage > 0.);
                a.validate().unwrap();
                values.push((a.feet, out.damage));
            }
            for pair in values.windows(2) {
                assert!(pair[0].0.distance(pair[1].0) < 0.1);
                assert!((pair[0].1 - pair[1].1).abs() < 0.1);
            }
        }
    }
    #[test]
    fn walls_notarget_and_ledge_support_prevent_unfair_attacks_or_falls() {
        let wall = World::fixture(&[
            (vec3(-2000., -2000., -20.), vec3(2000., 2000., 0.)),
            (vec3(200., -2000., 0.), vec3(220., 2000., 300.)),
        ]);
        let mut a = Ant::new(1, false, Vec3::Z * 0.1, 0.);
        assert_eq!(tick(&mut a, &wall, vec3(300., 0., 48.), 5, 60).damage, 0.);
        assert_eq!(a.phase, Phase::Idle);
        a.notarget = true;
        assert_eq!(tick(&mut a, &floor(), vec3(75., 0., 48.), 5, 60).damage, 0.);
        let ledge = World::fixture(&[(vec3(-100., -100., -20.), vec3(100., 100., 0.))]);
        for _ in 0..400 {
            a.walk(&ledge, Vec3::X, 2.);
        }
        assert!(a.feet.x < 84. && a.feet.z >= 0.);
    }
    #[test]
    fn damage_death_cleanup_loot_and_saved_continuation_are_one_shot() {
        crate::combat::always_flinch();
        for corporal in [false, true] {
            for kind in [DamageKind::Other, DamageKind::Ice] {
                let mut a = Ant::new(1, corporal, Vec3::Z * 0.1, 0.);
                assert!(a.hit(hit(10., DamageKind::Other)).is_some());
                a.time = 0.5;
                a.hit(hit(10., DamageKind::Other));
                assert_eq!(a.time, 0.5);
                let before = [crate::loot::Source {
                    delay: crate::loot::CORPSE_SECONDS,
                    id: 1,
                    feet: a.feet,
                    grade: a.grade(),
                    dead: false,
                }];
                assert!(a.hit(hit(1000., kind)).is_some());
                assert_eq!(a.phase, Phase::Dead);
                assert_eq!(a.frozen, kind == DamageKind::Ice);
                assert!(a.hit(hit(1., kind)).is_none());
                let mut b: Ant = serde_json::from_value(serde_json::to_value(&a).unwrap()).unwrap();
                let after = [crate::loot::Source {
                    delay: crate::loot::CORPSE_SECONDS,
                    dead: true,
                    ..before[0]
                }];
                let mut loot = crate::loot::Loot::default();
                loot.defeated(&before, &after, &floor());
                loot.update(crate::loot::CORPSE_SECONDS);
                assert_eq!(loot.drops.len(), 1);
                assert_eq!(loot.drops[0].grade, a.grade());
                assert_eq!(
                    tick(&mut a, &floor(), vec3(75., 0., 48.), 10, 60).damage,
                    0.
                );
                tick(&mut b, &floor(), vec3(75., 0., 48.), 10, 60);
                assert_eq!(
                    serde_json::to_value(&a).unwrap(),
                    serde_json::to_value(&b).unwrap()
                );
                assert_eq!(a.visual_scale(&Clips), 0.);
                assert!(a.shots.is_empty());
                a.validate().unwrap();
            }
        }
    }
    #[test]
    fn old_scene_saves_migrate_and_projectiles_expire_after_death() {
        let mut a = Ant::pusher(Vec3::Z * 0.1, 0., 634);
        let mut old = serde_json::to_value(&a).unwrap();
        for key in [
            "id",
            "corporal",
            "variant",
            "scale",
            "memory",
            "last_seen",
            "blasts",
        ] {
            old.as_object_mut().unwrap().remove(key);
        }
        let b: Ant = serde_json::from_value(old).unwrap();
        b.validate().unwrap();
        assert!(!b.enabled);
        a.enabled = true;
        a.shots.push(Bullet {
            at: vec3(0., 0., 80.),
            grenade: false,
            direction: Vec3::Y,
            age: 0.,
        });
        a.hit(hit(1000., DamageKind::Other));
        tick(&mut a, &floor(), vec3(-1000., 0., 48.), 6, 60);
        assert!(a.shots.is_empty());
        a.variant = 3;
        assert!(a.validate().is_err());
    }
    #[test]
    fn one_grenade_can_defeat_both_clustered_players_without_repeated_damage() {
        let world = floor();
        let mut ant = Ant::new(1, true, vec3(500., 0., 0.1), 0.);
        ant.notarget = true;
        ant.opponents.players = Some([0., 40.].map(|x| crate::combat::PlayerTarget {
            eye:vec3(x, 0., 48.), alive:true, hidden:false,
        }));
        ant.shots.push(Bullet { at:vec3(100., 0., 48.), grenade:true,
            direction:vec3(-300., 0., 0.), age:1.75 });
        let mut hit = Feedback::default();
        for _ in 0..120 {
            ant.update(1. / 120., &world, vec3(0., 0., 48.), &Clips, &mut hit);
        }
        assert!(hit.players[0].damage > 29. && hit.players[1].damage > 70.);
        assert!(hit.players.iter().all(|p| p.damage <= 85.));
        assert!(ant.shots.is_empty());
        let mut later = Feedback::default();
        for _ in 0..120 {
            ant.update(1. / 120., &world, vec3(0., 0., 48.), &Clips, &mut later);
        }
        assert!(later.players.iter().all(|p| p.damage == 0.));
    }
    #[test]
    fn grenades_bounce_expire_and_preserve_mid_flight_saves() {
        let mut a = Ant::new(1, true, Vec3::Z * 0.1, 0.);
        a.notarget = true;
        a.shots.push(Bullet {
            at: vec3(0., 0., 20.),
            grenade: true,
            direction: vec3(30., 0., -100.),
            age: 0.,
        });
        let mut out = Feedback::default();
        for _ in 0..60 {
            a.update(1. / 120., &floor(), vec3(1000., 0., 48.), &Clips, &mut out);
            if a.shots[0].direction.z > 0. {
                break;
            }
        }
        assert!(a.shots[0].direction.z > 0.);
        let mut b: Ant = serde_json::from_value(serde_json::to_value(&a).unwrap()).unwrap();
        b.notarget = true;
        tick(&mut a, &floor(), vec3(1000., 0., 48.), 3, 60);
        tick(&mut b, &floor(), vec3(1000., 0., 48.), 3, 60);
        assert!(a.shots.is_empty() && a.blasts.is_empty());
        assert_eq!(
            serde_json::to_value(a).unwrap(),
            serde_json::to_value(b).unwrap()
        );
    }
}
