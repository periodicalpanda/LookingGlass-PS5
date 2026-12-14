//! The placed Grasshopper Tea is the Actor `models/w_grasshoppertea.tik`, driven by
//! `ai/grasshoppertea.st`. The state machine, the `jumpxy` event (Sentient::JumpXY), the
//! `behavior turn` yaw spin (Turn::Evaluate), the per-frame animation deltas that Actor
//! applies as `total_delta += frame_delta * scale` and the ordinary step physics all follow
//! the archived engine; clip frames come straight from the TAN files.
use crate::{assets::Assets, collision::World, inventory::{Pickup, PickupKind}, powerups::Kind};
use macroquad::prelude::*;
use std::collections::BTreeMap;

const MODEL: &str = "w_grasshoppertea";
const TICK: f32 = 0.05;
const GRAVITY: f32 = crate::movement::GRAVITY;
const HALF: Vec3 = Vec3::new(24., 24., 16.);
const STEP: f32 = 18.;
const SCALE: f32 = 0.7;
/// Clip slots: idle_1, idle_2, idle_3, jump_1 (long hop), jump1..jump4 (jump_2.tan).
pub const CLIPS: [&str; 8] = ["idle_1", "idle_2", "idle_3", "jump_1", "jump1", "jump2", "jump3", "jump4"];
const JUMPXY: [(f32, f32); 4] = [(20., 20.), (-20., 20.), (20., -20.), (-20., -20.)];

#[derive(Clone, Copy, PartialEq)]
enum State {
    Idle,
    ShortJump,
    LongJump,
    JumpReset,
    Idle2,
    Idle3,
}

pub struct Hop {
    spawn: Vec3,
    origin: Vec3,
    velocity: Vec3,
    yaw: f32,
    state: State,
    state_time: f32,
    clip: usize,
    clip_time: f32,
    clip_frames: usize,
    fired: bool,
    seed: u32,
    acc: f32,
    clock: f32,
    cue: bool,
}

/// What the renderer needs for one tea.
#[derive(Clone, Copy)]
pub struct Pose {
    pub yaw: f32,
    pub clip: usize,
    pub time: f32,
}

#[derive(Default)]
pub struct Hoppers {
    hops: BTreeMap<String, Hop>,
    /// Per clip: per-frame (x, y, z) animation delta, unscaled.
    deltas: Vec<Vec<Vec3>>,
}

impl Hoppers {
    pub fn load(assets: &mut Assets) -> anyhow::Result<Self> {
        let def = crate::skeletal::Definition::load(assets, &format!("models/{MODEL}.tik"))?;
        let mut deltas = Vec::new();
        for name in CLIPS {
            let file = def.animations.get(name).ok_or_else(|| anyhow::anyhow!("grasshopper clip {name}"))?;
            let data = assets.read(&format!("{}/{file}", def.path))?;
            let f = |o: usize| f32::from_le_bytes(data[o..o + 4].try_into().unwrap());
            let n = i32::from_le_bytes(data[72..76].try_into().unwrap()) as usize;
            let base = i32::from_le_bytes(data[100..104].try_into().unwrap()) as usize;
            deltas.push(
                (0..n)
                    .map(|i| {
                        let p = base + i * 68 + 48;
                        let v = vec3(f(p), f(p + 4), f(p + 8));
                        if v.is_finite() { v } else { Vec3::ZERO }
                    })
                    .collect(),
            );
        }
        Ok(Self { hops: BTreeMap::new(), deltas })
    }

    pub fn pose(&self, id: &str) -> Option<Pose> {
        self.hops.get(id).map(|h| Pose { yaw: h.yaw, clip: h.clip, time: h.clip_time })
    }

    pub fn update(&mut self, dt: f32, items: &mut [Pickup], world: &World, sounds: &mut Vec<Vec3>) {
        for item in items.iter_mut() {
            if !matches!(item.kind, PickupKind::Power(Kind::Tea)) {
                continue;
            }
            let hop = self.hops.entry(item.id.clone()).or_insert_with(|| Hop {
                spawn: item.origin,
                origin: item.origin,
                velocity: Vec3::ZERO,
                yaw: 0.,
                state: State::Idle,
                state_time: 0.,
                clip: 0,
                clip_time: 0.,
                clip_frames: 21,
                fired: false,
                seed: item.id.bytes().fold(0x9e37_79b9, |a, b| a.wrapping_mul(31).wrapping_add(b as u32)),
                acc: 0.,
                clock: 0.,
                cue: false,
            });
            // A reloaded visit hands back the map origin; restart there.
            if item.origin != hop.origin && item.origin != hop.spawn {
                hop.spawn = item.origin;
                hop.origin = item.origin;
                hop.velocity = Vec3::ZERO;
            }
            hop.acc += dt.min(0.25);
            while hop.acc >= TICK {
                hop.acc -= TICK;
                hop.tick(&self.deltas, world);
            }
            if std::mem::take(&mut hop.cue) {
                sounds.push(hop.origin + Vec3::Z * 16.);
            }
            item.origin = hop.origin;
        }
    }
}

