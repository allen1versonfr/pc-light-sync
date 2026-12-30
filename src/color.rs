use serde::{Deserialize, Serialize};

/// Red, green, blue, each 0.0 to 1.0.
pub type Rgb = [f32; 3];

/// Part of the screen a bulb follows.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Zone {
    RightTop,
    RightMiddle,
    RightBottom,
    Middle,
    Left,
}

pub const ZONES: [(Zone, &str); 5] = [
    (Zone::RightTop, "right edge, top (window wall, in front of you)"),
    (Zone::RightMiddle, "right edge, middle (window wall, beside you)"),
    (Zone::RightBottom, "right edge, bottom (window wall, behind you)"),
    (Zone::Middle, "middle of the screen (far wall)"),
    (Zone::Left, "left edge (back-left corner)"),
];

impl Zone {
    /// x0, y0, x1, y1 as fractions of the screen.
    fn area(self) -> [f32; 4] {
        match self {
            Zone::RightTop => [0.7, 0.0, 1.0, 1.0 / 3.0],
            Zone::RightMiddle => [0.7, 1.0 / 3.0, 1.0, 2.0 / 3.0],
            Zone::RightBottom => [0.7, 2.0 / 3.0, 1.0, 1.0],
            Zone::Middle => [0.3, 0.15, 0.7, 0.85],
            Zone::Left => [0.0, 0.0, 0.3, 1.0],
        }
    }
}

/// One colour per zone, in the order of `ZONES`.
pub type ZoneColors = [Rgb; 5];

pub fn of(colors: &ZoneColors, zone: Zone) -> Rgb {
    colors[zone as usize]
}

/// Averages a small BGRA image per zone. Vivid pixels count more, so a colourful scene doesn't average to grey.
pub fn zone_colors(bgra: &[u8], width: usize, height: usize, pitch: usize) -> ZoneColors {
    ZONES.map(|(zone, _)| {
        let [x0, y0, x1, y1] = zone.area();
        let span = |a: f32, b: f32, n: usize| (a * n as f32) as usize..((b * n as f32).ceil() as usize).min(n);
        let (mut sum, mut total) = ([0.0f32; 3], 0.0f32);
        for y in span(y0, y1, height) {
            for x in span(x0, x1, width) {
                let p = &bgra[y * pitch + x * 4..][..3];
                let rgb = [p[2], p[1], p[0]].map(|c| c as f32 / 255.0);
                let weight = 0.1 + rgb.iter().fold(0.0, |a: f32, &c| a.max(c)) - rgb.iter().fold(1.0, |a: f32, &c| a.min(c));
                for (s, c) in sum.iter_mut().zip(rgb) {
                    *s += c * weight;
                }
                total += weight;
            }
        }
        sum.map(|s| s / total.max(f32::EPSILON))
    })
}

/// Moves `current` towards `target` by `amount` (0 to 1).
pub fn ease(current: &mut Rgb, target: Rgb, amount: f32) {
    for (c, t) in current.iter_mut().zip(target) {
        *c += (t - *c) * amount;
    }
}

/// Hue in degrees, saturation and value 0 to 1.
pub fn hsv([r, g, b]: Rgb) -> (f32, f32, f32) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, if max == 0.0 { 0.0 } else { d / max }, max)
}

/// The reverse of `hsv`.
pub fn rgb(h: f32, s: f32, v: f32) -> Rgb {
    [5.0, 3.0, 1.0].map(|n: f32| {
        let k = (n + h / 60.0).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_zone_reads_its_own_part_of_the_screen() {
        // 10 x 9, padded rows: left red, middle green, right blue / white / black from top to bottom.
        let (w, h, pitch) = (10, 9, 48);
        let mut img = vec![7u8; pitch * h];
        for y in 0..h {
            for x in 0..w {
                let bgr = match (x, y) {
                    (0..=2, _) => [0, 0, 255],
                    (3..=6, _) => [0, 255, 0],
                    (_, 0..=2) => [255, 0, 0],
                    (_, 3..=5) => [255, 255, 255],
                    _ => [0, 0, 0],
                };
                img[y * pitch + x * 4..][..3].copy_from_slice(&bgr);
            }
        }
        let c = zone_colors(&img, w, h, pitch);
        let expect = [[0., 0., 1.], [1., 1., 1.], [0., 0., 0.], [0., 1., 0.], [1., 0., 0.]];
        for ((zone, _), want) in ZONES.iter().zip(expect) {
            for (a, b) in of(&c, *zone).iter().zip(want) {
                assert!((a - b).abs() < 0.01, "{zone:?}: {:?} is not {want:?}", of(&c, *zone));
            }
        }
    }

    #[test]
    fn hsv_of_known_colours() {
        assert_eq!(hsv([1., 0., 0.]), (0., 1., 1.));
        assert_eq!(hsv([0., 0.5, 0.]), (120., 1., 0.5));
        assert_eq!(hsv([1., 0., 1.]), (300., 1., 1.));
        assert_eq!(hsv([0., 0., 0.]), (0., 0., 0.));
        assert_eq!(rgb(0., 1., 1.), [1., 0., 0.]);
        assert_eq!(rgb(120., 1., 0.5), [0., 0.5, 0.]);
        assert_eq!(rgb(300., 1., 1.), [1., 0., 1.]);
    }
}
