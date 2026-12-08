//! Source `Explosion` tikis (fx_explosion / fx_heartburn) drawn from their own clip events:
//! each `originspawn` birth is a nested model (fx_bexplodecyl / fx_explodecyl) sampled from the
//! impact age, so nothing repeats when the owner pauses or restores.
use super::*;
use crate::particles::{Attached, ModelBurst};
pub(super) struct Explosions {
    props: BTreeMap<String, Prop>,
    bursts: BTreeMap<String, Attached>,
    children: BTreeMap<String, Vec<ModelBurst>>,
    particles: BTreeMap<String, Attached>,
}
impl Explosions {
    /// Draws nothing; used when an effect tik fails to load so the actor still spawns.
    pub fn none() -> Self {
        Self {
            props: BTreeMap::new(),
            bursts: BTreeMap::new(),
            children: BTreeMap::new(),
            particles: BTreeMap::new(),
        }
    }
    pub fn load(
        assets: &mut Assets,
        roots: &[&str],
        specs: &BTreeMap<String, texture::MaterialSpec>,
    ) -> Result<Self> {
        let mut names: std::collections::BTreeSet<String> =
            roots.iter().map(|n| (*n).to_owned()).collect();
        let mut loaded = std::collections::BTreeSet::new();
        let (mut props, mut bursts, mut children, mut particles) =
            (BTreeMap::new(), BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        while let Some(name) = names.pop_first() {
            if !loaded.insert(name.clone()) || loaded.len() > 16 {
                continue;
            }
            let path = format!("models/{name}.tik");
            let text = String::from_utf8_lossy(&assets.read(&path)?).into_owned();
            let def = crate::skeletal::Definition::load(assets, &path)?;
            let frame = match def.animations.get("idle") {
                Some(file) => {
                    let bytes = assets.read(&format!("{}/{file}", def.path))?;
                    let b = crate::skeletal::Bytes(&bytes);
                    b.float(84)? / b.count(72, 10000)?.max(1) as f32
                }
                None => 0.05,
            };
            let nested = ModelBurst::parse(&text, frame);
            for child in &nested {
                if !loaded.contains(child.model()) {
                    names.insert(child.model().to_owned());
                }
            }
            if !nested.is_empty() {
                children.insert(name.clone(), nested);
            }
            if let Ok(prop) = Prop::load(assets, &name, specs) {
                props.insert(name.clone(), prop);
            }
            if let Some(fx) = Attached::load(assets, &name, specs)? {
                particles.insert(name.clone(), fx);
            }
            if let Some(fx) = Attached::load_clip_bursts(assets, &name, Some("idle"), frame, specs)? {
                bursts.insert(name.clone(), fx);
            }
        }
        Ok(Self { props, bursts, children, particles })
    }
    pub fn draw(
        &mut self,
        model: &str,
        at: Vec3,
        age: f32,
        camera: Vec3,
        atmosphere: &Atmosphere,
    ) {
        let pose = Transform { translation: at, rotation: Quat::IDENTITY };
        self.tree(model, pose, age, 1., camera, atmosphere, 1., 0);
    }
    #[allow(clippy::too_many_arguments)]
    fn tree(
        &mut self,
        model: &str,
        pose: Transform,
        age: f32,
        scale: f32,
        camera: Vec3,
        atmosphere: &Atmosphere,
        alpha: f32,
        depth: usize,
    ) {
        if depth > 4 || age < 0. || alpha <= 0. {
            return;
        }
        if let Some(prop) = self.props.get_mut(model) {
            for mesh in prop.meshes_at(pose, scale, true, age, false) {
                crate::render_fx::skin_effect(mesh, age, alpha);
            }
        }
        if let Some(fx) = self.bursts.get(model) {
            fx.fork().draw(age, scale, |_, _| pose, |_, _, default| default, camera, atmosphere);
        }
        let children = self
            .children
            .get(model)
            .into_iter()
            .flatten()
            .enumerate()
            .flat_map(|(i, b)| {
                b.sample(
                    age,
                    pose.translation.x.to_bits() ^ pose.translation.y.to_bits() ^ i as u32,
                )
            })
            .collect::<Vec<_>>();
        for child in children {
            let origin = child
                .tag
                .as_ref()
                .and_then(|tag| self.props.get(model).map(|p| p.point(pose, tag, scale)))
                .unwrap_or(pose.translation);
            let p = Transform { translation: origin + pose.rotation * child.offset * scale, ..pose };
            self.tree(&child.model, p, child.age, scale * child.scale, camera, atmosphere, alpha * child.alpha, depth + 1);
        }
        if let Some(fx) = self.particles.get(model) {
            fx.fork().draw(age, scale, |_, _| pose, |_, _, default| default, camera, atmosphere);
        }
    }
}
