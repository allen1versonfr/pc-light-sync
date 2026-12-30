//! Reads the main screen through DXGI and shrinks it on the graphics card, so the CPU only sees a tiny picture.
use crate::color::{ZoneColors, zone_colors};
use std::time::Duration;
use tokio::sync::watch;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, Result};

struct Capture {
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
    fn new() -> Result<Self> {
        unsafe {
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let (device, context) = (device.unwrap(), context.unwrap());
            let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
            // shortcut: the first screen of the default graphics card, add a choice when a second screen matters.
            let output: IDXGIOutput1 = adapter.EnumOutputs(0)?.cast()?;
            let duplication = output.DuplicateOutput(&device)?;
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
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
            };
            let mut mips = None;
            device.CreateTexture2D(&desc, None, Some(&mut mips))?;
            let mips = mips.unwrap();
            let mut view = None;
            device.CreateShaderResourceView(&mips, None, Some(&mut view))?;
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

    /// The zone colours, or None when the picture hasn't changed.
    fn colors(&self) -> Result<Option<ZoneColors>> {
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
            let colors = zone_colors(bytes, self.width, self.height, pitch);
            self.context.Unmap(&self.staging, 0);
            Ok(Some(colors))
        }
    }
}

/// Keeps the channel up to date about 25 times a second, until nobody listens any more.
pub fn watch() -> watch::Receiver<ZoneColors> {
    let (tx, rx) = watch::channel(ZoneColors::default());
    std::thread::spawn(move || {
        while !tx.is_closed() {
            // Windows ends the capture on a lock screen, a resolution change or a switch to full screen: start again.
            let lost = Capture::new().and_then(|capture| {
                while !tx.is_closed() {
                    if let Some(colors) = capture.colors()? {
                        tx.send_replace(colors);
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                Ok(())
            });
            if lost.is_err() {
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    /// Needs a real screen: cargo test --release real_screen -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_screen() {
        let capture = super::Capture::new().unwrap();
        let (mut frames, mut busy, mut last) = (0, std::time::Duration::ZERO, None);
        for _ in 0..250 {
            let start = std::time::Instant::now();
            if let Some(colors) = capture.colors().unwrap() {
                frames += 1;
                last = Some(colors);
            }
            busy += start.elapsed();
            std::thread::sleep(super::Duration::from_millis(40));
        }
        println!("{} x {}, {frames} new frames of 250, {:?} each look, last {last:.2?}", capture.width, capture.height, busy / 250);
        assert!(last.is_some());
    }
}
