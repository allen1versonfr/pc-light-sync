# PC Light Sync

A small Windows app that makes room lights follow the PC screen.

- **Philips Hue** bulbs change about 25 times a second, through the bridge's local Entertainment stream.
- **Energizer Smart RGB** bulbs (made by Tuya) change up to 4 times a second, smoothed, controlled directly over Wi-Fi.
- The graphics card shrinks each frame to about 60 x 33 pixels before the processor looks at it.

| Bulb | Follows |
| --- | --- |
| 3 Hue bulbs, right wall | right edge of the screen: top, middle, bottom |
| Energizer, far wall | middle of the screen |
| Energizer, back-left corner | left edge of the screen |

Setup lights each bulb and asks where it is, so any other arrangement works too.

## Use

Download `pc-light-sync.exe` from [Releases](https://github.com/allen1versonfr/pc-light-sync/releases), put it in a folder
of its own and run it in a terminal. Or build it: `cargo build --release`.

The first run sets everything up:

1. Press the round button on the Hue Bridge when asked.
2. Say where each glowing bulb is.
3. For Energizer, type the User Code from the Smart Life app (Me, gear, Account and Security, User Code), then scan the
   QR code with that app. The bulbs have to be in Smart Life, not only in the Energizer app.

After that it just syncs. Ctrl+C stops it and puts the lights back how they were.

| Command | What it does |
| --- | --- |
| `pc-light-sync` | sync (sets up first if needed) |
| `pc-light-sync setup` | set up again, for new bulbs, a moved bulb or a changed key |
| `pc-light-sync setup-energizer` | set up only the Energizer bulbs, keeping Hue as it is |
| `pc-light-sync update` | install the newest version; `undo-update` goes back |
| `pc-light-sync log` | show where the log is, and its newest lines |
| `pc-light-sync scan` | list the Hue Bridge and Tuya devices on this network; changes nothing |

## Apple Home

- **Hue bulbs** come into the Home app through the Hue Bridge itself, not this app. That also works with the PC off.
- **Energizer bulbs** and a **PC Sync** switch come from this app. While it runs and isn't paired yet, it shows a QR code:
  scan it with the iPhone's camera. They answer only while the app is running.
- If the phone says the code is wrong, scan again: about 1 try in 80 fails for no good reason.
- A colour picked on the phone stays on that Energizer bulb until PC Sync is switched off and on again.
- Hue bulbs ignore the phone while they sync. Switch PC Sync off first.

The HomeKit part is [edgelink-hap](https://crates.io/crates/edgelink-hap), a Rust take on what Homebridge does.
`vendor/edgelink-libmdns` is a copy of its network library with one record added, which pairing by QR code needs.

## Good to know

- Updates never touch the setup: it is stored apart from the exe. The app looks for a new version every 6 hours and says so;
  a download is checked by SHA-256 and has to start before it replaces the old version.
- The folder `.pc-light-sync` in your user folder holds the log and the pairing with Apple Home. Keep it private.

- Hue and Energizer keys are kept in Windows Credential Manager. The internet is only needed for the Smart Life login during setup, and for
  Philips' bridge lookup if the bridge doesn't answer on the local network.
- The Smart Life login uses Home Assistant's public app ID, as
  [tuya-local](https://github.com/make-all/tuya-local) does, because Tuya only accepts known apps there.
- Close the Smart Life app while syncing: a Tuya bulb takes one local connection at a time.

## Not built yet

Sound (Audio and Mix modes), a tray icon, lights back to normal when the PC locks, a second screen, and HDR colours.

## Tests

`cargo test`. These need the real thing: `cargo test NAME -- --ignored --nocapture`, with `real_screen`, `real_hue` or
`phone_controls` (plays an iPhone that pairs with the app).

A new version in `Cargo.toml` with a `CHANGELOG.md` section is released by GitHub Actions once it is on `main`.
