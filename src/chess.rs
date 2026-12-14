//! Red chess combat reconstructed from the supplied model declarations and animation data.
//! Scripted royalty and white scene actors keep their existing owners.
use crate::{
    ant::Timing,
    collision::World,
    combat::{DamageKind, Feedback, Hit, Opponents, Recoil, Target},
};
use anyhow::{ensure, Result};
use macroquad::prelude::*;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Pawn,
    Knight,
    Bishop,
    Rook,
}
impl Kind {
    pub const ALL: [Self; 4] = [Self::Pawn, Self::Knight, Self::Bishop, Self::Rook];
    pub fn from_model(model: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.model() == model)
    }
    pub fn model(self) -> &'static str {
        match self {
            Self::Pawn => "c_chess_red_pawn",
            Self::Knight => "c_chess_red_knight",
            Self::Bishop => "c_chess_red_bishop",
            Self::Rook => "c_chess_red_rook",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Pawn => "Red pawn",
            Self::Knight => "Red knight",
            Self::Bishop => "Red bishop",
            Self::Rook => "Red rook",
        }
    }
    /// c_chess_red_*.tik painthreshold.
    pub fn pain_threshold(self) -> f32 {
        match self {
            Self::Pawn => 25.,
            Self::Knight => 50.,
            Self::Bishop => 90.,
            Self::Rook => 75.,
        }
    }
    pub fn health(self) -> f32 {
        match self {
            Self::Pawn => 75.,
            Self::Knight => 150.,
            Self::Bishop => 125.,
            Self::Rook => 200.,
        }
    }
    /// Tik `eyeoffset` height (c_chess_red_*.tik): the native water test probes it.
    pub fn eye(self) -> f32 {
        match self {
            Self::Pawn => 56.,
            Self::Knight | Self::Rook => 72.,
            Self::Bishop => 96.,
        }
    }
    pub fn half(self) -> Vec3 {
        match self {
            Self::Pawn => vec3(24., 24., 32.),
            Self::Knight | Self::Rook => vec3(32., 32., 40.),
            Self::Bishop => vec3(30., 30., 54.),
        }
    }
    /// Mean length of the piece's two death clips (c_chess_*: pawn 1.15/2.55, knight 1.55/1.05,
    /// bishop 1.05/0.65, rook 1.65/1.3 s); native drops the essence when the clip ends.
    pub fn death_seconds(self) -> f32 {
        match self {
            Self::Pawn => 1.85,
            Self::Knight => 1.3,
            Self::Bishop => 0.85,
            Self::Rook => 1.475,
        }
    }
    pub fn grade(self) -> crate::loot::Grade {
        match self {
            Self::Pawn => crate::loot::Grade::Small,
            Self::Bishop => crate::loot::Grade::Medium,
            _ => crate::loot::Grade::Large,
        }
    }
    pub fn clips(self) -> &'static [&'static str] {
        match self {
            Self::Pawn => &[
                "idle",
                "walk",
                "attack_1",
                "pain1",
                "pain2",
                "pain3",
                "death1",
                "death_back",
                "death_frozen",
            ],
            Self::Knight => &[
                "idle",
                "stand_2_ready",
                "walk_1",
                "walk_2",
                "attack_1",
                "block_1",
                "block_2",
                "pain_front",
                "pain_right",
                "pain_left",
                "death1",
                "death2",
                "death_frozen",
            ],
            Self::Bishop => &[
                "idlea",
                "walk_1",
                "walk_2",
                "attack_1",
                "attack_range",
                "pain1",
                "pain2",
                "pain_back",
                "death",
                "death_back",
                "death_frozen",
            ],
            Self::Rook => &[
                "idle",
                "walk_1",
                "walk_2",
                "attack_1_a",
                "attack_1_b",
                "attack_2_a",
                "attack_2_b",
                "attack_3",
                "pain1",
                "pain_back",
                "pain3",
                "death1",
                "death_back",
                "death_frozen",
            ],
        }
    }
}
pub fn script_wait(map: &str, name: &str) -> bool {
    match map {
        "wchess1" => name == "red_knight_bully",
        "wchess2" => matches!(name, "r_knight_queen1" | "r_knight_queen2"),
        "rchess1" => name.starts_with("spec_") || name.starts_with("king_"),
        _ => false,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Phase {
    Idle,
    Ready,
    Chase,
    Melee,
    Beam,
    Charge,
    ChargeHit,
    Block,
    BlockEnd,
    Pain,
    Dead,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Beam {
    pub from: Vec3,
    pub to: Vec3,
    pub age: f32,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Piece {
    pub kind: Kind,
    pub active: bool,
    pub suppressed: bool,
    pub spawn_delay: Option<f32>,
    pub script_wait: bool,
    pub feet: Vec3,
    pub yaw: f32,
    pub scale: f32,
    pub health: f32,
    pub phase: Phase,
    pub time: f32,
    pub variant: usize,
    pub frozen: bool,
    pub fired: bool,
    pub beam: Option<Beam>,
    pub opponents: Opponents,
    #[serde(skip)]
    pub notarget: bool,
    recoil: Recoil,
    accumulator: f32,
    pub(crate) falling: f32,
    pub(crate) memory: f32,
    last_seen: Vec3,
    block_cooldown: f32,
    /// Native rope bishop: attack behaviour 1BA8061C starts once per ~8.9 s pacing loop
    /// (live reads at t=5.7/14.7/23.5 s), never back to back.
    #[serde(default)]
    beam_cooldown: f32,
    random: u32,
    /// Native CAN_SEE_ENEMY (0x1000c600) polls: the result is cached until `sight_timer`
    /// (now + 0.2 + rand * 0.1 s) runs out.
    #[serde(default)]
    sight_timer: f32,
    #[serde(default)]
    sight_cache: bool,
    /// Yaw of the last path step: GetCloseToEnemy turns the actor toward where it walks, not
    /// toward the enemy, so a piece led away by the node route has Alice behind it.
    #[serde(default)]
    heading: Option<f32>,
    /// Native APPROACH_FAST (`walk_2`): knight/bishop/rook switch to it at a clip end while the
    /// enemy is beyond RANGE 400/500 and back to APPROACH (`walk_1`) when it is within.
    #[serde(default)]
    fast: bool,
    /// Planned detours around obstacles and step edges (shared with spiders/ants).
    #[serde(default)]
    detour: crate::combat::navigation::Detour,
    /// Bodies of the other live pieces this tick; a step into one is refused (native TryMove
    /// returns blocked when its hull trace hits another actor).
    #[serde(skip)]
    solids: Vec<crate::combat::Target>,
}
impl Piece {
    pub fn new(kind: Kind, feet: Vec3, yaw: f32, scale: f32, seed: usize) -> Self {
        Self {
            kind,
            active: true,
            suppressed: false,
            spawn_delay: None,
            script_wait: false,
            feet,
            yaw,
            scale,
            health: kind.health(),
            phase: Phase::Idle,
            time: 0.,
            variant: 0,
            frozen: false,
            fired: false,
            beam: None,
            opponents: Opponents::default(),
            notarget: false,
            recoil: Recoil::default(),
            accumulator: 0.,
            falling: 0.,
            memory: 0.,
            last_seen: feet,
            block_cooldown: 0.,
            beam_cooldown: 0.,
            random: seed as u32,
            sight_timer: 0.,
            sight_cache: false,
            heading: None,
            fast: false,
            detour: Default::default(),
            solids: Vec::new(),
        }
    }
    pub fn target(&self, id: usize) -> Target {
        let half = self.kind.half() * self.scale;
        Target {
            id,
            center: self.feet + Vec3::Z * half.z,
            half,
        }
    }
    /// Live pieces are solid to each other: an overlapping pair is pushed apart along the
    /// line between them (native Actor::Push moves an actor that blocks another's step).
    pub fn separate(pieces: &mut [&mut Piece], world: &World) {
        let bodies: Vec<_> = pieces
            .iter()
            .map(|p| (p.active && p.health > 0.).then(|| p.target(0)))
            .collect();
        let mut push = vec![Vec3::ZERO; pieces.len()];
        for x in 0..bodies.len() {
            for y in x + 1..bodies.len() {
                let (Some(a), Some(b)) = (&bodies[x], &bodies[y]) else { continue };
                let d = b.center - a.center;
                let flat = d.truncate();
                let gap = a.half.x + b.half.x;
                if d.z.abs() >= a.half.z + b.half.z || flat.length() >= gap {
                    continue;
                }
                let dir = if flat.length() > 0.01 { flat.normalize() } else { Vec2::X };
                let shove = dir.extend(0.) * (gap - flat.length()) * 0.5;
                push[x] -= shove;
                push[y] += shove;
            }
        }
        for ((p, body), delta) in pieces.iter_mut().zip(bodies).zip(push) {
            if let (Some(t), true) = (body, delta.length_squared() > 1e-6) {
                p.feet = crate::combat::walk_body(world, p.feet, delta, vec3(t.half.x, t.half.x, 25.));
            }
        }
    }
    /// Records every other live piece's body as solid for this tick's walking.
    pub fn set_solids(pieces: &mut [&mut Piece]) {
        let bodies: Vec<_> = pieces
            .iter()
            .map(|p| (p.active && p.health > 0.).then(|| p.target(0)))
            .collect();
        for (i, p) in pieces.iter_mut().enumerate() {
            p.solids = bodies
                .iter()
                .enumerate()
                .filter_map(|(j, b)| if j == i { None } else { *b })
                .collect();
        }
    }
    /// Deepest horizontal penetration (0 when clear) of this piece's hull at `feet` into another
    /// live piece's hull.
    fn solid_depth(&self, feet: Vec3) -> f32 {
        let half = self.kind.half() * self.scale;
        let center = feet + Vec3::Z * half.z;
        self.solids
            .iter()
            .filter_map(|o| {
                let d = (o.center - center).abs();
                (d.x < o.half.x + half.x && d.y < o.half.y + half.y && d.z < o.half.z + half.z)
                    .then(|| (o.half.x + half.x - d.x).min(o.half.y + half.y - d.y))
            })
            .fold(0., f32::max)
    }
    /// Native `ObstacleAvoidance::Evaluate` (alice.exe fgamex86 0x100eb820, `Chase::Evaluate` calls it
    /// every step): sweep the hull straight ahead along the facing for twice the move speed; on
    /// hitting another entity turn away from it by 90 degrees x (1 - fraction), left when the entity
    /// lies on the right. Returns the yaw force in radians (0 when the way is clear).
    fn avoid_force(&self, yaw: f32, speed: f32) -> f32 {
        let half = self.kind.half() * self.scale;
        let center = self.feet + Vec3::Z * (half.z + 1.);
        let dir = vec2(yaw.cos(), yaw.sin());
        let length = speed * 2.;
        if length <= 0. {
            return 0.;
        }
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
                let left = vec2(-dir.y, dir.x);
                let side = left.dot((o.center - center).truncate());
                best = Some((t0 / length, side));
            }
        }
        best.map_or(0., |(fraction, side)| {
            let urgency = 1. - fraction;
            (if side < 0. { 90f32 } else { -90f32 }).to_radians() * urgency
        })
    }
    pub fn loops(&self) -> bool {
        matches!(
            self.phase,
            Phase::Idle | Phase::Chase | Phase::Charge | Phase::Block
        )
    }
    pub fn clip(&self) -> &'static str {
        match self.phase {
            Phase::Idle => {
                if self.kind == Kind::Bishop {
                    "idlea"
                } else {
                    "idle"
                }
            }
            Phase::Ready => "stand_2_ready",
            Phase::Chase => {
                if self.kind == Kind::Pawn {
                    "walk"
                } else if self.fast {
                    "walk_2"
                } else {
                    "walk_1"
                }
            }
            Phase::Melee => {
                if self.kind == Kind::Rook {
                    "attack_3"
                } else {
                    "attack_1"
                }
            }
            Phase::Beam => "attack_range",
            Phase::Charge => {
                if self.variant % 2 == 0 {
                    "attack_1_a"
                } else {
                    "attack_2_a"
                }
            }
            Phase::ChargeHit => {
                if self.variant % 2 == 0 {
                    "attack_1_b"
                } else {
                    "attack_2_b"
                }
            }
            Phase::Block => "block_1",
            Phase::BlockEnd => "block_2",
            Phase::Pain => match self.kind {
                Kind::Pawn => ["pain1", "pain2", "pain3"][self.variant],
                Kind::Knight => ["pain_front", "pain_right", "pain_left"][self.variant],
                Kind::Bishop => ["pain1", "pain2", "pain_back"][self.variant],
                Kind::Rook => ["pain1", "pain_back", "pain3"][self.variant],
            },
            Phase::Dead if self.frozen => "death_frozen",
            Phase::Dead => match self.kind {
                Kind::Knight => ["death1", "death2"][self.variant % 2],
                Kind::Bishop => ["death", "death_back"][self.variant % 2],
                _ => ["death1", "death_back"][self.variant % 2],
            },
        }
    }
    pub fn visual_scale(&self, data: &impl Timing) -> f32 {
        if !self.active {
            return 0.;
        }
        if self.health > 0. {
            return self.scale;
        }
        self.scale
            * (1. - (self.time - data.duration(self.kind.model(), self.clip()) - 5.).max(0.) / 2.)
                .clamp(0., 1.)
    }
    fn set(&mut self, phase: Phase) {
        self.phase = phase;
        self.time = 0.;
        self.fired = false;
        self.fast = false;
    }
    fn roll(&mut self) {
        self.random = self.random.wrapping_mul(1664525).wrapping_add(1013904223);
        self.variant = self.random as usize % 3;
    }
    pub fn threatened(&mut self, incoming: bool) {
        if incoming
            && self.active
            && !self.script_wait
            && self.kind == Kind::Knight
            && self.block_cooldown == 0.
            && matches!(self.phase, Phase::Idle | Phase::Chase)
        {
            self.set(Phase::Block);
            self.block_cooldown = 2.;
        }
    }
    pub fn hit(&mut self, hit: Hit) -> Option<&'static str> {
        if !self.active || self.health <= 0. || !hit.damage.is_finite() || hit.damage <= 0. {
            return None;
        }
        self.opponents.demon |= hit.kind.is_demon();
        // Directional shield: the impact impulse travels toward the actor. Rear hits,
        // energy, splash and impacts lacking direction remain effective.
        let front = hit
            .knockback
            .truncate()
            .normalize_or_zero()
            .dot(vec2(self.yaw.cos(), self.yaw.sin()))
            < -0.5;
        let blockable = matches!(hit.kind.means(), DamageKind::Knife | DamageKind::Cards);
        if front
            && blockable
            && self.kind == Kind::Knight
            && !self.script_wait
            && (self.phase == Phase::Block
                || (self.block_cooldown == 0. && matches!(self.phase, Phase::Idle | Phase::Chase)))
        {
            self.set(Phase::BlockEnd);
            self.block_cooldown = 2.;
            return Some("sound/character/chess_piece/knight/block_2.wav");
        }
        // Native Actor::Pain (FUN_100b5260) only records the damage; the PAIN state's clip
        // plays its sound from a frame-0 client event, and PAIN lists no self-transition, so
        // hits landing during the clip are silent.
        let was_pain = self.phase == Phase::Pain;
        self.health = (self.health - hit.damage).max(0.);
        self.recoil.hit(hit.knockback, 100.);
        if self.phase != Phase::Pain || self.health == 0. {
            self.roll();
        }
        if self.health == 0. {
            self.frozen = hit.kind.means() == DamageKind::Ice;
            self.set(Phase::Dead);
        } else if self.phase != Phase::Pain && crate::combat::pain_roll(hit.damage, self.kind.pain_threshold()) {
            self.set(Phase::Pain);
        }
        let flinched = !was_pain && self.phase == Phase::Pain;
        (flinched || self.health == 0.).then(|| self.sound())
    }
    fn sound(&self) -> &'static str {
        match (self.kind, self.health <= 0.) {
            (Kind::Pawn, false) => "sound/character/chess_piece/pawn/pain1.wav",
            (Kind::Pawn, true) => "sound/character/chess_piece/pawn/death1.wav",
            (Kind::Knight, false) => "sound/character/chess_piece/knight/pain_front.wav",
            (Kind::Knight, true) => "sound/character/chess_piece/knight/death1.wav",
            (Kind::Bishop, false) => "sound/character/chess_piece/bishop/pain1.wav",
            (Kind::Bishop, true) => "sound/character/chess_piece/bishop/death.wav",
            (Kind::Rook, false) => "sound/character/chess_piece/rook/pain1.wav",
            (Kind::Rook, true) => "sound/character/chess_piece/rook/death1.wav",
        }
    }
    pub fn update(
        &mut self,
        dt: f32,
        world: &World,
        eye: Vec3,
        data: &impl Timing,
        out: &mut Feedback,
    ) {
        if !dt.is_finite() || dt <= 0. || self.suppressed {
            return;
        }
        if !self.active && self.spawn_delay.is_none() {
            return;
        }
        self.accumulator += dt.min(0.1);
        while self.accumulator + 0.000001 >= 1. / 120. {
            self.accumulator = (self.accumulator - 1. / 120.).max(0.);
            if let Some(delay) = &mut self.spawn_delay {
                *delay = (*delay - 1. / 120.).max(0.);
                if *delay == 0. {
                    self.active = true;
                    self.spawn_delay = None;
                    // Script spawns call attackplayer: they start with the player as enemy.
                    self.memory = crate::combat::MAX_INACTIVE_TIME;
                }
                continue;
            }
            self.step(world, eye, data, out);
        }
    }
    fn step(&mut self, world: &World, eye: Vec3, data: &impl Timing, out: &mut Feedback) {
        let dt = 1. / 120.;
        self.time += dt;
        self.block_cooldown = (self.block_cooldown - dt).max(0.);
        self.feet += self.recoil.step(dt, world, self.target(0));
        // G_Physics_Step: gravity 800 until sv_maxvelocity (2000, gamecvars.cpp) clamps the fall.
        self.falling = (self.falling + 800. * dt).min(2000.);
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
        if let Some(b) = &mut self.beam {
            b.age += dt;
            if b.age >= 0.125 {
                self.beam = None;
            }
        }
        let duration = data.duration(self.kind.model(), self.clip());
        if self.phase == Phase::Dead {
            self.time = self.time.min(duration + 7.);
            return;
        }
        if self.script_wait {
            if self.phase == Phase::Pain && self.time >= duration {
                self.set(Phase::Idle);
            }
            return;
        }
        let player_eye = eye;
        let (eye, notarget, victim) = self.opponents.aim(
            world,
            self.target(0).center,
            eye,
            self.notarget,
            matches!(
                self.phase,
                Phase::Melee | Phase::Beam | Phase::Charge | Phase::ChargeHit
            ),
        );
        let delta = eye - self.target(0).center;
        let distance = delta.truncate().length();
        // CAN_SEE_ENEMY is re-evaluated only every 0.2 to 0.3 s and always needs the view cone
        // (0x10002690), also while hunting; pursuit itself does not depend on it.
        self.sight_timer -= dt;
        self.beam_cooldown = (self.beam_cooldown - dt).max(0.);
        if self.sight_timer <= 0. {
            self.random = self.random.wrapping_mul(1664525).wrapping_add(1013904223);
            self.sight_timer = 0.2 + (self.random >> 16 & 0x7fff) as f32 / 32768. * 0.1;
            self.sight_cache = delta.length() < 800.
                && crate::combat::can_see_from(world, self.feet, self.kind.eye() * self.scale, eye)
                && crate::combat::in_default_fov_at(self.feet, self.yaw, delta, false);
        }
        let visible = !notarget && self.sight_cache;
        if visible {
            self.memory = crate::combat::MAX_INACTIVE_TIME;
            self.last_seen = eye;
        } else {
            self.memory = (self.memory - dt).max(0.);
            if self.memory > 0. && !notarget {
                // GetCloseToEnemy: keep heading for the enemy while hunting.
                self.last_seen = eye;
            }
        }
        if notarget {
            self.memory = 0.;
        }
        // Native c_chess_*.st: IDLE -> APPROACH on HAVE_ENEMY and APPROACH -> IDLE only on
        // !HAVE_ENEMY (enemy dead or FL_NOTARGET). Neither depends on sight, so an active piece
        // keeps hunting (GetCloseToEnemy heads for the enemy's real position) after it loses LOS.
        // Native drops the enemy after MAX_INACTIVE_TIME (30 s) without sight
        // (Actor::Think, actor.cpp 10171) and must re-acquire it through FindEnemy.
        let pursuing = !notarget && self.memory > 0.;
        let toward = delta;
        // Per-state native behaviour (c_chess_*.st): GetCloseToEnemy (APPROACH, CHARGE_n) turns
        // through Chase/Accelerate, limited to the tik `turnspeed` 10 degrees per 20 Hz think;
        // Watch (ATTACK*, PUNCH, CHARGE_n_END, the king's BLOCK_SHIELD, which is not this module) overrides turnspeed with
        // 360 and so faces the enemy every think; `idle` (PAIN, knight START_APPROACH / BLOCK_*)
        // never turns.
        let turn_limit = match self.phase {
            // A walking Chase turns inside `walk` (the steering force moves the body along the
            // new facing); only a Chase that is not stepping this tick turns here.
            Phase::Chase if toward.truncate().length() > 24. => None,
            Phase::Chase | Phase::Charge => Some(10_f32.to_radians() * dt / 0.05),
            Phase::Melee | Phase::Beam | Phase::ChargeHit => Some(std::f32::consts::PI),
            _ => None,
        };
        if let (true, Some(limit)) = (pursuing, turn_limit) {
            // Chase turns the body to its walking heading even with the enemy in sight, so a
            // piece pacing a walkway only passes the CAN_SEE_ENEMY view cone when that heading
            // points at the target (rchess1 rope bishop fires once per turn-around).
            let aim = match self.heading {
                Some(h) if self.phase == Phase::Chase => h,
                _ => toward.y.atan2(toward.x),
            };
            let turn = (aim - self.yaw + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            self.yaw += turn.clamp(-limit, limit);
        }
        let facing =
            vec2(self.yaw.cos(), self.yaw.sin()).dot(delta.truncate().normalize_or_zero()) > 0.6;
        let reach = if self.kind == Kind::Pawn { 85. } else { 100. } * self.scale;
        match self.phase {
            Phase::Melee | Phase::ChargeHit | Phase::Beam => {
                let frame = match self.phase {
                    Phase::ChargeHit => 2.,
                    Phase::Beam => 10.,
                    _ => match self.kind {
                        Kind::Pawn | Kind::Knight => 8.,
                        Kind::Bishop => 10.,
                        Kind::Rook => 9.,
                    },
                };
                if !self.fired && self.time >= frame * data.frame(self.kind.model(), self.clip()) {
                    self.fired = true;
                    if self.phase == Phase::Beam {
                        // Source beam lifetime/range/damage. Clip the visual to the same sweep used for contact.
                        let from = self.feet + Vec3::Z * 72. * self.scale;
                        let end = from + (eye - from).normalize_or_zero() * 500.;
                        let wall = world.sweep(from, end, Vec3::splat(1.));
                        if visible && facing && !wall.start_solid {
                            let bodies = self.opponents.bodies(player_eye);
                            let contact = crate::combat::contact(
                                &crate::combat::Context {
                                    world,
                                    targets: &bodies,
                                },
                                from,
                                end,
                                1.,
                            );
                            self.beam = Some(Beam {
                                from,
                                to: from.lerp(end, contact.map_or(wall.fraction, |c| c.1)),
                                age: 0.,
                            });
                            if let Some((id, _)) = contact {
                                // Native beamattack (FUN_100144f0 -> FUN_100fbf70) calls the damage
                                // function with knockback 0, so the hit alone never throws a rope
                                // rider; the ROPE_* `PAIN CHANCE 0.1` decides (viewer rope_pain).
                                out.strike(id, 8., Vec3::ZERO, DamageKind::Electric);
                            }
                            out.spatial_sounds
                                .push(("sound/character/chess_piece/bishop/attack_2.wav", from));
                        }
                    } else if visible
                        && facing
                        && distance < reach + 12.
                        && delta.z.abs() < 72. * self.scale
                    {
                        out.strike(
                            victim,
                            match self.kind {
                                Kind::Pawn => 20.,
                                Kind::Knight => 10.,
                                _ => 15.,
                            },
                            // c_chess_red_*.tik: `impale` melee with knockback 2.
                            delta.normalize_or_zero() * crate::combat::melee_push(0., Some(2.)),
                            DamageKind::Other,
                        );
                        out.spatial_sounds.push((
                            match self.kind {
                                Kind::Pawn => "sound/character/chess_piece/pawn/attack_1.wav",
                                Kind::Knight => "sound/character/chess_piece/knight/attack_1.wav",
                                Kind::Bishop => "sound/character/chess_piece/bishop/attack_1.wav",
                                Kind::Rook => "sound/character/chess_piece/rook/attack_3.wav",
                            },
                            self.feet,
                        ));
                    }
                }
                if self.time >= duration {
                    self.set(Phase::Chase);
                }
            }
            Phase::Charge => {
                if visible && distance <= reach {
                    self.set(Phase::ChargeHit);
                } else if !visible
                    || self.time > 3.
                    || !self.walk(
                        world,
                        toward,
                        data.speed(self.kind.model(), self.clip()) * dt,
                        false,
                    )
                {
                    self.set(Phase::Chase);
                }
            }
            Phase::Block if self.time >= 0.6 => self.set(Phase::BlockEnd),
            Phase::Ready | Phase::Pain | Phase::BlockEnd if self.time >= duration => {
                self.set(Phase::Chase)
            }
            Phase::Idle | Phase::Chase if pursuing => {
                if self.phase == Phase::Chase && self.kind != Kind::Pawn && self.time >= duration {
                    // ANIM_DONE is true: APPROACH -> APPROACH_FAST on !RANGE, back on RANGE.
                    let range = match self.kind {
                        Kind::Rook => 500.,
                        _ => 400.,
                    };
                    if self.fast == (distance <= range) {
                        self.fast = !self.fast;
                        self.time = 0.;
                    }
                }
                if self.phase == Phase::Idle && self.kind == Kind::Knight {
                    self.set(Phase::Ready);
                } else if visible && facing && distance <= reach && delta.z.abs() < 72. * self.scale
                {
                    self.set(Phase::Melee);
                } else if visible
                    && facing
                    && self.kind == Kind::Bishop
                    && distance <= 500.
                    && self.time >= 0.35
                    && self.beam_cooldown == 0.
                {
                    self.beam_cooldown = 8.9;
                    self.set(Phase::Beam);
                } else if visible
                    && facing
                    && self.kind == Kind::Rook
                    && distance < 750.
                    && self.time >= 1.
                {
                    self.roll();
                    self.set(Phase::Charge);
                } else {
                    if self.phase == Phase::Idle {
                        self.set(Phase::Chase);
                    }
                    if toward.truncate().length() > 24. {
                        self.walk(
                            world,
                            toward,
                            data.speed(self.kind.model(), self.clip()) * dt,
                            true,
                        );
                    }
                    // Native keeps counting the state's clip time and the looped clip wraps it
                    // (no cap); the attack timers above only compare against small values.
                    if self.time > 3600. {
                        self.time = self.time.rem_euclid(duration.max(0.1));
                    }
                }
            }
            Phase::Chase if !pursuing => self.set(Phase::Idle),
            _ => {}
        }
    }
    /// The map's PathNode graph for owners whose `World` does not carry it.
    pub(crate) fn set_paths(&mut self, graph: Option<std::sync::Arc<crate::combat::pathnodes::PathGraph>>) {
        self.detour.set_graph(graph);
    }
    fn walk(&mut self, world: &World, delta: Vec3, step: f32, sidestep: bool) -> bool {
        let direction = delta.truncate().extend(0.).normalize_or_zero();
        if sidestep {
            let before = self.feet;
            let pi = std::f32::consts::PI;
            let wrap = |a: f32| (a + pi).rem_euclid(std::f32::consts::TAU) - pi;
            // Where Chase wants to go this tick: the detour/path aim (Seek / FollowPath target).
            let goal = self.feet + delta;
            self.detour.set_facing(self.yaw);
            let aimed = self.detour.walk_path(
                world,
                self.feet,
                goal,
                self.kind.half() * self.scale,
                step * self.scale,
                1. / 120.,
                self.kind.eye() * self.scale,
            );
            if self.detour.airborne() {
                // Native Jump behaviour: ballistic flight, not steered.
                self.feet = aimed;
                return true;
            }
            let want = (aimed - before).truncate();
            let desired = if want.length_squared() > 1e-6 {
                want.y.atan2(want.x)
            } else {
                self.heading.unwrap_or_else(|| direction.y.atan2(direction.x))
            };
            // Chase::Evaluate: seek force = angle from the current facing to the aim; the
            // ObstacleAvoidance sweep runs along the facing turned by that force, and
            // Actor::Accelerate limits the summed yaw force to the tik `turnspeed` (10 degrees
            // per 20 Hz think). Actor::CalcMove then walks along the *new* facing, so a chasing
            // piece cannot sidestep: it arcs toward its goal.
            let seek = wrap(desired - self.yaw);
            let steered = self.yaw + seek;
            let force = self.avoid_force(steered, step * self.scale * 120.);
            let limit = 10f32.to_radians() * (1. / 120.) / 0.05;
            let yaw = self.yaw + (seek + force).clamp(-limit, limit);
            self.yaw = yaw;
            self.heading = Some(yaw);
            let (next, _) = crate::combat::walk_body_eye_why(
                world,
                before,
                vec3(yaw.cos(), yaw.sin(), 0.) * step * self.scale,
                self.kind.half() * self.scale,
                self.kind.eye() * self.scale,
            );
            let moved = next.truncate().distance_squared(before.truncate()) > 0.0001;
            let depth = self.solid_depth(next);
            // Another actor in the way is a blocked move (native TryMove 0x10017020): refused
            // like a wall unless the step backs out of an existing overlap.
            if moved && (depth <= 0. || depth < self.solid_depth(before) - 0.01) {
                self.feet = next;
                return true;
            }
            self.feet = before;
            self.detour.refused();
            return false;
        }
        for angle in if sidestep {
            &[0., 0.65, -0.65, 1.1, -1.1][..]
        } else {
            &[0.][..]
        } {
            let (next, why) = crate::combat::walk_body_eye_why(
                world,
                self.feet,
                Quat::from_rotation_z(*angle) * direction * step * self.scale,
                self.kind.half() * self.scale,
                self.kind.eye() * self.scale,
            );
            if next.truncate().distance_squared(self.feet.truncate()) > 0.0001 {
                self.feet = next;
                return true;
            }
            // c_chess_rook.st CHARGE_*: only MOVE_BLOCKED (liquid) and MOVE_BLOCKED_FALL
            // (ledge/slope) end the charge; a wall refusal sets neither condition (TryMove
            // code 9, think 0x10022c83), so the charge keeps pushing until TOUCHED or DONE.
            if !sidestep && why == crate::combat::Refusal::Wall {
                return true;
            }
        }
        false
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (!self.suppressed || (!self.active && self.spawn_delay.is_none()))
                && self
                    .spawn_delay
                    .is_none_or(|t| !self.active && (0. ..=30.).contains(&t))
                && self.variant < 3
                && self.feet.is_finite()
                && self.feet.abs().max_element() < 100_000.
                && self.yaw.is_finite()
                && (0.01..=10.).contains(&self.scale)
                && (0. ..=self.kind.health()).contains(&self.health)
                && (self.health == 0.) == (self.phase == Phase::Dead)
                && (!self.frozen || self.health == 0.)
                && self.recoil.valid()
                && self.detour.valid()
                && self.last_seen.is_finite()
                && (0. ..=crate::combat::MAX_INACTIVE_TIME).contains(&self.memory)
                && (0. ..=2.).contains(&self.block_cooldown)
                && (0. ..=2000.).contains(&self.falling)
                && (0. ..=0.01).contains(&self.accumulator)
                && self.time.is_finite()
                && (0. ..=1e6).contains(&self.time)
                && self.beam.as_ref().is_none_or(|b| self.kind == Kind::Bishop
                    && b.from.is_finite()
                    && b.to.is_finite()
                    && b.from.distance(b.to) <= 501.
                    && (0. ..=0.125).contains(&b.age))
                && (!matches!(self.phase, Phase::Ready | Phase::Block | Phase::BlockEnd)
                    || self.kind == Kind::Knight)
                && (self.phase != Phase::Beam || self.kind == Kind::Bishop)
                && (!matches!(self.phase, Phase::Charge | Phase::ChargeHit)
                    || self.kind == Kind::Rook),
            "Invalid saved chess piece"
        );
        Ok(())
    }
}
