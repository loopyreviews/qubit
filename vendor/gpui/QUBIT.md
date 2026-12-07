# gpui 0.2.2, vendored

The crates.io release of `gpui` 0.2.2 (Apache-2.0, LICENSE-APACHE), patched in through
`[patch.crates-io]` in `.cargo/config.toml`. The examples are left out (and their `[[example]]`
targets dropped from `Cargo.toml`).

## Changes

- `src/platform/windows/directx_renderer.rs` (`get_font_info`): the grayscale enhanced contrast is
  0 instead of the system's (1.0 by default). The boost thickens dark text at 100% scale until the
  letters crowd together; without it Suisse Intl on Windows has the weight it has on macOS.
- `src/platform/linux/x11/window.rs`: X11 windows always use the screen's own visual, never the
  32-bit ARGB one. Mesa's software Vulkan (llvmpipe, in VMs and on machines without GPU drivers)
  presents nothing at all into an ARGB window, so the window was invisible there. Qubit never draws
  a transparent window.
- `src/platform/linux/x11/client.rs`: no client-side decorations on X11 (they need that ARGB
  visual); the window manager draws the frame.
- `src/platform/linux/wayland/window.rs` `request_decorations`: a compositor without
  xdg-decoration (GNOME's mutter) never draws a server frame, so the window reports client
  decorations there whatever was asked. Upstream reported `Server`, and Qubit drew no window
  controls on GNOME.
- `src/window.rs`: `DispatchEventResult` is `pub` (it is upstream too), so the snapshot script's
  `mouse:` step can call `Window::dispatch_event` and move a simulated pointer through the real hit
  test.
- `src/taffy.rs:312`: two float literals typed as `f32`, which silences a future-incompatibility
  warning that a path dependency (unlike a registry one) prints on every build.

To move to a newer gpui, drop this directory and the patch, then redo the change above if the
newer release still needs it.
