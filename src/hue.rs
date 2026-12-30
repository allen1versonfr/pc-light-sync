//! Philips Hue over the local network: setup by web calls, colours by the encrypted Entertainment stream.
use crate::{
    Mode,
    color::{Rgb, Zone, ZoneColors, ease, of},
};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{net::UdpSocket, sync::Arc, time::Duration};
use tokio::sync::watch;
use webrtc_dtls::{cipher_suite::CipherSuiteId, config::Config, conn::DTLSConn};

#[derive(Clone, Serialize, Deserialize)]
pub struct Hue {
    bridge: String,
    username: String,
    client_key: String,
    #[serde(default)]
    pub area: String,
    /// Stream channel and the zone it shows.
    #[serde(default)]
    pub channels: Vec<(u8, Zone)>,
    /// The lights in the area, so their old state can be put back.
    #[serde(default)]
    lights: Vec<String>,
}

pub struct Light {
    pub id: String,
    pub name: String,
    device: String,
}

pub struct Bridge {
    ip: String,
    agent: ureq::Agent,
    pub hue: Hue,
}

fn agent() -> ureq::Agent {
    // shortcut: the bridge's own certificate isn't checked, pin it if untrusted devices share this network.
    let tls = ureq::tls::TlsConfig::builder().disable_verification(true).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(5)))
        .http_status_as_error(false)
        .build()
        .into()
}

fn bridge_id(agent: &ureq::Agent, ip: &str) -> Option<String> {
    let config: Value = agent.get(format!("https://{ip}/api/config")).call().ok()?.body_mut().read_json().ok()?;
    Some(config["bridgeid"].as_str()?.to_lowercase())
}

/// Asks the local network (mDNS) for bridges, then Philips' online lookup if none answers. Returns (id, address).
pub fn find() -> Result<Vec<(String, String)>> {
    const QUERY: &[u8] = b"\0\0\0\0\0\x01\0\0\0\0\0\0\x04_hue\x04_tcp\x05local\0\0\x0c\0\x01";
    let agent = agent();
    let mut ips = Vec::new();
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(Duration::from_millis(1500)))?;
    let mut buf = [0; 2048];
    if socket.send_to(QUERY, "224.0.0.251:5353").is_ok() {
        while let Ok((n, from)) = socket.recv_from(&mut buf) {
            let ip = from.ip().to_string();
            if buf[..n].windows(4).any(|w| w == b"_hue") && !ips.contains(&ip) {
                ips.push(ip);
            }
        }
    }
    if ips.is_empty() {
        let found: Value = agent.get("https://discovery.meethue.com/").call()?.body_mut().read_json()?;
        ips.extend(found.as_array().into_iter().flatten().filter_map(|b| b["internalipaddress"].as_str().map(String::from)));
    }
    Ok(ips.into_iter().filter_map(|ip| Some((bridge_id(&agent, &ip)?, ip))).collect())
}

