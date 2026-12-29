//! From what a file stores to what the screen shows: 8 bits per channel, sRGB, premultiplied.
//!
//! A screen without colour management shows numbers and not colours. Photos from phones are often
//! in Display P3 and would look pale, HDR pictures would be grey or white.

use super::{Error, Pixels, Result, broken};
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
use rayon::prelude::*;
use std::sync::Arc;

/// What the numbers in a file mean.
pub enum Space {
    Srgb,
    /// An ICC profile.
    Icc(Vec<u8>),
    /// The numbers that video uses for primaries and transfer function (ITU-T H.273).
    Coded {
        primaries: u8,
        transfer: u8,
    },
    /// Twice the number is twice the light, and 1 is white.
    Linear,
}

pub enum Values {
    Bytes(Vec<u8>),
    Words(Vec<u16>),
    Floats(Vec<f32>),
}

/// A picture the way a decoder hands it over.
pub struct Samples {
    pub width: u32,
    pub height: u32,
    /// Grey, grey with alpha, RGB, or RGB with alpha. Four are CMYK if `ink` is set.
    pub channels: usize,
    pub values: Values,
    pub space: Space,
    pub ink: bool,
    /// The colours are multiplied by alpha already.
    pub premultiplied: bool,
}

impl Samples {
    pub fn new(width: u32, height: u32, channels: usize, values: Values, space: Space) -> Self {
        Self {
            width,
            height,
            channels,
            values,
            space,
            ink: false,
            premultiplied: false,
        }
    }

    pub fn finish(mut self) -> Result<Pixels> {
        let mut pixels = Pixels::new(self.width, self.height)?;
        let length = pixels.data.len() * self.channels;
        let given = match &self.values {
            Values::Bytes(values) => values.len(),
            Values::Words(values) => values.len(),
            Values::Floats(values) => values.len(),
        };
        if given < length {
            return Err(Error::Damaged("the picture ends too early".into()));
        }
        let mut space = std::mem::replace(&mut self.space, Space::Srgb);
        let mut curve = None;
        if let Space::Coded {
            primaries,
            transfer,
        } = space
        {
            curve = Curve::coded(primaries, transfer);
            space = Space::Srgb;
        } else if matches!(space, Space::Linear) {
            curve = Some(Curve::linear());
        }
        if self.premultiplied && self.has_alpha() {
            if let (Values::Bytes(values), Space::Srgb, None, 4) =
                (&self.values, &space, &curve, self.channels)
            {
                copy_premultiplied(values, &mut pixels);
                pixels.opaque = pixels.is_opaque();
                return Ok(pixels);
            }
            self.divide_by_alpha();
        }
        match (curve, space) {
            (Some(curve), _) => self.with_curve(curve, &mut pixels),
            (None, Space::Icc(profile)) => self.with_profile(&profile, &mut pixels)?,
            (None, _) => self.plain(&mut pixels),
        }
        pixels.opaque = !self.has_alpha() || pixels.is_opaque();
        Ok(pixels)
    }

    fn has_alpha(&self) -> bool {
        !self.ink && matches!(self.channels, 2 | 4)
    }

    /// The numbers are right as they are.
    fn plain(&self, pixels: &mut Pixels) {
        let (channels, ink) = (self.channels, self.ink);
        match &self.values {
            Values::Bytes(values) => rows(pixels, values, channels, |row, out| {
                store(row, out, channels, ink, |v| v)
            }),
            Values::Words(values) => rows(pixels, values, channels, |row, out| {
                store(row, out, channels, ink, narrow)
            }),
            Values::Floats(values) => rows(pixels, values, channels, |row, out| {
                store(row, out, channels, ink, |v| (v * 255.0 + 0.5) as u8)
            }),
        }
    }

    /// Colours cannot be converted while they are mixed with alpha.
    fn divide_by_alpha(&mut self) {
        fn all<T: Copy + Send>(values: &mut [T], channels: usize, divide: fn(T, T) -> T) {
            values
                .par_chunks_mut(channels)
                .with_min_len(16_384)
                .for_each(|v| {
                    let alpha = v[v.len() - 1];
                    let colours = v.len() - 1;
                    v[..colours].iter_mut().for_each(|v| *v = divide(*v, alpha));
                });
        }
        let channels = self.channels;
        match &mut self.values {
            Values::Bytes(values) => all(values, channels, |v, alpha| {
                let (v, alpha) = (v as u32, alpha.max(1) as u32);
                ((v * 255 + alpha / 2) / alpha).min(255) as u8
            }),
            Values::Words(values) => all(values, channels, |v, alpha| {
                let (v, alpha) = (v as u64, alpha.max(1) as u64);
                ((v * 65535 + alpha / 2) / alpha).min(65535) as u16
            }),
            Values::Floats(values) => all(values, channels, |v, alpha| {
                // Light without any alpha is a glow, which cannot be shown.
                if alpha > 0.0 { v / alpha } else { 0.0 }
            }),
        }
    }

