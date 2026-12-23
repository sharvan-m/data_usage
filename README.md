<div align="center">

<img src="assets/logo.png" width="96" alt="Data Usage logo">

# Data Usage

**See how much internet data your PC uses, by app, by day and by network.**

![Version](https://img.shields.io/badge/version-2.5.0-2370cd)
![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-2370cd)
[![Build](https://github.com/sharvan-m/data_usage/actions/workflows/build.yml/badge.svg)](https://github.com/sharvan-m/data_usage/actions/workflows/build.yml)
![Built with Rust](https://img.shields.io/badge/built%20with-Rust-e76624)

![Data Usage in dark mode](docs/dark.png)

</div>

Data Usage brings the "Data usage" screen from your phone to your PC. On Windows it reads the history Windows already keeps, so your past data appears the first time you open it. On Linux, which keeps no such history, a small recorder counts from the day you install it. There is no account, and nothing you do is sent anywhere.

## Download

| Your system | File |
|---|---|
| Windows 10 or 11, most PCs | [`DataUsage-windows-x64.exe`](https://github.com/sharvan-m/data_usage/releases/latest/download/DataUsage-windows-x64.exe) |
| Windows 11 on ARM (Snapdragon) | [`DataUsage-windows-arm64.exe`](https://github.com/sharvan-m/data_usage/releases/latest/download/DataUsage-windows-arm64.exe) |
| Ubuntu, Debian, Mint | [`DataUsage-linux-x64.deb`](https://github.com/sharvan-m/data_usage/releases/latest/download/DataUsage-linux-x64.deb) |
| Other Linux, 64-bit Intel or AMD | [`DataUsage-linux-x64.tar.gz`](https://github.com/sharvan-m/data_usage/releases/latest/download/DataUsage-linux-x64.tar.gz) |
| Linux on 64-bit ARM (Raspberry Pi and others) | [`.deb`](https://github.com/sharvan-m/data_usage/releases/latest/download/DataUsage-linux-arm64.deb) or [`.tar.gz`](https://github.com/sharvan-m/data_usage/releases/latest/download/DataUsage-linux-arm64.tar.gz) |

The Linux and ARM versions are new. If something doesn't work, please [open an issue](https://github.com/sharvan-m/data_usage/issues/new/choose).

## Features

**Overview**
- **Periods:** today, 7 days, 30 days, this month, last month, or everything saved so far
- **Networks:** each one with its share of the total; click one to see only that network
- **Apps:** ranked by data used, with search, and details for the last 7 days
- **Graph and table:** downloads and uploads by hour, day or month, with a comparison to the period before
- **Data limits:** per network or for all of them, with an estimate for the end of the month
- **Live speed** for the last 60 seconds
- **Block internet** for a chosen app, using Windows Firewall (Windows only)
- **Export** the current view as a CSV spreadsheet

**Insights**
- **What just used my data:** the apps behind the last 10 minutes
- **Weekly summary:** total, busiest day and top apps for any saved week
- **Heatmap:** the hours of the week in which you use the most
- **Used while you were away:** what your PC downloads when nobody is using it

**Everywhere**
- **Mini speed window** that stays above other apps (`Ctrl+Alt+N`, Windows only)
- **Hotspot mode** that counts each connection to a phone's hotspot and tells you as it adds up
- **Notifications** at 80% and 100% of a limit, and a summary of each finished week
- **Longer history:** Windows forgets after about 60 days, Data Usage doesn't
- **Automatic refresh**, from every 10 seconds to every 5 minutes
- **Updates itself:** new versions download in the background, and one click on **Restart to update** installs them
- **Real loading progress:** the Refresh button shows how many questions the system has answered, never a guess
- **Leave and get notified:** hide the app during a long read, and a notification tells you when it is finished
- **Smooth movement** that follows the animation setting of your system and costs nothing at rest
- **Light and dark** themes, following your system or your choice

![Insights](docs/insights.png)

<details>
<summary>Light mode</summary>

![Data Usage in light mode](docs/light.png)

</details>

The screenshots use made-up data from the built-in demo mode.

## Lightweight by design

Version 2 is a rewrite in Rust that draws its own window: with Direct2D on Windows, and with X11 and its own drawing code on Linux. There is no browser engine and no .NET runtime.

| | Version 1 (C#, WPF) | Version 2 (Rust) |
|---|---|---|
| Memory in use | about 177 MB | about 60 MB |

Measured as working set on one Windows 11 PC, with the same data. Your numbers will vary.

## Install

### Windows

1. Download `DataUsage-windows-x64.exe` from the [latest release](https://github.com/sharvan-m/data_usage/releases/latest).
2. Put it in a folder of its own that you can write to, such as `C:\Users\you\Apps\DataUsage`.
3. Open it. The first start reads up to 60 days of history from Windows and finishes that in the background. Later starts show your saved numbers right away. You don't have to wait: choose **Leave and get notified** on the left.

The file isn't signed, so Windows SmartScreen may warn you the first time. You can check the download against the SHA-256 on the release page, or build it yourself.

To uninstall, allow any blocked apps again and turn off "Start with Windows" in Settings, then exit the app and delete the folder.

### Linux

With the `.deb`:

```sh
sudo apt install ./DataUsage-linux-x64.deb
```

With the `.tar.gz`, for you alone and without administrator rights:

```sh
tar -xzf DataUsage-linux-x64.tar.gz
cd data-usage-*
./install.sh          # "./install.sh remove" takes it away again
```

Then open **Data Usage** from your apps menu. The first time you open it, it starts the recorder, which keeps counting after you close the window. Turn on **Record from sign-in** in Settings so it also runs after a restart.

It works on X11, and on Wayland through XWayland, which nearly every desktop includes. `curl`, `notify-send`, `xdg-open` and `zenity` or `kdialog` are used if they are there: for updates, notifications, opening the folder, and choosing where to save.

## Updates

Data Usage looks for a new version when it starts and once a day, and downloads it in the background. When it is ready, **Restart to update** appears at the bottom left. Click it, and the app closes, replaces itself and opens again. Your settings and history stay as they are.

A download is only used if its SHA-256 is the one GitHub lists for that file. On Linux, the `.deb` version asks for your password, because it is installed for everyone on the PC. If the app can't replace itself, for example in a folder you can't write to, it offers the download page instead.

Versions before 2.5.0 can't do this yet, so update those by hand once.

## Build from source

**Windows:** you need 64-bit Windows 10 or 11 (tested on Windows 11), [Rust](https://rustup.rs), and the Visual Studio C++ Build Tools with a Windows SDK.

```powershell
git clone https://github.com/sharvan-m/data_usage.git
cd data_usage
cargo build --release
.\target\release\DataUsage.exe
```

The result is a single `DataUsage.exe` of about 0.8 MB that needs nothing else installed.

If the build fails with `LNK1104: cannot open file`, the folder path is probably too long. Clone into a shorter one, such as `C:\src`.

**Linux:** you only need [Rust](https://rustup.rs). The result is one file that runs on any distribution.

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
```

## Usage

Pick a period at the top right and a network on the left. Click an app to see its details, or hover over the graph for exact numbers.

To block an app on Windows, click it and choose **Block internet**. Windows asks for your permission, because this adds rules to Windows Firewall. The rules stay active when Data Usage is closed. To undo it, choose **Allow internet** on the app or under "Blocked apps" in Settings.

| Key | Action |
|---|---|
| `Tab`, `Enter` | Move between controls and select |
| `Up`, `Down` | Scroll the app list |
| `Page Up`, `Page Down` | Scroll the main column |
| `F5` | Refresh |
| `Ctrl+F` | Find an app |
| `Esc` | Close the limit form, clear the search, or go back to the overview |
| `Ctrl+Alt+N` | Show or hide the mini speed window, from any app (Windows) |

| Option | Effect |
|---|---|
| `--demo` | Show made-up data, for trying it out or taking screenshots |
| `--demo --slow` | The same, with waiting times to show the loading states |
| `--period today\|7\|30\|cycle\|last\|all` | Choose the starting period |
| `--theme light\|dark` | Ignore the theme of your system |

## Privacy

Your usage never leaves your PC. Data Usage reads the totals from your system and shows them on your screen. The only internet connection it makes is to GitHub, when it starts and once a day, to look for a new version and download it. You can turn that off in Settings. It writes two files, next to the exe on Windows and in `~/.local/share/data-usage` on Linux:

- `settings.txt`: your settings and limits
- `history.txt`: the saved history, including the names of apps and networks you have used

Delete `history.txt` to erase the saved history. If you turn on "Start with Windows", the app also adds itself to your Windows startup list. "Record from sign-in" on Linux adds a file in `~/.config/autostart`. Blocked apps are kept as rules in Windows Firewall.

## Limitations

**On Windows**
- History starts with what Windows still has, about 60 days, and grows from there. Open the app at least once every two months to avoid gaps.
- Alerts, hotspot totals and "Used while you were away" only work while the app is running. Turn on "Keep running when closed" for that.
- The mini window can't appear above games in exclusive full-screen mode. Borderless mode works.
- Windows doesn't name the app for some traffic. It appears as "Not named by Windows".
- Parts of Windows, Microsoft Store apps and apps that Windows doesn't name can't be blocked. An app that moves to a new folder when it updates has to be blocked again. Blocking works only while Windows Firewall is on.

**On Linux**
- Data is only counted while the recorder runs, from the day you install it.
- Apps are known by their TCP connections. Video in browsers often uses UDP (QUIC), which Linux doesn't count per app, so it appears as "Not named by Linux", as do programs of other users and packet overhead. The totals for each network include all of it.
- "Used while you were away" needs X11, as Wayland doesn't tell apps when you are away.
- Blocking apps, the mini speed window and the icon next to the clock are missing.

**Everywhere**
- Usage is counted per app, not per website.
- Limits warn you. They don't stop your connection.
- Totals can include local network traffic, such as copying files between devices.
- Screen readers can't read the window's contents yet.

## How it works

| File | Purpose |
|---|---|
| [`src/win.rs`](src/win.rs) | The window on Windows: input, timers, notifications and the tray icon |
| [`src/os_win.rs`](src/os_win.rs) | Asks Windows for usage, app names and icons |
| [`src/linux/app.rs`](src/linux/app.rs) | The window on Linux |
| [`src/linux/meter.rs`](src/linux/meter.rs) | The recorder on Linux |
| [`src/linux/os.rs`](src/linux/os.rs) | Asks Linux for networks, app names and icons |
| [`src/ui.rs`](src/ui.rs) | Overview: layout, graph, limits and alerts |
| [`src/ui/pages.rs`](src/ui/pages.rs) | Insights, Settings, the mini window and hotspot mode |
| [`src/data.rs`](src/data.rs) | Collects usage on its own thread |
| [`src/history.rs`](src/history.rs) | The saved history |
| [`src/firewall.rs`](src/firewall.rs) | Blocks and allows apps in Windows Firewall |
| [`src/update.rs`](src/update.rs) | Finds, downloads and installs new versions |
| [`src/motion.rs`](src/motion.rs) | Springs for everything that moves |
| [`src/gfx/d2d.rs`](src/gfx/d2d.rs), [`soft.rs`](src/gfx/soft.rs) | Drawing on Windows and on Linux |
| [`src/date.rs`](src/date.rs) | Local calendar days |
| [`src/settings.rs`](src/settings.rs) | Saves settings and limits |

On Windows, usage comes from the [`ConnectionProfile`](https://learn.microsoft.com/uwp/api/windows.networking.connectivity.connectionprofile) API: `GetNetworkUsageAsync` for daily and hourly totals and `GetAttributedNetworkUsageAsync` for apps. Each question takes Windows a second or two, so finished days are read once and then kept in `history.txt`.

On Linux, the recorder reads the counters of the network adapter every two seconds, and asks the kernel (`sock_diag`) how much each connection moved and which program holds it. This needs no administrator rights.

Run the tests with `cargo test`. Add `-- --include-ignored` for the one that asks GitHub. [`packaging/`](packaging) also has tests that let an older version update itself.

## Contributing

Bug reports and suggestions are welcome in [Issues](https://github.com/sharvan-m/data_usage/issues). Please include your system and the version shown at the bottom left of the app.