/// Waits for the button on the bridge and registers this app.
pub fn register() -> Result<Bridge> {
    let (id, ip) = find()?.into_iter().next().context("No Hue Bridge found on this network")?;
    println!("Found a Hue Bridge at {ip}.\n\n  >>> Press the round button on the Hue Bridge now. <<<\n");
    let agent = agent();
    for _ in 0..90 {
        let reply: Value = agent
            .post(format!("https://{ip}/api"))
            .send_json(json!({"devicetype": "pc-light-sync#windows", "generateclientkey": true}))?
            .body_mut()
            .read_json()?;
        let ok = &reply[0]["success"];
        if let (Some(username), Some(key)) = (ok["username"].as_str(), ok["clientkey"].as_str()) {
            let hue = Hue {
                bridge: id,
                username: username.into(),
                client_key: key.into(),
                area: String::new(),
                channels: vec![],
                lights: vec![],
            };
            return Ok(Bridge { ip, agent, hue });
        }
        if reply[0]["error"]["type"] != 101 {
            bail!("The bridge refused: {}", reply[0]["error"]["description"]);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    bail!("The button wasn't pressed in time. Run setup again.")
}

impl Bridge {
    pub fn open(hue: Hue) -> Result<Self> {
        let (_, ip) = find()?.into_iter().find(|(id, _)| *id == hue.bridge).context("The Hue Bridge isn't answering")?;
        Ok(Self { ip, agent: agent(), hue })
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let url = format!("https://{}/clip/v2/resource/{path}", self.ip);
        let key = &self.hue.username;
        let mut reply = match (method, body) {
            ("PUT", Some(b)) => self.agent.put(&url).header("hue-application-key", key).send_json(b)?,
            ("POST", Some(b)) => self.agent.post(&url).header("hue-application-key", key).send_json(b)?,
            ("DELETE", _) => self.agent.delete(&url).header("hue-application-key", key).call()?,
            _ => self.agent.get(&url).header("hue-application-key", key).call()?,
        };
        let status = reply.status();
        let mut value: Value = reply.body_mut().read_json().with_context(|| format!("Hue Bridge answered {status}"))?;
        if !status.is_success() {
            bail!("Hue Bridge said no to {method} {path}: {}", value["errors"][0]["description"]);
        }
        Ok(value["data"].take())
    }

    pub fn color_lights(&self) -> Result<Vec<Light>> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        Ok(self
            .call("GET", "light", None)?
            .as_array()
            .into_iter()
            .flatten()
            .filter(|l| l["color"].is_object())
            .map(|l| Light { id: text(&l["id"]), name: text(&l["metadata"]["name"]), device: text(&l["owner"]["rid"]) })
            .collect())
    }

    pub fn state(&self, id: &str) -> Result<Value> {
        let light = self.call("GET", &format!("light/{id}"), None)?[0].take();
        let mut state = json!({"on": light["on"]});
        if light["on"]["on"] == true {
            state["dimming"] = json!({"brightness": light["dimming"]["brightness"]});
            if light["color_temperature"]["mirek"].is_number() {
                state["color_temperature"] = json!({"mirek": light["color_temperature"]["mirek"]});
            } else {
                state["color"] = json!({"xy": light["color"]["xy"]});
            }
        }
        Ok(state)
    }

    pub fn set(&self, id: &str, state: Value) -> Result<()> {
        self.call("PUT", &format!("light/{id}"), Some(state)).map(drop)
    }

    /// Makes the "PC Sync" area from the placed lights, replacing the one from an earlier setup.
    pub fn make_area(&mut self, placed: &[(Light, Zone)]) -> Result<()> {
        let services = self.call("GET", "entertainment", None)?;
        let mut locations = Vec::new();
        let mut zones = Vec::new();
        for (light, zone) in placed {
            let service = services
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["owner"]["rid"] == light.device.as_str())
                .and_then(|s| s["id"].as_str())
                .with_context(|| format!("{} can't be used for syncing", light.name))?;
            let y = match zone {
                Zone::RightTop | Zone::Middle => 0.8,
                Zone::RightMiddle => 0.0,
                Zone::RightBottom | Zone::Left => -0.8,
            };
            let x = match zone {
                Zone::Middle => 0.0,
                Zone::Left => -1.0,
                _ => 1.0,
            };
            locations.push(json!({
                "service": {"rid": service, "rtype": "entertainment"},
                "positions": [{"x": x, "y": y, "z": 0.0}],
            }));
            zones.push((service.to_string(), *zone));
        }
        let made = self.call(
            "POST",
            "entertainment_configuration",
            Some(json!({
                "metadata": {"name": "PC Sync"},
                "configuration_type": "screen",
                "stream_proxy": {"mode": "auto"},
                "locations": {"service_locations": locations},
            })),
        )?;
        let area = made[0]["rid"].as_str().context("The bridge didn't return the new area")?.to_string();
        let config = self.call("GET", &format!("entertainment_configuration/{area}"), None)?;
        let channels = config[0]["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let service = c["members"][0]["service"]["rid"].as_str()?;
                Some((c["channel_id"].as_u64()? as u8, zones.iter().find(|(s, _)| s == service)?.1))
            })
            .collect();
        let old = std::mem::replace(&mut self.hue.area, area);
        self.hue.channels = channels;
        self.hue.lights = placed.iter().map(|(l, _)| l.id.clone()).collect();
        if !old.is_empty() {
            // It may already have been removed in the Hue app.
            let _ = self.call("DELETE", &format!("entertainment_configuration/{old}"), None);
        }
        Ok(())
    }

    fn action(&self, action: &str) -> Result<()> {
        self.call("PUT", &format!("entertainment_configuration/{}", self.hue.area), Some(json!({"action": action}))).map(drop)
    }

    async fn connect(&self) -> Result<DTLSConn> {
        let auth = self
            .agent
            .get(format!("https://{}/auth/v1", self.ip))
            .header("hue-application-key", &self.hue.username)
            .call()?;
        let identity = auth
            .headers()
            .get("hue-application-id")
            .context("The bridge doesn't know this app any more. Run setup again")?
            .as_bytes()
            .to_vec();
        let key = from_hex(&self.hue.client_key)?;
        // Two libraries bring different crypto backends, so rustls needs one picked. It errors if already picked.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let socket = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
        socket.connect((self.ip.as_str(), 2100)).await?;
        let config = Config {
            psk: Some(Arc::new(move |_| Ok(key.clone()))),
            psk_identity_hint: Some(identity),
            cipher_suites: vec![CipherSuiteId::Tls_Psk_With_Aes_128_Gcm_Sha256],
            ..Default::default()
        };
        let handshake = DTLSConn::new(Arc::new(socket), config, true, None);
        Ok(tokio::time::timeout(Duration::from_secs(8), handshake).await.map_err(|_| anyhow!("The Hue stream didn't start"))??)
    }

    async fn stream(&self, screen: &watch::Receiver<ZoneColors>, mode: &mut watch::Receiver<Mode>) -> Result<()> {
        self.action("start").context("Couldn't start syncing. Is Hue Sync or another app using the lights?")?;
        let conn = self.connect().await?;
        crate::note!("Hue: syncing {} bulbs.", self.hue.channels.len());
        let mut now = ZoneColors::default();
        let mut tick = tokio::time::interval(Duration::from_millis(40));
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = mode.changed() => break,
            }
            let target = *screen.borrow();
            for (n, t) in now.iter_mut().zip(target) {
                ease(n, t, 0.35);
            }
            let colors: Vec<_> = self.hue.channels.iter().map(|&(id, zone)| (id, of(&now, zone))).collect();
            conn.write(&packet(&self.hue.area, &colors), Some(Duration::from_secs(2))).await?;
        }
        let _ = conn.close().await;
        Ok(())
    }

    /// Streams whenever syncing is on, and puts the lights back each time it goes off.
    pub async fn sync(self, screen: watch::Receiver<ZoneColors>, mut mode: watch::Receiver<Mode>) -> Result<()> {
        while *mode.wait_for(|m| *m != Mode::Idle).await? == Mode::Sync {
            self.sync_once(&screen, &mut mode).await?;
        }
        Ok(())
    }

    async fn sync_once(&self, screen: &watch::Receiver<ZoneColors>, mode: &mut watch::Receiver<Mode>) -> Result<()> {
        let before: Vec<_> = self.hue.lights.iter().map(|id| Ok((id, self.state(id)?))).collect::<Result<_>>()?;
        while *mode.borrow() == Mode::Sync {
            if let Err(e) = self.stream(screen, mode).await {
                crate::note!("Hue: {e:#}. Trying again in 5 seconds.");
                let _ = self.action("stop");
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    _ = mode.changed() => {}
                }
            }
        }
        let _ = self.action("stop");
        for (id, state) in before {
            if let Err(e) = self.set(id, state) {
                crate::note!("Hue: couldn't put a light back: {e:#}");
            }
        }
        Ok(())
    }
}

