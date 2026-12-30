//! Tuya bulbs (Energizer Smart RGB): keys through one Smart Life QR login, then local control only.
use crate::{
    Mode,
    color::{Rgb, Zone, ZoneColors, ease, hsv, of, rgb},
    homekit::Phone,
};
use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, prelude::BASE64_STANDARD};
use hmac::{Hmac, Mac};
use md5::{Digest, Md5};
use rustuya_tokio::{Device, Discovery, Event, Version};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

// The Smart Life QR login only accepts known apps. These are Home Assistant's public values, as tuya-local uses them.
const CLIENT_ID: &str = "HA_3y9q4ak7g4ephrvke";
const SCHEMA: &str = "haauthorize";
const LOGIN: &str = "https://apigw.iotbing.com/v1.0/m/life/home-assistant/qrcode/tokens";

#[derive(Clone, Serialize, Deserialize)]
pub struct Bulb {
    pub id: String,
    pub key: String,
    pub name: String,
    pub zone: Zone,
    /// Colours go through "music mode", which the bulb doesn't save to its memory each time.
    pub music: bool,
}

pub struct CloudDevice {
    pub id: String,
    pub key: String,
    pub name: String,
    pub light: bool,
}

/// Shows a QR code, waits for the scan and returns the account's devices with their local keys.
pub fn login(user_code: &str) -> Result<Vec<CloudDevice>> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).build().into();
    let reply: Value = agent
        .post(LOGIN)
        .query("clientid", CLIENT_ID)
        .query("usercode", user_code)
        .query("schema", SCHEMA)
        .send_empty()?
        .body_mut()
        .read_json()?;
    let token = reply["result"]["qrcode"].as_str().with_context(|| format!("Smart Life refused that user code: {}", reply["msg"]))?;
    crate::print_qr(&format!("tuyaSmart--qrLogin?token={token}"))?;
    println!("  >>> In the Smart Life app, tap + (top right), then Scan, and scan this code. <<<\n");

    for _ in 0..90 {
        std::thread::sleep(Duration::from_secs(2));
        let reply: Value = agent
            .get(format!("{LOGIN}/{token}"))
            .query("clientid", CLIENT_ID)
            .query("usercode", user_code)
            .call()?
            .body_mut()
            .read_json()?;
        if reply["success"] == true {
            return devices(&agent, &reply["result"]);
        }
    }
    bail!("The code wasn't scanned in time. Run setup again.")
}

fn devices(agent: &ureq::Agent, session: &Value) -> Result<Vec<CloudDevice>> {
    let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), String::from);
    let mut found = Vec::new();
    for home in cloud_get(agent, session, "/v1.0/m/life/users/homes", None)?.as_array().into_iter().flatten() {
        let params = json!({"homeId": text(&home["ownerId"])});
        for d in cloud_get(agent, session, "/v1.0/m/life/ha/home/devices", Some(params))?.as_array().into_iter().flatten() {
            let Some(key) = d["local_key"].as_str() else { continue };
            found.push(CloudDevice { id: text(&d["id"]), key: key.into(), name: text(&d["name"]), light: d["category"] == "dj" });
        }
    }
    Ok(found)
}

