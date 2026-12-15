# TimeWise                                            <img width="64" height="64" alt="image" src="https://github.com/user-attachments/assets/ba6923c4-265c-410a-8f1e-e8152d3144c9" />

> *Understand your screen time.*

TimeWise is a privacy-first screen time tracker for families. It helps kids (under 15) see how much time they spend on their computers — building self-awareness through data visibility and positive reinforcement, **not punishment or enforcement**. All data stays inside your home network. No cloud, no accounts, no subscriptions.

![TimeWise dashboard](docs/img/dashboard-overview.png)

## How it works

One app, two roles — chosen per OS user account on first launch:

| Role | Runs on | Does |
|---|---|---|
| **Master** | A parent's computer (one per parent, multiple allowed) | Embedded server + database + parent dashboard. Receives data from workers on the home network |
| **Worker** | Each child's computer/account | Tracks the active window, buffers locally, syncs to master(s) every 60 s, shows gentle nudges |

```
Child's Mac/PC/Linux              Parent's Mac
┌────────────────────┐            ┌─────────────────────────┐
│ Window tracker (2s)│            │ REST API (LAN :47820)   │
│ Idle pause (5 min) │   HTTP/    │ SQLite                  │
│ Local buffer       │── JSON ──▶ │ Dashboard (in-app)      │
│ Sync + heartbeat   │   LAN      │ Goals / points / merge  │
└────────────────────┘            └─────────────────────────┘
        mDNS auto-discovery · zero cloud · works offline
```

## Features

- **Passive tracking** — app + window title, session-based, categorized automatically (Games, Educational, Entertainment, Social Media, Productivity, Browsers, Other) with parent overrides
- **Parent dashboard** — per-child totals (day/week), per-app breakdown, time-of-day distribution, live online/offline status, points
- **Child status screen** — kids see their own day, goal progress, points, and a live countdown to their next break
- **Goals & points** — daily/weekly goals per child; points awarded only for completed days/weeks with actual usage
- **Gentle nudges** — positively-framed, non-blocking notifications at 90/100/110% of goal, plus stretch-break prompts after 40 min of continuous use
- **Break reminders** — parents set "remind after N minutes" per child; the child is reminded at N, N+10 and N+15 minutes of continuous use, and if they keep going the parent's computer gets a notification (also listed on the dashboard). A 5-minute break resets the count
- **Multi-device identity merge** — one child, several computers or usernames: merge devices into one child and time/goals/points combine
- **Multiple parents** — workers can report to more than one master
- **Home-network only** — mDNS auto-discovery, offline buffering with exponential-backoff resync, no data ever leaves the LAN
- **Lightweight** — Rust/Tauri 2, near-zero idle CPU, system-tray app, starts at login
- **Parent self-tracking** — optional, because awareness is for everyone

## Screenshots

| Child detail | Settings: goals, device merge, categories |
|---|---|
| ![Child detail](docs/img/dashboard-child.png) | ![Settings](docs/img/dashboard-settings.png) |

## Install

### macOS