fn from_hex(text: &str) -> Result<Vec<u8>> {
    (0..text.len()).step_by(2).map(|i| Ok(u8::from_str_radix(text.get(i..i + 2).context("Bad key")?, 16)?)).collect()
}

/// One HueStream v2 message: header, area id, then channel number and 16-bit RGB for each channel.
fn packet(area: &str, colors: &[(u8, Rgb)]) -> Vec<u8> {
    let mut out = b"HueStream\x02\x00\x00\x00\x00\x00\x00".to_vec();
    out.extend(area.as_bytes());
    for (channel, rgb) in colors {
        out.push(*channel);
        for c in rgb {
            out.extend(((c.clamp(0.0, 1.0) * 65535.0) as u16).to_be_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_layout() {
        let p = packet("12345678-1234-1234-1234-123456789012", &[(0, [1., 0., 0.]), (2, [0., 0.5, 2.])]);
        assert_eq!(p.len(), 16 + 36 + 2 * 7);
        assert_eq!(&p[..11], b"HueStream\x02\x00");
        assert_eq!(p[52..59], [0, 255, 255, 0, 0, 0, 0]);
        assert_eq!(p[59..], [2, 0, 0, 127, 255, 255, 255]);
    }

    /// Needs a finished Hue setup, and moves the real lights for 8 seconds:
    /// cargo test real_hue -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn real_hue() {
        let bridge = Bridge::open(crate::Store::load().unwrap().hue.unwrap()).unwrap();
        let (stop, mut stopped) = watch::channel(Mode::Sync);
        let before: Vec<_> = bridge.hue.lights.iter().map(|id| (id.clone(), bridge.state(id).unwrap())).collect();
        let screen = crate::screen::watch();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(8)).await;
            stop.send_replace(Mode::Quit);
        });
        let result = bridge.stream(&screen, &mut stopped).await;
        let early = *stopped.borrow() == Mode::Sync;
        let _ = bridge.action("stop");
        for (id, state) in before {
            bridge.set(&id, state).unwrap();
        }
        result.unwrap();
        assert!(!early, "the stream ended early");
    }

    #[test]
    fn hex_keys() {
        assert_eq!(from_hex("00fFa1").unwrap(), [0, 255, 161]);
        assert!(from_hex("0").is_err());
        assert!(from_hex("zz").is_err());
    }
}
