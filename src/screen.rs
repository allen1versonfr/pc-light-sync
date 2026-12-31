//! Reads the screens through DXGI and shrinks them on the graphics card, so the CPU only sees tiny pictures.
use crate::{
    Mode,
    color::{Tones, Zone, join, tones},
    settings::{React, Settings},
};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, HMODULE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_SRV_DIMENSION_TEXTURE2D};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub width: u32,
    pub height: u32,
}

struct Found {
    screen: Screen,
    left: i32,
    adapter: IDXGIAdapter1,
    output: IDXGIOutput1,
}

fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(&wide[..wide.iter().position(|c| *c == 0).unwrap_or(wide.len())])
}

/// Windows' short name for each screen (\\.\DISPLAY1) with the name its maker gave it.
fn names() -> Vec<(String, String)> {
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != ERROR_SUCCESS {
            return vec![];
        }
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), None) != ERROR_SUCCESS {
            return vec![];
        }
        path.truncate(paths as usize);
        path.iter()
            .map(|p| {
                let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
                source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
                source.header.size = size_of_val(&source) as u32;
                source.header.adapterId = p.sourceInfo.adapterId;
                source.header.id = p.sourceInfo.id;
                DisplayConfigGetDeviceInfo(&mut source.header);
                let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
                target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
                target.header.size = size_of_val(&target) as u32;
                target.header.adapterId = p.targetInfo.adapterId;
                target.header.id = p.targetInfo.id;
                DisplayConfigGetDeviceInfo(&mut target.header);
                (text(&source.viewGdiDeviceName), text(&target.monitorFriendlyDeviceName))
            })
            .collect()
    }
}

/// Connected screens from left to right.
fn find() -> Result<Vec<Found>> {
    let names = names();
    let mut found: Vec<Found> = Vec::new();
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for a in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(a) else { break };
            for o in 0.. {
                let Ok(output) = adapter.EnumOutputs(o) else { break };
                let desc = output.GetDesc()?;
                let short = text(&desc.DeviceName);
                let known = names.iter().find(|(s, n)| *s == short && !n.is_empty()).map(|(_, n)| n.clone());
                let mut name = known.unwrap_or_else(|| short.trim_start_matches(r"\\.\").to_string());
                if found.iter().any(|f| f.screen.name == name) {
                    name = format!("{name} ({})", short.trim_start_matches(r"\\.\"));
                }
                let r = desc.DesktopCoordinates;
                let screen = Screen { name, width: (r.right - r.left) as u32, height: (r.bottom - r.top) as u32 };
                found.push(Found { screen, left: r.left, adapter: adapter.clone(), output: output.cast()? });
            }
        }
    }
    found.sort_by_key(|f| f.left);
    Ok(found)
}

pub fn list() -> Vec<Screen> {
    find().map(|f| f.into_iter().map(|f| f.screen).collect()).unwrap_or_default()
}

struct Capture {
    name: String,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    mips: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    staging: ID3D11Texture2D,
    level: u32,
    width: usize,
    height: usize,
}

impl Capture {
    fn new(found: &Found) -> Result<Self> {
        unsafe {
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                &found.adapter.cast::<IDXGIAdapter>()?,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let (device, context) = (device.unwrap(), context.unwrap());
            // shortcut: a screen turned to portrait is read unturned, turn the zones with GetDesc().Rotation if one is used.
            let duplication = found.output.DuplicateOutput(&device)?;
            let mode = duplication.GetDesc().ModeDesc;

            let mut level = 0;
            while mode.Width >> level > 64 {
                level += 1;
            }
            let (width, height) = (mode.Width >> level, (mode.Height >> level).max(1));
            let desc = D3D11_TEXTURE2D_DESC {
                Width: mode.Width,
                Height: mode.Height,
                MipLevels: level + 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_TYPELESS,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
            };
            let mut mips = None;
            device.CreateTexture2D(&desc, None, Some(&mut mips))?;
            let mips = mips.unwrap();
            // Seen as sRGB, the card mixes real light while shrinking.
            let look = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
                ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: level + 1 } },
            };
            let mut view = None;
            device.CreateShaderResourceView(&mips, Some(&look), Some(&mut view))?;
            let small = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
                ..desc
            };
            let mut staging = None;
            device.CreateTexture2D(&small, None, Some(&mut staging))?;
            Ok(Self {
                name: found.screen.name.clone(),
                context,
                duplication,
                mips,
                view: view.unwrap(),
                staging: staging.unwrap(),
                level,
                width: width as usize,
                height: height as usize,
            })
        }
    }

    /// The tones, or None when the picture hasn't changed.
    fn look(&self, before: &Tones, whole: bool) -> Result<Option<Tones>> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut frame = None;
            match self.duplication.AcquireNextFrame(0, &mut info, &mut frame) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                other => other?,
            }
            let texture: Result<ID3D11Texture2D> = frame.unwrap().cast();
            if let Ok(texture) = &texture {
                self.context.CopySubresourceRegion(&self.mips, 0, 0, 0, 0, texture, 0, None);
            }
            self.duplication.ReleaseFrame()?;
            texture?;
            self.context.GenerateMips(&self.view);
            self.context.CopySubresourceRegion(&self.staging, 0, 0, 0, 0, &self.mips, self.level, None);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let pitch = map.RowPitch as usize;
            let bytes = std::slice::from_raw_parts(map.pData as *const u8, pitch * (self.height - 1) + self.width * 4);
            let tones = tones(bytes, self.width, self.height, pitch, before, whole);
            self.context.Unmap(&self.staging, 0);
            Ok(Some(tones))
        }
    }
}

