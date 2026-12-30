//! Shows the Energizer bulbs and a "PC Sync" light, for all bulbs together, in Apple's Home app. The Hue Bridge brings its own bulbs there.
use crate::{
    Mode, set_mode,
    shared::{Pairing, Shared, lock},
};
use crate::settings::Settings;
use anyhow::{Context, Result, anyhow};
use hap::{
    Config, MacAddress, Pin,
    accessory::{AccessoryCategory, AccessoryInformation, bridge::BridgeAccessory, lightbulb::LightbulbAccessory},
    characteristic::{CharacteristicCallbacks, HapCharacteristic},
    server::{IpServer, Server},
    storage::{FileStorage, Storage},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use md5::{Digest, Md5};
use sha2::Sha512;
use std::{net::UdpSocket, path::Path, sync::Arc};
use tokio::sync::watch;

/// What the Home app shows for a bulb, and what it last asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Phone {
    pub on: bool,
    /// Degrees, 0 to 360.
    pub hue: f32,
    /// Percent.
    pub saturation: f32,
    /// Percent.
    pub brightness: i32,
    /// Goes up each time the phone changes something.
    pub asked: u32,
}

pub struct PhoneBulb {
    pub id: String,
    pub name: String,
    pub state: watch::Sender<Phone>,
}

fn info(name: &str, serial: &str) -> AccessoryInformation {
    AccessoryInformation {
        manufacturer: "PC Light Sync".into(),
        model: "PC Light Sync".into(),
        name: name.into(),
        serial_number: serial.into(),
        firmware_revision: Some(env!("CARGO_PKG_VERSION").into()),
        ..Default::default()
    }
}

/// A number that stays the same for a bulb, so the Home app keeps its room and scenes after a new setup.
fn accessory_id(bulb: &str) -> u64 {
    let hash = Md5::digest(bulb);
    // 1 is the bridge, and 2 was a switch before version 0.3.
    u64::from(u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]])) + 3
}

/// The library numbers the firmware version the same as a bulb's brightness, and the phone needs every number once.
macro_rules! renumber {
    ($accessory:expr) => {
        if let Some(firmware) = $accessory.accessory_information.firmware_revision.as_mut() {
            firmware.set_id(1000);
        }
    };
}

/// Links one setting to the shared state: the phone reads it from there and writes it there.
macro_rules! link {
    ($characteristic:expr, $state:expr, $field:ident) => {{
        let state = $state.clone();
        $characteristic.on_read(Some(move || Ok(Some(state.borrow().$field))));
        let state = $state.clone();
        $characteristic.on_update(Some(move |_: &_, new: &_| {
            // The library also calls this when the phone only reads a value.
            state.send_if_modified(|s| {
                let changed = s.$field != *new;
                if changed {
                    s.$field = *new;
                    s.asked += 1;
                }
                changed
            });
            Ok(())
        }));
    }};
}

fn bulb(bulb: PhoneBulb) -> Result<LightbulbAccessory> {
    let mut accessory = LightbulbAccessory::new(accessory_id(&bulb.id), info(&bulb.name, &bulb.id))?;
    renumber!(accessory);
    let light = &mut accessory.lightbulb;
    light.color_temperature = None;
    light.name = None;
    link!(light.power_state, bulb.state, on);
    link!(light.hue.as_mut().context("no hue")?, bulb.state, hue);
    link!(light.saturation.as_mut().context("no saturation")?, bulb.state, saturation);
    link!(light.brightness.as_mut().context("no brightness")?, bulb.state, brightness);
    Ok(accessory)
}

const BASE36: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// Four characters that tie the QR code to this app on the network.
fn setup_id(device: &str) -> String {
    Md5::digest(device)[..4].iter().map(|b| BASE36[*b as usize % 36] as char).collect()
}

/// What the app announces so a phone that scanned the code recognises it (`sh`).
fn setup_hash(setup_id: &str, device: &str) -> String {
    BASE64_STANDARD.encode(&Sha512::digest(format!("{setup_id}{device}"))[..4])
}

/// The text inside a HomeKit QR code, for an accessory on the network.
fn qr_text(category: u64, digits: &str, setup_id: &str) -> Result<String> {
    let mut number = category << 31 | 1 << 28 | digits.parse::<u64>()?;
    let mut code = [0; 9];
    for c in code.iter_mut().rev() {
        *c = BASE36[(number % 36) as usize];
        number /= 36;
    }
    Ok(format!("X-HM://{}{setup_id}", std::str::from_utf8(&code)?))
}

fn local_ip() -> Result<std::net::IpAddr> {
    // Nothing is sent: this only asks Windows which address it would use.
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect("192.0.2.1:9")?;
    Ok(socket.local_addr()?.ip())
}

