//! The liquid background: slow chrome behind a session and Home, faded until it is a texture
//! (nano `dohse26rb`, page "Liquid background (experiment)").
//!
//! It is Rune's liquid metal fill (`rune-fx`), painted by a compositor into one effect slot
//! ([`slot`]) that the main pane puts under its content. With no slot on screen the frame is
//! Rune's own, drawn exactly as it is without a compositor.
//!
//! It moves only while someone can be watching: the window in front and used in the last few
//! minutes. Otherwise, with the system's reduced motion on, or on a computer that draws on the
//! CPU, it is a still picture and costs no frames. A device that cannot run the effect's
//! shaders shows no liquid at all.

use crate::model::App;
use rune::compose::{Compositor, DeviceKey, Frame};
use rune::render::{EffectSite, Instance, KIND_EFFECT};
use rune::El;
use rune_fx::{rgb, FillAnchor, Fx, FxFrame, FxLayer, FxOptions, FxRenderer, FxSlot, LiquidMetalParams, Shape};
use std::time::Duration;

/// The slot's `El::effect` tag.
pub const MARK: u32 = 0x11D;

/// How much of the liquid shows over the content colour. The mockups' pick was 8%, which
/// moving on a real screen drew the eye; half of it does not. Rune blends in sRGB by default.
const STRENGTH: f32 = 0.04;
/// The same look when a window blends in linear light (`App::srgb_blend(false)`), where 4%
/// of white is far brighter.
const STRENGTH_LINEAR: f32 = 0.01;
/// Ripple size in points: large, so the shapes are few and broad.
const SCALE: f32 = 280.0;
/// How far the surface ripples.
const FLOW: f32 = 0.9;
/// Drift: at this the ripples travel about 12 pt a second.
const SPEED: f32 = 0.4;
/// Above 1 the studio's floor goes to black and its lights sharpen.
const CONTRAST: f32 = 1.8;
const DOME: f32 = 0.4;
/// The fill's shape is this many times the slot's height, the slot at its foot. A domed
/// surface leans more the further from its centre, so the part on screen leans one way and
/// reflects the studio's dark floor: black, with the ripples' crests catching the lights.
/// Flat, it would reflect the sky and be bright all over.
const TALL: f32 = 5.0;
/// No input for this long and the liquid rests.
const IDLE: Duration = Duration::from_secs(180);
/// The most one frame moves the liquid on, so it never jumps after a rest.
const MAX_STEP: f32 = 0.05;

/// The liquid, behind whatever follows it in the same box: put it first.
pub fn slot() -> El {
    rune::effect(MARK).key("liquid").pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
}

/// Where the liquid shows: an open session and Home, not the list screens.
pub fn shows(s: &App) -> bool {
    use crate::model::Screen;
    s.liquid && s.settings.is_none() && !matches!(s.screen, Screen::Automations | Screen::Notes | Screen::Memory)
}

/// The fill's shape for a slot at `[x, y, w, h]` (points): see [`TALL`].
fn shape(r: [f32; 4]) -> [f32; 4] {
    [r[0], r[1] - r[3] * (TALL - 1.0), r[2], r[3] * TALL]
}

/// What cuts the fill, in device pixels as `[x0, y0, x1, y1]`: the slot's own box, since the
/// shape is taller than it, inside whatever already clips the slot.
fn cut(rect: [f32; 4], clip: [f32; 4]) -> [f32; 4] {
    [clip[0].max(rect[0]), clip[1].max(rect[1]), clip[2].min(rect[0] + rect[2]), clip[3].min(rect[1] + rect[3])]
}

/// Whether the liquid moves this frame.
fn moves(focused: bool, idle: Option<Duration>, still: bool) -> bool {
    focused && !still && idle.is_none_or(|d| d < IDLE)
}

/// The slot's tag, as Rune packs it into its record.
fn tag(i: &Instance) -> u32 {
    i.border[0] as u32 | (i.border[1] as u32) << 16
}

fn layer(shape: Shape, strength: f32, time: f32, still: bool) -> FxLayer {
    let p = LiquidMetalParams { tint: rgb(0xe9ecf0), light: rgb(0xffffff), flow: FLOW, scale: SCALE, speed: SPEED, bevel: 0.0, dome: DOME, angle: 0.0, iridescence: 0.0, contrast: CONTRAST, anchor: FillAnchor::World };
    Fx::fill(p.intensity(strength)).on(shape).at(time).reduced(still)
}

struct Gpu {
    device: DeviceKey,
    format: wgpu::TextureFormat,
    fx: FxRenderer,
    /// Drawn on the CPU (llvmpipe, WARP): a full window repainted every frame is too much there.
    software: bool,
}

#[derive(Default)]
pub struct Liquid {
    gpu: Option<Gpu>,
    /// A device the effect cannot run on: asked once, not every frame.
    refused: Option<DeviceKey>,
    /// Seconds the liquid has been moving for; its clock stops while it rests.
    time: f32,
    moving: bool,
    drew: bool,
}

