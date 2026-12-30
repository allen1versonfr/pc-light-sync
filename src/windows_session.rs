//! Starting with Windows, and knowing when the PC is locked.
use crate::{Mode, set_mode, shared::Shared};
use anyhow::Result;
use std::{sync::Arc, time::Duration};
use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::{
            Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW},
            RemoteDesktop::{WTS_CURRENT_SESSION, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx},
        },
    },
    core::{PCWSTR, PWSTR, w},
};

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("PC Light Sync");

pub fn starts_with_windows() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

pub fn start_with_windows(on: bool) -> Result<()> {
    unsafe {
        if on {
            let command = format!("\"{}\" hidden", std::env::current_exe()?.display());
            let wide: Vec<u16> = command.encode_utf16().chain([0]).collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(wide.as_ptr() as _), wide.len() as u32 * 2).ok()?;
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME).ok()?;
        }
    }
    Ok(())
}

/// None when Windows doesn't say.
fn locked() -> Option<bool> {
    unsafe {
        let (mut data, mut size) = (PWSTR::null(), 0);
        WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut data, &mut size).ok()?;
        let flags = (size as usize >= size_of::<WTSINFOEXW>()).then(|| (*(data.0 as *const WTSINFOEXW)).Data.WTSInfoExLevel1.SessionFlags);
        WTSFreeMemory(data.0 as _);
        // 0 is locked and 1 is not.
        flags.filter(|f| matches!(f, 0 | 1)).map(|f| f == 0)
    }
}

/// What to do when the PC is locked or not. `paused` says whether the lock is why the lights don't follow.
fn step(locked: bool, wanted: bool, mode: Mode, paused: &mut bool) -> Option<Mode> {
    if locked && wanted && mode == Mode::Sync {
        *paused = true;
        return Some(Mode::Idle);
    }
    if !locked && std::mem::take(paused) && mode == Mode::Idle {
        return Some(Mode::Sync);
    }
    None
}

/// Puts the lights back while the PC is locked.
pub async fn watch_lock(shared: Arc<Shared>) {
    let mut paused = false;
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let Some(locked) = locked() else { continue };
        let (wanted, mode) = (shared.settings.borrow().pause_on_lock, *shared.mode.borrow());
        if let Some(mode) = step(locked, wanted, mode, &mut paused) {
            crate::note!("{}", if locked { "The PC is locked: lights put back." } else { "The PC is unlocked: following again." });
            set_mode(&shared.mode, mode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locking_pauses_and_unlocking_resumes() {
        let mut paused = false;
        assert_eq!(step(false, true, Mode::Sync, &mut paused), None);
        assert_eq!(step(true, true, Mode::Sync, &mut paused), Some(Mode::Idle));
        assert_eq!(step(true, true, Mode::Idle, &mut paused), None);
        assert_eq!(step(false, true, Mode::Idle, &mut paused), Some(Mode::Sync));
        // Switched off by hand before the lock: stays off.
        assert_eq!(step(true, true, Mode::Idle, &mut paused), None);
        assert_eq!(step(false, true, Mode::Idle, &mut paused), None);
        assert_eq!(step(true, false, Mode::Sync, &mut paused), None);
    }

    #[test]
    fn windows_says_whether_it_is_locked() {
        // A build server has no session to lock.
        if std::env::var_os("CI").is_none() {
            assert!(locked().is_some());
        }
    }
}
