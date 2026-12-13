//! Meter a global display curve from flat, co-located Bayer and IFD0 patches.
//! This estimates the camera's tone response, not scene exposure from average
//! brightness. Only two scalars survive the fit; every output pixel, including
//! highlight detail and colour, still comes from the sensor.

use super::raw_color::Calibration;
use crate::icc::{linear_to_srgb, srgb_to_linear};
use image::RgbImage;
use rawloader::{RawImage, RawImageData};

#[cfg(test)]
mod tests;

const TOE: f32 = 1.0 / 128.0;
const STEPS: usize = 4096;

pub(super) struct ToneCurve(Vec<f32>);

impl ToneCurve {
    pub(super) fn meter(raw: &RawImage, cal: &Calibration, thumb: &RgbImage) -> Option<Self> {
        // Only called after sensor bounds validation. The verified Nikon
        // adapter guarantees integer RGGB and a single sample per site.
        let RawImageData::Integer(data) = &raw.data else {
            return None;
        };
        let (width, height) = super::raw_dimensions(raw).ok()?;
        let (nx, ny) = thumb.dimensions();
        let pad = padding(thumb, width, height)?;
        let ny = ny - 2 * pad;
        let [top, _, _, left] = raw.crops;
        let mut fit = Meter::default();
        let mut candidates = 0;
        let mut colored = 0;
        for y in 1..ny - 1 {
            for x in 1..nx - 1 {
                let color = thumb.get_pixel(x, y + pad).0.map(f32::from);
                let chroma = range(color);
                colored += u32::from(chroma > 1.0);
                if !flat(thumb, x, y + pad) {
                    continue;
                }
                let xs = sites(x, nx, left, width);
                let ys = sites(y, ny, top, height);
                let Some(rgb) = sample(data, raw.width, cal, xs, ys) else {
                    continue;
                };
                let target = color.map(|v| v / 255.0);
                let dst = luminance(target.map(srgb_to_linear));
                if !(srgb_to_linear(0.05)..=srgb_to_linear(0.95)).contains(&dst) {
                    continue;
                }
                candidates += 1;
                // Exclude saturated colours and tinted picture controls.
                let delta = std::array::from_fn(|c| target[c] - linear_to_srgb(rgb[c].max(0.0)));
                if chroma <= 51.0 && range(delta) < 0.12 {
                    fit.push(luminance(rgb), dst);
                }
            }
        }
        // Discard monochrome previews and weak colour agreement. A missing
        // reference must never trigger automatic brightening of a dark frame.
        if colored * 100 < nx * ny || fit.count * 3 < candidates * 2 {
            return None;
        }
        fit.finish()
    }

    fn new(contrast: f32, mid: f32) -> Self {
        // A linear toe below the metering range, smooth highlight roll-off.
        let values = (0..=STEPS)
            .map(|i| {
                let x = i as f32 / STEPS as f32;
                let measured = x.max(TOE);
                let mapped = (x / measured) / (1.0 + (mid / measured).powf(contrast));
                // The next stage quantizes linear RGB to 12 bits. Even a
                // steep fitted toe must keep 1/2048 above its first half-step.
                mapped.max(x * 0.25)
            })
            .collect();
        Self(values)
    }

    #[inline]
    fn value(&self, x: f32) -> f32 {
        if x >= 1.0 {
            return 1.0 - (1.0 - self.0[STEPS]) / x;
        }
        let index = x * STEPS as f32;
        let i = index as usize;
        self.0[i] + (self.0[i + 1] - self.0[i]) * (index - i as f32)
    }

    #[inline]
    pub(super) fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let rgb = rgb.map(|c| c.max(0.0));
        let src = luminance(rgb);
        if src == 0.0 {
            return [0.0; 3];
        }
        let mut gain = self.value(src) / src;
        let peak = rgb[0].max(rgb[1]).max(rgb[2]);
        // Projected peak u spans [0, peak/src]. A rational shoulder above
        // the knee maps its upper endpoint to 1, with unit slope at the knee
        // and no change for neutrals. Keep RGB ratios even for pure primaries.
        const KNEE: f32 = 0.8;
        let excess = peak * gain - KNEE;
        if excess > 0.0 && peak > src {
            let shape = (peak - src) / ((peak - KNEE * src) * (1.0 - KNEE));
            gain = (KNEE + excess / (1.0 + shape * excess)) / peak;
        }
        rgb.map(|c| c * gain)
    }
}

