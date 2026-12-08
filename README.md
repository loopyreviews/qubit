<p align="center">
  <a href="https://usequbit.app">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="assets/banner-dark.png" />
      <source media="(prefers-color-scheme: light)" srcset="assets/banner-light.png" />
      <img alt="Meet Qubit: a native app for SSH, terminals and Kubernetes on macOS, Windows and Linux" src="assets/banner-light.png" width="100%" />
    </picture>
  </a>
</p>

# Qubit

A native SSH client and Kubernetes IDE for macOS, Windows and Linux, built in Rust with [GPUI](https://www.gpui.rs/), [Ghostty VT](https://ghostty.org/), and [kube-rs](https://kube.rs/).

Website: [usequbit.app](https://usequbit.app) · Download: [macOS](https://downloads.usequbit.app/latest/Qubit-macOS-arm64.dmg) (Apple silicon) · [Windows](https://downloads.usequbit.app/latest/Qubit-windows-x64-setup.exe) (x64) · Linux [.deb](https://downloads.usequbit.app/latest/qubit_amd64.deb) or [AppImage](https://downloads.usequbit.app/latest/Qubit-linux-x86_64.AppImage) (x86_64; ARM64 builds on the [download page](https://usequbit.app/download))

Qubit keeps itself up to date: it checks `downloads.usequbit.app/latest.json` at launch and every four hours, downloads a newer release in the background, and installs it when you restart or quit. It only installs builds that pass Gatekeeper and carry Loopy's Developer ID (team `A8X2693XRP`).

## Features

- **Native GPU-accelerated UI** — 120Hz ProMotion transitions, virtualized resource tables (`uniform_list`), Light & neutral carbon Dark themes, and borderless bento panes.
- **Full Kubernetes resource coverage** — 27 resource views across Cluster, Workloads, Network, Config, Storage, Access Control, Helm v3 releases (native Secret decoder), and live Custom Resource Definitions (CRDs).
- **Progressive parallel loading** — two-stage HTTP/2 cluster snapshots with automatic kubeconfig context discovery and namespace scoping.
- **Persistent Ghostty VT Exec** — live interactive PTY shell inside any pod container with Tab completion, `vim`/`top`, bracketed paste, scrollback, and automatic disconnect when leaving the Exec tab.
- **Grafana-style telemetry** — live CPU, Disk, and Memory area charts, radial gauges, node utilization bars, and stacked per-pod micro-bars powered by `metrics.k8s.io` and kubelet `/stats/summary`.
- **Live Inspector** — resource overview, syntax-highlighted YAML (clean/full), sticky streaming container logs with expandable search, Ghostty Exec shell, CRD instance browser, and scoped events.
- **Instant Command Palette (`⌘K`)** — fuzzy-search across clusters, namespaces, views, live resources, and IDE actions with keyed per-row animations.
- **Direct cluster actions** — scale replicas, rollout restart, copy YAML/`kubectl` commands, reveal base64 Secrets, and delete resources.

## Workspace Layout

- `crates/qubit-app` — GPUI application, workspace state, keyboard shortcuts, and views (`topbar`, `sidebar`, `overview`, `table`, `inspector`, `palette`).
- `crates/qubit-kube` — async Kubernetes API client, kubeconfig & exec-plugin PATH resolution, Helm v3 release decoder, streaming logs, WebSocket exec, and demo sandbox cluster.
- `crates/qubit-ui` — theme tokens, 120Hz motion primitives, flat bento components, native text input, YAML/log/CLI syntax highlighting, and embedded icons/fonts.
- `Packaging/` — `dmgbuild` drag-and-drop macOS installer layout and Retina backdrop.
- `scripts/bundle.sh` — builds, signs/notarizes (when `LOOPY_SIGNING_IDENTITY` / `LOOPY_NOTARY_PROFILE` are set), and packs `Qubit.app`, `Qubit-macOS-arm64.dmg`, and `Qubit-<version>-macOS-arm64.zip`.

## Running & Building

```sh
# Run in development
cargo run --release -p qubit-app

# Probe a kubeconfig context from the CLI
cargo run --release -p qubit-app -- --probe <context-name>

# Run workspace tests
cargo test --workspace

# Build Qubit.app + drag-and-drop Qubit-macOS-arm64.dmg (outputs target/)
./scripts/bundle.sh
```

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `⌘K` | Open Command Palette |
| `⌘B` | Toggle Sidebar |
| `⌘R` | Refresh Cluster |
| `⌘F` / `/` | Focus Table Filter |
| `⌘⇧T` | Toggle Light / Dark Theme |
| `⌘1`–`⌘6` | Jump to Overview, Pods, Deployments, Nodes, Services, Events |
| `↑` / `↓` / `↵` | Navigate & open resources |
| `Esc` | Close modal, popover, or inspector |
