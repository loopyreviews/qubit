# gpui 0.2.2, vendored

The crates.io release of `gpui` 0.2.2 (Apache-2.0, LICENSE-APACHE), patched in through
`[patch.crates-io]` in `.cargo/config.toml`. The examples are left out (and their `[[example]]`
targets dropped from `Cargo.toml`).

## Changes

- `src/platform/windows/directx_renderer.rs` (`get_font_info`): the grayscale enhanced contrast is
  0 instead of the system's (1.0 by default). The boost thickens dark text at 100% scale until the
  letters crowd together; without it Suisse Intl on Windows has the weight it has on macOS.
- `src/taffy.rs:312`: two float literals typed as `f32`, which silences a future-incompatibility
  warning that a path dependency (unlike a registry one) prints on every build.

To move to a newer gpui, drop this directory and the patch, then redo the change above if the
newer release still needs it.
