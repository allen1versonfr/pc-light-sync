mod color;
mod hue;
mod screen;
mod tuya;

use anyhow::{Context, Result, bail};
use color::{ZONES, Zone};
use rustuya_tokio::Discovery;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{io::Write, time::Duration};
use tokio::{sync::watch, task::JoinSet};

/// Saved as one entry in Windows' own password store.
#[derive(Default, Serialize, Deserialize)]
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
    println!("\nHue is ready with {} bulbs.", placed.len());
    Ok(())
}

async fn setup_tuya(store: &mut Store) -> Result<()> {
    println!("\nEnergizer bulbs have to be in the Smart Life app. In that app: Me, the gear (top right), Account and Security, User Code.");
    let code = ask("Type your User Code (or just press Enter to skip):")?;
    if code.is_empty() {
        return Ok(());
    }
    let devices = tuya::login(&code)?;
    println!("Smart Life has {} devices on this account.", devices.len());
    if devices.is_empty() {
        bail!("Add the bulbs to the Smart Life app first (not only the Energizer app), then run setup again");
    }
    let disco = Discovery::new()?;
    let mut bulbs = Vec::new();
    for d in devices {
        if !d.light {
            println!("{}: not a light, left alone.", d.name);
            continue;
        }
        let mut music = true;
        loop {
            let live = match tuya::Live::open(&disco, &d.id, &d.key, music, Duration::from_secs(15)).await {
                Ok(live) => live,
                Err(e) => {
                    println!("{}: {e:#}", d.name);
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
    println!("\nEnergizer is ready with {} bulbs.", bulbs.len());
    store.bulbs = bulbs;
    store.save()
}

async fn setup() -> Result<Store> {
    let mut store = Store::load()?;
    if let Err(e) = setup_hue(&mut store) {
        println!("\nHue isn't set up: {e:#}");
    }
    if let Err(e) = setup_tuya(&mut store).await {
        println!("\nEnergizer isn't set up: {e:#}");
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
    let (stop, stopped) = watch::channel(false);
    let mut jobs = JoinSet::new();
    if let Some(hue) = store.hue {
        let (screen, stopped) = (screen.clone(), stopped.clone());
        jobs.spawn(async move { hue::Bridge::open(hue)?.sync(screen, stopped).await });
    }
    if !store.bulbs.is_empty() {
        let disco = Discovery::new()?;
        for bulb in store.bulbs {
            jobs.spawn(tuya::sync(bulb, disco.clone(), screen.clone(), stopped.clone()));
        }
    }
    println!("Syncing. Press Ctrl+C to stop and put the lights back.");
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
                stop.send_replace(true);
            }
            job = jobs.join_next() => match job {
                Some(done) => if let Err(e) = done? {
                    eprintln!("Stopped: {e:#}");
                },
                None => return Ok(()),
            },
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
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
        _ => bail!("Use: pc-light-sync [scan | setup | setup-energizer]. With no word it syncs, after setup the first time."),
    }
}