fn hmac_hex(key: &str, text: &str) -> String {
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(key.as_bytes()).expect("any key length works");
    mac.update(text.as_bytes());
    hex(&mac.finalize().into_bytes())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The request's signing key and its encryption secret, as in Tuya's device sharing SDK.
fn secrets(request_id: &str, refresh_token: &str) -> (String, String) {
    let hash = hex(&Md5::digest(format!("{request_id}{refresh_token}")));
    let secret = hmac_hex(request_id, &hash)[..16].to_string();
    (hash, secret)
}

fn sign(hash: &str, request_id: &str, time: &str, token: &str, query: &str) -> String {
    hmac_hex(hash, &format!("X-appKey={CLIENT_ID}||X-requestId={request_id}||X-time={time}||X-token={token}{query}"))
}

fn cloud_get(agent: &ureq::Agent, session: &Value, path: &str, params: Option<Value>) -> Result<Value> {
    let field = |name: &str| session[name].as_str().with_context(|| format!("Smart Life's login reply has no {name}"));
    let token = field("access_token")?;
    let request_id = uuid::Uuid::new_v4().to_string();
    let (hash, secret) = secrets(&request_id, field("refresh_token")?);
    let cipher = Aes128Gcm::new_from_slice(secret.as_bytes())?;
    let query = match params {
        None => String::new(),
        Some(p) => {
            let nonce = &uuid::Uuid::new_v4().simple().to_string().into_bytes()[..12];
            let sealed = cipher.encrypt(nonce.into(), p.to_string().as_bytes()).map_err(|_| anyhow!("Couldn't encrypt the request"))?;
            BASE64_STANDARD.encode(nonce) + &BASE64_STANDARD.encode(sealed)
        }
    };
    let time = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis().to_string();
    let mut request = agent
        .get(format!("{}{path}", field("endpoint")?))
        .header("X-appKey", CLIENT_ID)
        .header("X-requestId", &request_id)
        .header("X-sid", "")
        .header("X-time", &time)
        .header("X-token", token)
        .header("X-sign", sign(&hash, &request_id, &time, token, &query));
    if !query.is_empty() {
        request = request.query("encdata", &query);
    }
    let reply: Value = request.call()?.body_mut().read_json()?;
    if reply["success"] != true {
        bail!("Smart Life error: {}", reply["msg"]);
    }
    let sealed = BASE64_STANDARD.decode(reply["result"].as_str().context("Smart Life sent an empty reply")?)?;
    let (nonce, body) = sealed.split_at_checked(12).context("Smart Life sent a short reply")?;
    let plain = cipher.decrypt(nonce.into(), body).map_err(|_| anyhow!("Couldn't decrypt Smart Life's reply"))?;
    Ok(serde_json::from_slice(&plain)?)
}

/// Tuya bulbs come in two layouts of numbered settings.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    New,
    Old,
}

impl Layout {
    fn of(dps: &Value) -> Option<Self> {
        if dps.get("20").is_some() && dps.get("24").is_some() {
            Some(Self::New)
        } else if dps.get("1").is_some() && dps.get("5").is_some() {
            Some(Self::Old)
        } else {
            None
        }
    }

    fn start(self, music: bool) -> Value {
        match self {
            Self::New => json!({"20": true, "21": if music { "music" } else { "colour" }}),
            Self::Old => json!({"1": true, "2": "colour"}),
        }
    }

    fn color(self, music: bool, rgb: Rgb) -> Value {
        let rgb = rgb.map(|c| c.clamp(0.0, 1.0));
        let (h, s, v) = hsv(rgb);
        match self {
            Self::New => {
                // The bulb ignores a brightness under 10 of 1000.
                let hsv = format!("{:04x}{:04x}{:04x}", h as u32, (s * 1000.0) as u32, ((v * 1000.0) as u32).max(10));
                if music { json!({"28": format!("1{hsv}00000000")}) } else { json!({"24": hsv}) }
            }
            Self::Old => {
                let [r, g, b] = rgb.map(|c| (c * 255.0) as u8);
                json!({"5": format!("{r:02x}{g:02x}{b:02x}{:04x}{:02x}{:02x}", h as u32, (s * 255.0) as u8, (v * 255.0) as u8)})
            }
        }
    }

    /// What a state looks like in the Home app.
    fn phone(self, dps: &Value) -> Phone {
        let part = |key: &str, from: usize, to: usize| {
            dps[key].as_str().and_then(|s| s.get(from..to)).and_then(|s| u32::from_str_radix(s, 16).ok()).unwrap_or(0) as f32
        };
        let (on, white, hue, saturation, value) = match self {
            Self::New => {
                let white = dps["21"] == "white";
                let value = if white { dps["22"].as_f64().unwrap_or(0.0) as f32 } else { part("24", 8, 12) };
                (&dps["20"], white, part("24", 0, 4), part("24", 4, 8) / 10.0, value / 10.0)
            }
            Self::Old => {
                let white = dps["2"] == "white";
                let value = if white { dps["3"].as_f64().unwrap_or(0.0) as f32 } else { part("5", 12, 14) };
                (&dps["1"], white, part("5", 6, 10), part("5", 10, 12) / 2.55, value / 2.55)
            }
        };
        let (hue, saturation) = if white { (0.0, 0.0) } else { (hue, saturation) };
        Phone { on: on == true, hue, saturation, brightness: value.round().clamp(1.0, 100.0) as i32, asked: 0 }
    }

