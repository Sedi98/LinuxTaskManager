# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.0]

### Added
- The version at the bottom right of every page; a click shows what is new in it. When the program opens, it asks GitHub
  for a newer release. If there is one, a dialog shows its changes and can update to it at once; with "Later" it waits
  beside the version. This works for the AppImage, deb, rpm and tar.gz packages and needs `curl`.

## [0.2.0]

### Added
- While minimized, figures are updated every 30 seconds, which uses less power. Settings has other intervals, or the
  same speed as when open. This needs the KDE Plasma 6 desktop.

### Changed
- Uses much less memory, about 50 MB less on an Intel laptop. OpenGL is now loaded only when Vulkan can't draw the window.
- The charts of logical processors and GPU engines have a grid, as the large ones do.

## [0.1.0]

First release.

### Added
- Processes, Performance, App history, Resource Monitor, Startup apps, Users, Details and Services pages.
- Ending, suspending and prioritizing processes, managing services and startup apps, signing users off.
- Light and dark themes, tray icon, Ctrl+Shift+Esc.
- The interface in 21 languages: English, Arabic, Azerbaijani, Chinese (Simplified and Traditional), Dutch, French,
  German, Hindi, Indonesian, Italian, Japanese, Korean, Polish, Portuguese, Russian, Spanish, Thai, Turkish, Ukrainian
  and Vietnamese. Translations other than Azerbaijani are not checked by native speakers yet, and Arabic keeps the
  left-to-right layout.
- AppImage, deb, rpm and tar.gz packages for x64 and ARM64.
