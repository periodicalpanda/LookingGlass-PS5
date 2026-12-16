//! Fortress of Doors playable visits. Original archives remain read-only data.
pub mod check;
pub mod coop_check;
pub mod cinema;
pub(crate) mod spline;
use crate::{
    bsp::Bsp,
    collision::{Collider, World, PLAYER_CENTER, PLAYER_HALF},
    event::{Condition, Facts},
    interaction::{vector, Events},
    movement::Player,
};
use anyhow::{Context, Result};
use macroquad::prelude::*;
use std::collections::BTreeMap;

pub fn supported(e: &BTreeMap<String, String>) -> bool {
    matches!(
        e.get("classname").map(String::as_str),
        Some("script_object" | "func_fulcrum")
    ) && e.get("model").is_some_and(|s| s.starts_with('*'))
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct State {
    #[serde(default)]
    pub cinema: cinema::State,
    pub returning: bool,
    age: f32,
    pub splitting: bool,
    pub split: f32,
    pub shutters: bool,
    /// `split_middle` and `split_fulc` (`Fulcrum`) tip under whoever stands on them.
    #[serde(default)]
    tip: [Tip; 2],
    #[serde(default)]
    tip_clock: f32,
}
/// Angles and angular velocity, in degrees, of a native `func_fulcrum` about its start pose.
#[derive(Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Tip {
    pitch: f32,
    roll: f32,
    pitch_rate: f32,
    roll_rate: f32,
}
impl Tip {
    fn live(&self) -> bool {
        *self != Tip::default()
    }
}
/// `specialfx.cpp` `Fulcrum`: (speed, limit). Spawn keys apply in entity order, so
/// `speed` also resets `resetspeed` to `speed * 0.002` for both of this map's fulcrums.
const FULCRUMS: [(&str, f32, f32); 2] = [("split_middle", 4., 8.), ("split_fulc", 8., 14.)];
const FULCRUM_DAMPENING: f32 = 0.95;
const FRAMETIME: f32 = 0.05;
fn fulcrum(name: &str) -> Option<usize> {
    FULCRUMS.iter().position(|f| f.0 == name)
}
struct Object {
    name: String,
    model: usize,
    base: Vec3,
    /// Model maxs relative to the origin (`Fulcrum::Touched` divides by these).
    half: Vec3,
    solid: bool,
    /// Brushes and curved patches, cached once; placing it per pose is cheap until queried.
    shape: crate::collision::model_shape::Template,
    collider: Collider,
}
pub struct Fortress {
    pub cinema: cinema::Data,
    pub state: State,
    objects: Vec<Object>,
}
fn rotation(pitch: f32, yaw: f32, roll: f32) -> Quat {
    Quat::from_rotation_z(yaw.to_radians())
        * Quat::from_rotation_y(pitch.to_radians())
        * Quat::from_rotation_x(roll.to_radians())
}
/// `$last_door.rotateY( 45 )`: a constant 45 degrees per second of yaw (`f1_changelevel` is bound to it).
fn last_door(s: &State) -> Quat {
    rotation(0., (45. * s.age).rem_euclid(360.), 0.)
}
fn school(s: &State) -> Quat {
    rotation(
        3.,
        0.,
        6. + 3. * (s.age * std::f32::consts::TAU / 12.).sin(),
    )
}
fn pose(name: &str, base: Vec3, s: &State) -> (Vec3, Quat) {
    let mut p = base;
    let mut r = Quat::IDENTITY;
    match name {
        "split_byebye" => p.y += 400. * s.split,
        "split_middle" => {
            p.y += 220. * s.split;
            let t = s.tip[0];
            r = rotation(t.pitch, 0., t.roll);
        }
        "split_fulc" => {
            p.y += 216. * s.split;
            let t = s.tip[1];
            r = rotation(-s.split + t.pitch, -6. * s.split, -3. * s.split + t.roll);
        }
        "last_door" | "f1_changelevel" => r = last_door(s),
        "drawbridge" => {
            p.x -= 112.;
            r = rotation(90., 0., 0.);
        }
        "schoolhouse" => r = school(s),
        "schoolbell" | "window_portal" | "shutter1" | "shutter2" | "s1_changelevel" => {
            let pivot = vec3(-4060., 3088., -184.);
            r = school(s);
            p = pivot + r * (base - pivot);
            let local = match name {
                "schoolbell" => rotation(18. * (s.age * std::f32::consts::TAU / 6.).sin(), 0., 0.),
                "shutter1" if s.shutters => rotation(0., -75., 0.),
                "shutter2" if s.shutters => rotation(0., 75., 0.),
                _ => Quat::IDENTITY,
            };
            r *= local;
        }
        "hand1" | "hand3" => r = rotation(0., 0., s.age * 72.),
        "hand2" => r = rotation(0., 0., -s.age * 54.),
        "hand4" => r = rotation(0., 0., s.age * 54.),
        "pendulum1" | "pendulum2" => {
            let t = (s.age - if name == "pendulum2" { 4. } else { 0. }).rem_euclid(8.);
            let amount = if t < 2. {
                t / 2.
            } else if t < 4. {
                (4. - t) / 2.
            } else {
                0.
            };
            r = rotation(
                0.,
                0.,
                amount * if name == "pendulum1" { -40. } else { 40. },
            );
        }
        _ => (),
    }
    (p, r)
}
impl Fortress {
    pub fn objective(&self) -> String {
        if self.state.returning {
            "Follow the upper wall to the Skool. Run and jump from the raised edge through its open window.".into()
        } else {
            "The Skool window opens on your return. Follow the lower platforms to the portal, then cross the splitting room to Beyond the Wall.".into()
        }
    }
    pub fn load(assets: &mut crate::assets::Assets, map: &Bsp, returning: bool) -> Result<Self> {
        let state = State {
            cinema: cinema::State::fresh(returning),
            returning,
            age: 0.,
            splitting: false,
            split: 0.,
            shutters: false,
            tip: Default::default(),
            tip_clock: 0.,
        };
        let mut objects = Vec::new();
        for e in map.entities.iter().filter(|e| supported(e)) {
            let name = e.get("targetname").cloned().unwrap_or_default();
            let model: usize = e["model"].trim_start_matches('*').parse()?;
            let base = vector(&e["origin"]).context("Invalid fortress origin")?;
            let (p, r) = pose(&name, base, &state);
            let half = map.models.get(model).map_or(Vec3::ZERO, |m| m.max);
            let shape = crate::collision::model_shape::Template::model(map, model)?;
            objects.push(Object {
                half,
                solid: matches!(
                    name.as_str(),
                    "skool_clip_hide"
                        | "split_byebye"
                        | "split_herehere"
                        | "split_fulc"
                        | "split_middle"
                        | "t176"
                ),
                name,
                model,
                base,
                collider: shape.at(p, r),
                shape,
            });
        }
        Ok(Self {
            cinema: cinema::Data::load(assets, map)?,
            state,
            objects,
        })
    }
    fn visible(&self, name: &str) -> bool {
        match name {
            "skool_clip_hide" => !self.state.returning,
            "window_portal" | "portal_back1" => self.state.returning,
            "second_portal1" => !self.state.returning,
            "skymojo" => false,
            _ => !name.starts_with("stal") || self.state.cinema.beat == Some(cinema::Beat::Arrival),
        }
    }
    pub fn facts(&self) -> Facts {
        let mut f = Facts::default();
        f.flag("fortress.returning", self.state.returning);
        f
    }
    pub fn gate(name: &str, thread: &str) -> Condition {
        match (name, thread) {
            ("s1_changelevel" | "skool_cat_trigger" | "boojum_trigger", _) => {
                Condition::flag("fortress.returning")
            }
            ("second_teleport" | "f1_changelevel", _)
            | (_, "push_cat_trigger" | "Fortress1_Start_Split") => {
                Condition::flag("fortress.returning").not()
            }
            _ => Condition::Always,
        }
    }
    pub fn event(&mut self, thread: &str) -> Option<Events> {
        match thread {
            "Fortress1_Start_Split" => {
                self.state.splitting = true;
                Some(Events {
                    sound: Some("sound/ambience/special/roomsplit.wav".into()),
                    ..Default::default()
                })
            }
            "Fortress1_Boojum_Attack" => {
                self.state.shutters = true;
                if self.state.returning
                    && !self.state.cinema.boojum_done
                    && !self.state.cinema.active()
                {
                    self.state.cinema.beat = Some(cinema::Beat::Boojum);
                    self.state.cinema.time = 0.;
                }
                Some(Events::default())
            }
            _ => None,
        }
    }
    pub fn transforms(&self) -> impl Iterator<Item = (usize, Vec3, Quat)> + '_ {
        self.objects
            .iter()
            .filter(|o| self.visible(&o.name))
            .map(|o| {
                let (p, r) = self
                    .cinema
                    .brush(&o.name, o.base, &self.state.cinema)
                    .unwrap_or_else(|| pose(&o.name, o.base, &self.state));
                (o.model, p, r)
            })
    }
    pub fn colliders(&self) -> impl Iterator<Item = Collider> + '_ {
        self.objects
            .iter()
            .filter(|o| o.solid && self.visible(&o.name))
            .map(|o| o.collider.clone())
    }
    /// The return portal is passable scenery, but the follow camera must stay
    /// in front of its visible volume instead of filling the view with orange.
    pub fn camera_colliders(&self) -> impl Iterator<Item = Collider> + '_ {
        self.objects.iter()
            .filter(|o| o.name == "portal_back1" && self.visible(&o.name))
            .map(|o| o.collider.clone())
    }
    pub fn trigger_pose(&self, name: &str, base: Vec3) -> Option<(Vec3, Quat)> {
        match name {
            "s1_changelevel" => Some(pose(name, base, &self.state)),
            "f1_changelevel" => {
                let pivot = vec3(-360., -2680., 128.);
                let r = last_door(&self.state);
                Some((pivot + r * (base - pivot), r))
            }
            _ => None,
        }
    }
    pub fn snapshot(&self) -> State {
        self.state.clone()
    }
    pub fn restore(&mut self, s: &State, map: &Bsp) -> Result<()> {
        s.cinema.validate(s.returning)?;
        anyhow::ensure!(
            s.returning == self.state.returning
                && s.age.is_finite()
                && s.age >= 0.
                && (0. ..=1.).contains(&s.split)
                && (s.splitting || s.split == 0.)
                && s.tip_clock.is_finite()
                && s.tip.iter().all(|t| {
                    [t.pitch, t.roll, t.pitch_rate, t.roll_rate].iter().all(|v| v.is_finite())
                }),
            "Invalid fortress save"
        );
        self.state = s.clone();
        if self.state.cinema.version == 0 {
            self.migrate_cinema();
        }
        self.rebuild(map)
    }
    pub fn migrate_cinema(&mut self) {
        self.state.cinema = cinema::State {
            version: 1,
            arrival_done: true,
            boojum_done: self.state.shutters,
            ..Default::default()
        };
    }
    pub fn skip(&mut self, player: &mut Player, story: &mut crate::story::Story) -> bool {
        self.cinema.skip(&mut self.state.cinema, player, story)
    }
    fn rebuild(&mut self, _map: &Bsp) -> Result<()> {
        for o in &mut self.objects {
            if o.solid {
                let (p, r) = pose(&o.name, o.base, &self.state);
                o.collider = o.shape.at(p, r);
            }
        }
        Ok(())
    }
    pub fn advance(
        &mut self,
        dt: f32,
        map: &Bsp,
        world: &mut World,
        player: &mut Player,
        fixed: &[Collider],
    ) -> Result<()> {
        if dt <= 0. {
            return Ok(());
        }
        self.state.age += dt.min(0.1);
        self.cinema.advance(&mut self.state.cinema, dt, player);
        self.advance_machinery(dt, map, world, &mut [player], fixed)
    }
    /// Freely controlled co-op bodies share one moving-room clock. Original
    /// cutscenes continue through `advance` with only their authored Alice.
    pub fn advance_players(
        &mut self, dt: f32, map: &Bsp, world: &mut World,
        players: &mut [&mut Player], fixed: &[Collider],
    ) -> Result<()> {
        if !dt.is_finite() || dt <= 0. { return Ok(()); }
        self.state.age += dt.min(0.1);
        self.advance_machinery(dt, map, world, players, fixed)
    }
    fn advance_machinery(
        &mut self, dt: f32, map: &Bsp, world: &mut World,
        players: &mut [&mut Player], fixed: &[Collider],
    ) -> Result<()> {
        let splitting = self.state.splitting && self.state.split < 1.;
        let riding: Vec<Option<usize>> = players.iter().map(|player| self.objects
            .iter()
            .position(|o| {
                if !o.solid || !self.visible(&o.name) {
                    return false;
                }
                let hit = o.collider.trace(
                    player.feet + PLAYER_CENTER,
                    player.feet + PLAYER_CENTER - Vec3::Z * 3.,
                    PLAYER_HALF,
                );
                player.velocity.z <= 1.
                    && !hit.start_solid
                    && hit.fraction < 1.
                    && hit.normal.z > 0.65
            })).collect();
        let tipped = riding.iter().flatten().any(|&i| fulcrum(&self.objects[i].name).is_some());
        if splitting || tipped || self.state.tip.iter().any(Tip::live) {
            let old = self.state.clone();
            if splitting {
                self.state.split = (old.split + dt.min(0.1) / 10.).min(1.);
            }
            self.tip(dt.min(0.1), &riding, players);
            self.rebuild(map)?;
            world.set_dynamic(fixed.iter().cloned().chain(self.colliders()).collect());
            // Native G_Push: a rider is carried about a point one body radius above its
            // feet, G_FixEntityPosition re-seats it from 8 units above, and a rider that
            // still cannot fit simply stays where it was; only a rider that is blocked in
            // both places makes the whole push fail.
            let radius = Vec3::Z * PLAYER_HALF.x.min(PLAYER_HALF.z);
            let mut moved: Vec<Option<(Vec3, Vec3)>> = Vec::with_capacity(players.len());
            let mut blocked = false;
            for (player, riding) in players.iter().zip(&riding) {
                let Some(&i) = riding.as_ref() else {
                    moved.push(None);
                    continue;
                };
                let o = &self.objects[i];
                let (p0, r0) = pose(&o.name, o.base, &old);
                let (p1, r1) = pose(&o.name, o.base, &self.state);
                let mut feet = p1 + r1 * r0.inverse() * (player.feet + radius - p0) - radius;
                if !world.body_clear(feet) {
                    let up = feet + Vec3::Z * 8.;
                    let t = world.body_trace(up, feet);
                    feet = if t.start_solid { player.feet } else { up.lerp(feet, t.fraction) };
                }
                if !world.body_clear(feet) {
                    if world.body_clear(player.feet) {
                        moved.push(None);
                        continue;
                    }
                    blocked = true;
                    break;
                }
                // Re-seat on the tilted plank (within 2 units) so the 0.25 unit ground probe keeps
                // finding it; a carried body left hovering above the surface drops into the air
                // pose and loses its ground friction.
                let seat = o.collider.rider_feet(feet).filter(|(f, _)| world.body_clear(*f));
                let normal = seat.map_or(player.ground_normal, |(_, n)| n);
                if let Some((f, _)) = seat {
                    feet = f;
                }
                moved.push(Some((feet, normal)));
            }
            if !blocked {
                for (player, step) in players.iter_mut().zip(moved) {
                    if let Some((feet, normal)) = step {
                        player.feet = feet;
                        player.ground_normal = normal;
                        player.grounded = true;
                    }
                }
            } else {
                self.state = old;
                self.rebuild(map)?;
            }
        }
        world.set_dynamic(fixed.iter().cloned().chain(self.colliders()).collect());
        Ok(())
    }
    /// `Fulcrum::Touched` and `Fulcrum::Adjust` at the 20 Hz server frame: a rider
    /// sets the angular velocity from its offset on the platform, otherwise the
    /// platform springs back with damping and snaps to rest below 0.01 deg/s.
    fn tip(&mut self, dt: f32, riding: &[Option<usize>], players: &[&mut Player]) {
        self.state.tip_clock += dt;
        while self.state.tip_clock >= FRAMETIME {
            self.state.tip_clock -= FRAMETIME;
            for (n, &(name, speed, limit)) in FULCRUMS.iter().enumerate() {
                let Some(i) = self.objects.iter().position(|o| o.name == name) else { continue };
                let rider = riding.iter().zip(players).filter(|(r, _)| **r == Some(i)).last();
                let mut t = self.state.tip[n];
                if let Some((_, player)) = rider {
                    let o = &self.objects[i];
                    let (p, r) = pose(&o.name, o.base, &self.state);
                    let delta = r.inverse() * (player.feet - p);
                    t.pitch_rate = speed * delta.x / o.half.x;
                    t.roll_rate = -speed * delta.y / o.half.y;
                    if t.pitch.abs() >= limit && t.pitch * t.pitch_rate < 0. {
                        t.pitch_rate = 0.;
                    }
                    if t.roll.abs() >= limit && t.roll * t.roll_rate < 0. {
                        t.roll_rate = 0.;
                    }
                } else if t.live() {
                    let reset = speed * 0.002;
                    t.pitch_rate = (t.pitch_rate - reset * t.pitch) * FULCRUM_DAMPENING;
                    t.roll_rate = (t.roll_rate - reset * t.roll) * FULCRUM_DAMPENING;
                    if t.pitch_rate.abs() <= 0.01 && t.roll_rate.abs() <= 0.01 {
                        t = Tip::default();
                    }
                }
                t.pitch += t.pitch_rate * FRAMETIME;
                t.roll += t.roll_rate * FRAMETIME;
                self.state.tip[n] = t;
            }
        }
    }
}