    /// The bulb settings for what the Home app asked.
    fn phone_state(self, p: &Phone) -> Value {
        if !p.on {
            return match self {
                Self::New => json!({"20": false}),
                Self::Old => json!({"1": false}),
            };
        }
        let mut state = self.start(false);
        let rgb = rgb(p.hue, p.saturation / 100.0, p.brightness as f32 / 100.0);
        if let (Some(state), Value::Object(color)) = (state.as_object_mut(), self.color(false, rgb)) {
            state.extend(color);
        }
        state
    }

    /// The part of an earlier state that brings the bulb back to it.
    fn restore(self, before: &Value) -> Value {
        let (switch, mode, white, color) = match self {
            Self::New => ("20", "21", ["22", "23"], "24"),
            Self::Old => ("1", "2", ["3", "4"], "5"),
        };
        let keys = if before[mode] == "white" { vec![switch, mode, white[0], white[1]] } else { vec![switch, mode, color] };
        keys.into_iter().filter_map(|k| Some((k.to_string(), before.get(k)?.clone()))).collect::<serde_json::Map<_, _>>().into()
    }
}

/// A connected bulb and the state it had before we touched it.
pub struct Live {
    device: Device,
    layout: Layout,
    before: Value,
    pub music: bool,
}

impl Live {
    fn device(disco: &Discovery, id: &str, key: &str) -> Result<Device> {
        Ok(Device::builder(id, key).version(Version::Auto).rediscover(disco).connect()?)
    }

    pub async fn open(disco: &Discovery, id: &str, key: &str, music: bool, wait: Duration) -> Result<Self> {
        let device = Self::device(disco, id, key)?;
        if device.wait_connected(wait).await.is_err() {
            let why = device.watch_error().borrow().as_ref().map(|e| format!(" ({e})")).unwrap_or_default();
            device.close().await;
            bail!("no answer{why}. Is it switched on, and is the Smart Life app closed?");
        }
        let mut events = device.listener();
        device.query().await?;
        let status = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(event) = events.recv().await {
                let Event::Frame(message) = event else { continue };
                let Ok(value) = serde_json::from_slice::<Value>(&message.payload) else { continue };
                if let Some(layout) = Layout::of(&value["dps"]) {
                    return Some((layout, value["dps"].clone()));
                }
            }
            None
        })
        .await;
        match status {
            Ok(Some((layout, before))) => Ok(Self { device, layout, before, music }),
            _ => {
                device.close().await;
                bail!("it answered, but not like a colour bulb (or its key changed: run setup again)")
            }
        }
    }

    pub async fn start(&self) -> Result<()> {
        Ok(self.device.set_dps(self.layout.start(self.music)).await?)
    }

    pub async fn show(&self, rgb: Rgb) -> Result<()> {
        Ok(self.device.set_dps(self.layout.color(self.music, rgb)).await?)
    }

    /// Puts the bulb in `state`. Commands are only queued, so this waits a moment for them to leave.
    async fn put(&self, state: Value) -> Result<()> {
        let sent = self.device.set_dps(state);
        tokio::time::timeout(Duration::from_secs(3), sent).await.context("the bulb went away before it could be put back")??;
        tokio::time::sleep(Duration::from_millis(500)).await;
        Ok(())
    }

    pub async fn restore(self) -> Result<()> {
        self.put(self.layout.restore(&self.before)).await?;
        self.device.close().await;
        Ok(())
    }
}

