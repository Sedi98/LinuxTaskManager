# Contributing

Bug reports, ideas and pull requests are welcome. For a large change, open an issue first.

## Building

You need Rust 1.100 or newer and the development files of fontconfig, freetype, Wayland, XCB and xkbcommon.
On Ubuntu:

    sudo apt install libfontconfig-dev libfreetype-dev libwayland-dev libxcb1-dev libxcb-xkb-dev \
      libxkbcommon-dev libxkbcommon-x11-dev

Then `cargo run --release`.

## Checking

CI runs these two, and a pull request needs them to pass:

    cargo clippy --features driver -- -D warnings
    cargo test --features driver

`tools/check/all.sh` also drives the real program in an invisible desktop. It needs KDE's KWin, so it is optional.
If you change something visible, add a screenshot to the pull request.

## Code

- For a change users can see, add a line under `Unreleased` in `CHANGELOG.md`.
- `CLAUDE.md` has the code map and the conventions, useful for people too.
- The code is not formatted with `rustfmt`. Don't run `cargo fmt`; follow the style around you.
- Code and comments are in English.
- Every text on screen goes through `tr("…")` or `tf!("…")` and needs a line in every file of `locales/`, or a test fails.
  Where you don't know a language, write your best attempt and say so in the pull request.
  Corrections of the translations by people who speak them are welcome.
- The window never runs as root. The root helper only reads and accepts no commands.
- Don't add a setting or button that does nothing. Forced or system-critical actions ask first.

Contributions are licensed under the [MIT license](LICENSE).
