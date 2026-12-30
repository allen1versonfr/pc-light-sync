//! Listens to what the PC plays (WASAPI loopback) and boils it down to how hard the low, middle and high notes hit.
//! Nothing is recorded or kept.
use crate::{
    Mode,
    color::{Tone, Zone, hsv, rgb},
    settings::{React, Settings},
};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use windows::{
    Win32::{
        Media::Audio::*,
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
    },
    core::Result,
};

const RATE: u32 = 48000;
/// 10 ms.
const BLOCK: usize = RATE as usize / 100;

/// Low, middle and high notes, each 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sound {
    /// Jumps with every beat, for bulbs that can keep up.
    pub quick: [f32; 3],
    /// Smoothed, for bulbs that can't.
    pub slow: [f32; 3],
    /// Degrees. Drifts, faster when the music is loud.
    pub hue: f32,
}

struct Ear {
    low: [f32; 2],
    high: f32,
    /// The loudest lately, so quiet and loud volumes look the same.
    loudest: [f32; 3],
    usual: [f32; 3],
    heard: Sound,
}

/// The part of a change that happens in one block, for a change that takes about `ms`.
fn part(ms: f32) -> f32 {
    1.0 - (-10.0 / ms).exp()
}

impl Ear {
    fn new() -> Self {
        // The loudest never goes under this, or the hiss of a silent song would light up the room.
        Self { low: [0.0; 2], high: 0.0, loudest: [0.004; 3], usual: [0.0; 3], heard: Sound::default() }
    }

    fn hear(&mut self, block: &[f32]) {
        let filter = |hz: f32| 1.0 - (-std::f32::consts::TAU * hz / RATE as f32).exp();
        let (low, high) = (filter(150.0), filter(2500.0));
        let mut power = [0.0f32; 3];
        for x in block {
            self.low[0] += (x - self.low[0]) * low;
            self.low[1] += (self.low[0] - self.low[1]) * low;
            self.high += (x - self.high) * high;
            for (p, v) in power.iter_mut().zip([self.low[1], self.high - self.low[0], x - self.high]) {
                *p += v * v;
            }
        }
        for i in 0..3 {
            let loud = (power[i] / BLOCK as f32).sqrt();
            self.loudest[i] = loud.max(self.loudest[i] * (1.0 - part(12000.0))).max(0.004);
            let now = loud / self.loudest[i];
            self.usual[i] += (now - self.usual[i]) * part(1000.0);
            // What sticks out counts, so a droning bass doesn't keep the lights at full.
            let hit = ((now - self.usual[i] * 0.5) / (1.0 - self.usual[i] * 0.5)).clamp(0.0, 1.0);
            let heard = &mut self.heard;
            heard.quick[i] = hit.max(heard.quick[i] * (1.0 - part(200.0)));
            heard.slow[i] += (now - heard.slow[i]) * part(500.0);
        }
        self.heard.hue = (self.heard.hue + 0.04 + 0.25 * self.heard.slow[0]) % 360.0;
    }
}

/// `tone` is what the picture gives a bulb. `fast` is for bulbs that can show single beats.
pub fn mix(tone: Tone, sound: &Sound, zone: Zone, fast: bool, settings: &Settings, bulb: f32) -> Tone {
    let bands = if fast { sound.quick } else { sound.slow };
    let bright = settings.brightness * bulb;
    match settings.react {
        React::Picture => tone,
        React::Both => {
            let (hit, amount) = (bands[0], settings.sound);
            // Between beats a little under the picture, on a beat over it, so a dark scene can still flash.
            let level = tone.level * (1.0 - 0.45 * amount * (1.0 - hit)) + 0.45 * amount * hit * bright;
            Tone { level: level.min(bright.max(tone.level)).min(1.0), ..tone }
        }
        React::Sound => {
            let (band, turn) = match zone {
                Zone::RightTop => (2, 80.0),
                Zone::RightMiddle => (1, 40.0),
                Zone::RightBottom => (0, 0.0),
                Zone::Middle => (0, 140.0),
                Zone::Left => (1, 200.0),
            };
            let tone = Tone::from_screen(rgb((sound.hue + turn) % 360.0, 1.0, 1.0));
            let (h, s, _) = hsv(tone.color);
            let color = rgb(h, (s * settings.color).min(1.0), 1.0);
            Tone { color, level: ((0.12 + 0.88 * bands[band]) * bright).clamp(0.0, 1.0) }
        }
    }
}

struct Listener {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    id: String,
}

fn speakers() -> Result<(IMMDevice, String)> {
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let id = device.GetId()?;
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as _));
        Ok((device, text))
    }
}

impl Listener {
    fn new() -> Result<Self> {
        unsafe {
            let (device, id) = speakers()?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            // Windows turns whatever the speakers use into this: one channel of 32-bit floats.
            let format = WAVEFORMATEX {
                wFormatTag: 3,
                nChannels: 1,
                nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * 4,
                nBlockAlign: 4,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self { client, capture, id })
        }
    }

    /// Adds what was played since the last time.
    fn read(&self, samples: &mut Vec<f32>) -> Result<()> {
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut count, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.capture.GetBuffer(&mut data, &mut count, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    samples.resize(samples.len() + count as usize, 0.0);
                } else {
                    samples.extend_from_slice(std::slice::from_raw_parts(data as *const f32, count as usize));
                }
                self.capture.ReleaseBuffer(count)?;
            }
        }
        Ok(())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Keeps the channel up to date about 50 times a second while sound is used, until nobody listens any more.
