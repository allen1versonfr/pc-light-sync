//! What can be changed in the window. Saved next to the log, away from the exe, so updates keep it.
use crate::color::Zone;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
use tokio::sync::watch;

/// What the lights react to.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum React {
    Picture,
    Both,
    Sound,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Speed {
    Calm,
    Normal,
    Fast,
}

impl Speed {
    /// How much of the way to the new colour a bulb goes in a tick of `ms`.
    pub fn step(self, ms: u64) -> f32 {
        let settle: f32 = match self {
            Self::Calm => 700.0,
            Self::Normal => 180.0,
            Self::Fast => 50.0,
        };
        1.0 - (-(ms as f32) / settle).exp()
    }
}

/// Across and down the room seen from above, each 0 to 1. The wall behind the screens is at the top.
pub type Place = [f32; 2];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BulbSettings {
    pub zone: Option<Zone>,
    /// Where it was dragged to in the room.
    pub place: Option<Place>,
    /// 0 to 1.
    pub brightness: f32,
    /// For Energizer bulbs that ignore the usual fast colour commands.
    pub plain: bool,
}

impl Default for BulbSettings {
    fn default() -> Self {
        Self { zone: None, place: None, brightness: 1.0, plain: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The name of one screen, or empty for all of them.
    pub screen: String,
    /// Every bulb shows the main colour of the whole screen, and not of its own part.
    pub whole: bool,
    /// 0 to 1.
    pub brightness: f32,
    /// How far dark scenes are lifted, 0 to 1.
    pub lift: f32,
    /// Colour strength, 0 to 2. 1 is as on the screen.
    pub color: f32,
    pub speed: Speed,
    pub react: React,
    /// How much sound changes the brightness when both are used, 0 to 1.
    pub sound: f32,
    pub pause_on_lock: bool,
    pub look_for_updates: bool,
    pub show_room: bool,
    /// Width and depth in feet.
    pub room: [f32; 2],
    /// How the drawing is turned, in quarter turns clockwise.
    pub turn: u8,
    /// Where screens were dragged to, by name.
    pub screens: BTreeMap<String, Place>,
    pub bulbs: BTreeMap<String, BulbSettings>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            screen: String::new(),
            whole: false,
            brightness: 1.0,
            lift: 0.6,
            color: 1.0,
            speed: Speed::Normal,
            react: React::Picture,
            sound: 0.6,
            pause_on_lock: true,
            look_for_updates: true,
            show_room: true,
            room: [11.0, 12.0],
            turn: 0,
            screens: BTreeMap::new(),
            bulbs: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn bulb(&self, id: &str) -> BulbSettings {
        self.bulbs.get(id).cloned().unwrap_or_default()
    }

    /// Where a screen stands. `index` counts from the left as Windows has them, which is used until it is dragged.
    pub fn screen_place(&self, name: &str, index: usize, count: usize) -> Place {
        let middle = (count as f32 - 1.0) / 2.0;
        self.screens.get(name).copied().unwrap_or([0.5 + (index as f32 - middle) * 0.22, 0.25])
    }

    /// The indexes of the screens, given as Windows has them, from left to right in the room.
    pub fn left_to_right(&self, names: &[&str]) -> Vec<usize> {
        let mut order: Vec<_> = (0..names.len()).collect();
        order.sort_by(|a, b| {
            let x = |i: usize| self.screen_place(names[i], i, names.len())[0];
            x(*a).total_cmp(&x(*b))
        });
        order
    }
}

fn path() -> Result<PathBuf> {
    Ok(crate::folder()?.join("settings.json"))
}

pub fn load() -> Settings {
    let Ok(path) = path() else { return Settings::default() };
    let Ok(bytes) = std::fs::read(&path) else { return Settings::default() };
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        crate::note!("The settings can't be read, so the usual ones are used: {e}");
        let _ = std::fs::rename(&path, path.with_extension("broken.json"));
        Settings::default()
    })
}

pub fn save(settings: &Settings) -> Result<()> {
    // Written beside it first: a power cut halfway must not lose the settings.
    let new = path()?.with_extension("new.json");
    std::fs::write(&new, serde_json::to_vec_pretty(settings)?)?;
    Ok(std::fs::rename(new, path()?)?)
}

/// Saves changes, at most once a second, as a slider changes many times.
pub async fn keep(mut settings: watch::Receiver<Settings>) {
    while settings.changed().await.is_ok() {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let now = settings.borrow_and_update().clone();
        if let Err(e) = save(&now) {
            crate::note!("The settings couldn't be saved: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_settings_get_their_usual_value() {
        let s: Settings = serde_json::from_str(r#"{"screen":"A","bulbs":{"x":{"zone":"Left"}}}"#).unwrap();
        assert_eq!((s.screen.as_str(), s.lift, s.bulb("x").brightness), ("A", 0.6, 1.0));
        assert_eq!(s.bulb("x").zone, Some(Zone::Left));
        assert_eq!(s.bulb("unknown"), BulbSettings::default());
    }

    #[test]
    fn dragged_screens_change_order() {
        let mut s = Settings::default();
        assert_eq!(s.left_to_right(&["A", "B", "C"]), [0, 1, 2]);
        s.screens.insert("A".into(), [0.9, 0.2]);
        assert_eq!(s.left_to_right(&["A", "B", "C"]), [1, 2, 0]);
        assert_eq!(s.left_to_right(&["A"]), [0]);
    }

    #[test]
    fn faster_speeds_go_further() {
        assert!(Speed::Calm.step(40) < Speed::Normal.step(40) && Speed::Normal.step(40) < Speed::Fast.step(40));
        assert!(Speed::Fast.step(250) < 1.0);
    }
}