/// Starts reading the chosen screen, or all of them if it's empty or not connected. False: some couldn't be read.
fn open(chosen: &str) -> (Vec<(Capture, Tones)>, bool) {
    let mut found = find().unwrap_or_default();
    if found.iter().any(|f| f.screen.name == chosen) {
        found.retain(|f| f.screen.name == chosen);
    }
    let captures: Vec<_> = found.iter().filter_map(|f| Some((Capture::new(f).ok()?, Tones::default()))).collect();
    let all = !captures.is_empty() && captures.len() == found.len();
    (captures, all)
}

/// Keeps the channel up to date about 25 times a second, until nobody listens any more.
pub fn watch(settings: watch::Receiver<Settings>, mode: watch::Receiver<Mode>) -> watch::Receiver<Tones> {
    let (tx, rx) = watch::channel(Tones::default());
    std::thread::spawn(move || {
        while !tx.is_closed() {
            // Windows ends the capture on a lock screen, a resolution change or a switch to full screen: start again.
            let read = || (settings.borrow().screen.clone(), settings.borrow().whole);
            // A change of settings also starts again, as a still picture isn't sent twice.
            let now = read();
            let (chosen, whole) = now.clone();
            let (mut screens, all) = open(&chosen);
            let retry = (!all).then(|| Instant::now() + Duration::from_secs(3));
            let mut lost = screens.is_empty();
            while !lost && !tx.is_closed() && read() == now && retry.is_none_or(|t| Instant::now() < t) {
                if *mode.borrow() == Mode::Idle || settings.borrow().react == React::Sound {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
                let mut changed = false;
                for (capture, last) in &mut screens {
                    match capture.look(last, whole) {
                        Ok(Some(new)) => (*last, changed) = (new, true),
                        Ok(None) => {}
                        Err(_) => lost = true,
                    }
                }
                if changed {
                    let names: Vec<_> = screens.iter().map(|(c, _)| c.name.as_str()).collect();
                    let order = settings.borrow().left_to_right(&names);
                    let all = join(&order.into_iter().map(|i| screens[i].1).collect::<Vec<_>>());
                    tx.send_replace(if whole { [all[Zone::Middle as usize]; 5] } else { all });
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            if lost {
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs real screens: cargo test real_screen -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_screens() {
        println!("{:?}", list());
        assert!(!list().is_empty());
        for chosen in list().into_iter().map(|s| s.name).chain([String::new()]) {
            let (screens, all) = open(&chosen);
            assert!(all, "{chosen}: a screen can't be read");
            let (mut frames, mut busy, mut last) = (0, Duration::ZERO, None);
            for _ in 0..125 {
                let start = Instant::now();
                for (capture, shown) in &screens {
                    if let Some(tones) = capture.look(shown, false).unwrap() {
                        frames += 1;
                        last = Some(tones.map(|t| t.on_screen()));
                    }
                }
                busy += start.elapsed();
                std::thread::sleep(Duration::from_millis(40));
            }
            println!("\"{chosen}\": {} screens, {frames} new pictures, {:?} each look, last {last:.2?}", screens.len(), busy / 125);
            assert!(last.is_some());
        }
    }
}
