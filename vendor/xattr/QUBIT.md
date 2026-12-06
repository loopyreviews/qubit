# xattr 0.2.3, vendored

The crates.io release (MIT OR Apache-2.0), patched in through `[patch.crates-io]` in
`.cargo/config.toml` for gpui's `zed-async-tar`. One change, in `src/sys/mod.rs`: on Linux and
Android `ENOATTR` is `libc::ENODATA`, since libc 0.2.190 dropped its `ENOATTR` alias there and the
crate no longer built for Linux. Drop it once gpui moves to xattr 1.x.
- `src/sys/linux_macos/macos.rs`: `u32` for libc's deprecated `uint32_t`.
