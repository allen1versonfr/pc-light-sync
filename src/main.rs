// Windows opens no console with the window. The commands below use the one they were typed in.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod color;
mod homekit;
mod hue;
mod log;
mod screen;
mod settings;
mod setup;
mod shared;
mod sound;
mod tuya;
mod ui;
mod update;
mod windows_session;

use anyhow::{Context, Result, bail};
use rustuya_tokio::Discovery;
use serde::{Deserialize, Serialize};
use shared::{Shared, lock};
use std::{process::ExitCode, sync::Arc, sync::atomic::Ordering, time::Duration};
use tokio::{sync::watch, task::JoinSet};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
        System::{
            Console::{ATTACH_PARENT_PROCESS, AttachConsole},
            Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
        },
    },
    core::w,
};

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

/// Holds the settings, the log and the pairing with Apple Home.
fn folder() -> Result<std::path::PathBuf> {
    // Not in %APPDATA%: Windows hides files there that were made from inside some packaged apps.
    let folder = std::path::PathBuf::from(std::env::var_os("USERPROFILE").context("No user folder")?).join(".pc-light-sync");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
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

/// Runs `job` again after a pause each time it fails, until the app quits.
async fn keep_going<F: Future<Output = Result<()>>>(shared: &Shared, name: &str, job: impl Fn() -> F) {
    while *shared.mode.borrow() != Mode::Quit {
        let Err(e) = job().await else { return };
        note!("{name}: {e:#}. Trying again in 15 seconds.");
        *lock(&shared.problem) = format!("{name}: {e:#}.");
        let mut mode = shared.mode.subscribe();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
            _ = mode.wait_for(|m| *m == Mode::Quit) => {}
        }
        lock(&shared.problem).clear();
    }
}

/// Everything but the window. Ends when the app quits and the lights are put back.
async fn engine(shared: &Arc<Shared>) -> Result<()> {
    #[cfg(debug_assertions)]
    if std::env::var_os("PC_LIGHT_SYNC_PRETEND").is_some() {
        return pretend(shared).await;
    }
    let store = Store::load()?;
    let mut jobs = JoinSet::new();
    if let Some(hue) = store.hue {
        let shared = shared.clone();
        jobs.spawn(async move { keep_going(&shared, "Hue", || async { hue::Bridge::open(hue.clone())?.sync(&shared).await }).await });
    }
    let mut phone_bulbs = Vec::new();
    if !store.bulbs.is_empty() {
        let disco = Discovery::new()?;
        for bulb in store.bulbs {
            let state = watch::Sender::new(homekit::Phone::default());
            phone_bulbs.push(homekit::PhoneBulb { id: bulb.id.clone(), name: bulb.name.clone(), state: state.clone() });
            let (shared, disco) = (shared.clone(), disco.clone());
            jobs.spawn(async move {
                keep_going(&shared, &bulb.name, || tuya::sync(bulb.clone(), disco.clone(), &shared, state.clone())).await;
            });
        }
    }
    let home = shared.clone();
    tokio::spawn(async move {
        let served = async { homekit::serve(&folder()?, phone_bulbs, &home).await };
        if let Err(e) = served.await {
            note!("Apple Home isn't available: {e:#}");
            lock(&home.pairing).problem = format!("{e:#}");
        }
    });
    while let Some(done) = jobs.join_next().await {
        done?;
    }
    Ok(())
}

