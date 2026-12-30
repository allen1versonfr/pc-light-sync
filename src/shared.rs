//! What the window and the lights tell each other.
use crate::{
    Mode,
    color::{Tone, Tones, Zone},
    settings::Settings,
    sound::{self, Sound},
    setup::Setup,
};
use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// A bulb as the window shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Bulb {
    pub id: String,
    pub name: String,
    pub energizer: bool,
    /// From setup. The settings can say otherwise.
    pub zone: Zone,
    /// What it shows now, when it follows the screen.
    pub shown: Option<Tone>,
    pub status: String,
}

/// For adding the lights to Apple Home.
#[derive(Clone, Default)]
pub struct Pairing {
    pub qr: String,
    pub code: String,
    pub problem: String,
}

#[derive(Clone, Default)]
pub struct Updates {
    pub newer: Option<String>,
    pub busy: bool,
    pub message: String,
}

pub struct Shared {
    pub settings: watch::Sender<Settings>,
    pub mode: watch::Sender<Mode>,
    pub screen: watch::Receiver<Tones>,
    pub sound: watch::Receiver<Sound>,
    bulbs: Mutex<Vec<Bulb>>,
    pub setup: Mutex<Setup>,
    pub pairing: Mutex<Pairing>,
    pub updates: Mutex<Updates>,
    /// Why something isn't working, for the top of the window.
    pub problem: Mutex<String>,
    flash: Mutex<Option<(String, Instant)>>,
    /// Start again after quitting, for a new setup or version.
    pub restart: AtomicBool,
    /// The lights are put back and the app can go.
    pub finished: AtomicBool,
    pub runtime: tokio::runtime::Handle,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}

impl Shared {
    pub fn new(settings: Settings, runtime: tokio::runtime::Handle) -> Arc<Self> {
        let settings = watch::Sender::new(settings);
        let mode = watch::Sender::new(Mode::Sync);
        Arc::new(Self {
            screen: crate::screen::watch(settings.subscribe(), mode.subscribe()),
            sound: sound::watch(settings.subscribe(), mode.subscribe()),
            settings,
            mode,
            bulbs: Mutex::default(),
            setup: Mutex::default(),
            pairing: Mutex::default(),
            updates: Mutex::default(),
            problem: Mutex::default(),
            flash: Mutex::default(),
            restart: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            runtime,
        })
    }

    pub fn bulbs(&self) -> Vec<Bulb> {
        lock(&self.bulbs).clone()
    }

    pub fn add_bulb(&self, bulb: Bulb) {
        let mut bulbs = lock(&self.bulbs);
        match bulbs.iter_mut().find(|b| b.id == bulb.id) {
            Some(old) => *old = bulb,
            None => bulbs.push(bulb),
        }
    }

    pub fn update_bulb(&self, id: &str, change: impl FnOnce(&mut Bulb)) {
        if let Some(bulb) = lock(&self.bulbs).iter_mut().find(|b| b.id == id) {
            change(bulb);
        }
    }

    /// The colour the picture gives a bulb now, with the settings and any flashing applied.
    pub fn target(&self, id: &str, zone: Zone) -> Tone {
        let settings = self.settings.borrow();
        let bulb = settings.bulb(id);
        if self.flashing(id) {
            return PINK;
        }
        self.screen.borrow()[bulb.zone.unwrap_or(zone) as usize].adjusted(&settings, bulb.brightness)
    }

    /// Adds the sound to a colour from `target`, after easing, so beats stay sharp.
    pub fn with_sound(&self, tone: Tone, id: &str, zone: Zone, fast: bool) -> Tone {
        if self.flashing(id) {
            return tone;
        }
        let settings = self.settings.borrow();
        let bulb = settings.bulb(id);
        sound::mix(tone, &self.sound.borrow(), bulb.zone.unwrap_or(zone), fast, &settings, bulb.brightness)
    }

    /// Turns a bulb pink for a moment, to see which one it is.
    pub fn flash(&self, id: &str) {
        *lock(&self.flash) = Some((id.to_string(), Instant::now() + Duration::from_secs(3)));
    }

    pub fn flashing(&self, id: &str) -> bool {
        lock(&self.flash).as_ref().is_some_and(|(bulb, until)| bulb == id && Instant::now() < *until)
    }

    pub fn quit(&self, restart: bool) {
        self.restart.store(restart, Ordering::Relaxed);
        crate::set_mode(&self.mode, Mode::Quit);
    }
}

pub const PINK: Tone = Tone { color: [1.0, 0.0, 0.35], level: 1.0 };