// Some 4:3 thumbnails letterbox a 3:2 frame. Remove only the exact symmetric
// black rows justified by the sensor aspect ratio, before EXIF rotation.
fn padding(image: &RgbImage, width: u32, height: u32) -> Option<u32> {
    let (nx, ny) = image.dimensions();
    if !(64..=256).contains(&nx) || !(48..=192).contains(&ny) || width < nx * 2 || height < ny * 2 {
        return None;
    }
    let expected = nx as f32 * height as f32 / width as f32;
    let pad = ((ny as f32 - expected) * 0.5).round().max(0.0) as u32;
    let active = ny.checked_sub(2 * pad)?;
    if active < 48 || (active as f32 - expected).abs() > 1.0 {
        return None;
    }
    let size = (3 * nx * pad) as usize;
    let bytes = image.as_raw();
    bytes[..size]
        .iter()
        .chain(&bytes[bytes.len() - size..])
        .all(|&v| v <= 1)
        .then_some(pad)
}

#[inline]
fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn range([a, b, c]: [f32; 3]) -> f32 {
    a.max(b).max(c) - a.min(b).min(c)
}

fn flat(image: &RgbImage, x: u32, y: u32) -> bool {
    let (mut lo, mut hi) = (255.0_f32, 0.0_f32);
    for row in y - 1..=y + 1 {
        for col in x - 1..=x + 1 {
            let level = luminance(image.get_pixel(col, row).0.map(f32::from)).round();
            lo = lo.min(level);
            hi = hi.max(level);
            if hi - lo > 12.0 {
                return false;
            }
        }
    }
    true
}

// Three interior RGGB cells across each axis of a thumbnail pixel.
fn sites(pos: u32, count: u32, origin: usize, length: u32) -> [usize; 3] {
    [3, 10, 17].map(|offset| {
        let coord = u64::from(20 * pos + offset) * u64::from(length) / u64::from(20 * count);
        (origin + coord as usize) & !1
    })
}

fn sample(
    data: &[u16],
    stride: usize,
    cal: &Calibration,
    xs: [usize; 3],
    ys: [usize; 3],
) -> Option<[f32; 3]> {
    let mut sum = [0.0; 3];
    let (mut lo, mut hi) = (f32::INFINITY, 0.0_f32);
    for y in ys {
        for x in xs {
            let i = stride * y + x;
            let at = |index: usize, c| cal.sample(f32::from(data[index]), c);
            let rgb = cal.rgb([
                at(i, 0),
                0.5 * (at(i + 1, 1) + at(i + stride, 1)),
                at(i + stride + 1, 2),
                0.0,
            ]);
            let level = luminance(rgb);
            lo = lo.min(level);
            hi = hi.max(level);
            for c in 0..3 {
                sum[c] += rgb[c];
            }
        }
    }
    let mean = sum.map(|c| c / 9.0);
    let level = luminance(mean);
    ((TOE..0.95).contains(&level) && hi - lo <= level * 0.25).then_some(mean)
}

// Fit logit(display Y) = contrast * log2(sensor Y / mid). Give the
// median of each half-stop equal weight so large flat areas cannot dominate.
#[derive(Default)]
struct Meter {
    bins: [Vec<(f32, f32)>; 14],
    count: usize,
}

impl Meter {
    fn push(&mut self, src: f32, dst: f32) {
        let x = src.log2();
        let index = ((x * 2.0 + 14.0) as usize).min(13);
        self.bins[index].push((x, dst));
        self.count += 1;
    }

    fn finish(mut self) -> Option<ToneCurve> {
        if self.count < 100 {
            return None;
        }
        let mut points = Vec::new();
        for bin in &mut self.bins {
            if bin.len() < 8 {
                continue;
            }
            let mid = bin.len() / 2;
            let (x, _) = *bin
                .select_nth_unstable_by(mid, |a, b| a.0.total_cmp(&b.0))
                .1;
            let (_, y) = *bin
                .select_nth_unstable_by(mid, |a, b| a.1.total_cmp(&b.1))
                .1;
            points.push((x, (y / (1.0 - y)).log2()));
        }
        let n = points.len() as f32;
        if points.len() < 4
            || points.last()?.0 - points.first()?.0 < 1.5
            || points.first()?.1 > -1.5
            || points.last()?.1 < -1.0
        {
            return None;
        }
        let mx = points.iter().map(|p| p.0).sum::<f32>() / n;
        let my = points.iter().map(|p| p.1).sum::<f32>() / n;
        let mut xx = 0.0;
        let mut xy = 0.0;
        for (x, y) in points {
            xx += (x - mx) * (x - mx);
            xy += (x - mx) * (y - my);
        }
        let contrast = xy / xx;
        let mid = (mx - my / contrast).exp2();
        if !(1.1..=2.6).contains(&contrast) || !(0.09..=0.4).contains(&mid) {
            return None;
        }
        let curve = ToneCurve::new(contrast, mid);
        let matches = self
            .bins
            .iter()
            .flatten()
            .filter(|&&(x, y)| {
                (linear_to_srgb(curve.value(x.exp2())) - linear_to_srgb(y)).abs() <= 0.08
            })
            .count();
        (matches * 100 >= self.count * 85).then_some(curve)
    }
}
