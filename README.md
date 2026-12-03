# Qubit

A fast, native macOS Kubernetes IDE built in Rust with [GPUI](https://www.gpui.rs/) and [kube-rs](https://kube.rs/).

## Features

- **Native GPU-accelerated UI** — 120Hz ProMotion transitions, virtualized resource tables (`uniform_list`), Light & neutral carbon Dark themes, and borderless bento panes.
- **Full Kubernetes resource coverage** — 27 resource views across Cluster, Workloads, Network, Config, Storage, Access Control, Helm v3 releases (native Secret decoder), and live Custom Resource Definitions (CRDs).
- **Progressive parallel loading** — two-stage HTTP/2 cluster snapshots with automatic kubeconfig context discovery and namespace scoping.
- **Live Inspector** — resource overview, syntax-highlighted YAML (clean/full), streaming container logs with filter & follow, native Kubernetes WebSocket `exec` shell, CRD instance browser, and scoped events.
- **Instant Command Palette (`⌘K`)** — fuzzy-search across clusters, namespaces, views, live resources, and IDE actions with keyed per-row animations.
- **Direct cluster actions** — scale replicas, rollout restart, copy YAML/`kubectl` commands, reveal base64 Secrets, and delete resources.

## Workspace Layout

- `crates/qubit-app` — GPUI application, workspace state, keyboard shortcuts, and views (`topbar`, `sidebar`, `overview`, `table`, `inspector`, `palette`).
- `crates/qubit-kube` — async Kubernetes API client, kubeconfig & exec-plugin PATH resolution, Helm v3 release decoder, streaming logs, WebSocket exec, and demo sandbox cluster.
- `crates/qubit-ui` — theme tokens, 120Hz motion primitives, flat bento components, native text input, YAML/log/CLI syntax highlighting, and embedded icons/fonts.
- `scripts/bundle.sh` — builds a signed `Qubit.app` macOS application bundle.

## Running & Building

```sh
# Run in development
cargo run --release -p qubit-app

# Probe a kubeconfig context from the CLI
cargo run --release -p qubit-app -- --probe <context-name>

# Run workspace tests
cargo test --workspace

# Build macOS Qubit.app bundle (outputs target/Qubit.app)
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
