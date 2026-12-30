use crate::settings::Settings;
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
    (Zone::RightTop, "Right edge, top"),
    (Zone::RightMiddle, "Right edge, middle"),
    (Zone::RightBottom, "Right edge, bottom"),
    (Zone::Middle, "Middle of the screen"),
    (Zone::Left, "Left edge"),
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

/// Screens store colours so that numbers match what the eye sees. Mixing light only works on the real amounts.
pub fn to_light(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

pub fn to_screen(c: f32) -> f32 {
    if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// What a bulb shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    /// Amounts of light, the strongest one being 1.
    pub color: Rgb,
    /// 0 to 1, in even steps for the eye.
    pub level: f32,
}

impl Default for Tone {
    fn default() -> Self {
        Self { color: [1.0; 3], level: 0.0 }
    }
}

impl Tone {
    fn new(light: Rgb, level: f32) -> Self {
        let max = light.iter().fold(0.0, |a: f32, &c| a.max(c));
        Self { color: if max > 1e-5 { light.map(|c| c / max) } else { [1.0; 3] }, level }
    }

    /// From an ordinary screen colour.
    pub fn from_screen(rgb: Rgb) -> Self {
        Self::new(rgb.map(to_light), rgb.iter().fold(0.0, |a: f32, &c| a.max(c)))
    }

    /// The same colour for a screen.
    pub fn on_screen(self) -> Rgb {
        self.color.map(|c| to_screen(c * to_light(self.level)))
    }

    /// The position in the colour chart that Hue bulbs are told.
    pub fn xy(self) -> (f32, f32) {
        let [r, g, b] = self.color;
        let x = 0.4124 * r + 0.3576 * g + 0.1805 * b;
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let z = 0.0193 * r + 0.1192 * g + 0.9505 * b;
        (x / (x + y + z), y / (x + y + z))
    }

    /// Moves towards `target` by `amount` (0 to 1).
    pub fn ease(&mut self, target: Tone, amount: f32) {
        // From dark there is no colour to fade from.
        let mix = if self.level < 0.02 { 1.0 } else { amount };
        for (c, t) in self.color.iter_mut().zip(target.color) {
            *c += (t - *c) * mix;
        }
        self.level += (target.level - self.level) * amount;
    }

    /// Applies the brightness and colour settings.
    pub fn adjusted(self, settings: &Settings, bulb: f32) -> Self {
        let mean = self.color.iter().sum::<f32>() / 3.0;
        let color = self.color.map(|c| (mean + (c - mean) * settings.color).max(0.0));
        let lifted = self.level.max(0.0).powf(1.0 - 0.65 * settings.lift.clamp(0.0, 1.0));
        Self::new(color, (lifted * settings.brightness * bulb).clamp(0.0, 1.0))
    }
}

/// One tone per zone, in the order of `ZONES`.
pub type Tones = [Tone; 5];

/// Averages a small BGRA picture per zone. Vivid pixels count more for the colour, so a colourful scene doesn't turn grey,
/// but not for the brightness.
pub fn tones(bgra: &[u8], width: usize, height: usize, pitch: usize) -> Tones {
    ZONES.map(|(zone, _)| {
        let [x0, y0, x1, y1] = zone.area();
        let span = |a: f32, b: f32, n: usize| (a * n as f32) as usize..((b * n as f32).ceil() as usize).min(n);
        let (mut vivid, mut plain, mut count) = ([0.0f32; 3], [0.0f32; 3], 0.0f32);
        for y in span(y0, y1, height) {
            for x in span(x0, x1, width) {
                let p = &bgra[y * pitch + x * 4..][..3];
                let light = [p[2], p[1], p[0]].map(|c| to_light(c as f32 / 255.0));
                let weight = 0.1 + light.iter().fold(0.0, |a: f32, &c| a.max(c)) - light.iter().fold(1.0, |a: f32, &c| a.min(c));
                for i in 0..3 {
                    vivid[i] += light[i] * weight;
                    plain[i] += light[i];
                }
                count += 1.0;
            }
        }
        let brightest = plain.iter().fold(0.0, |a: f32, &c| a.max(c)) / count.max(1.0);
        Tone::new(vivid, to_screen(brightest))
    })
}

/// Joins screens, given from left to right: the left zone comes from the first, the right ones from the last, and the
/// middle is a mix of all.
pub fn join(screens: &[Tones]) -> Tones {
    let (Some(first), Some(last)) = (screens.first(), screens.last()) else { return Tones::default() };
    let mut out = *last;
    out[Zone::Left as usize] = first[Zone::Left as usize];
    let mut light = [0.0; 3];
    for tone in screens.iter().map(|s| s[Zone::Middle as usize]) {
        for (l, c) in light.iter_mut().zip(tone.color) {
            *l += c * to_light(tone.level) / screens.len() as f32;
        }
    }
    out[Zone::Middle as usize] = Tone::new(light, to_screen(light.iter().fold(0.0, |a: f32, &c| a.max(c))));
    out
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

    fn near(a: Rgb, b: Rgb) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01)
    }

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
        let got = tones(&img, w, h, pitch);
        let expect = [[0., 0., 1.], [1., 1., 1.], [0., 0., 0.], [0., 1., 0.], [1., 0., 0.]];
        for ((zone, _), want) in ZONES.iter().zip(expect) {
            let shown = got[*zone as usize].on_screen();
            assert!(near(shown, want), "{zone:?}: {shown:?} is not {want:?}");
        }
    }

    #[test]
    fn mixes_light_and_not_screen_numbers() {
        // Half white, half black gives off half the light, which a screen writes as 188 of 255.
        let img: Vec<u8> = (0..100).flat_map(|i| [if i % 2 == 0 { 255 } else { 0 }; 4]).collect();
        let tone = tones(&img, 10, 10, 40)[Zone::Left as usize];
        assert!((tone.level - 188.0 / 255.0).abs() < 0.12, "{tone:?}");
        // A grey picture keeps its own brightness.
        let grey = tones(&[128; 400], 10, 10, 40)[Zone::Middle as usize];
        assert!((grey.level - 128.0 / 255.0).abs() < 0.01 && near(grey.color, [1.; 3]), "{grey:?}");
    }

    #[test]
    fn hue_chart_positions() {
        // The corners and the white point of the sRGB standard.
        for (rgb, want) in [([1., 0., 0.], (0.64, 0.33)), ([0., 1., 0.], (0.30, 0.60)), ([0., 0., 1.], (0.15, 0.06)), ([0.5; 3], (0.3127, 0.329))] {
            let (x, y) = Tone::from_screen(rgb).xy();
            assert!((x - want.0).abs() < 0.001 && (y - want.1).abs() < 0.001, "{rgb:?}: {x} {y}");
        }
    }

    #[test]
    fn settings_change_a_tone() {
        let tone = Tone::from_screen([0.4, 0.2, 0.1]);
        let mut s = Settings { lift: 0.0, ..Default::default() };
        assert!(near(tone.adjusted(&s, 1.0).on_screen(), [0.4, 0.2, 0.1]));
        assert!((tone.adjusted(&s, 0.5).level - 0.2).abs() < 0.001);
        s.lift = 1.0;
        assert!(tone.adjusted(&s, 1.0).level > 0.6);
        assert_eq!(Tone::default().adjusted(&s, 1.5).level, 0.0);
        s.color = 0.0;
        assert!(near(tone.adjusted(&s, 1.0).color, [1.; 3]));
    }

    #[test]
    fn joins_screens_from_left_to_right() {
        let one = |rgb| [Tone::from_screen(rgb); 5];
        let both = join(&[one([1., 0., 0.]), one([0., 0., 1.])]);
        assert_eq!(both[Zone::Left as usize].color, [1., 0., 0.]);
        assert_eq!(both[Zone::RightTop as usize].color, [0., 0., 1.]);
        assert_eq!(both[Zone::Middle as usize].color, [1., 0., 1.]);
        assert_eq!(join(&[]), Tones::default());
        let single = join(&[one([0.2, 0.5, 0.1])]);
        assert!(near(single[Zone::Middle as usize].on_screen(), [0.2, 0.5, 0.1]));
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