    fn with_profile(&self, profile: &[u8], pixels: &mut Pixels) -> Result<()> {
        let Some(from) = ColorProfile::new_from_slice(profile)
            .ok()
            .filter(|profile| self.suits(profile.color_space))
        else {
            self.plain(pixels);
            return Ok(());
        };
        let (layout, to) = match self.channels {
            1 => (Layout::Gray, Layout::Rgb),
            2 => (Layout::GrayAlpha, Layout::Rgba),
            3 => (Layout::Rgb, Layout::Rgb),
            // Four inks come in under the same name as RGB with alpha.
            _ if self.ink => (Layout::Rgba, Layout::Rgb),
            _ => (Layout::Rgba, Layout::Rgba),
        };
        let srgb = ColorProfile::new_srgb();
        let options = TransformOptions::default();
        let (channels, out) = (self.channels, if to == Layout::Rgb { 3 } else { 4 });
        match &self.values {
            Values::Bytes(values) => {
                let transform = from.create_transform_8bit(layout, &srgb, to, options);
                let transform = transform.map_err(broken)?;
                if channels == 3 && is_srgb(&transform) {
                    self.plain(pixels);
                    return Ok(());
                }
                rows(pixels, values, channels, |row, line| {
                    let mut converted = vec![0u8; line.len() * out];
                    let _ = transform.transform(row, &mut converted);
                    store(&converted, line, out, false, |v| v);
                });
            }
            Values::Words(values) => {
                let transform = from.create_transform_16bit(layout, &srgb, to, options);
                let transform = transform.map_err(broken)?;
                rows(pixels, values, channels, |row, line| {
                    let mut converted = vec![0u16; line.len() * out];
                    let _ = transform.transform(row, &mut converted);
                    store(&converted, line, out, false, narrow);
                });
            }
            // A profile for these describes the gamut at best. The light is linear.
            Values::Floats(_) => self.with_curve(Curve::linear(), pixels),
        }
        Ok(())
    }

    fn suits(&self, space: DataColorSpace) -> bool {
        match self.channels {
            1 | 2 => space == DataColorSpace::Gray,
            4 if self.ink => space == DataColorSpace::Cmyk,
            _ => space == DataColorSpace::Rgb,
        }
    }

    fn with_curve(&self, mut curve: Curve, pixels: &mut Pixels) {
        let channels = self.channels;
        match &self.values {
            Values::Bytes(values) => {
                let table: Vec<f32> = (0..256).map(|v| curve.light(v as f32 / 255.0)).collect();
                curve.adapt(values, channels, |v| table[v as usize]);
                rows(pixels, values, channels, |row, out| {
                    curve.store(row, out, channels, |v| table[v as usize], |v| v)
                });
            }
            Values::Words(values) => {
                let table: Vec<f32> = (0..=65535)
                    .into_par_iter()
                    .map(|v| curve.light(v as f32 / 65535.0))
                    .collect();
                curve.adapt(values, channels, |v| table[v as usize]);
                rows(pixels, values, channels, |row, out| {
                    curve.store(row, out, channels, |v| table[v as usize], narrow)
                });
            }
            Values::Floats(values) => {
                let light = |v: f32| if v.is_finite() { v } else { 0.0 };
                curve.adapt(values, channels, light);
                rows(pixels, values, channels, |row, out| {
                    curve.store(row, out, channels, light, |v| (v * 255.0 + 0.5) as u8)
                });
            }
        }
    }
}

/// The way it has to be in the end.
fn copy_premultiplied(values: &[u8], pixels: &mut Pixels) {
    rows(pixels, values, 4, |row, out| {
        for (v, out) in row.as_chunks::<4>().0.iter().zip(out) {
            let c = |i: usize| v[i].min(v[3]) as u32;
            *out = (v[3] as u32) << 24 | c(0) << 16 | c(1) << 8 | c(2);
        }
    });
}