impl Liquid {
    /// The effect renderer for this frame's device, made on first use; false when the device
    /// cannot run it.
    fn ready(&mut self, f: &Frame<'_, App>) -> bool {
        let device = f.device_key();
        if self.gpu.as_ref().is_some_and(|g| g.device == device && g.format == f.format) {
            return true;
        }
        self.gpu = None;
        if self.refused == Some(device) {
            return false;
        }
        let Some(adapter) = f.adapter().filter(|a| FxRenderer::supported(a, f.device).is_ok()) else {
            self.refused = Some(device);
            return false;
        };
        let software = adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        let mut fx = FxRenderer::new(f.device, f.format, FxOptions { dither: true });
        // A slot fading in or out with its screen is drawn into an isolated layer.
        fx.add_format(f.device, wgpu::TextureFormat::Rgba16Float);
        self.gpu = Some(Gpu { device, format: f.format, fx, software });
        true
    }
}

impl Compositor<App> for Liquid {
    fn animating(&self) -> bool {
        self.moving
    }

    fn draws_own(&self) -> bool {
        self.drew
    }

    fn release_gpu(&mut self) {
        self.gpu = None;
        self.refused = None;
    }

    fn render(&mut self, f: &mut Frame<'_, App>) {
        self.moving = false;
        self.drew = false;
        // (place in the painter stream, rect and clip in device pixels, device pixels per point)
        let slots: Vec<(u32, [f32; 4], [f32; 4], f32)> = f
            .rt
            .instances
            .iter()
            .enumerate()
            .filter(|(_, i)| i.params[1] == KIND_EFFECT && tag(i) == MARK && i.params[3] > 0.0)
            .map(|(n, i)| (n as u32, i.rect, i.clip, i.params[3]))
            .collect();
        if slots.is_empty() || !self.ready(f) {
            f.draw_ui();
            return;
        }
        let Some(gpu) = self.gpu.as_mut() else {
            f.draw_ui();
            return;
        };
        let still = gpu.software || f.rt.reduced_motion;
        self.moving = moves(f.rt.state.window_focused, rune::last_input().map(|t| t.elapsed()), still);
        if self.moving {
            self.time += (f.dt as f32).clamp(0.0, MAX_STEP);
        }
        let strength = if f.srgb_blend() { STRENGTH } else { STRENGTH_LINEAR };
        let mut layers = Vec::with_capacity(slots.len());
        let mut places = Vec::with_capacity(slots.len());
        for (_, rect, clip, k) in &slots {
            let [x, y, w, h] = shape(rect.map(|v| v / k));
            layers.push(layer(Shape::rounded(x, y, w, h, 0.0), strength, self.time, still));
            places.push(FxSlot::default().scale(*k).clip(cut(*rect, *clip), [0; 4]));
        }
        let (device, queue, size) = (f.device, f.queue, f.size);
        let stops = f.rt.fade_stops();
        let fx = &mut gpu.fx;
        fx.set_srgb_blend(f.srgb_blend());
        fx.set_fade_stops(stops);
        fx.prepare_with_slots(device, queue, &FxFrame { viewport: [size.0, size.1], scale: 1.0, layers: &layers, backdrop: None, sources: &[] }, &places);
        let clear = f.rt.clear_color();
        f.ui.set_fade_stops(stops);
        f.ui.prepare(device, queue, &mut f.rt.text.atlas, &f.rt.instances, size);
        f.ui.draw_with(f.encoder, f.target, clear, &mut |pass, site: &EffectSite<'_>| {
            if let Some(k) = slots.iter().position(|s| s.0 == site.index) {
                fx.draw_layer_in(pass, site.format, site.origin, k);
            }
        });
        self.drew = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fill_is_taller_than_its_slot_and_cut_back_to_it() {
        // The slot sits at the foot of the shape, so the part on screen leans one way.
        assert_eq!(shape([240.0, 52.0, 800.0, 700.0]), [240.0, 52.0 - 2800.0, 800.0, 3500.0]);
        let [_, y, _, h] = shape([240.0, 52.0, 800.0, 700.0]);
        assert_eq!(y + h, 752.0, "its foot is the slot's");
        // Nothing clips the slot: its own box does. Something does: whichever is tighter.
        let open = [-1e9, -1e9, 1e9, 1e9];
        assert_eq!(cut([480.0, 104.0, 1600.0, 1400.0], open), [480.0, 104.0, 2080.0, 1504.0]);
        assert_eq!(cut([480.0, 104.0, 1600.0, 1400.0], [0.0, 200.0, 2000.0, 3000.0]), [480.0, 200.0, 2000.0, 1504.0]);
    }

    #[test]
    fn it_moves_only_while_someone_can_be_watching() {
        let s = Duration::from_secs;
        assert!(moves(true, None, false), "nothing typed yet is not idle");
        assert!(moves(true, Some(s(60)), false));
        assert!(!moves(false, Some(s(1)), false), "not behind another window");
        assert!(!moves(true, Some(IDLE), false), "not once you have walked away");
        assert!(!moves(true, Some(s(1)), true), "not with reduced motion on, nor drawn on the CPU");
    }

    #[test]
    fn it_shows_behind_a_session_and_home_only_and_can_be_turned_off() {
        use crate::model::Screen;
        let mut s = crate::model::init();
        assert!(s.liquid && shows(&s), "Home, at launch");
        for screen in [Screen::Automations, Screen::Notes, Screen::Memory] {
            s.screen = screen;
            assert!(!shows(&s));
        }
        s.screen = Screen::Session("ses_1".into());
        assert!(shows(&s));
        s.set_liquid(false);
        assert!(!shows(&s));
    }
}
