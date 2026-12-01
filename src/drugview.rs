//! Alice's poisoned-view effect. fgamex86 Entity::Damage runs the `DrugFade` thread
//! (scripts/utils.scr) when a Player takes MOD poison (index 0x33): a black blink, `drugview 1`
//! (view flag 0x8000 at FUN_10082b20 warps the FOV), the `textures/special/drugfade` overlay and,
//! four seconds later, `drugview 0` with a short black reveal. It cannot restart while active.
use crate::{assets::Assets, texture};
use anyhow::Result;
use macroquad::prelude::*;

const BLINK: f32 = 0.15; // cam_fadeout 0.15 black
const ON: f32 = 0.1; // wait 0.1, drugview 1, cam_fadein 0.6
const REVEAL: f32 = 0.6;
const BUILD: f32 = 0.6; // wait 0.5 more, cam_fadeout 10
const OFF: f32 = 4.6; // wait 4, drugview 0, cam_fadein 0.2
const END: f32 = 4.8;

#[derive(Default)]
pub struct DrugView {
    time: Option<f32>,
    swirl: Option<Texture2D>,
}
impl DrugView {
    pub fn load(assets: &mut Assets) -> Result<Self> {
        Ok(Self {
            time: None,
            swirl: crate::ui::load_texture(assets, "textures/special/drugfade").ok(),
        })
    }
    /// `fadeisactive() == 0` gates the thread, so a hit during the effect does nothing.
    pub fn start(&mut self) {
        if self.time.is_none() {
            self.time = Some(0.);
        }
    }
    pub fn update(&mut self, dt: f32) {
        if let Some(t) = &mut self.time {
            *t += dt;
            if *t >= END {
                self.time = None;
            }
        }
    }
    pub fn clear(&mut self) {
        self.time = None;
    }
    pub fn active(&self) -> bool {
        self.time.is_some()
    }
    fn drug_on(t: f32) -> bool {
        (ON..OFF).contains(&t)
    }
    /// Strength of the drugfade overlay: faded out over 0.6 s, then built up over the next 10 s.
    fn strength(t: f32) -> f32 {
        if t < ON || t >= OFF {
            0.
        } else if t < BUILD {
            1. - ((t - ON) / REVEAL).min(1.)
        } else {
            (t - BUILD) / 10.
        }
    }
    /// Black cover alpha: the opening blink and the closing reveal.
    pub fn black(&self) -> f32 {
        match self.time {
            Some(t) if t < ON => t / BLINK,
            Some(t) if t >= OFF => 1. - (t - OFF) / (END - OFF),
            _ => 0.,
        }
    }
    /// View-angle scale while `drugview` is on (the native warp amplitude was not recovered).
    pub fn fov_scale(&self) -> f32 {
        match self.time {
            Some(t) if Self::drug_on(t) => 1. + 0.1 * (t * 2.5).sin(),
            _ => 1.,
        }
    }
    pub fn draw(&self) {
        let Some(t) = self.time else { return };
        let (w, h) = (screen_width(), screen_height());
        let a = Self::strength(t);
        if a > 0. {
            if let Some(tex) = &self.swirl {
                // tcMod rotate 8 (deg/s), stretched past the screen so the corners stay covered.
                let side = w.hypot(h);
                draw_texture_ex(
                    tex,
                    w / 2. - side / 2.,
                    h / 2. - side / 2.,
                    Color::new(1., 1., 1., (a * 0.9).min(0.9)),
                    DrawTextureParams {
                        dest_size: Some(vec2(side, side)),
                        rotation: (8. * t).to_radians(),
                        ..Default::default()
                    },
                );
            }
        }
        let black = self.black();
        if black > 0. {
            draw_rectangle(0., 0., w, h, Color::new(0., 0., 0., black));
        }
    }
}