/// Follows the screen slowly while syncing is on, and obeys the Home app. A colour picked on the phone stays until syncing
/// is switched on again.
pub async fn sync(
    bulb: Bulb,
    disco: Discovery,
    screen: watch::Receiver<ZoneColors>,
    mut mode: watch::Receiver<Mode>,
    phone: watch::Sender<Phone>,
) -> Result<()> {
    let live = loop {
        tokio::select! {
            live = Live::open(&disco, &bulb.id, &bulb.key, bulb.music, Duration::from_secs(15)) => match live {
                Ok(live) => break live,
                Err(e) => crate::note!("{}: {e:#} Trying again in 30 seconds.", bulb.name),
            },
            _ = mode.wait_for(|m| *m == Mode::Quit) => return Ok(()),
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            _ = mode.wait_for(|m| *m == Mode::Quit) => return Ok(()),
        }
    };
    crate::note!("{}: connected.", bulb.name);
    // How the bulb should look when it isn't following the screen.
    let mut rest = live.layout.restore(&live.before);
    let mut asked = phone.borrow().asked;
    if asked == 0 {
        phone.send_replace(live.layout.phone(&live.before));
    }
    let (mut now, mut sent, mut connected) = ([0.0; 3], Value::Null, false);
    let (mut follow, mut following) = (*mode.borrow_and_update() == Mode::Sync, false);
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = mode.changed() => {
                let mode = *mode.borrow_and_update();
                if mode == Mode::Quit {
                    break;
                }
                follow = mode == Mode::Sync;
            }
        }
        let wish = *phone.borrow();
        if wish.asked != asked {
            asked = wish.asked;
            rest = live.layout.phone_state(&wish);
            follow = false;
            sent = Value::Null;
        }
        ease(&mut now, of(&screen.borrow(), bulb.zone), 0.25);
        if !live.device.is_connected() {
            connected = false;
            continue;
        }
        if !connected {
            // Also after a power cut, when the bulb has forgotten its mode. Until told otherwise, leave it alone.
            connected = true;
            following = false;
            if sent != Value::Null {
                sent = Value::Null;
            } else if !follow && asked == 0 {
                sent = rest.clone();
            }
        }
        if follow && !following {
            live.start().await?;
            sent = Value::Null;
        }
        if follow != following {
            following = follow;
            // While it follows the screen it is on, whatever it was before.
            let on = follow || live.layout.phone(&rest).on;
            phone.send_modify(|p| p.on = on);
        }
        let next = if follow { live.layout.color(live.music, now) } else { rest.clone() };
        if next != sent {
            live.device.set_dps(next.clone()).await?;
            sent = next;
        }
    }
    if following {
        live.put(rest).await?;
    }
    live.device.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values come from running Tuya's own Python SDK (customerapi.py) on the same input.
    #[test]
    fn login_secrets_match_tuyas_sdk() {
        let (hash, secret) = secrets("11111111-2222-3333-4444-555555555555", "refresh");
        assert_eq!(hash, "13dd2e74603b9afe9af1149da40450d9");
        assert_eq!(secret, "12109d70d6514824");
        assert_eq!(sign(&hash, "11111111-2222-3333-4444-555555555555", "1700000000000", "tok", "QUJD"), "30464d10f3f95a3cd1b357648a3788e2fe9e313e2cfc2ddb6cb64af746ff01fd");
    }

    #[test]
    fn colours_for_both_bulb_layouts() {
        assert_eq!(Layout::New.color(true, [1., 0., 0.]), json!({"28": "1000003e803e800000000"}));
        assert_eq!(Layout::New.color(false, [0., 0., 1.]), json!({"24": "00f003e803e8"}));
        assert_eq!(Layout::New.color(false, [0., 0., 0.]), json!({"24": "00000000000a"}));
        assert_eq!(Layout::Old.color(true, [1., 0., 0.]), json!({"5": "ff00000000ffff"}));
    }

    #[test]
    fn home_app_values() {
        let p = Phone { on: true, hue: 240.0, saturation: 100.0, brightness: 50, asked: 1 };
        let state = Layout::New.phone_state(&p);
        assert_eq!(state, json!({"20": true, "21": "colour", "24": "00f003e801f4"}));
        assert_eq!(Layout::New.phone(&state), Phone { asked: 0, ..p });
        assert_eq!(Layout::Old.phone(&Layout::Old.phone_state(&p)).brightness, 50);
        assert_eq!(Layout::New.phone_state(&Phone { on: false, ..p }), json!({"20": false}));
        let white = json!({"20": true, "21": "white", "22": 500, "24": "00f003e803e8"});
        assert_eq!(Layout::New.phone(&white), Phone { on: true, brightness: 50, ..Default::default() });
    }

    #[test]
    fn restores_white_and_colour_states() {
        let white = json!({"20": true, "21": "white", "22": 500, "23": 100, "24": "00f003e803e8", "26": 0});
        assert_eq!(Layout::of(&white), Some(Layout::New));
        assert_eq!(Layout::New.restore(&white), json!({"20": true, "21": "white", "22": 500, "23": 100}));
        let off = json!({"1": false, "2": "colour", "3": 25, "5": "ff00000000ffff"});
        assert_eq!(Layout::Old.restore(&off), json!({"1": false, "2": "colour", "5": "ff00000000ffff"}));
        assert_eq!(Layout::of(&json!({"1": true, "9": 0})), None);
    }
}