impl Hop {
    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed >> 8) as f32 / (1u32 << 24) as f32
    }
    fn enter(&mut self, state: State, deltas: &[Vec<Vec3>]) {
        self.state = state;
        self.state_time = self.clock;
        let clip = match state {
            State::Idle | State::JumpReset => 0,
            State::Idle2 => 1,
            State::Idle3 => 2,
            State::LongJump => 3,
            State::ShortJump => 4 + (self.random() * 4.) as usize % 4,
        };
        // JUMP_RESET has no animation of its own: the previous one keeps running.
        if state != State::JumpReset {
            self.clip = clip;
            self.clip_time = 0.;
            self.clip_frames = deltas[clip].len();
            self.fired = false;
        }
    }
    fn anim_done(&self) -> bool {
        self.clip_time >= self.clip_frames as f32 * TICK
    }
    fn tick(&mut self, deltas: &[Vec<Vec3>], world: &World) {
        self.clock += TICK;
        // ProcessActorStateMachine: transitions are tested in file order.
        let next = match self.state {
            State::Idle => {
                if self.state_time + 2. < self.clock {
                    if self.random() < 0.35 {
                        Some(State::ShortJump)
                    } else if self.random() < 0.25 {
                        Some(State::LongJump)
                    } else if self.random() < 0.1 {
                        Some(State::Idle2)
                    } else if self.random() < 0.1 {
                        Some(State::Idle3)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            State::ShortJump | State::LongJump | State::Idle2 | State::Idle3 => {
                if self.anim_done() {
                    Some(if matches!(self.state, State::ShortJump | State::LongJump) {
                        State::JumpReset
                    } else {
                        State::Idle
                    })
                } else {
                    None
                }
            }
            State::JumpReset => Some(if self.random() < 0.5 { State::ShortJump } else { State::Idle }),
        };
        if let Some(next) = next {
            self.enter(next, deltas);
        }
        // behavior turn: Turn::Evaluate adds its speed to yaw every think.
        match self.state {
            State::ShortJump => self.yaw += 1.,
            State::LongJump => self.yaw += 2.,
            _ => {}
        }
        // Frame events: `2 jumpxy` and the client `2 sound` fire on frame 2.
        let frame = (self.clip_time / TICK + 0.001) as usize;
        if self.clip >= 3 && frame >= 2 && !self.fired {
            self.fired = true;
            self.cue = true;
            if self.clip >= 4 {
                let (forward, side) = JUMPXY[self.clip - 4];
                let yaw = self.yaw.to_radians();
                let fwd = vec3(yaw.cos(), yaw.sin(), 0.);
                let left = vec3(-yaw.sin(), yaw.cos(), 0.);
                let mut v = fwd * forward - left * side;
                let distance = v.length();
                v *= 60. / distance;
                v.z = GRAVITY * (distance / 60.) * 0.5;
                self.velocity = v;
            }
        }
        // Animation delta of the frame being shown: total_delta += frame_delta * scale.
        let frames = &deltas[self.clip];
        let index = (self.clip_time / TICK) as usize;
        let delta = if self.anim_done() { Vec3::ZERO } else { frames.get(index).copied().unwrap_or(Vec3::ZERO) * SCALE };
        self.clip_time += TICK;
        self.physics(delta, world);
    }
    fn physics(&mut self, delta: Vec3, world: &World) {
        let centre = Vec3::Z * HALF.z;
        if self.velocity != Vec3::ZERO {
            // G_RunStep-style flight: gravity, then a clipped move that lands on floors.
            self.velocity.z -= GRAVITY * TICK;
            let start = self.origin + centre;
            let t = world.move_sweep(start, start + self.velocity * TICK, HALF);
            self.origin = start + (self.velocity * TICK) * t.fraction - centre;
            if t.fraction < 1. {
                if t.normal.z > 0.7 {
                    self.velocity = Vec3::ZERO;
                } else {
                    let into = self.velocity.dot(t.normal);
                    self.velocity -= t.normal * into;
                }
            }
            return;
        }
        // Actor::TryMove: step up, move, step back down; fall when unsupported.
        let rotated = {
            let yaw = self.yaw.to_radians();
            vec3(
                delta.x * yaw.cos() - delta.y * yaw.sin(),
                delta.x * yaw.sin() + delta.y * yaw.cos(),
                delta.z,
            )
        };
        if rotated != Vec3::ZERO {
            let up = self.origin + centre + Vec3::Z * STEP;
            let t = world.move_sweep(up, up + rotated, HALF);
            if !t.start_solid && t.fraction > 0.0001 {
                let end = up + rotated * t.fraction;
                let d = world.move_sweep(end, end - Vec3::Z * STEP * 2., HALF);
                self.origin = end - Vec3::Z * STEP * 2. * d.fraction - centre;
                if d.fraction >= 1. {
                    self.velocity = Vec3::new(0., 0., -1.);
                }
            }
        }
        let below = self.origin + centre;
        if world.move_sweep(below, below - Vec3::Z * 2., HALF).fraction >= 1. && self.velocity == Vec3::ZERO {
            self.velocity = Vec3::new(0., 0., -1.);
        }
    }
}
