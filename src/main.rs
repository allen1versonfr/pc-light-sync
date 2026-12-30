mod color;
mod homekit;
mod hue;
mod log;
mod screen;
mod tuya;
mod update;

use anyhow::{Context, Result, bail};
use color::{ZONES, Zone};
use rustuya_tokio::Discovery;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{io::Write, time::Duration};
use tokio::{sync::watch, task::JoinSet};

/// What the lights should be doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Sync,
    Idle,
    Quit,
}

/// Quitting is final: a tap on the phone can't undo it.
fn set_mode(mode: &watch::Sender<Mode>, new: Mode) {
    mode.send_if_modified(|m| {
        let change = *m != new && *m != Mode::Quit;
        if change {
            *m = new;
        }
        change
    });
}

/// Saved as one entry in Windows' own password store. Updates have to keep reading what older versions saved, so give
/// every new field a default.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    hue: Option<hue::Hue>,
    bulbs: Vec<tuya::Bulb>,
}

fn entry() -> Result<keyring::Entry> {
    Ok(keyring::Entry::new("pc-light-sync", "setup")?)
}

impl Store {
    fn load() -> Result<Self> {
        match entry()?.get_secret() {
            Ok(bytes) => serde_json::from_slice(&bytes).context("The saved setup can't be read"),
            Err(keyring::Error::NoEntry) => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    fn save(&self) -> Result<()> {
        Ok(entry()?.set_secret(&serde_json::to_vec(self)?)?)
    }
}

/// Holds the log and the pairing with Apple Home.
fn folder() -> Result<std::path::PathBuf> {
    // Not in %APPDATA%: Windows hides files there that were made from inside some packaged apps.
    let folder = std::path::PathBuf::from(std::env::var_os("USERPROFILE").context("No user folder")?).join(".pc-light-sync");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

fn print_qr(text: &str) -> Result<()> {
    use qrcode::render::unicode::Dense1x2;
    let qr = qrcode::QrCode::new(text).map_err(|e| anyhow::anyhow!("Couldn't draw the QR code: {e}"))?;
    println!("{}", qr.render::<Dense1x2>().dark_color(Dense1x2::Light).light_color(Dense1x2::Dark).build());
    Ok(())
}

fn ask(question: &str) -> Result<String> {
    print!("{question} ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line)? == 0 {
        bail!("Setup needs a keyboard: run it in a terminal");
    }
    Ok(line.trim().to_string())
}

enum Place {
    Follow(Zone),
    Skip,
    NoLight,
}

fn ask_place(name: &str) -> Result<Place> {
    println!("\n\"{name}\" should be glowing pink. Where is it?");
    for (i, (_, label)) in ZONES.iter().enumerate() {
        println!("  {}  {label}", i + 1);
    }
    println!("  0  leave this bulb out\n  x  nothing lit up");
    loop {
        match ask(">")?.as_str() {
            "0" => return Ok(Place::Skip),
            "x" => return Ok(Place::NoLight),
            n => match n.parse::<usize>().ok().and_then(|n| ZONES.get(n.wrapping_sub(1))) {
                Some((zone, _)) => return Ok(Place::Follow(*zone)),
                None => println!("Type a number from 0 to {}, or x.", ZONES.len()),
            },
        }
    }
}

fn setup_hue(store: &mut Store) -> Result<()> {
    let mut bridge = match store.hue.clone().map(hue::Bridge::open) {
        Some(Ok(bridge)) if bridge.color_lights().is_ok() => bridge,
        _ => hue::register()?,
    };
    let mut placed = Vec::new();
    for light in bridge.color_lights()? {
        let before = bridge.state(&light.id)?;
        let pink = json!({"on": {"on": true}, "dimming": {"brightness": 100}, "color": {"xy": {"x": 0.38, "y": 0.16}}});
        let place = bridge.set(&light.id, pink).and_then(|()| ask_place(&light.name));
        bridge.set(&light.id, before)?;
        if let Place::Follow(zone) = place? {
            placed.push((light, zone));
        }
    }
    if placed.is_empty() {
        bail!("No Hue colour bulbs were chosen");
    }
    bridge.make_area(&placed)?;
    store.hue = Some(bridge.hue);
    store.save()?;
    crate::note!("\nHue is ready with {} bulbs.", placed.len());
    Ok(())
}

async fn setup_tuya(store: &mut Store) -> Result<()> {
    println!("\nEnergizer bulbs have to be in the Smart Life app. In that app: Me, the gear (top right), Account and Security, User Code.");
    let code = ask("Type your User Code (or just press Enter to skip):")?;
    if code.is_empty() {
        return Ok(());
    }
    let devices = tuya::login(&code)?;
    crate::note!("Smart Life has {} devices on this account.", devices.len());
    if devices.is_empty() {
        bail!("Add the bulbs to the Smart Life app first (not only the Energizer app), then run setup again");
    }
    let disco = Discovery::new()?;
    let mut bulbs = Vec::new();
    for d in devices {
        if !d.light {
            crate::note!("{}: not a light, left alone.", d.name);
            continue;
        }
        let mut music = true;
        loop {
            let live = match tuya::Live::open(&disco, &d.id, &d.key, music, Duration::from_secs(15)).await {
                Ok(live) => live,
                Err(e) => {
                    crate::note!("{}: {e:#}", d.name);
                    break;
                }
            };
            live.start().await?;
            live.show([1.0, 0.0, 0.6]).await?;
            let place = ask_place(&d.name);
            live.restore().await?;
            match place? {
                Place::Follow(zone) => {
                    bulbs.push(tuya::Bulb { id: d.id, key: d.key, name: d.name, zone, music });
                    break;
                }
                Place::NoLight if music => {
                    println!("Trying another way...");
                    music = false;
                }
                _ => break,
            }
        }
    }
    if bulbs.is_empty() {
        bail!("No Energizer bulbs were chosen. The lines above say why for each device");
    }
    crate::note!("\nEnergizer is ready with {} bulbs.", bulbs.len());
    store.bulbs = bulbs;
    store.save()
}

async fn setup() -> Result<Store> {
    let mut store = Store::load()?;
    if let Err(e) = setup_hue(&mut store) {
        crate::note!("\nHue isn't set up: {e:#}");
    }
    if let Err(e) = setup_tuya(&mut store).await {
        crate::note!("\nEnergizer isn't set up: {e:#}");
    }
    Ok(store)
}

async fn scan() -> Result<()> {
    for (id, ip) in hue::find()? {
        println!("Hue Bridge   {ip}  {id}");
    }
    println!("Listening 15 seconds for Tuya devices...");
    for d in Discovery::new()?.scan(Duration::from_secs(15)).await {
        println!("Tuya device  {}  {}  protocol {:?}", d.ip, d.id, d.version);
    }
    Ok(())
}

async fn run(store: Store) -> Result<()> {
    if store.hue.is_none() && store.bulbs.is_empty() {
        bail!("No bulbs are set up yet. Run: pc-light-sync setup");
    }
    let screen = screen::watch();
    let (mode, watcher) = watch::channel(Mode::Sync);
    let mut jobs = JoinSet::new();
    if let Some(hue) = store.hue {
        let (screen, watcher) = (screen.clone(), watcher.clone());
        jobs.spawn(async move { hue::Bridge::open(hue)?.sync(screen, watcher).await });
    }
    let mut phone_bulbs = Vec::new();
    if !store.bulbs.is_empty() {
        let disco = Discovery::new()?;
        for bulb in store.bulbs {
            let state = watch::Sender::new(homekit::Phone::default());
            phone_bulbs.push(homekit::PhoneBulb { id: bulb.id.clone(), name: bulb.name.clone(), state: state.clone() });
            jobs.spawn(tuya::sync(bulb, disco.clone(), screen.clone(), watcher.clone(), state));
        }
    }
    let folder = folder()?;
    update::watch();
    let home = mode.clone();
    tokio::spawn(async move {
        if let Err(e) = homekit::serve(&folder, phone_bulbs, home).await {
            crate::note!("Apple Home isn't available: {e:#}");
        }
    });
    crate::note!("Syncing. Press Ctrl+C to stop and put the lights back.");
    let mut close = tokio::signal::windows::ctrl_close()?;
    let mut quit = std::pin::pin!(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = close.recv() => {}
        }
    });
    let mut stopping = false;
    loop {
        tokio::select! {
            _ = &mut quit, if !stopping => {
                stopping = true;
                set_mode(&mode, Mode::Quit);
            }
            job = jobs.join_next() => match job {
                Some(done) => if let Err(e) = done? {
                    crate::note!("Stopped: {e:#}");
                },
                None => return Ok(()),
            },
        }
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let command = std::env::args().nth(1);
    // Before anything else, because an update asks a new version this to see whether it starts.
    if command.as_deref() == Some("version") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    if let Ok(folder) = folder() {
        log::start(&folder.join("log.txt"));
    }
    log::write(&format!("==== Version {}, {}", env!("CARGO_PKG_VERSION"), command.as_deref().unwrap_or("sync")));
    match start(command.as_deref()).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            crate::note!("Error: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn start(command: Option<&str>) -> Result<()> {
    match command {
        Some("update") => update::install(),
        Some("undo-update") => update::undo(),
        Some("log") => {
            let path = folder()?.join("log.txt");
            println!("{}\n\n{}", path.display(), log::newest(&path, 40)?);
            Ok(())
        }
        Some("scan") => scan().await,
        Some("setup") => setup().await.map(drop),
        Some("setup-energizer") => setup_tuya(&mut Store::load()?).await,
        None => {
            let mut store = Store::load()?;
            if store.hue.is_none() && store.bulbs.is_empty() {
                store = setup().await?;
            }
            run(store).await
        }
        _ => bail!("Use: pc-light-sync [scan | setup | setup-energizer | update | undo-update | log | version]. With no word it syncs, after setup the first time."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What version 0.1 saved. If this stops loading, an update would lose people's setup.
    #[test]
    fn setup_from_the_first_version_still_loads() {
        let old = r#"{"hue":{"bridge":"b","username":"u","client_key":"00ff","area":"a","channels":[[0,"RightTop"],[1,"Left"]],"lights":["l"]},
            "bulbs":[{"id":"i","key":"k","name":"n","zone":"Middle","music":true}]}"#;
        let store: Store = serde_json::from_str(old).unwrap();
        assert_eq!(store.hue.unwrap().channels, [(0, Zone::RightTop), (1, Zone::Left)]);
        assert_eq!((store.bulbs.len(), store.bulbs[0].zone), (1, Zone::Middle));
        assert!(serde_json::from_str::<Store>("{}").unwrap().hue.is_none());
    }

    #[test]
    fn quitting_is_final() {
        let mode = watch::Sender::new(Mode::Sync);
        set_mode(&mode, Mode::Quit);
        set_mode(&mode, Mode::Sync);
        assert_eq!(*mode.borrow(), Mode::Quit);
    }
}
