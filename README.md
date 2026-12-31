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

Each bulb shows the most common colour in its part of the screen, not an average, and is as bright as that part. Any other
arrangement of bulbs works too.

## Use

Download `pc-light-sync.exe` from [Releases](https://github.com/allen1versonfr/pc-light-sync/releases), put it in a folder
of its own and open it. Or build it: `cargo build --release`.

In the window, under **Set up bulbs**:

1. **Hue**: press the round button on the bridge when asked.
2. **Energizer**: type the User Code from the Smart Life app (Me, gear, Account and Security, User Code), then scan the QR
   code with that app. The bulbs have to be in Smart Life, not only in the Energizer app.
3. Tick the bulbs to use and pick what each one follows. Flash shows which one is which.

After that it just syncs. Closing the window keeps it running, with an icon by the clock. Quit puts the lights back how they
were.

| Setting | What it does |
| --- | --- |
| Screen | all screens together, or one. Together, the left bulb follows the leftmost screen, the right bulbs the rightmost one, and the middle bulb the brighter one |
| Main colour of | each bulb's own area of the screen, or the whole screen for all bulbs together |
| Reacts to | the picture, the picture with bass making the lights jump, or only the sound |
| Brightness | of all bulbs. Each bulb also has its own |
| Dark scenes | how much dark pictures are lifted; black stays dark |
| Colour | 100% is as on the screen |
| Speed | how quickly the lights change |

In the drawing of the room, set the room's size and drag the screens and bulbs to where they are. The order of the screens
from left to right decides which one the left and right bulbs follow. A bulb moved to another side of the screens follows
that side.

More settings has **Start with Windows** and **Put the lights back while the PC is locked**. Sound is only listened to
while it is used, and never recorded.

There are a few commands for a terminal too: `scan` (lists the Hue Bridge and Tuya devices on this network and changes
nothing), `update`, `undo-update`, `log` and `version`.

## Apple Home

- **Hue bulbs** come into the Home app through the Hue Bridge itself, not this app. That also works with the PC off.
- **Energizer bulbs** and a **PC Sync** light come from this app. The QR code to add them is in the window, under
  Apple Home: scan it with the iPhone's camera. They answer only while the app is running.
- If the phone says the code is wrong, scan again: about 1 try in 80 fails for no good reason.
- PC Sync switches syncing on and off, and its brightness is for all bulbs together.
- An Energizer bulb's brightness works while it follows the screen. A colour picked on the phone stays until the bulb, or
  PC Sync, is switched off and on again.
- Hue bulbs ignore the phone while they sync. Dim them with PC Sync, or switch it off first.

The HomeKit part is [edgelink-hap](https://crates.io/crates/edgelink-hap), a Rust take on what Homebridge does.
`vendor/edgelink-libmdns` is a copy of its network library with one record added, which pairing by QR code needs.

## Good to know

- Updates never touch the setup: it is stored apart from the exe. The app looks for a new version every 6 hours and says so;
  a download is checked by SHA-256 and has to start before it replaces the old version.
- The folder `.pc-light-sync` in your user folder holds the settings, the log and the pairing with Apple Home. Keep it private.

- Hue and Energizer keys are kept in Windows Credential Manager. The internet is only needed for the Smart Life login during setup, and for
  Philips' bridge lookup if the bridge doesn't answer on the local network.
- The Smart Life login uses Home Assistant's public app ID, as
  [tuya-local](https://github.com/make-all/tuya-local) does, because Tuya only accepts known apps there.
- Close the Smart Life app while syncing: a Tuya bulb takes one local connection at a time.

## Not built yet

HDR colours, and screens turned
to portrait.

## Tests

`cargo test`. These need the real thing: `cargo test NAME -- --ignored --nocapture`, with `real_screens`, `real_sound`, `real_hue`, `real_energizer` or
`phone_controls` (plays an iPhone that pairs with the app).

To try the window without touching real bulbs, run a debug build with `PC_LIGHT_SYNC_PRETEND=1`. How it should look is in
[DESIGN.md](DESIGN.md).

A new version in `Cargo.toml` with a `CHANGELOG.md` section is released by GitHub Actions once it is on `main`.
