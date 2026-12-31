//! The static liquid background: subtle liquid-metal texture behind a session and Home.
//!
//! Pre-rendered once on the CPU into a compact `rune::Pixels` texture using the same domed
//! studio-reflection math as `rune-fx`'s liquid metal fill, then blended at low opacity as a
//! plain image element. Using a static texture instead of a live `Compositor` / `rune-fx`
//! shader pass keeps Rune's quiet-frame skip, partial-damage redraws, 2-second idle memory
//! reclamation, and macOS 2-drawable policy working at full efficiency.

use crate::model::App;
use rune::El;
use std::sync::OnceLock;

/// How much of the liquid shows over the content colour (sRGB blend).
const STRENGTH: f32 = 0.02;
/// Reference pane dimensions in points for generating the seamless ripple field.
const REF_W: f32 = 1040.0;
const REF_H: f32 = 748.0;
/// Backing texture size in pixels: `SCALE = 280 pt` ripples are broad and smooth, so a
/// 384×256 RGBA8 texture (~384 KB) upscales cleanly with zero visible softness.
const TEX_W: u32 = 384;
const TEX_H: u32 = 256;

/// Ripple size in points: large, so the shapes are few and broad.
const SCALE: f32 = 280.0;
/// How far the surface ripples.
const FLOW: f32 = 0.9;
/// Above 1 the studio's floor goes to black and its lights sharpen.
const CONTRAST: f32 = 1.8;
const DOME: f32 = 0.4;
/// The fill's virtual shape is this many times the pane's height, the pane at its foot. A
/// domed surface leans more the further from its centre, so the visible portion reflects the
/// studio's dark floor with ripple crests catching the lights.
const TALL: f32 = 5.0;

/// The static liquid background, behind whatever follows it in the same box: put it first.
pub fn slot() -> El {
    rune::el()
        .key("liquid")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .pixels_fit(texture(), rune::SurfaceFit::Fill)
        .opacity(STRENGTH)
}

/// Where the liquid shows: an open session and Home, not the list screens.
pub fn shows(s: &App) -> bool {
    use crate::model::Screen;
    s.liquid && s.settings.is_none() && !matches!(s.screen, Screen::Automations | Screen::Notes | Screen::Memory)
}

/// The baked static liquid texture, generated lazily on first use.
fn texture() -> &'static rune::Pixels {
    static TEX: OnceLock<rune::Pixels> = OnceLock::new();
    TEX.get_or_init(|| {
        let px = rune::Pixels::new();
        px.set(TEX_W, TEX_H, render_rgba(TEX_W, TEX_H));
        px
    })
}

#[inline]
fn pcg(v: u32) -> u32 {
    let s = v.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let w = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277_803_737);
    (w >> 22) ^ w
}

#[inline]
fn u01(n: u32) -> f32 {
    (pcg(n) >> 8) as f32 * (1.0 / 16_777_216.0)
}

#[inline]
fn hcell(cx: i32, cy: i32, seed: u32) -> f32 {
    let h = pcg((cx as u32) ^ pcg((cy as u32) ^ pcg(seed)));
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

#[inline]
fn grad2(cx: i32, cy: i32, seed: u32) -> (f32, f32) {
    let a = hcell(cx, cy, seed) * std::f32::consts::TAU;
    (a.cos(), a.sin())
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn gauss(x: f32, w: f32) -> f32 {
    let w2 = (w * w).max(1e-6);
    (-(x * x) / w2).exp()
}

/// Gradient noise in ~[-1, 1], matching `rune-fx`'s `gnoise`.
fn gnoise(px: f32, py: f32, seed: u32) -> f32 {
    let ix = px.floor() as i32;
    let iy = py.floor() as i32;
    let fx = px - ix as f32;
    let fy = py - iy as f32;
    let ux = fx * fx * fx * (fx * (fx * 6.0 - 15.0) + 10.0);
    let uy = fy * fy * fy * (fy * (fy * 6.0 - 15.0) + 10.0);

    let (gx00, gy00) = grad2(ix, iy, seed);
    let (gx10, gy10) = grad2(ix + 1, iy, seed);
    let (gx01, gy01) = grad2(ix, iy + 1, seed);
    let (gx11, gy11) = grad2(ix + 1, iy + 1, seed);

    let a = gx00 * fx + gy00 * fy;
    let b = gx10 * (fx - 1.0) + gy10 * fy;
    let c = gx01 * fx + gy01 * (fy - 1.0);
    let d = gx11 * (fx - 1.0) + gy11 * (fy - 1.0);
    mix(mix(a, b, ux), mix(c, d, ux), uy) * std::f32::consts::SQRT_2
}

/// Domain-warped static ripple height (`t = 0`), matching `rune-fx`'s `flow_h`.
fn flow_h(ux: f32, uy: f32, wx: f32, wy: f32) -> f32 {
    let px = ux + wx;
    let py = uy + wy;
    // WGSL mat2x2f(0.8, 0.6, -0.6, 0.8) * p * 2.03 (column-major).
    let rx = (0.8 * px - 0.6 * py) * 2.03;
    let ry = (0.6 * px + 0.8 * py) * 2.03;
    gnoise(px, py, 3) + 0.5 * gnoise(rx, ry, 17)
}

/// Studio environment map seen from reflected direction `r`, matching `rune-fx`'s `studio`.
fn studio(rx: f32, ry: f32, rz: f32, contrast: f32) -> [f32; 3] {
    let up = -ry;
    let e = up + 0.1;
    let w = 0.014;
    let sky = 0.2 + 0.6 * (-e.max(0.0) * 3.2).exp() + 0.45 * (-e.max(0.0) * 24.0).exp();
    // normalize(-0.3, -0.82, 0.5)
    let klen = (0.3_f32 * 0.3 + 0.82 * 0.82 + 0.5 * 0.5).sqrt();
    let kdot = (rx * -0.3 + ry * -0.82 + rz * 0.5) / klen;
    let key = smoothstep(0.80, 0.95, kdot) * 2.4;
    let strip = gauss(rx - 0.6, 0.075) * smoothstep(-0.05, 0.2, e) * (1.0 - smoothstep(0.55, 0.9, up)) * 1.7;
    let fill_l = gauss(rx + 0.72, 0.045) * smoothstep(0.0, 0.25, e) * (1.0 - smoothstep(0.4, 0.8, up)) * 0.55;
    let lights = (key + strip + fill_l) * contrast;

    let fl = smoothstep(0.05, 1.0, -e);
    let pool = 0.16 * gauss(rx + 0.25, 0.35) * smoothstep(0.25, 0.9, -e);
    let ground = (0.014 + 0.3 * fl * fl + pool + 0.05 * gauss(e + 0.06, 0.04)) / (contrast * contrast);
    let h = smoothstep(-w, w, e);
    let sky_l = sky * mix(1.0, 0.82, (contrast - 1.0).clamp(0.0, 1.0)) + lights;
    let skyc = [sky_l * 0.97, sky_l * 0.99, sky_l * 1.03];
    let floorc = [ground * 1.04, ground * 1.0, ground * 0.95];
    [mix(floorc[0], skyc[0], h), mix(floorc[1], skyc[1], h), mix(floorc[2], skyc[2], h)]
}

#[inline]
fn shoulder_ch(c: f32) -> f32 {
    let k = 0.78;
    if c > k { k + (1.0 - k) * (1.0 - (-(c - k) / (1.0 - k)).exp()) } else { c }
}

#[inline]
fn to_lin_ch(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c.max(0.0) + 0.055) / 1.055).powf(2.4) }
}