/// Works on all lines at once.
fn rows<T: Sync>(
    pixels: &mut Pixels,
    values: &[T],
    channels: usize,
    work: impl Fn(&[T], &mut [u32]) + Sync,
) {
    // One line of a small picture is not worth waking a thread for.
    let width = pixels.width.max(1) as usize;
    let part = width * (16_384 / width).max(1);
    pixels
        .data
        .par_chunks_mut(part)
        .zip(values.par_chunks(part * channels))
        .for_each(|(out, row)| {
            let lines = out.chunks_mut(width).zip(row.chunks(width * channels));
            lines.for_each(|(out, row)| work(row, out));
        });
}

fn narrow(value: u16) -> u8 {
    ((value as u32 * 255 + 32_895) >> 16) as u8
}

pub fn pack(r: u8, g: u8, b: u8, a: u8) -> u32 {
    if a == 255 {
        return 0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32;
    }
    let mul = |v: u8| {
        let t = v as u32 * a as u32 + 128;
        (t + (t >> 8)) >> 8
    };
    (a as u32) << 24 | mul(r) << 16 | mul(g) << 8 | mul(b)
}

fn store<T: Copy>(
    row: &[T],
    out: &mut [u32],
    channels: usize,
    ink: bool,
    byte: impl Fn(T) -> u8 + Copy,
) {
    match channels {
        1 => row.iter().zip(out).for_each(|(&v, out)| {
            let v = byte(v);
            *out = pack(v, v, v, 255);
        }),
        2 => {
            for (v, out) in row.as_chunks::<2>().0.iter().zip(out) {
                let grey = byte(v[0]);
                *out = pack(grey, grey, grey, byte(v[1]));
            }
        }
        3 => {
            for (v, out) in row.as_chunks::<3>().0.iter().zip(out) {
                *out = pack(byte(v[0]), byte(v[1]), byte(v[2]), 255);
            }
        }
        _ if ink => {
            for (v, out) in row.as_chunks::<4>().0.iter().zip(out) {
                let left = 255 - byte(v[3]) as u32;
                let light = |ink: T| ((255 - byte(ink) as u32) * left / 255) as u8;
                *out = pack(light(v[0]), light(v[1]), light(v[2]), 255);
            }
        }
        _ => {
            for (v, out) in row.as_chunks::<4>().0.iter().zip(out) {
                *out = pack(byte(v[0]), byte(v[1]), byte(v[2]), byte(v[3]));
            }
        }
    }
}

/// Most profiles just say "sRGB". Then there is nothing to convert.
fn is_srgb(transform: &Arc<moxcms::Transform8BitExecutor>) -> bool {
    let steps = [0u8, 32, 64, 96, 128, 160, 192, 224, 255];
    let mut before = Vec::new();
    for r in steps {
        for g in steps {
            for b in steps {
                before.extend([r, g, b]);
            }
        }
    }
    let mut after = vec![0u8; before.len()];
    transform.transform(&before, &mut after).is_ok()
        && before.iter().zip(&after).all(|(a, b)| a.abs_diff(*b) <= 2)
}

/// Whether a profile changes anything at all for pictures with three channels.
pub fn matters(profile: &[u8]) -> bool {
    let Ok(from) = ColorProfile::new_from_slice(profile) else {
        return false;
    };
    let srgb = ColorProfile::new_srgb();
    let options = TransformOptions::default();
    from.color_space == DataColorSpace::Rgb
        && from
            .create_transform_8bit(Layout::Rgb, &srgb, Layout::Rgb, options)
            .is_ok_and(|transform| !is_srgb(&transform))
}

/// How bright the white of a page is in an HDR picture, in candela per square metre.
const WHITE: f32 = 203.0;

#[derive(Clone, Copy, PartialEq)]
enum Transfer {
    Linear,
    Srgb,
    Pq,
    Hlg,
}

type Matrix = [[f32; 3]; 3];

/// Goes through linear light, for other primaries and for pictures brighter than white.
struct Curve {
    transfer: Transfer,
    matrix: Option<Matrix>,
    /// Multiplies the light.
    exposure: f32,
    /// The brightest light in the picture that still matters.
    peak: f32,
    /// From linear light to sRGB.
    encode: Vec<u8>,
}

const FROM_2020: Matrix = [
    [1.660_491, -0.587_641, -0.072_85],
    [-0.124_55, 1.132_9, -0.008_349],
    [-0.018_151, -0.100_579, 1.118_73],
];
const FROM_P3: Matrix = [
    [1.224_94, -0.224_94, 0.0],
    [-0.042_057, 1.042_057, 0.0],
    [-0.019_638, -0.078_636, 1.098_273],
];