Download `TimeWise.app` from [Releases](https://github.com/CooperWaNg-py/TimeWise/releases) (or build from source below), move it to `/Applications`, and open it.

1. On a **parent's** computer: choose **Parent (Master)** on first launch.
2. On each **child's** computer (under their own OS account): choose **Child (Worker)**, then **Search the network** and pair with the parent — or enter the parent's address manually.
3. Back on the parent's dashboard: **approve** the new device and assign it to a named child.
4. macOS may ask for Accessibility permission (needed to read window titles) and notification permission — grant both on worker machines.

### Windows

Build from source (below) or grab the CI-built installer from Actions/Releases. Windows support compiles clean; runtime testing is in progress.

### Linux

Grab the `.deb` (Debian, Ubuntu, Mint, Pop!_OS), `.rpm` (Fedora, openSUSE, RHEL) or `.AppImage` (anything else, e.g. Arch) from Releases, or build from source below. The setup steps match macOS.

Window tracking works on X11 and on the major Wayland desktops:

| Desktop | Notes |
|---|---|
| Any X11 session (Xfce, Cinnamon, MATE, i3, …) | Works out of the box |
| KDE Plasma 5/6 (Wayland) | Works out of the box (TimeWise loads a small KWin script) |
| GNOME (Wayland) | TimeWise installs a tiny GNOME Shell extension on first run; **log out and back in once** to activate it |
| Sway, Hyprland, niri, labwc, Wayfire, river | Works out of the box (wlr-foreign-toplevel protocol) |

- **Tray icon** needs `libayatana-appindicator` (installed with the package when available). On GNOME the icon only shows with the AppIndicator extension (preinstalled on Ubuntu); without a visible tray, closing the window minimizes it instead, and tracking keeps running.
- **Firewall**: the parent's computer must accept TCP port 47820 and mDNS (UDP 5353) from the home network, e.g. `sudo ufw allow 47820/tcp` or `sudo firewall-cmd --permanent --add-port=47820/tcp --add-service=mdns && sudo firewall-cmd --reload`.

## Build from source

Prerequisites: [Rust](https://rustup.rs) (stable), macOS: Xcode CLT · Windows: VS Build Tools + WebView2 · Linux: WebKitGTK 4.1 and friends:

```bash
# Debian / Ubuntu (22.04+)
sudo apt install build-essential libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev
# Fedora
sudo dnf install gcc webkit2gtk4.1-devel libayatana-appindicator-gtk3-devel librsvg2-devel
# Arch
sudo pacman -S --needed base-devel webkit2gtk-4.1 libayatana-appindicator librsvg
# openSUSE
sudo zypper install gcc webkit2gtk3-devel libappindicator3-1 librsvg-devel
```

```bash
git clone https://github.com/CooperWaNg-py/TimeWise.git
cd TimeWise
cargo test --workspace          # 57 tests
cargo build -p timewise-app     # debug binary at target/debug/timewise-app

# macOS .app bundle (output: target/release/bundle/macos/TimeWise.app)
cd crates/timewise-app && npx @tauri-apps/cli@2 build --bundles app

# Linux packages (output: target/release/bundle/{deb,rpm,appimage}/)
cd crates/timewise-app && npx @tauri-apps/cli@2 build --bundles deb,rpm,appimage
```

Run two roles on one machine for testing with separate data dirs:

```bash
TIMEWISE_HOME=/tmp/tw-master ./target/debug/timewise-app   # pick Master
TIMEWISE_HOME=/tmp/tw-worker ./target/debug/timewise-app   # pick Worker
```

## Tech

Rust · Tauri 2 · axum · rusqlite (SQLite) · reqwest · mdns-sd · Chart.js (vendored, no CDN). Workspace: `crates/timewise-core` (models, categorizer, stores) + `crates/timewise-app` (worker runtime, master server, Tauri shell, dashboard UI). CI builds and tests on Windows 10/11 (Server 2022/2025 runners), macOS 15 Sequoia and 26 Tahoe (Intel + Apple silicon), Ubuntu 22.04/24.04/26.04, Debian 12/13 and Fedora 44/45. Release installers are built on the oldest of each (Windows Server 2022, macOS 15 universal, Ubuntu 22.04, so Linux packages run on any distro with glibc 2.35+); native Debian `.deb` and Fedora `.rpm` packages are attached to each CI run as artifacts.

## Design principles

- **Awareness, not enforcement** — no lockouts, no blocking; data sparks family conversation
- **Positive reinforcement** — points and encouragement over punishment
- **Privacy by default** — everything stays on your home network
- **Simplicity** — a child who can't use it won't use it

## Status

Working MVP in active home use (macOS). Linux runs on X11, KDE Plasma, GNOME and wlroots-based Wayland desktops. Windows cross-compiles and passes CI; runtime validation ongoing. Roadmap: mobile tracking, browser-extension URL classification, printable weekly report card. See `product_requirement.md` for the full PRD.

## License

MIT
