# Changelog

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