#[inline]
fn to_srgb_ch(c: f32) -> f32 {
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.max(0.0).powf(1.0 / 2.4) - 0.055 }
}

/// Render the static liquid-metal reflection into an opaque straight-sRGB RGBA8 buffer.
/// Rendered at full 0..255 dynamic range (and blended via `.opacity(STRENGTH)` on the `El`)
/// so the GPU blends in floating point without 8-bit quantization banding.
fn render_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    let half_x = REF_W * 0.5;
    let half_y = REF_H * TALL * 0.5;
    let cx = half_x;
    let cy = REF_H - half_y;
    // Tint `0xe9ecf0` in linear light.
    let f0 = [to_lin_ch(0xe9 as f32 / 255.0), to_lin_ch(0xec as f32 / 255.0), to_lin_ch(0xf0 as f32 / 255.0)];
    let eps = 0.04_f32;
    let k_ripple = FLOW * 0.42;

    for iy in 0..h {
        let py = (iy as f32 + 0.5) / h as f32 * REF_H;
        let qny = (py - cy) / half_y;
        for ix in 0..w {
            let px = (ix as f32 + 0.5) / w as f32 * REF_W;
            let qnx = (px - cx) / half_x;

            let mut tx = qnx * 0.55 * DOME * 0.8;
            let mut ty = qny * DOME * 0.8;

            let ux = px / SCALE;
            let uy = py / SCALE;
            let wx = gnoise(ux * 0.6, uy * 0.6 + 1.7, 7) * 0.9;
            let wy = gnoise(ux * 0.6 + 4.3, uy * 0.6, 11) * 0.9;
            let h0 = flow_h(ux, uy, wx, wy);
            let gx = (flow_h(ux + eps, uy, wx, wy) - h0) / eps;
            let gy = (flow_h(ux, uy + eps, wx, wy) - h0) / eps;
            tx -= gx * k_ripple;
            ty -= gy * k_ripple;

            let nlen = (tx * tx + ty * ty + 1.0).sqrt();
            let nx = tx / nlen;
            let ny = ty / nlen;
            let nz = 1.0 / nlen;

            let rx = 2.0 * nz * nx;
            let ry = 2.0 * nz * ny;
            let rz = 2.0 * nz * nz - 1.0;
            let rlen = (rx * rx + ry * ry + rz * rz).sqrt().max(1e-6);
            let env = studio(rx / rlen, ry / rlen, rz / rlen, CONTRAST);

            let cz = (1.0 - nz).clamp(0.0, 1.0);
            let cz5 = cz * cz * cz * cz * cz;
            let n_dither = (u01(ix.wrapping_add(pcg(iy))) + u01(ix.wrapping_mul(7919).wrapping_add(pcg(iy.wrapping_add(104_729)))) - 1.0) / 255.0;

            let base = ((iy * w + ix) * 4) as usize;
            for c in 0..3 {
                let f = f0[c] + (1.0 - f0[c]) * cz5;
                let s = (to_srgb_ch(shoulder_ch(f * env[c])) + n_dither).clamp(0.0, 1.0);
                out[base + c] = (s * 255.0 + 0.5) as u8;
            }
            out[base + 3] = 255;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_texture_renders_subtle_non_flat_chrome() {
        let rgba = render_rgba(64, 48);
        assert_eq!(rgba.len(), 64 * 48 * 4);
        assert!(rgba.chunks_exact(4).all(|px| px[3] == 255));
        let (min_l, max_l) = rgba.chunks_exact(4).fold((255u8, 0u8), |(lo, hi), px| (lo.min(px[0]), hi.max(px[0])));
        assert!(max_l > min_l + 20, "expected visible liquid contrast, got {min_l}..{max_l}");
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
