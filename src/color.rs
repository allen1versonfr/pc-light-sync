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

/// Colours are counted in groups of 15 degrees, with one more group for greys and white.
const GROUPS: usize = 24;

/// The main colour of each zone of a small BGRA picture, or of all of it for every zone if `whole`, and how much
/// light the zone gives off. Averaging the colours too would turn red beside blue into a purple that is nowhere on the screen. `before` is the last result: a colour that is
/// about as common as the one shown doesn't replace it, or the lights would flicker between the two.
pub fn tones(bgra: &[u8], width: usize, height: usize, pitch: usize, before: &Tones, whole: bool) -> Tones {
    let main = |[x0, y0, x1, y1]: [f32; 4], shown: Tone| {
        let span = |a: f32, b: f32, n: usize| (a * n as f32) as usize..((b * n as f32).ceil() as usize).min(n);
        let mut groups = [([0.0f32; 3], 0.0f32); GROUPS + 1];
        let (mut all, mut count) = ([0.0f32; 3], 0.0f32);
        for y in span(y0, y1, height) {
            for x in span(x0, x1, width) {
                let p = &bgra[y * pitch + x * 4..][..3];
                let screen = [p[2], p[1], p[0]].map(|c| c as f32 / 255.0);
                let light = screen.map(to_light);
                // By eye, so in screen numbers. Greys count less the darker they are, or grey text and panels would win
                // over a dark coloured background and give a dim white.
                let (_, s, v) = hsv(screen);
                let group = group(screen);
                let weight = if group == GROUPS { v * v * 0.6 } else { v * (0.6 + 0.4 * s) };
                let (sum, votes) = &mut groups[group];
                for i in 0..3 {
                    sum[i] += light[i] * weight;
                    all[i] += light[i];
                }
                *votes += weight;
                count += 1.0;
            }
        }
        // A colour on the edge of two groups counts in full, so each group is taken with its neighbours.
        let near = |g: usize| if g == GROUPS { vec![g] } else { vec![(g + GROUPS - 1) % GROUPS, g, (g + 1) % GROUPS] };
        let stay = (shown.level > 0.02).then(|| group(shown.color.map(to_screen)));
        let votes = |g: usize| near(g).iter().map(|n| groups[*n].1).sum::<f32>() * if stay == Some(g) { 1.25 } else { 1.0 };
        let best = (0..=GROUPS).max_by(|a, b| votes(*a).total_cmp(&votes(*b))).unwrap_or(GROUPS);
        let main = near(best).iter().fold([0.0; 3], |sum: Rgb, n| std::array::from_fn(|i| sum[i] + groups[*n].0[i]));
        let brightest = all.iter().fold(0.0, |a: f32, &c| a.max(c)) / count.max(1.0);
        let main = if best == GROUPS { main } else { vivid(main, near(best).iter().map(|n| groups[*n].1).sum()) };
        Tone::new(main, to_screen(brightest))
    };
    if whole { [main([0.0, 0.0, 1.0, 1.0], before[0]); 5] } else { ZONES.map(|(zone, _)| main(zone.area(), before[zone as usize])) }
}

/// Dark dull colours look coloured on a screen but white on a bulb, which can only show them brighter. So the darker a
/// colour is, the stronger it is made. `sum` is light added up by `weight`.
fn vivid(sum: Rgb, weight: f32) -> Rgb {
    let (h, s, v) = hsv(sum.map(|c| to_screen(c / weight)));
    let dark = (1.0 - v / 0.4).max(0.0);
    rgb(h, s.powf(1.0 - 0.7 * dark), 1.0).map(to_light)
}

fn group(screen: Rgb) -> usize {
    let (h, s, v) = hsv(screen);
    if s < 0.15 || v < 0.03 { GROUPS } else { (h / 360.0 * GROUPS as f32) as usize % GROUPS }
}

