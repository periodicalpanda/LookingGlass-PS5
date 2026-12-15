//! The native PathNode graph (`maps/*.pth`) and the route search of GetCloseToEnemy's Chase.
//!
//! Reversed from fgamex86 (see docs/handoff/NATIVE_REFERENCE.md, "Enemy pathing"):
//! - Archive loader 0x100a21b0. Per node: three ints (entity number, node index, flags), origin
//!   and angles (6 floats), an int, a string, the node name, three more strings, then up to 16
//!   authored links, each `i16 target, i16 cost, 16 size-class bytes, i32 door entity`.
//! - Route build 0x100ed630: start = NearestNode(actor), goal = NearestNode(enemy); same node or
//!   either missing means no route. Search 0x100ed540: A* with g = sum of link costs and
//!   h = largest absolute axis distance (0x1002a8d0) to the goal node; a node reopens when a
//!   cheaper g is found (0x100ed400).
//! - NearestNode 0x100a0400: nodes in index order; the nearest by squared distance that the
//!   actor box can reach (0x1009e350); a node closer than 4 units wins at once.
//! - Reach test 0x1009e350 / 0x1009dfe0 (mask 0x20001 = solid | monster clip): a clear box sweep
//!   passes; otherwise both ends are raised 31, that sweep must be clear, and the midpoint needs
//!   floor within 62 below.
//! - FollowPath think 0x100ebf50 takes the next node once the actor is within one tick of travel
//!   of it. Chase (0x100ed7b0) counts blocked moves (> 1 asks for a path) and recovers after 2 s.
//! Link size-class bytes: ValidLink 0x1002a980 (see `Link::fits`). The door entity (link +0x14,
//! Door::CanBeOpenedBy 0x10062740) is parsed but not modelled: enemies are not stopped by doors.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Link {
    pub to: usize,
    pub cost: i32,
    /// The 16 authored size-class bytes (0x80 = clear for any height up to 128, 0 = too narrow).
    pub clear: [u8; 16],
}
impl Link {
    /// PathSearch::ValidLink 0x1002a980: for an actor `width` (int of max(maxs.x, maxs.y)) under
    /// 128 the link's byte at offset 3 + width / 8 must be at least the actor `height` (int of
    /// maxs.z). The array starts at offset 4, so width / 8 == 0 reads the cost's high byte.
    pub fn fits(&self, width: i32, height: i32) -> bool {
        if !(0..128).contains(&width) {
            return true;
        }
        let class = (width / 8) as usize;
        let byte = if class == 0 { ((self.cost >> 8) & 0xff) as u8 } else { self.clear[class - 1] };
        i32::from(byte) >= height
    }
}
#[derive(Debug, Default)]
pub(crate) struct PathGraph {
    pub pos: Vec<Vec3>,
    pub links: Vec<Vec<Link>>,
    /// Node flags; 0x10 marks a jump node (spawnflags 16 on info_pathnode).
    pub flags: Vec<i32>,
    /// Per node: authored target string and node name (the jump destination's name).
    pub target: Vec<String>,
    pub name: Vec<String>,
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}
impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }
    fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn float(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn short(&mut self) -> Option<i16> {
        Some(i16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn string(&mut self) -> Option<String> {
        let n = usize::try_from(self.int()?).ok().filter(|&n| n < 256)?;
        Some(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

impl PathGraph {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        const MARK: &[u8] = b"\x08\x00\x00\x00PathNode";
        let starts: Vec<usize> = (0..bytes.len().saturating_sub(MARK.len()))
            .filter(|&i| &bytes[i..i + MARK.len()] == MARK)
            .collect();
        let n = starts.len();
        if n < 2 {
            return None;
        }
        let mut graph = Self::default();
        for (k, &s) in starts.iter().enumerate() {
            let mut r = Reader { b: bytes, at: s + MARK.len() };
            r.int()?;
            if r.int()? != k as i32 {
                return None;
            }
            let flags = r.int()?;
            let pos = vec3(r.float()?, r.float()?, r.float()?);
            r.take(12)?;
            r.int()?;
            let target = r.string()?;
            let name = r.string()?;
            for _ in 0..3 {
                r.string()?;
            }
            let count = usize::try_from(r.int()?).ok().filter(|&c| c <= 16)?;
            let mut links = Vec::with_capacity(count);
            for _ in 0..count {
                let to = usize::try_from(r.short()?).ok().filter(|&t| t < n)?;
                let cost = i32::from(r.short()?);
                let clear: [u8; 16] = r.take(16)?.try_into().ok()?;
                r.int()?;
                links.push(Link { to, cost, clear });
            }
            if !pos.is_finite() || starts.get(k + 1).is_some_and(|&next| r.at > next) {
                return None;
            }
            graph.pos.push(pos);
            graph.links.push(links);
            graph.flags.push(flags);
            graph.target.push(target);
            graph.name.push(name);
        }
        Some(graph)
    }
    /// 0x1009e350 as called by NearestNode: can a body standing at `feet` get to `node`?
    fn reach(&self, world: &World, feet: Vec3, node: Vec3, half: Vec3) -> bool {
        let centre = |p: Vec3, lift: f32| p + Vec3::Z * (half.z + 0.1 + lift);
        let direct = world.move_sweep(centre(feet, 0.), centre(node, 0.), half);
        if !direct.start_solid && direct.fraction >= 1. {
            return true;
        }
        let (a, b) = (centre(feet, 31.), centre(node, 31.));
        let lifted = world.move_sweep(a, b, half);
        if lifted.start_solid || lifted.fraction < 1. {
            return false;
        }
        let mid = a.lerp(b, 0.5);
        let ground = world.move_sweep(mid, mid - Vec3::Z * 62., half);
        !ground.start_solid && ground.fraction < 1.
    }
    /// 0x100a0400.
    pub fn nearest(&self, world: &World, feet: Vec3, half: Vec3) -> Option<usize> {
        let mut best = None;
        let mut best_d = 1e9;
        for (i, &p) in self.pos.iter().enumerate() {
            let d = p.distance_squared(feet);
            if d < best_d && self.reach(world, feet, p, half) {
                best = Some(i);
                best_d = d;
                if d < 16. {
                    break;
                }
            }
        }
        best
    }
    fn heuristic(&self, from: usize, goal: usize) -> i32 {
        let d = self.pos[goal] - self.pos[from];
        (d.x as i32).abs().max((d.y as i32).abs()).max((d.z as i32).abs())
    }
    /// 0x100ed540: the node route from `start` to `goal`, start excluded. Empty when none.
    pub fn route(&self, start: usize, goal: usize, width: i32, height: i32) -> Vec<usize> {
        if start == goal || start >= self.pos.len() || goal >= self.pos.len() {
            return Vec::new();
        }
        // 0 = unseen, 1 = open, 2 = closed (the native node state at +0x1b4).
        let mut state = vec![0u8; self.pos.len()];
        let mut g = vec![0i32; self.pos.len()];
        let mut f = vec![0i32; self.pos.len()];
        let mut parent = vec![usize::MAX; self.pos.len()];
        state[start] = 1;
        f[start] = self.heuristic(start, goal);
        loop {
            let Some(cur) = (0..state.len())
                .filter(|&i| state[i] == 1)
                .min_by_key(|&i| (f[i], i))
            else {
                return Vec::new();
            };
            if cur == goal {
                let mut path = vec![goal];
                let mut at = goal;
                while parent[at] != start && parent[at] != usize::MAX {
                    at = parent[at];
                    path.push(at);
                }
                path.reverse();
                return path;
            }
            state[cur] = 2;
            for link in self.links[cur].iter().filter(|l| l.fits(width, height)) {
                let ng = g[cur] + link.cost;
                match state[link.to] {
                    0 => {
                        parent[link.to] = cur;
                        g[link.to] = ng;
                        f[link.to] = ng + self.heuristic(link.to, goal);
                        state[link.to] = 1;
                    }
                    _ if ng < g[link.to] => {
                        parent[link.to] = cur;
                        g[link.to] = ng;
                        f[link.to] = ng + self.heuristic(link.to, goal);
                        state[link.to] = 1;
                    }
                    _ => {}
                }
            }
        }
    }
}

/// GetCloseToEnemy's Chase: head straight for the enemy; two blocked moves in a row ask for a
/// node route, which is followed node by node and then handed back to the direct chase.
#[derive(Clone, Default, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Chase {
    following: bool,
    blocked: u8,
    #[serde(default)]
    /// `blocked` as it stood before the latest `moved`, so an owner that undoes the step can recount it.
    blocked_before: u8,
    path: Vec<u16>,
    /// Native stuck timeout (+0x228): a route is recomputed after 2 s.
    replan: f32,
    /// Seconds since the route search last ran; the native think runs at 20 Hz, the body steps faster.
    #[serde(skip)]
    think: f32,
    /// State 2 (stuck recovery): seconds left walking `heading`, and the last two headings used.
    #[serde(default)]
    recover: f32,
    #[serde(default)]
    heading: [f32; 2],
    /// Previous two headings as degrees + 1 (0 = none).
    #[serde(default)]
    prev: [i16; 2],
    #[serde(skip)]
    facing: Option<f32>,
    /// Set when a jump node was reached: the launch velocity for the actor.
    #[serde(skip)]
    jump: Option<Vec3>,
    /// Native condition NO_PATH (actor +0x4b0 bit 0x400, set by Chase 0x100ed7b0 when the route
    /// build fails): true while the last route request found nothing.
    #[serde(default)]
    no_path: bool,
    /// Native +0x1d0: seconds until the straight walk to the enemy is tested again (interval
    /// +0x214 = 2.0, ctor 0x100ecdb0).
    #[serde(default)]
    check: f32,
    /// Last move (TryMove code +0x344) was refused; it persists while the actor stands still.
    #[serde(default)]
    last_blocked: bool,
    /// Native Chase 0x100ed7b0: a second blocked move while already on the path (state 1) drops
    /// into the random-heading wander (state 2); `aim` starts it (it needs the world).
    #[serde(default)]
    wander_next: bool,
}
/// Jump::Begin (0x100ec8b0) -> Actor jump solver 0x1000bd80: horizontal speed (Jump +0x40, default
/// 200; JumpAttack passes its first argument), flight time = distance / speed,
/// vz = (dz + 16) / t + t * g / 2, at least 200. `to` is the destination origin (feet).
pub(crate) fn jump_velocity(from: Vec3, to: Vec3) -> Vec3 {
    jump_velocity_at(from, to, 200.)
}
pub(crate) fn jump_velocity_at(from: Vec3, to: Vec3, speed: f32) -> Vec3 {
    const GRAVITY: f32 = 800.;
    let flat = (to - from).truncate();
    let t = (flat.length() / speed).max(1e-3);
    let vz = ((to.z - from.z + 16.) / t + t * GRAVITY * 0.5).max(200.);
    (flat.normalize_or_zero() * speed).extend(vz)
}
impl Chase {
    pub fn valid(&self) -> bool {
        self.path.len() <= 2048 && self.replan.is_finite() && (0. ..=2.).contains(&self.replan)
    }
    pub fn no_path(&self) -> bool {
        self.no_path
    }
    /// A launch velocity if the last `aim` reached a jump node.
    pub fn take_jump(&mut self) -> Option<Vec3> {
        self.jump.take()
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// The owner undid the step `moved(true)` reported: a success must not have reset the counter.
    pub fn move_undone(&mut self) {
        self.blocked = self.blocked_before;
        self.moved(false);
    }
    /// A move toward the last aim point succeeded or failed.
    pub fn moved(&mut self, ok: bool) {
        self.blocked_before = self.blocked;
        self.last_blocked = !ok;
        if self.recover > 0. {
            // Chase state 2 ends after 2 s or more than three blocked moves.
            if ok {
                self.blocked = 0;
            } else {
                self.blocked += 1;
                if self.blocked > 3 {
                    self.recover = 0.;
                    self.blocked = 0;
                }
            }
            return;
        }
        if ok {
            self.blocked = 0;
        } else {
            self.blocked = self.blocked.saturating_add(1);
            if self.blocked > 1 {
                self.blocked = 0;
                if self.following {
                    self.wander_next = true;
                } else {
                    self.following = true;
                    self.path.clear();
                    self.replan = 0.;
                }
            }
        }
    }
    /// The point to head for this tick. `step` is the distance one tick moves the body.
    #[allow(clippy::too_many_arguments)]
    pub fn aim(
        &mut self,
        graph: &PathGraph,
        world: &World,
        feet: Vec3,
        goal: Vec3,
        half: Vec3,
        step: f32,
        dt: f32,
    ) -> Vec3 {
        if std::mem::take(&mut self.wander_next) && self.recover == 0. {
            self.following = false;
            self.path.clear();
            if let Some(p) = self.start_recovery(world, feet, goal, half) {
                return p;
            }
        }
        if self.recover > 0. {
            self.recover = (self.recover - dt).max(0.);
            if self.recover > 0. {
                return feet + Vec3::new(self.heading[0], self.heading[1], 0.) * 200.;
            }
            self.following = false;
            return goal;
        }
        self.check = (self.check - dt).max(0.);
        if !self.following {
            // State 0 (0x100ed7b0): every 2 s test the stepped ground walk to the enemy
            // (FUN_1000ae40); when it fails go straight to the path state.
            if self.check == 0. {
                if crate::combat::can_jump_to(world, feet, half, goal) {
                    self.check = 2.;
                } else {
                    self.following = true;
                    self.path.clear();
                    self.replan = 0.;
                }
            }
            if !self.following {
                return goal;
            }
        }
        self.replan = (self.replan - dt).max(0.);
        self.think += dt;
        if self.path.is_empty() && self.replan == 0. && self.think >= 0.05 {
            self.think = 0.;
            self.replan = 2.;
            // State 1 recompute: a walkable straight line sends the chase back to state 0.
            if self.check == 0. && crate::combat::can_jump_to(world, feet, half, goal) {
                self.following = false;
                self.check = 2.;
                return goal;
            }
            // The route starts at the node the actor was found to reach, so walk to it first.
            // 0x100ed7b0 Chase: the goal node is the node nearest to the point where a trace
            // from the enemy's origin straight down 1000 units meets the world (FUN_10002b10), not
            // to the enemy itself, so an enemy hanging over a pit routes to the pit floor.
            let floor = {
                let t = world.move_sweep(goal, goal - Vec3::Z * 1000., Vec3::ZERO);
                goal - Vec3::Z * 1000. * t.fraction
            };
            let route = graph
                .nearest(world, feet, half)
                .zip(graph.nearest(world, floor, half))
                .map(|(a, b)| {
                    // PathSearch::SetSizes (0x100ed707): width = int(max(maxs.x, maxs.y)), height = int(maxs.z).
                    let rest = graph.route(a, b, half.x.max(half.y) as i32, (half.z * 2.) as i32);
                    if rest.is_empty() { rest } else { std::iter::once(a).chain(rest).collect() }
                })
                .unwrap_or_default();
            if route.is_empty() {
                self.no_path = true;
                // "No path found": Think returns 0 without steering. The actor stands, and only
                // when its last move was refused does the blocked counter push it into state 2
                // (a random clear heading).
                if self.last_blocked {
                    self.following = false;
                    return self.start_recovery(world, feet, goal, half).unwrap_or(feet);
                }
                return feet;
            }
            self.no_path = false;
            self.path = route.into_iter().map(|n| n as u16).collect();
        }
        while let Some(&n) = self.path.first() {
            let p = graph.pos.get(n as usize).copied().unwrap_or(feet);
            if p.truncate().distance(feet.truncate()) <= step.max(8.) && (p.z - feet.z).abs() < 64. {
                self.path.remove(0);
                // FollowPath 0x100ebf50: a flagged (0x10) node whose target is the next node
                // starts the Jump behaviour instead of a walk.
                let i = n as usize;
                if graph.flags.get(i).is_some_and(|f| f & 0x10 != 0) {
                    if let Some(&m) = self.path.first() {
                        let m = m as usize;
                        if !graph.target[i].is_empty() && graph.name.get(m) == Some(&graph.target[i]) {
                            self.jump = Some(jump_velocity(feet, graph.pos[m]));
                            return feet;
                        }
                    }
                }
            } else {
                return p;
            }
        }
        // Route finished: stay in state 1; the next tick re-tests the straight walk (and
        // routes again when it still fails).
        self.replan = 0.;
        feet
    }
    /// Owner's current yaw (radians), the base of ChooseRandomDirection (actor +0xa0).
    pub fn set_facing(&mut self, yaw: Option<f32>) {
        self.facing = yaw;
    }
    /// Chase::ChooseRandomDirection (0x100eaac0). The base is int(actor yaw in degrees); the
    /// candidates are base - o then base + o for o = 0, 20 .. 180 (the +180 one is taken from the
    /// unrounded yaw). Each gets a 140 unit clear trace with ground at 32 units; the longest
    /// clear fraction wins (first above 0.9 returns at once); a candidate equal to one of the two
    /// previous headings (+0x230, +0x23c) is skipped.
    fn start_recovery(&mut self, world: &World, feet: Vec3, goal: Vec3, half: Vec3) -> Option<Vec3> {
        let yaw_deg = match self.facing {
            Some(y) => y.to_degrees(),
            None => {
                let f = (goal - feet).truncate();
                f.y.atan2(f.x).to_degrees()
            }
        };
        let base = yaw_deg as i32;
        let mut best: Option<(f32, f32)> = None;
        let mut candidates = vec![base as f32];
        for o in (20..=180).step_by(20) {
            candidates.push((base - o) as f32);
            candidates.push(if o == 180 { yaw_deg + o as f32 } else { (base + o) as f32 });
        }
        'search: for deg in candidates {
            let key = (deg.round() as i32).rem_euclid(360) as i16 + 1;
            if self.prev.contains(&key) {
                continue;
            }
            let a = deg.to_radians();
            let d = Vec3::new(a.cos(), a.sin(), 0.);
            let from = feet + Vec3::Z * (half.z + 0.1);
            let t = world.move_sweep(from, from + d * 140., half);
            if t.start_solid {
                continue;
            }
            let near = from + d * 32.;
            let g = world.move_sweep(near, near - Vec3::Z * 62., half);
            if g.start_solid || g.fraction >= 1. {
                continue;
            }
            let f = t.fraction;
            if best.map_or(true, |(_, bf)| f > bf) {
                best = Some((deg, f));
            }
            if f > 0.9 {
                break 'search;
            }
        }
        let (deg, _) = best?;
        self.prev = [(deg.round() as i32).rem_euclid(360) as i16 + 1, self.prev[0]];
        let a = deg.to_radians();
        self.heading = [a.cos(), a.sin()];
        self.recover = 2.;
        self.blocked = 0;
        Some(feet + Vec3::new(self.heading[0], self.heading[1], 0.) * 200.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn graph() -> PathGraph {
        // 0 - 1 - 2 and a longer 0 - 3 - 2.
        let l = |to, cost| Link { to, cost, clear: [0x80; 16] };
        PathGraph {
            pos: vec![vec3(0., 0., 0.), vec3(100., 0., 0.), vec3(200., 0., 0.), vec3(100., 300., 0.)],
            links: vec![
                vec![l(1, 100), l(3, 320)],
                vec![l(0, 100), l(2, 100)],
                vec![l(1, 100), l(3, 320)],
                vec![l(0, 320), l(2, 320)],
            ],
            ..Default::default()
        }
    }
    #[test]
    fn narrow_links_refuse_wide_or_tall_actors() {
        let mut g = graph();
        // The short 0-1 link only passes widths up to 79 (nine 0x80 size bytes).
        let mut narrow = [0u8; 16];
        narrow[..9].fill(0x80);
        g.links[0][0].clear = narrow;
        assert_eq!(g.route(0, 2, 16, 64), vec![1, 2]);
        // width 80 is size class 10, byte 9 is zero: that link is refused and 0-3-2 is used.
        assert_eq!(g.route(0, 2, 80, 64), vec![3, 2]);
        // taller than the 0x80 clearance byte
        assert!(g.route(0, 2, 16, 129).is_empty());
        // widths of 128 or more are never checked
        assert_eq!(g.route(0, 2, 128, 200), vec![1, 2]);
    }
    #[test]
    fn route_takes_the_cheaper_links() {
        let g = graph();
        assert_eq!(g.route(0, 2, 16, 64), vec![1, 2]);
        assert_eq!(g.route(2, 0, 16, 64), vec![1, 0]);
        assert!(g.route(1, 1, 16, 64).is_empty());
    }
    #[test]
    fn chase_goes_around_a_blocked_move_by_following_the_route() {
        let world = World::fixture(&[(vec3(-500., -500., -20.), vec3(500., 500., 0.))]);
        let g = graph();
        let half = vec3(16., 16., 32.);
        let mut chase = Chase::default();
        let goal = vec3(200., 0., 0.1);
        assert_eq!(chase.aim(&g, &world, Vec3::Z * 0.1, goal, half, 5., 0.05), goal);
        chase.moved(false);
        chase.moved(false);
        let aim = chase.aim(&g, &world, Vec3::Z * 0.1, goal, half, 5., 0.05);
        assert_eq!(aim, vec3(100., 0., 0.));
    }
    #[test]
    fn wforest_graph_parses_and_connects_the_cliff() {
        let Ok(bytes) = std::fs::read(std::env::var("WFOREST_PTH").unwrap_or_default()) else { return };
        let g = PathGraph::parse(&bytes).expect("pth parses");
        assert_eq!(g.pos.len(), 158);
        assert_eq!(g.links.iter().map(Vec::len).sum::<usize>(), 328);
        assert_eq!(
            g.links[40].iter().map(|l| (l.to, l.cost)).collect::<Vec<_>>(),
            vec![(39, 206), (41, 198)]
        );
    }
}