/// Bulbs that only exist in the window, for trying it without touching the real ones.
#[cfg(debug_assertions)]
async fn pretend(shared: &Arc<Shared>) -> Result<()> {
    use shared::Bulb;
    let bulbs = color::ZONES.map(|(zone, _)| {
        let energizer = matches!(zone, color::Zone::Middle | color::Zone::Left);
        Bulb { id: format!("{zone:?}"), name: format!("Pretend {zone:?}"), energizer, zone, shown: None, status: "Not syncing".into() }
    });
    bulbs.iter().for_each(|b| shared.add_bulb(b.clone()));
    // The example from Apple's own kit.
    *lock(&shared.pairing) = shared::Pairing { qr: "X-HM://0071WK4SM7OSX".into(), code: "518-08-582".into(), problem: String::new() };
    while *shared.mode.borrow() != Mode::Quit {
        for b in &bulbs {
            let shown = (*shared.mode.borrow() == Mode::Sync).then(|| shared.with_sound(shared.target(&b.id, b.zone), &b.id, b.zone, true));
            shared.update_bulb(&b.id, |b| b.shown = shown);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(())
}

fn window(hidden: bool) -> Result<()> {
    let first = unsafe {
        let event = CreateEventW(None, false, false, w!("Local\\pc-light-sync-show"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Already running: that one shows its window.
            return Ok(SetEvent(event)?);
        }
        event
    };
    let runtime = tokio::runtime::Runtime::new()?;
    let shared = Shared::new(settings::load(), runtime.handle().clone());
    runtime.spawn(settings::keep(shared.settings.subscribe()));
    runtime.spawn(windows_session::watch_lock(shared.clone()));
    update::watch(&shared);
    // The app may have been moved to another folder since.
    #[cfg(not(debug_assertions))]
    if windows_session::starts_with_windows() {
        let _ = windows_session::start_with_windows(true);
    }

    let (pixels, side) = ui::icon();
    let size = ui::size(shared.settings.borrow().show_room);
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size(size)
        .with_min_inner_size([380.0, 420.0])
        .with_active(!hidden)
        .with_icon(eframe::egui::IconData { rgba: pixels, width: side, height: side });
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    let app = shared.clone();
    let done = eframe::run_native(
        "PC Light Sync",
        options,
        Box::new(move |cc| {
            let (ctx, event) = (cc.egui_ctx.clone(), first.0 as usize);
            std::thread::spawn(move || {
                while unsafe { WaitForSingleObject(HANDLE(event as *mut _), INFINITE) }.0 == 0 {
                    ui::ask_to_show(&ctx);
                }
            });
            let (ctx, shared) = (cc.egui_ctx.clone(), app.clone());
            app.runtime.spawn(async move {
                if let Err(e) = engine(&shared).await {
                    note!("Stopped: {e:#}");
                    *lock(&shared.problem) = format!("{e:#}.");
                }
                let _ = shared.mode.subscribe().wait_for(|m| *m == Mode::Quit).await;
                shared.finished.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            });
            Ok(Box::new(ui::Window::new(cc, app, folder()?, hidden)))
        }),
    );
    if let Err(e) = done {
        bail!("The window couldn't open: {e}");
    }
    settings::save(&shared.settings.borrow())?;
    runtime.shutdown_timeout(Duration::from_secs(1));
    if shared.restart.load(Ordering::Relaxed) {
        // Or the new one would think this one is still running.
        unsafe { CloseHandle(first)? };
        std::process::Command::new(std::env::current_exe()?).spawn()?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let command = std::env::args().nth(1);
    if command.as_deref().is_some_and(|c| c != "hidden") {
        // Fails when there is no console, and then nobody is reading either.
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    // Before anything else, because an update asks a new version this to see whether it starts.
    if command.as_deref() == Some("version") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if let Ok(folder) = folder() {
        log::start(&folder.join("log.txt"));
    }
    log::write(&format!("==== Version {}, {}", env!("CARGO_PKG_VERSION"), command.as_deref().unwrap_or("window")));
    match start(command.as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            note!("Error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn start(command: Option<&str>) -> Result<()> {
    match command {
        None => window(false),
        // How Windows starts it at sign-in.
        Some("hidden") => window(true),
        Some("update") => update::install().map(|text| note!("{text}")),
        Some("undo-update") => update::undo().map(|text| note!("{text}")),
        Some("log") => {
            let path = folder()?.join("log.txt");
            println!("{}\n\n{}", path.display(), log::newest(&path, 40)?);
            Ok(())
        }
        Some("scan") => tokio::runtime::Runtime::new()?.block_on(scan()),
        _ => bail!("Use: pc-light-sync [scan | update | undo-update | log | version]. With no word it opens the window."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use color::Zone;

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