/// On and off for syncing, with the brightness of all bulbs. Hue bulbs don't listen to the phone while they sync, so this is
/// also the way to dim those.
fn pc_sync(shared: &Arc<Shared>) -> Result<LightbulbAccessory> {
    let mut accessory = LightbulbAccessory::new(accessory_id("pc-sync"), info("PC Sync", "pc-sync"))?;
    renumber!(accessory);
    let light = &mut accessory.lightbulb;
    (light.color_temperature, light.name, light.hue, light.saturation) = (None, None, None, None);
    let s = shared.clone();
    light.power_state.on_read(Some(move || Ok(Some(*s.mode.borrow() == Mode::Sync))));
    let s = shared.clone();
    light.power_state.on_update(Some(move |_: &bool, on: &bool| {
        set_mode(&s.mode, if *on { Mode::Sync } else { Mode::Idle });
        Ok(())
    }));
    let brightness = light.brightness.as_mut().context("no brightness")?;
    let percent = |s: &Settings| (s.brightness * 100.0).round() as i32;
    let s = shared.clone();
    brightness.on_read(Some(move || Ok(Some(percent(&s.settings.borrow())))));
    let s = shared.clone();
    brightness.on_update(Some(move |_: &i32, new: &i32| {
        s.settings.send_if_modified(|settings| {
            let changed = percent(settings) != *new;
            if changed {
                settings.brightness = *new as f32 / 100.0;
            }
            changed
        });
        Ok(())
    }));
    Ok(accessory)
}

/// Whether a phone has added the lights.
pub fn paired(folder: &Path) -> bool {
    std::fs::read_dir(folder.join("pairings")).is_ok_and(|mut files| files.next().is_some())
}