pub fn watch(settings: watch::Receiver<Settings>, mode: watch::Receiver<Mode>) -> watch::Receiver<Sound> {
    let (tx, rx) = watch::channel(Sound::default());
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut told = false;
        while !tx.is_closed() {
            let wanted = || *mode.borrow() == Mode::Sync && settings.borrow().react != React::Picture;
            if !wanted() {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            match listen(&tx, wanted) {
                Ok(()) => told = false,
                // No speakers, or they were unplugged. Once in the log is enough.
                Err(e) if !told => {
                    crate::note!("Sound: {e}. Trying again every 2 seconds.");
                    told = true;
                }
                Err(_) => {}
            }
            tx.send_replace(Sound::default());
            std::thread::sleep(Duration::from_secs(if wanted() { 2 } else { 0 }));
        }
    });
    rx
}

/// Ends without an error when sound isn't wanted any more or other speakers are chosen.
fn listen(tx: &watch::Sender<Sound>, wanted: impl Fn() -> bool) -> Result<()> {
    let listener = Listener::new()?;
    let (mut ear, mut samples) = (Ear::new(), Vec::new());
    let (mut last, mut looked) = (Instant::now(), Instant::now());
    while wanted() && !tx.is_closed() {
        std::thread::sleep(Duration::from_millis(20));
        let before = samples.len();
        listener.read(&mut samples)?;
        if samples.len() > before {
            last = Instant::now();
        } else if last.elapsed() > Duration::from_millis(60) {
            // Windows sends nothing at all while nothing plays.
            samples.resize(before + 2 * BLOCK, 0.0);
        }
        let whole = samples.len() / BLOCK * BLOCK;
        for block in samples[..whole].chunks_exact(BLOCK) {
            ear.hear(block);
        }
        samples.drain(..whole);
        tx.send_replace(ear.heard);
        if looked.elapsed() > Duration::from_secs(2) {
            looked = Instant::now();
            if speakers()?.1 != listener.id {
                break;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half a second of `hz` that dies away like a drum, then the same time of silence.
    fn drum(hz: f32, volume: f32) -> Vec<f32> {
        let hit = |i: usize| (i as f32 / RATE as f32 * hz * std::f32::consts::TAU).sin() * volume * (-(i as f32) / 4000.0).exp();
        (0..RATE as usize).map(|i| if i < RATE as usize / 2 { hit(i) } else { 0.0 }).collect()
    }

    #[test]
    fn beats_show_at_any_volume_and_silence_is_dark() {
        for volume in [0.05, 0.9] {
            let mut ear = Ear::new();
            let (mut best, mut least) = (0.0f32, 1.0f32);
            for second in 0..4 {
                for block in drum(60.0, volume).chunks_exact(BLOCK) {
                    ear.hear(block);
                    if second == 3 {
                        best = best.max(ear.heard.quick[0]);
                        least = least.min(ear.heard.quick[0]);
                    }
                }
            }
            assert!(best > 0.7 && least < 0.1, "volume {volume}: {best} {least}");
        }
        let mut ear = Ear::new();
        drum(60.0, 0.0002).chunks_exact(BLOCK).for_each(|b| ear.hear(b));
        assert!(ear.heard.quick[0] < 0.1);
    }

    #[test]
    fn low_and_high_notes_are_told_apart() {
        for (hz, band) in [(60.0, 0), (800.0, 1), (9000.0, 2)] {
            let mut ear = Ear::new();
            let mut power = [0.0f32; 3];
            for block in drum(hz, 0.5).chunks_exact(BLOCK) {
                ear.hear(block);
                power = [0, 1, 2].map(|i| power[i].max(ear.loudest[i]));
            }
            assert!((0..3).all(|i| i == band || power[i] < power[band]), "{hz} Hz: {power:?}");
        }
    }

    #[test]
    fn mixing_with_the_picture() {
        let dim = Tone { color: [1.0, 0.0, 0.0], level: 0.2 };
        let beat = Sound { quick: [1.0; 3], ..Default::default() };
        let mut s = Settings { react: React::Both, sound: 1.0, ..Default::default() };
        let hit = mix(dim, &beat, Zone::Left, true, &s, 1.0);
        let rest = mix(dim, &Sound::default(), Zone::Left, true, &s, 1.0);
        assert!(hit.level > 0.5 && rest.level < 0.2 && hit.color == dim.color);
        s.brightness = 0.1;
        assert!(mix(Tone { level: 0.02, ..dim }, &beat, Zone::Left, true, &s, 1.0).level <= 0.1);
        s.react = React::Picture;
        assert_eq!(mix(dim, &beat, Zone::Left, true, &s, 1.0), dim);
        s.react = React::Sound;
        assert!(mix(dim, &beat, Zone::Left, true, &s, 1.0).level <= 0.1);
    }

    /// Hears what the PC plays for 5 seconds: cargo test real_sound -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_sound() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let (tx, rx) = watch::channel(Sound::default());
        let until = Instant::now() + Duration::from_secs(5);
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            listen(&tx, || Instant::now() < until).unwrap();
        });
        let mut best = [0.0f32; 3];
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
            best = [0, 1, 2].map(|i| best[i].max(rx.borrow().quick[i]));
        }
        println!("Strongest hits, low to high: {best:.2?}");
        assert!(best.iter().any(|b| *b > 0.3), "nothing was heard. Was something playing?");
    }
}