/// Joins screens, given from left to right: the left zone comes from the first, the right ones from the last, and the
/// middle one from the brightest, blending only when they are about as bright.
pub fn join(screens: &[Tones]) -> Tones {
    let (Some(first), Some(last)) = (screens.first(), screens.last()) else { return Tones::default() };
    let mut out = *last;
    out[Zone::Left as usize] = first[Zone::Left as usize];
    let (mut color, mut level, mut weights) = ([0.0; 3], 0.0, 0.0);
    for tone in screens.iter().map(|s| s[Zone::Middle as usize]) {
        let weight = tone.level.powi(6).max(1e-9);
        for (sum, c) in color.iter_mut().zip(tone.color) {
            *sum += c * weight;
        }
        level += tone.level * weight;
        weights += weight;
    }
    out[Zone::Middle as usize] = Tone::new(color, level / weights);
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
        let got = tones(&img, w, h, pitch, &Tones::default(), false);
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
        let tone = tones(&img, 10, 10, 40, &Tones::default(), false)[Zone::Left as usize];
        assert!((tone.level - 188.0 / 255.0).abs() < 0.12, "{tone:?}");
        // A grey picture keeps its own brightness.
        let grey = tones(&[128; 400], 10, 10, 40, &Tones::default(), false)[Zone::Middle as usize];
        assert!((grey.level - 128.0 / 255.0).abs() < 0.01 && near(grey.color, [1.; 3]), "{grey:?}");
    }

    #[test]
    fn the_main_colour_wins_over_a_mix() {
        // `red` of every 10 pixels are red and the others `other`, as BGR.
        let picture = |red: usize, other: [u8; 3]| -> Vec<u8> {
            (0..400).flat_map(|i| if (i + i / 20 * 3) % 10 < red { [0, 0, 255, 0] } else { [other[0], other[1], other[2], 0] }).collect()
        };
        let main = |red, other, before: &Tones| tones(&picture(red, other), 20, 20, 80, before, false)[Zone::Left as usize];
        let none = Tones::default();
        assert!(near(main(7, [255, 0, 0], &none).color, [1., 0., 0.]));
        assert!(near(main(3, [255, 0, 0], &none).color, [0., 0., 1.]));
        assert!(near(main(3, [255, 255, 255], &none).color, [1., 1., 1.]));
        // Black gives no light, so it dims the bulb but doesn't take away the colour.
        let night = main(3, [0, 0, 0], &none);
        assert!(near(night.color, [1., 0., 0.]) && night.level < 0.7, "{night:?}");
        // About even: it stays with what it showed.
        for shown in [[1., 0., 0.], [0., 0., 1.]] {
            let before = [Tone { color: shown, level: 1.0 }; 5];
            assert!(near(main(5, [255, 0, 0], &before).color, shown));
        }
    }

    #[test]
    fn the_whole_screen_gives_every_bulb_the_same() {
        // The left 3 of 10 are blue, the rest red.
        let img: Vec<u8> = (0..400).flat_map(|i| if i % 20 < 6 { [255, 0, 0, 0] } else { [0, 0, 255, 0] }).collect();
        let look = |whole| tones(&img, 20, 20, 80, &Tones::default(), whole);
        assert!(look(true).iter().all(|t| *t == look(true)[0] && near(t.color, [1., 0., 0.])));
        assert!(near(look(false)[Zone::Left as usize].color, [0., 0., 1.]));
    }

    /// A dark green app with grey text, like Clip Radar.
    #[test]
    fn a_dull_green_app_gives_green_light() {
        let img: Vec<u8> = (0..400).flat_map(|i| if i % 5 == 0 { [120, 120, 120, 0] } else { [0x11, 0x14, 0x0e, 0] }).collect();
        let Tone { color: [r, g, b], level } = tones(&img, 20, 20, 80, &Tones::default(), false)[0];
        assert!(g == 1.0 && r < 0.4 && b < 0.5 && level < 0.4, "{r} {g} {b} {level}");
        // A bright pale colour stays pale.
        let sky = tones(&[250, 220, 200, 0].repeat(400), 20, 20, 80, &Tones::default(), false)[0];
        assert!(near(sky.color, Tone::from_screen([200., 220., 250.].map(|c| c / 255.0)).color), "{sky:?}");
    }

    /// What bulbs make of 60 x 34 BGRA files: PICTURES="a.bgra b.bgra" cargo test real_pictures -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_pictures() {
        for file in std::env::var("PICTURES").unwrap().split(' ') {
            let got = tones(&std::fs::read(file).unwrap(), 60, 34, 240, &Tones::default(), false);
            println!("{file}");
            for (tone, (_, name)) in got.iter().zip(ZONES) {
                let t = tone.adjusted(&Settings::default(), 1.0);
                println!("  {name}: {:.2?} at {:.0}%", t.color.map(to_screen), t.level * 100.0);
            }
        }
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
        let dim_and_bright = join(&[one([0.3, 0., 0.]), one([0., 0., 1.])]);
        assert!(near(dim_and_bright[Zone::Middle as usize].color, [0., 0., 1.]));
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