/// Runs until dropped. `folder` keeps the pairing with the Home app.
pub async fn serve(folder: &Path, bulbs: Vec<PhoneBulb>, shared: &Arc<Shared>) -> Result<()> {
    let mut storage = FileStorage::new(folder).await?;
    let mut config = match storage.load_config().await {
        Ok(config) => config,
        // A damaged file must not silently drop an existing pairing.
        Err(e) if storage.count_pairings().await? > 0 => return Err(anyhow!("{} can't be read: {e}", folder.display())),
        Err(_) => {
            let random = uuid::Uuid::new_v4().into_bytes();
            let mut device = <[u8; 6]>::try_from(&random[10..])?;
            device[0] = device[0] & 0xfc | 2;
            Config {
                pin: Pin::new(std::array::from_fn(|i| random[i % 6 + i / 6 * 9] % 10))?,
                name: "PC Light Sync".into(),
                device_id: MacAddress::from(device),
                category: AccessoryCategory::Bridge,
                ..Default::default()
            }
        }
    };
    // Right after signing in, Windows may not be on the network yet.
    config.host = loop {
        match local_ip() {
            Ok(ip) => break ip,
            Err(_) => tokio::time::sleep(std::time::Duration::from_secs(5)).await,
        }
    };
    if cfg!(test) {
        // The real app may be running.
        config.port = 32111;
        config.name = "Light Test".into();
    }
    storage.save_config(&config).await?;
    let device = config.device_id.to_string().to_uppercase();
    let setup_id = setup_id(&device);
    let _ = libmdns::EXTRA_TXT.set(format!("sh={}", setup_hash(&setup_id, &device)));
    let pin = serde_json::to_value(&config.pin)?;
    let digits: String = pin["pin"].as_array().context("no pin")?.iter().map(|d| d.to_string()).collect();
    *lock(&shared.pairing) = Pairing {
        qr: qr_text(AccessoryCategory::Bridge as u64, &digits, &setup_id)?,
        code: format!("{}-{}-{}", &digits[..3], &digits[3..5], &digits[5..]),
        problem: String::new(),
    };

    let server = IpServer::new(config, storage).await?;
    server.add_accessory(BridgeAccessory::new(1, info("PC Light Sync", "bridge"))?).await?;
    server.add_accessory(pc_sync(shared)?).await?;
    for b in bulbs {
        server.add_accessory(bulb(b)?).await?;
    }
    Ok(server.run_handle().await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hap_controller::{CharValue, CharacteristicType as C, HapController, JsonFileStore, ServiceType as S};
    use std::time::Duration;

    // Expected values are from the tests in Apple's own HomeKitADK.
    #[test]
    fn qr_code_matches_apples_kit() {
        assert_eq!(qr_text(7, "51808582", "7OSX").unwrap(), "X-HM://0071WK4SM7OSX");
        assert_eq!(setup_hash("7OSX", "E1:91:1A:70:85:AA"), BASE64_STANDARD.encode([0xC9, 0xFE, 0x1B, 0xCF]));
        assert_eq!(setup_hash("7OSX", "C8:D8:58:C6:63:F5"), BASE64_STANDARD.encode([0xEF, 0x5D, 0x8E, 0x9B]));
    }

    /// Plays the iPhone: finds the app on the network, pairs with its code and controls a pretend bulb and the switch.
    /// cargo test phone_controls -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn phone_controls_a_bulb_and_the_switch() {
        let folder = std::env::temp_dir().join(format!("pc-light-sync-{}", uuid::Uuid::new_v4()));
        let shared = Shared::new(Settings::default(), tokio::runtime::Handle::current());
        let watcher = shared.mode.subscribe();
        let (state, bulb) = watch::channel(Phone { on: true, hue: 200.0, saturation: 50.0, brightness: 80, asked: 0 });
        let bulbs = vec![PhoneBulb { id: "test-bulb".into(), name: "Test bulb".into(), state }];
        let home = folder.join("app");
        let app = tokio::spawn({
            let shared = shared.clone();
            async move { serve(&home, bulbs, &shared).await }
        });
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(!app.is_finished(), "{:?}", app.await);

        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(folder.join("app/config.json")).unwrap()).unwrap();
        let d: Vec<String> = saved["pin"]["pin"].as_array().unwrap().iter().map(|d| d.to_string()).collect();
        let code = format!("{}-{}-{}", d[..3].concat(), d[3..5].concat(), d[5..].concat());

        crate::log::start(&folder.join("log.txt"));
        // The rest of this test runs on the same PC, so check that other devices would hear the app too.
        let lan = local_ip().unwrap();
        let ask = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).unwrap();
        let std::net::IpAddr::V4(v4) = lan else { panic!("no IPv4") };
        ask.bind(&std::net::SocketAddr::new(lan, 0).into()).unwrap();
        ask.set_multicast_if_v4(&v4).unwrap();
        ask.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let ask = UdpSocket::from(ask);
        ask.send_to(b"\0\0\0\0\0\x01\0\0\0\0\0\0\x04_hap\x04_tcp\x05local\0\0\x0c\x80\x01", "224.0.0.251:5353").unwrap();
        let mut reply = [0; 4096];
        let heard = std::iter::from_fn(|| ask.recv_from(&mut reply).ok().map(|(n, from)| (reply[..n].to_vec(), from.ip())))
            .any(|(data, from)| from == lan && data.windows(10).any(|w| w == b"Light Test"));
        assert!(heard, "other devices can't see the app");

        // An iPhone names itself with a UUID, and the library insists on one.
        let hex = |n: usize| uuid::Uuid::new_v4().simple().to_string().repeat(n);
        let identity = serde_json::json!({"id": uuid::Uuid::new_v4().to_string().to_uppercase(), "signing_key_hex": hex(2)});
        let phone_file = serde_json::json!({"version": 2, "controller": identity, "accessories": []});
        std::fs::write(folder.join("phone.json"), phone_file.to_string()).unwrap();
        let mut phone = HapController::new(JsonFileStore::new(folder.join("phone.json"))).await.unwrap();
        let found = phone.discover(Duration::from_secs(5)).await.unwrap();
        let ours = found.iter().find(|a| a.name().contains("Light Test")).expect("the app isn't visible on the network");
        // About 1 in 80 tries is refused: the library drops leading zeros while checking the code.
        let mut handle = match phone.pair(ours, &code).await {
            Ok(handle) => handle,
            Err(_) => phone.pair(ours, &code).await.unwrap(),
        };
        handle.accessories().await.unwrap();

        // Both lights number their settings the same.
        let aid = accessory_id("test-bulb");
        let (_, on) = handle.find(S::LightBulb, C::On).unwrap();
        let (_, brightness) = handle.find(S::LightBulb, C::Brightness).unwrap();
        assert!(matches!(handle.read(aid, on).await.unwrap(), CharValue::Bool(true)));
        handle.write(aid, on, CharValue::Bool(false)).await.unwrap();
        handle.write(aid, brightness, CharValue::Int(35)).await.unwrap();
        let now = *bulb.borrow();
        assert_eq!((now.on, now.brightness, now.hue, now.asked), (false, 35, 200.0, 2));

        let aid = accessory_id("pc-sync");
        handle.write(aid, on, CharValue::Bool(false)).await.unwrap();
        assert_eq!(*watcher.borrow(), Mode::Idle);
        handle.write(aid, on, CharValue::Bool(true)).await.unwrap();
        assert_eq!(*watcher.borrow(), Mode::Sync);
        handle.write(aid, brightness, CharValue::Int(40)).await.unwrap();
        assert_eq!(shared.settings.borrow().brightness, 0.4);
        app.abort();
        std::fs::remove_dir_all(folder).unwrap();
    }
}
