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

```powershell
cargo build --release
.\target\release\pc-light-sync.exe
```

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
| `pc-light-sync scan` | list the Hue Bridge and Tuya devices on this network; changes nothing |

## Good to know

- Keys are kept in Windows Credential Manager. The internet is only needed for the Smart Life login during setup, and for
  Philips' bridge lookup if the bridge doesn't answer on the local network.
- The Smart Life login uses Home Assistant's public app ID, as
  [tuya-local](https://github.com/make-all/tuya-local) does, because Tuya only accepts known apps there.
- Close the Smart Life app while syncing: a Tuya bulb takes one local connection at a time.

## Not built yet

Sound (Audio and Mix modes), a tray icon, lights back to normal when the PC locks, a second screen, and HDR colours.

## Tests

`cargo test`. With a real screen: `cargo test real_screen -- --ignored --nocapture`.