impl Curve {
    fn new(transfer: Transfer, matrix: Option<Matrix>) -> Self {
        let encode = |i: usize| {
            let light = i as f32 / 65535.0;
            let value = if light <= 0.003_130_8 {
                light * 12.92
            } else {
                1.055 * light.powf(1.0 / 2.4) - 0.055
            };
            (value * 255.0 + 0.5) as u8
        };
        Self {
            transfer,
            matrix,
            exposure: 1.0,
            peak: 1.0,
            encode: (0..65536).into_par_iter().map(encode).collect(),
        }
    }

    fn linear() -> Self {
        Self::new(Transfer::Linear, None)
    }

    /// `None` if sRGB is what was meant.
    fn coded(primaries: u8, transfer: u8) -> Option<Self> {
        let transfer = match transfer {
            8 => Transfer::Linear,
            16 => Transfer::Pq,
            18 => Transfer::Hlg,
            // The others are for television, and everybody shows them as sRGB.
            _ => Transfer::Srgb,
        };
        let matrix = match primaries {
            9 => Some(FROM_2020),
            11 | 12 => Some(FROM_P3),
            _ => None,
        };
        (transfer != Transfer::Srgb || matrix.is_some()).then(|| Self::new(transfer, matrix))
    }

    fn light(&self, value: f32) -> f32 {
        match self.transfer {
            Transfer::Linear => value,
            Transfer::Srgb if value <= 0.040_45 => value / 12.92,
            Transfer::Srgb => ((value + 0.055) / 1.055).powf(2.4),
            Transfer::Pq => {
                let v = value.powf(1.0 / 78.843_75);
                let light = (v - 0.835_937_5).max(0.0) / (18.851_562 - 18.687_5 * v);
                light.powf(1.0 / 0.159_301_76) * 10_000.0 / WHITE
            }
            Transfer::Hlg => {
                let scene = if value <= 0.5 {
                    value * value / 3.0
                } else {
                    (((value - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.0
                };
                scene.powf(1.2) * 1000.0 / WHITE
            }
        }
    }

    /// Finds out how much brighter than white the picture gets.
    fn adapt<T: Copy>(&mut self, values: &[T], channels: usize, light: impl Fn(T) -> f32) {
        if self.transfer == Transfer::Srgb || values.is_empty() {
            return;
        }
        let colours = if channels < 3 { 1 } else { 3 };
        let step = (values.len() / channels / 50_000).max(1);
        let mut found: Vec<f32> = values
            .chunks_exact(channels)
            .step_by(step)
            .map(|v| v[..colours].iter().fold(0.0, |max, &v| light(v).max(max)))
            .collect();
        found.sort_unstable_by(f32::total_cmp);
        let at = |part: f32| found[((found.len() - 1) as f32 * part) as usize];
        // Numbers without any relation to white, such as candela.
        let middle = at(0.5);
        if middle > 1.0 && self.transfer == Transfer::Linear {
            self.exposure = 0.4 / middle;
        }
        self.peak = (at(0.998) * self.exposure).max(1.0);
    }

    /// Leaves a picture alone that is not brighter than white. In others, the highlights keep
    /// their shape instead of becoming one white area.
    fn tone(&self, light: f32) -> usize {
        let light = (light * self.exposure).max(0.0);
        let light = light * (1.0 + light / (self.peak * self.peak)) / (1.0 + light);
        (light.min(1.0) * 65535.0 + 0.5) as usize
    }

    fn store<T: Copy>(
        &self,
        row: &[T],
        out: &mut [u32],
        channels: usize,
        light: impl Fn(T) -> f32,
        alpha: impl Fn(T) -> u8,
    ) {
        for (v, out) in row.chunks_exact(channels).zip(out) {
            let mut rgb = if channels < 3 {
                [light(v[0]); 3]
            } else {
                [light(v[0]), light(v[1]), light(v[2])]
            };
            if let Some(m) = &self.matrix {
                let [r, g, b] = rgb;
                rgb = [0, 1, 2].map(|i| m[i][0] * r + m[i][1] * g + m[i][2] * b);
            }
            let [r, g, b] = rgb.map(|light| self.encode[self.tone(light)]);
            let has_alpha = matches!(channels, 2 | 4);
            *out = pack(
                r,
                g,
                b,
                if has_alpha {
                    alpha(v[channels - 1])
                } else {
                    255
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(channels: usize, values: Values, space: Space) -> u32 {
        let samples = Samples::new(1, 1, channels, values, space);
        samples.finish().unwrap().data[0]
    }

    #[test]
    fn every_number_of_channels_ends_up_in_the_right_place() {
        let bytes = |bytes: &[u8]| one(bytes.len(), Values::Bytes(bytes.to_vec()), Space::Srgb);
        assert_eq!(bytes(&[7]), 0xFF07_0707);
        assert_eq!(bytes(&[255, 128]), 0x8080_8080);
        assert_eq!(bytes(&[1, 2, 3]), 0xFF01_0203);
        assert_eq!(bytes(&[255, 0, 128, 128]), 0x8080_0040);
        assert_eq!(bytes(&[9, 9, 9, 0]), 0);
        let words = Values::Words(vec![65535, 0, 32896]);
        assert_eq!(one(3, words, Space::Srgb), 0xFFFF_0080);
    }

    #[test]
    fn ink_takes_light_away() {
        let ink = |values: [u8; 4]| {
            let mut samples = Samples::new(1, 1, 4, Values::Bytes(values.into()), Space::Srgb);
            samples.ink = true;
            samples.finish().unwrap().data[0]
        };
        assert_eq!(ink([0, 0, 0, 0]), 0xFFFF_FFFF);
        assert_eq!(ink([0, 0, 0, 255]), 0xFF00_0000);
        assert_eq!(ink([255, 0, 0, 0]), 0xFF00_FFFF);
    }

    #[test]
    fn linear_light_up_to_white_is_only_encoded() {
        let grey = |light: f32| one(1, Values::Floats(vec![light]), Space::Linear) & 0xFF;
        assert_eq!(grey(0.0), 0);
        assert_eq!(grey(0.214), 127);
        assert_eq!(grey(1.0), 255);
        assert_eq!(grey(-3.0), 0);
        assert_eq!(grey(f32::NAN), 0);
    }

    #[test]
    fn highlights_keep_their_shape() {
        let values = (0..=64).map(|i| (i as f32 / 32.0).powi(3)).collect();
        let samples = Samples::new(65, 1, 1, Values::Floats(values), Space::Linear);
        let pixels = samples.finish().unwrap().data;
        assert!(pixels.is_sorted());
        assert!(
            pixels[45] < pixels[60],
            "both would be white without a curve"
        );
        assert_eq!(pixels[64], 0xFFFF_FFFF);
    }

    #[test]
    fn alpha_is_not_applied_twice() {
        let half = |values: Values, space: Space| {
            let mut samples = Samples::new(1, 1, 4, values, space);
            samples.premultiplied = true;
            samples.finish().unwrap().data[0]
        };
        let coded = || Space::Coded {
            primaries: 1,
            transfer: 13,
        };
        assert_eq!(
            half(Values::Bytes(vec![128, 0, 0, 128]), Space::Srgb),
            0x8080_0000
        );
        assert_eq!(
            half(Values::Bytes(vec![128, 0, 0, 128]), coded()),
            0x8080_0000
        );
        assert_eq!(
            half(Values::Words(vec![32896, 0, 0, 32896]), coded()),
            0x8080_0000
        );
        assert_eq!(
            half(Values::Floats(vec![0.5, 0.0, 0.0, 0.5]), Space::Linear),
            0x8080_0000
        );
        assert_eq!(
            half(Values::Floats(vec![9.0, 1.0, 0.0, 0.0]), Space::Linear),
            0
        );
        let p3 = ColorProfile::new_display_p3().encode().unwrap();
        assert_eq!(
            half(Values::Bytes(vec![64; 4]), Space::Icc(p3)),
            0x4040_4040
        );
    }

    #[test]
    fn white_of_other_primaries_is_still_white() {
        for (primaries, transfer) in [(9, 1), (12, 13), (12, 8)] {
            let space = Space::Coded {
                primaries,
                transfer,
            };
            assert_eq!(one(3, Values::Bytes(vec![255; 3]), space), 0xFFFF_FFFF);
        }
        // The strongest red of a phone is more than sRGB can show.
        let space = Space::Coded {
            primaries: 12,
            transfer: 13,
        };
        let red = one(3, Values::Bytes(vec![200, 0, 0]), space);
        assert!(red >> 16 & 0xFF > 210, "{red:08x}");
    }

    #[test]
    fn a_profile_is_applied_and_srgb_is_not() {
        let srgb = ColorProfile::new_srgb().encode().unwrap();
        let p3 = ColorProfile::new_display_p3().encode().unwrap();
        assert!(!matters(&srgb) && matters(&p3) && !matters(b"nonsense"));
        let red = |profile: Vec<u8>| {
            one(3, Values::Bytes(vec![200, 0, 0]), Space::Icc(profile)) >> 16 & 0xFF
        };
        assert_eq!(red(srgb), 200);
        assert!(red(p3) > 210);
        assert_eq!(red(b"nonsense".into()), 200);
    }
}
