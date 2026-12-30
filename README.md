# Crimp

![Rust](https://img.shields.io/badge/Rust-1.100%2B%20(edition%202024)-orange?logo=rust)
![Platform](https://img.shields.io/badge/Platform-Linux%20PipeWire-blue)
![License](https://img.shields.io/badge/License-MIT-green)

**Crimp** is a lightweight PipeWire **patchbay GUI** (an alternative to `qpwgraph`), **routing & blocklist daemon**, and **live DSP / settings inspector** for Linux written in pure Rust.

---

## Quick Install

Download the latest prebuilt Linux release from GitHub (falls back to building from source if needed), install **`crimp`** + **`crimp-ui`**, register the desktop entry (`.desktop`), and enable `crimp.service`:

```bash
curl -fsSL https://raw.githubusercontent.com/mychalVidea/crimp/main/install.sh | bash
```

Check system compatibility without installing (Arch/CachyOS, Fedora/Ultramarine, Debian/Ubuntu):

```bash
curl -fsSL https://raw.githubusercontent.com/mychalVidea/crimp/main/install.sh | bash -s -- --check
```

Uninstall (keeps `~/.config/crimp/rules.toml`):

```bash
curl -fsSL https://raw.githubusercontent.com/mychalVidea/crimp/main/install.sh | bash -s -- --uninstall
```

Packages are also available for **Arch / CachyOS** ([`contrib/PKGBUILD`](contrib/PKGBUILD)), **Fedora / Ultramarine** ([`contrib/crimp.spec`](contrib/crimp.spec)), and **Debian / Ubuntu** (`.deb` attached to GitHub Releases).

---

## Key Features

- **Native `egui` + `glow` Patchbay (`crimp-ui`):** No Electron bloat. Drag nodes, wire Bézier cables between ports, stereo L+R linking, undo/redo, search, and clean saved layouts (ephemeral loopback/portal streams are ignored automatically).
- **Active Topology Guard (`crimp` daemon):** Unlike passive patchbays, Crimp watches the PipeWire registry and enforces `[[deny]]` and `[[route]]` rules against WirePlumber auto-linking.
- **Stable Metadata Matching:** Matches `node.name`, `node.description`, `node.nick`, `application.name`, `media.name`, `application.process.binary`, and `target.object` first — `instance = N` is only used when multiple live streams are completely identical, with a UI warning suggesting named virtual buses.
- **Respectful Default Device Handling:** Switching default output/input in KDE Plasma or `wpctl` is respected by default (`enforce_default_sink = false`, `enforce_default_source = false`), with optional locking in Settings.
- **Live PipeWire Clock & Settings Inspector:** View and adjust effective latency (ms), quantum, sample rate, min/max/limit quantum, allowed rates, power-of-two quantum, and raw `settings` / `default` / `core` properties.
- **Virtual Audio Buses (`[[virtual_sink]]`):** Declarative null sinks managed directly by the daemon (one-click `Stream-Game` / `Stream-Voice` presets included).
- **Scenes & System Tray (`crimp-ui --tray`):** Save and switch full audio presets from the top bar or tray icon, with optional autostart (`crimp.service` + tray).
- **Versioned GitHub Releases & Hot-Reload:** Config changes in `~/.config/crimp/rules.toml` hot-reload automatically or via `crimp reload`.

---

## AI & Terminal Automation

Every query and mutation command supports `--json` for scripts, shell pipelines, and AI agents:

```bash
# Inspect live audio graph, nodes, port IDs, and links
crimp graph --json

# Create a named virtual sink to isolate game / voice / OBS tracks
crimp virtual-sink add crimp_stream_game --desc "Stream-Game" --json

# Wire output node:port -> input node:port (persisted to rules.toml)
crimp link 84:841 120:1201 --json

# Remove a link (add --no-persist for temporary change)
crimp unlink 155 --json

# Preview or clean duplicate, disabled auto, and stale hardware rules
crimp cleanup --dry-run --json
crimp cleanup --json

# Control live DSP clock and default-device locking
crimp set-quantum 256 --json
crimp set-rate 48000 --json
crimp enforce-default sink off --json

# Raw JSON IPC passthrough (reads argument or stdin with "-")
crimp ipc '{"cmd":"status"}'
```

---

## Workspace Layout

```text
crimp/
├── Cargo.toml                 # Workspace + daemon & CLI (`crimp`)
├── install.sh                 # One-line GitHub installer
├── crimp.svg                  # Vector application icon
├── contrib/
│   ├── crimp.desktop          # Desktop application entry (`crimp-ui`)
│   ├── crimp.service          # systemd --user unit for the daemon
│   ├── crimp.spec             # Fedora / Ultramarine RPM spec
│   └── PKGBUILD               # Arch / CachyOS package recipe
├── .github/workflows/
│   └── release.yml            # CI build & versioned GitHub Releases (.tar.gz + .deb)
├── crimp-proto/               # Pure Rust core (config, detect, graph, rules, ipc, update)
├── crimp-ui/                  # Native GUI Patchbay, Settings & Rules (`eframe`/`glow`)
└── src/                       # PipeWire daemon + CLI (`main.rs`, `pw_thread.rs`)
```

---

## Build From Source

Requires **Rust 1.100+** (`edition = "2024"`), PipeWire dev headers, and `clang`:

- **Arch / CachyOS:** `sudo pacman -S pipewire clang pkgconf`
- **Ubuntu / Debian:** `sudo apt install libpipewire-0.3-dev libspa-0.2-dev clang pkg-config`
- **Fedora:** `sudo dnf install pipewire-devel clang pkgconf-pkg-config`

```bash
cargo build --release --workspace
```

Binaries are written to `target/release/crimp` and `target/release/crimp-ui`.

---

## Configuration (`~/.config/crimp/rules.toml`)

```toml
[ipc]
enabled = true

[dsp]
default_quantum = 1024
default_rate = 48000

[pw_settings]
min_quantum = 64
max_quantum = 2048
allowed_rates = [44100, 48000, 96000]
power_of_two_quantum = true
enforce_default_sink = false
enforce_default_source = false

[[virtual_sink]]
name = "crimp_stream_game"
description = "Stream-Game"
channels = 2
positions = ["FL", "FR"]

[[deny]]
name = "Block HDMI monitor into Discord"
enabled = true
source = { node_name = "alsa_output.*hdmi*.monitor" }
target = { application_name = "WEBRTC VoiceEngine" }

[[route]]
name = "Firefox to virtual bus"
enabled = true
exclusive = true
source = { application_name = "Firefox" }
target = { node_name = "crimp_stream_game" }

[[dsp_profile]]
name = "DAW low-latency"
enabled = true
priority = 100
source = { application_name = "REAPER" }
quantum = 128
rate = 48000
```

---

## CLI Reference

| Command | Description |
| :--- | :--- |
| `crimp` / `crimp daemon` | Start the PipeWire daemon (auto-reconnects on PipeWire restart) |
| `crimp ui` | Launch `crimp-ui` |
| `crimp doctor [--json]` | Check OS, `libpipewire-0.3`, socket, display server, and audio hardware |
| `crimp auto [--apply] [--json]` | Detect output/mic/HDMI and suggest (or save) safe rules |
| `crimp update [--check] [--force]` | Check and install the latest release from GitHub |
| `crimp status [--json]` | Show daemon status and counters |
| `crimp config [--json]` | Print active configuration (TOML or JSON) |
| `crimp settings [--json]` | Show live PipeWire clock, metadata, and default devices |
| `crimp set-setting <KEY> <VAL\|auto> [--json]` | Update a PipeWire `settings` metadata key |
| `crimp set-default-sink <NAME\|auto> [--json]` | Switch `default.audio.sink` |
| `crimp set-default-source <NAME\|auto> [--json]` | Switch `default.audio.source` |
| `crimp enforce-default <sink\|source> <on\|off> [--json]` | Lock or respect external system default changes |
| `crimp graph [--json]` | List live PipeWire nodes, ports, and links |
| `crimp link <OUT_N:OUT_P> <IN_N:IN_P> [--no-persist] [--no-replace] [--json]` | Create a link |
| `crimp unlink <LINK_ID> [--no-persist] [--json]` | Destroy a link |
| `crimp virtual-sink <list\|add\|remove> [NAME] [--desc D] [--channels N] [--json]` | Manage virtual null sinks |
| `crimp cleanup [--dry-run] [--json]` | Prune duplicate, disabled auto, and stale hardware rules |
| `crimp block-list [--json]` | Show recent blocked auto-links |
| `crimp ipc <JSON\|->` | Send a raw `IpcRequest` JSON payload to the daemon socket |
| `crimp check [--json]` | Validate `rules.toml` offline |
| `crimp reload [--json]` | Hot-reload `rules.toml` |
| `crimp set-quantum <N\|auto> [--json]` | Set live `clock.force-quantum` |
| `crimp set-rate <N\|auto> [--json]` | Set live `clock.force-rate` |
| `crimp shutdown [--json]` | Cleanly stop the daemon |

---

## License

MIT — see [`LICENSE`](LICENSE).
