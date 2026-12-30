//! What can be changed in the window. Saved next to the log, away from the exe, so updates keep it.
use crate::color::Zone;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
use tokio::sync::watch;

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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BulbSettings {
    pub zone: Option<Zone>,
    /// 0 to 1.
    pub brightness: f32,
    /// For Energizer bulbs that ignore the usual fast colour commands.
    pub plain: bool,
}

impl Default for BulbSettings {
    fn default() -> Self {
        Self { zone: None, brightness: 1.0, plain: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The name of one screen, or empty for all of them.
    pub screen: String,
    /// 0 to 1.
    pub brightness: f32,
    /// How far dark scenes are lifted, 0 to 1.
    pub lift: f32,
    /// Colour strength, 0 to 2. 1 is as on the screen.
    pub color: f32,
    pub speed: Speed,
    pub look_for_updates: bool,
    pub show_room: bool,
    pub bulbs: BTreeMap<String, BulbSettings>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            screen: String::new(),
            brightness: 1.0,
            lift: 0.6,
            color: 1.0,
            speed: Speed::Normal,
            look_for_updates: true,
            show_room: true,
            bulbs: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn bulb(&self, id: &str) -> BulbSettings {
        self.bulbs.get(id).cloned().unwrap_or_default()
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
    fn faster_speeds_go_further() {
        assert!(Speed::Calm.step(40) < Speed::Normal.step(40) && Speed::Normal.step(40) < Speed::Fast.step(40));
        assert!(Speed::Fast.step(250) < 1.0);
    }
}
