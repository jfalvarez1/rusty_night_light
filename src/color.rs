//! Kelvin to gamma ramp, using Tanner Helland's blackbody fit normalised so 6500K is exactly linear.

pub const NEUTRAL: u32 = 6500;
pub const WARMEST: u32 = 1000;

pub type Ramp = [[u16; 256]; 3];

/// Largest per-entry difference treated as "the same ramp"; covers drivers that round to 8 bits.
pub const TOLERANCE: u16 = 512;

/// Red, green and blue strength from 0 to 1, for 1000K to 6500K where red is always full.
fn helland(kelvin: f64) -> [f64; 3] {
    let t = kelvin / 100.0;
    let green = 99.4708025861 * t.ln() - 161.1195681661;
    let blue = if t <= 19.0 { 0.0 } else { 138.5177312231 * (t - 10.0).ln() - 305.0447927307 };
    [1.0, (green / 255.0).clamp(0.0, 1.0), (blue / 255.0).clamp(0.0, 1.0)]
}

/// How much of each channel is left at `kelvin`, relative to 6500K.
pub fn strengths(kelvin: f64) -> [f64; 3] {
    let want = helland(kelvin.clamp(WARMEST as f64, NEUTRAL as f64));
    let white = helland(NEUTRAL as f64);
    std::array::from_fn(|ch| want[ch] / white[ch])
}

pub fn ramp(kelvin: u32) -> Ramp {
    strengths(kelvin as f64).map(|s| std::array::from_fn(|i| (i as f64 * 257.0 * s).round() as u16))
}

pub fn same(a: &Ramp, b: &Ramp, tolerance: u16) -> bool {
    a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| x.abs_diff(*y) <= tolerance)
}

/// The temperature that produced `r`, or None if this app did not make it (e.g. a calibration curve).
pub fn identify(r: &Ramp, tolerance: u16) -> Option<u32> {
    // Green rises with Kelvin over the whole range; blue is flat at zero below 1900K.
    let (mut lo, mut hi) = (WARMEST, NEUTRAL);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let m = ramp(mid);
        let sum = |x: &Ramp| x[1][255] as u32 + x[2][255] as u32;
        if sum(&m) < sum(r) { lo = mid + 1 } else { hi = mid }
    }
    same(&ramp(lo), r, tolerance).then_some(lo)
}

/// Blend between temperatures in mireds, which tracks perceived colour better than Kelvin.
pub fn blend(from: u32, to: u32, amount: f64) -> u32 {
    let (a, b) = (1.0 / from as f64, 1.0 / to as f64);
    (1.0 / (a + (b - a) * amount.clamp(0.0, 1.0))).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_is_exactly_linear() {
        let r = ramp(NEUTRAL);
        for ch in r {
            for (i, v) in ch.iter().enumerate() {
                assert_eq!(*v as usize, i * 257);
            }
        }
    }

    // Accepted by this PC's driver in the gamma test: 3400K tops out at blue 35428, 3300K at 33883.
    #[test]
    fn matches_the_ramps_measured_on_the_display() {
        assert_eq!(ramp(3400)[2][255], 35428);
        assert_eq!(ramp(3300)[2][255], 33883);
        assert_eq!(ramp(3400)[0][255], 65535);
    }

    #[test]
    fn ramps_rise_and_get_warmer() {
        let mut prev = ramp(NEUTRAL);
        for k in (WARMEST..NEUTRAL).rev().step_by(50) {
            let r = ramp(k);
            for ch in &r {
                assert!(ch.windows(2).all(|w| w[0] <= w[1]));
            }
            assert!(r[0][255] == 65535 && r[1][255] <= prev[1][255] && r[2][255] <= prev[2][255]);
            prev = r;
        }
    }

    #[test]
    fn identifies_its_own_ramps() {
        assert_eq!(identify(&ramp(NEUTRAL), TOLERANCE), Some(NEUTRAL));
        for k in (2000..NEUTRAL).step_by(137) {
            let got = identify(&ramp(k), TOLERANCE).unwrap();
            assert!(got.abs_diff(k) <= 5, "{k} -> {got}");
        }
    }

    #[test]
    fn identifies_ramps_a_driver_rounded_to_8_bits() {
        let mut r = ramp(3400);
        r.iter_mut().flatten().for_each(|v| *v &= 0xFF00);
        assert!(identify(&r, TOLERANCE).unwrap().abs_diff(3400) <= 60);
    }

    #[test]
    fn leaves_calibration_curves_alone() {
        let mut r = ramp(NEUTRAL);
        for ch in &mut r {
            for (i, v) in ch.iter_mut().enumerate() {
                *v = ((i as f64 / 255.0).powf(1.2) * 65535.0) as u16;
            }
        }
        assert_eq!(identify(&r, TOLERANCE), None);
    }

    #[test]
    fn blend_hits_both_ends_and_stays_between() {
        assert_eq!(blend(6500, 3400, 0.0), 6500);
        assert_eq!(blend(6500, 3400, 1.0), 3400);
        let mid = blend(6500, 3400, 0.5);
        assert_eq!(mid, 4465);
    }
}
