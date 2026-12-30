//! Updates from GitHub Releases, by Vidocq's rules: checked by SHA-256, tried before it's used, the old version kept.
//! Settings are stored away from the exe, so replacing it never touches them.
use crate::note;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const REPOSITORY: &str = "allen1versonfr/pc-light-sync";
const EXE: &str = "pc-light-sync.exe";
const LARGEST: u64 = 128 * 1024 * 1024;
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// The API and the download pages. Debug builds can point both at a local test server.
fn servers() -> (String, String, bool) {
    #[cfg(debug_assertions)]
    if let Ok(server) = std::env::var("PC_LIGHT_SYNC_TEST_SERVER") {
        return (server.clone(), server, false);
    }
    (format!("https://api.github.com/repos/{REPOSITORY}"), format!("https://github.com/{REPOSITORY}"), true)
}

fn agent(https_only: bool) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(https_only)
        .user_agent(concat!("pc-light-sync/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(Duration::from_secs(15 * 60)))
        .build()
        .into()
}

fn version(tag: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = tag.strip_prefix('v')?.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// The version and size of a finished release that has both files.
fn parse(release: &Value) -> Option<([u32; 3], u64)> {
    let assets = release["assets"].as_array()?;
    let asset = |name: &str| assets.iter().find(|a| a["name"] == name);
    asset(&format!("{EXE}.sha256"))?;
    let size = asset(EXE)?["size"].as_u64().filter(|s| (2..=LARGEST).contains(s))?;
    (release["draft"] == false && release["prerelease"] == false).then_some(())?;
    Some((version(release["tag_name"].as_str()?)?, size))
}

fn checksum(text: &str) -> Option<String> {
    let mut words = text.split_whitespace();
    let (hex, file) = (words.next()?, words.next()?);
    let good = hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) && file.trim_start_matches('*') == EXE && words.next().is_none();
    good.then(|| hex.to_lowercase())
}

/// The newest release, if it is newer than this app.
fn newer() -> Result<Option<([u32; 3], u64)>> {
    let (api, _, https) = servers();
    let release: Value = match agent(https).get(format!("{api}/releases/latest")).call() {
        Ok(mut reply) => reply.body_mut().read_json()?,
        Err(ureq::Error::StatusCode(404)) => bail!("GitHub shows no releases for this app"),
        Err(ureq::Error::StatusCode(403 | 429)) => bail!("GitHub is busy. Try again in an hour"),
        Err(e) => return Err(e).context("GitHub could not be reached"),
    };
    let found = parse(&release).context("The newest version on GitHub is missing its files. Try again later")?;
    Ok((Some(found.0) > version(concat!("v", env!("CARGO_PKG_VERSION")))).then_some(found))
}

fn beside(exe: &Path, name: &str) -> PathBuf {
    exe.with_file_name(format!("pc-light-sync-{name}.exe"))
}

/// Puts `new` in the place of `exe` and keeps the old one as `kept`. Windows lets a running exe be renamed.
fn swap(exe: &Path, new: &Path, kept: &Path) -> Result<()> {
    if kept.exists() {
        fs::remove_file(kept).context("The previous version is still running. Close it first")?;
    }
    fs::rename(exe, kept)?;
    if let Err(e) = fs::rename(new, exe) {
        fs::rename(kept, exe).context("The old version couldn't be put back: rename pc-light-sync-previous.exe yourself")?;
        return Err(e).context("The new version couldn't be put in place, so nothing changed");
    }
    Ok(())
}

fn fetch(new: &Path, [a, b, c]: [u32; 3], size: u64) -> Result<()> {
    let (_, site, https) = servers();
    let agent = agent(https);
    let base = format!("{site}/releases/download/v{a}.{b}.{c}/{EXE}");
    let expected = checksum(&agent.get(format!("{base}.sha256")).call()?.body_mut().read_to_string()?).context("The checksum file is malformed")?;
    let mut bytes = Vec::new();
    agent.get(&base).call()?.body_mut().as_reader().take(size + 1).read_to_end(&mut bytes).context("The download stopped. Try again")?;
    if bytes.len() as u64 != size || format!("{:x}", Sha256::digest(&bytes)) != expected {
        bail!("The download doesn't match its checksum, so it wasn't installed");
    }
    fs::write(new, bytes)?;
    let tried = Command::new(new).arg("version").output().context("The new version doesn't start")?;
    if !tried.status.success() || String::from_utf8_lossy(&tried.stdout).trim() != format!("{a}.{b}.{c}") {
        bail!("The new version doesn't start properly, so it wasn't installed");
    }
    Ok(())
}

pub fn install() -> Result<()> {
    let Some((v @ [a, b, c], size)) = newer()? else {
        note!("You have the newest version, {}.", env!("CARGO_PKG_VERSION"));
        return Ok(());
    };
    note!("Downloading version {a}.{b}.{c}...");
    let exe = std::env::current_exe()?;
    let new = beside(&exe, "new");
    let done = fetch(&new, v, size).and_then(|()| swap(&exe, &new, &beside(&exe, "previous")));
    if done.is_err() {
        let _ = fs::remove_file(&new);
    }
    done?;
    note!("Updated from {} to {a}.{b}.{c}. Your setup is kept. To go back: pc-light-sync undo-update", env!("CARGO_PKG_VERSION"));
    Ok(())
}

pub fn undo() -> Result<()> {
    let exe = std::env::current_exe()?;
    let (previous, new) = (beside(&exe, "previous"), beside(&exe, "new"));
    if !previous.is_file() {
        bail!("There is no previous version to go back to");
    }
    // Aside first, because the version in use takes the "previous" name.
    fs::rename(&previous, &new)?;
    swap(&exe, &new, &previous)?;
    note!("Went back to the previous version.");
    Ok(())
}

/// Says so when there is a new version, now and every 6 hours.
pub fn watch() {
    std::thread::spawn(|| {
        let mut told = None;
        loop {
            match newer() {
                Ok(Some((v @ [a, b, c], _))) if told != Some(v) => {
                    told = Some(v);
                    note!("Version {a}.{b}.{c} is out. To install it, press Ctrl+C and run: pc-light-sync update");
                }
                Ok(_) => {}
                // Being offline is normal, so this only goes in the log.
                Err(e) => crate::log::write(&format!("Looking for an update failed: {e:#}")),
            }
            std::thread::sleep(CHECK_EVERY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_only_complete_releases() {
        let release = |tag: &str, draft: bool, names: &[&str]| {
            let assets: Vec<_> = names.iter().map(|n| json!({"name": n, "size": 1000})).collect();
            json!({"tag_name": tag, "draft": draft, "prerelease": false, "assets": assets})
        };
        let both = [EXE, "pc-light-sync.exe.sha256"];
        assert_eq!(parse(&release("v1.10.2", false, &both)), Some(([1, 10, 2], 1000)));
        assert_eq!(parse(&release("v1.10.2", true, &both)), None);
        assert_eq!(parse(&release("v1.10.2", false, &both[..1])), None);
        assert_eq!(parse(&release("v1.10", false, &both)), None);
        assert!(version("v0.10.0") > version("v0.9.9"));
    }

    #[test]
    fn checksum_files() {
        let hex = "AB".repeat(32);
        assert_eq!(checksum(&format!("{hex}  {EXE}\n")), Some(hex.to_lowercase()));
        assert_eq!(checksum(&format!("{hex}  other.exe")), None);
        assert_eq!(checksum("abc  pc-light-sync.exe"), None);
    }

    #[test]
    fn a_failed_swap_puts_the_old_version_back() {
        let folder = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&folder).unwrap();
        let (exe, new, kept) = (folder.join("a"), folder.join("b"), folder.join("c"));
        fs::write(&exe, "old").unwrap();
        assert!(swap(&exe, &new, &kept).is_err());
        assert_eq!(fs::read_to_string(&exe).unwrap(), "old");
        fs::write(&new, "new").unwrap();
        swap(&exe, &new, &kept).unwrap();
        assert_eq!((fs::read_to_string(&exe).unwrap(), fs::read_to_string(&kept).unwrap()), ("new".into(), "old".into()));
        fs::remove_dir_all(folder).unwrap();
    }
}
