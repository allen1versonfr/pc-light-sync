# Changelog

## [0.6.1] - 2026-12-30

### Fixed
- Dark dull colours, like the dark green of an app's background, looked white on the bulbs. The darker a colour is on the
  screen, the stronger it is now made on the bulb.
- Dark grey text and panels count less, so they don't win over a coloured background.

## [0.6.0] - 2026-12-30

### Added
- Main colour of: Its own area (as before), or The whole screen, which gives every bulb the same colour.

## [0.5.1] - 2026-12-30

### Fixed
- Bulbs show the main colour of their part of the screen. Before, the colours were averaged, so red beside blue gave a purple
  that wasn't on the screen.
- With both screens, the middle bulb follows the brighter one instead of mixing the two.

## [0.5.0] - 2026-12-30

### Added
- Sound. Under Reacts to: Picture, Picture and sound (bass makes the lights jump), or Sound (only what you hear, in slowly
  changing colours). It adjusts itself to the volume and follows a change of speakers.
- Start with Windows, under More settings. It starts by the clock without opening the window.
- The lights are put back while the PC is locked, and sync again when it is unlocked. Can be turned off under More settings.
- A Rotate button that turns the drawing of the room.

### Changed
- Updates and log is now called More settings.

### Fixed
- Apple Home gave up when the app started before the PC was on the network.

## [0.4.0] - 2026-12-30

### Added
- Screens and bulbs can be dragged to their real place in the room drawing, or moved with the arrow keys.
- With several screens, their order in the room decides which one is left and which is right.
- A bulb moved to another side of the screens follows that side. Its Follows list can still say otherwise.
- The room's width and depth can be set, and the drawing is to scale.

## [0.3.0] - 2026-12-30

### Added
- A window. It has the on/off switch, the settings, the bulbs, and a drawing of the room with every bulb in its live colour.
- Screen choice: both screens together, or only the one you pick.
- Settings for brightness, dark scenes, colour strength and speed, and for each bulb its place, its own brightness and a
  button that flashes it. They are kept through updates.
- An icon by the clock. Closing the window keeps the lights running.
- Bulb setup, the Apple Home code, updates and the log are in the window too.
- Apple Home: PC Sync is now a light with a brightness for all bulbs, Hue too.

### Changed
- `setup` and `setup-energizer` are gone. Use Set up bulbs in the window. An existing setup carries over.
- In Apple Home, the PC Sync switch is replaced by the new PC Sync light, so automations with the old switch need it picked again.

### Fixed
- Colours: light is now mixed as light and not as screen numbers, and Hue bulbs get an exact colour position.
- Lights were too dark: brightness is now the scene's real brightness, and dark scenes are lifted.
- Phone colours on Energizer bulbs were off (orange came out yellowish), and whites used the coloured LEDs.
- Changing an Energizer bulb's brightness on the phone stopped it following the screen. Now it only dims it.
- An Energizer bulb could be left in the wrong mode after the app was stopped the hard way.

## [0.2.1] - 2026-12-30

### Fixed
- An iPhone said "Accessory Not Found" after scanning the code: Windows sent the app's announcements only to the PC itself.

## [0.2.0] - 2026-12-30

### Added
- Apple Home: the Energizer bulbs (on/off, brightness, colour) and a "PC Sync" switch. Scan the QR code on the PC screen
  with an iPhone to add them. Hue bulbs come into Apple Home through the Hue Bridge itself.
- Updates from GitHub Releases: `update` installs, `undo-update` goes back. The setup is kept.
- A log of messages, errors and crashes. `log` shows where it is and its newest lines.
- `setup-energizer`, to set up only the Energizer bulbs.

### Fixed
- The app crashed when Hue syncing started.

## [0.1.0] - 2026-12-30

- First version: Hue and Energizer bulbs follow the screen.
