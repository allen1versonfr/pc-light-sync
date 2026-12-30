//! Finding bulbs and choosing which ones to use, driven by the window.
use crate::{
    Mode, Store, color::Zone, hue, set_mode,
    shared::{Shared, lock},
    tuya,
};
use anyhow::{Result, bail};
use rustuya_tokio::Discovery;
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[derive(Clone, PartialEq)]
pub struct Found {
    pub id: String,
    pub name: String,
    /// None: not used.
    pub zone: Option<Zone>,
}

/// What stays open while the person chooses.
#[derive(Clone)]
pub enum Source {
    Hue(Arc<hue::Bridge>),
    Tuya(Arc<Vec<tuya::CloudDevice>>, Discovery),
}

#[derive(Clone, Default)]
pub enum Setup {
    #[default]
    None,
    Working(String),
    Scan(String),
    Choose(Source, Vec<Found>),
    Failed(String),
}

fn say(shared: &Shared, step: Setup) {
    *lock(&shared.setup) = step;
}

fn cancelled(shared: &Shared) -> bool {
    matches!(*lock(&shared.setup), Setup::None)
}

/// Leaves setup, and goes back to what the lights did before.
pub fn close(shared: &Shared) {
    say(shared, Setup::None);
    set_mode(&shared.mode, Mode::Sync);
}

fn start(shared: &Arc<Shared>, text: &str, work: impl FnOnce(&Shared) -> Result<Setup> + Send + 'static) {
    say(shared, Setup::Working(text.into()));
    // The bulbs have to be free to flash.
    set_mode(&shared.mode, Mode::Idle);
    let shared = shared.clone();
    std::thread::spawn(move || {
        let end = work(&shared).unwrap_or_else(|e| {
            crate::note!("Setup: {e:#}");
            Setup::Failed(format!("{e:#}"))
        });
        if !cancelled(&shared) {
            say(&shared, end);
        }
    });
}

pub fn hue(shared: &Arc<Shared>) {
    start(shared, "Looking for the Hue Bridge...", |shared| {
        let saved = Store::load()?.hue;
        let known: Vec<_> = shared.bulbs().into_iter().filter(|b| !b.energizer).collect();
        let bridge = match saved.map(hue::Bridge::open) {
            Some(Ok(bridge)) if bridge.color_lights().is_ok() => bridge,
            _ => hue::register(
                || say(shared, Setup::Working("Press the round button on top of the Hue Bridge now.".into())),
                || cancelled(shared),
            )?,
        };
        let found: Vec<_> = bridge
            .color_lights()?
            .into_iter()
            .map(|l| Found { zone: zone_of(shared, known.iter().find(|b| b.id == l.id).map(|b| (&b.id, b.zone))), id: l.id, name: l.name })
            .collect();
        if found.is_empty() {
            bail!("The Hue Bridge has no colour bulbs");
        }
        Ok(Setup::Choose(Source::Hue(Arc::new(bridge)), found))
    });
}

fn zone_of(shared: &Shared, known: Option<(&String, Zone)>) -> Option<Zone> {
    known.map(|(id, zone)| shared.settings.borrow().bulb(id).zone.unwrap_or(zone))
}

pub fn energizer(shared: &Arc<Shared>, code: String) {
    start(shared, "Asking Smart Life for a code to scan...", move |shared| {
        let known = Store::load()?.bulbs;
        let devices = tuya::login(code.trim(), |qr| say(shared, Setup::Scan(qr)), || cancelled(shared))?;
        crate::note!("Smart Life has {} devices on this account.", devices.len());
        let devices: Vec<_> = devices.into_iter().filter(|d| d.light).collect();
        if devices.is_empty() {
            bail!("This Smart Life account has no lights. Add the bulbs to the Smart Life app first, not only to the Energizer app");
        }
        let found = devices
            .iter()
            .map(|d| Found {
                id: d.id.clone(),
                name: d.name.clone(),
                zone: zone_of(shared, known.iter().find(|b| b.id == d.id).map(|b| (&b.id, b.zone))),
            })
            .collect();
        let _guard = shared.runtime.enter();
        Ok(Setup::Choose(Source::Tuya(Arc::new(devices), Discovery::new()?), found))
    });
}

/// Makes a found bulb pink for a moment.
pub fn flash(shared: &Arc<Shared>, source: Source, id: String) {
    let runtime = shared.runtime.clone();
    let work = async move {
        match source {
            Source::Hue(bridge) => {
                let before = bridge.state(&id)?;
                bridge.set(&id, json!({"on": {"on": true}, "dimming": {"brightness": 100}, "color": {"xy": {"x": 0.38, "y": 0.16}}}))?;
                tokio::time::sleep(Duration::from_secs(2)).await;
                bridge.set(&id, before)
            }
            Source::Tuya(devices, disco) => {
                let Some(d) = devices.iter().find(|d| d.id == id) else { return Ok(()) };
                // Plain commands work on every bulb. The fast ones don't.
                let live = tuya::Live::open(&disco, &d.id, &d.key, false, Duration::from_secs(12)).await?;
                live.start().await?;
                live.show(crate::shared::PINK).await?;
                tokio::time::sleep(Duration::from_secs(2)).await;
                live.restore().await
            }
        }
    };
    runtime.spawn(async move {
        if let Err(e) = work.await {
            crate::note!("A bulb couldn't be flashed: {e:#}");
        }
    });
}

/// Saves the chosen bulbs and starts the app again with them.
pub fn finish(shared: &Arc<Shared>, source: Source, found: Vec<Found>) {
    start(shared, "Saving...", move |shared| {
        let chosen: Vec<_> = found.iter().filter_map(|f| Some((f, f.zone?))).collect();
        if chosen.is_empty() {
            bail!("No bulbs were chosen, so nothing changed");
        }
        let mut store = Store::load()?;
        match source {
            Source::Hue(bridge) => {
                let lights: Vec<_> = bridge
                    .color_lights()?
                    .into_iter()
                    .filter_map(|l| chosen.iter().find(|(f, _)| f.id == l.id).map(|(_, zone)| *zone).map(|zone| (l, zone)))
                    .collect();
                store.hue = Some(bridge.make_area(&lights)?);
            }
            Source::Tuya(devices, _) => {
                let old = std::mem::take(&mut store.bulbs);
                store.bulbs = chosen
                    .iter()
                    .filter_map(|(f, zone)| {
                        let d = devices.iter().find(|d| d.id == f.id)?;
                        let music = old.iter().find(|b| b.id == d.id).is_none_or(|b| b.music);
                        Some(tuya::Bulb { id: d.id.clone(), key: d.key.clone(), name: d.name.clone(), zone: *zone, music })
                    })
                    .collect();
            }
        }
        store.save()?;
        shared.settings.send_modify(|s| {
            for (f, zone) in &chosen {
                if let Some(bulb) = s.bulbs.get_mut(&f.id) {
                    bulb.zone = Some(*zone);
                }
            }
        });
        crate::settings::save(&shared.settings.borrow())?;
        crate::note!("Setup saved with {} bulbs.", chosen.len());
        shared.quit(true);
        Ok(Setup::Working("Starting again with your bulbs...".into()))
    });
}
