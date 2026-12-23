<div align="center">

<img src="assets/logo.png" width="96" alt="Data Usage logo">

# Data Usage

**See how much internet data your Windows PC uses, by app, by day and by network.**

![Version](https://img.shields.io/badge/version-2.0.0-2370cd)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-2370cd)
![Built with Rust](https://img.shields.io/badge/built%20with-Rust-e76624)

![Data Usage in dark mode](docs/dark.png)

</div>

Data Usage brings the "Data usage" screen from your phone to your PC. It reads the history Windows already keeps, so your past data appears the first time you open it. There is no background service, no account and no admin permission.

## Features

- **Time periods:** today, 7 days, 30 days, or your own monthly cycle
- **Networks:** totals for every Wi-Fi or wired network, together or one at a time
- **Apps:** ranked by data used, with downloads, uploads, networks and the last 7 days for each
- **Graph and table:** by hour for today, by day for longer periods
- **Comparison:** how this period compares with the one before
- **Data limits:** a monthly limit for each network or for all of them, with a warning at 80%
- **Live speed:** current download and upload speed over the last 60 seconds
- **Light and dark:** follows your Windows theme

<details>
<summary>Light mode</summary>

![Data Usage in light mode](docs/light.png)

</details>

The screenshots use made-up data from the built-in demo mode.

## Lightweight by design

Version 2 is a rewrite in Rust that draws its window directly with Direct2D. There is no browser engine and no .NET runtime.

| | Version 1 (C#, WPF) | Version 2 (Rust) |
|---|---|---|
| Memory in use | about 177 MB | about 50 to 60 MB |

Measured as working set on one Windows 11 PC, with the same data. Your numbers will vary.

## Build and run

You need 64-bit Windows 10 or 11 (tested on Windows 11), [Rust](https://rustup.rs), and the Visual Studio C++ Build Tools with a Windows SDK.

```powershell
git clone https://github.com/sharvan-m/data_usage.git
cd data_usage
cargo build --release
.\target\release\DataUsage.exe
```

The result is a single `DataUsage.exe` of about 0.5 MB. Put it in any folder you can write to; its settings are saved next to it.

If the build fails with `LNK1104: cannot open file`, the folder path is probably too long. Clone into a shorter one, such as `C:\src`.

## Usage

Pick a period at the top right and a network on the left. Click an app to see its details, or hover over the graph for exact numbers.

| Key | Action |
|---|---|
| `Tab`, `Enter` | Move between controls and select |
| `Up`, `Down` | Scroll the app list |
| `Page Up`, `Page Down` | Scroll the main column |
| `F5` | Refresh |

| Option | Effect |
|---|---|
| `--demo` | Show made-up data, for trying it out or taking screenshots |
| `--period today\|7\|30\|cycle` | Choose the starting period |
| `--theme light\|dark` | Ignore the Windows theme |

## Privacy

Data Usage makes no internet connections of its own. It reads usage totals from Windows and shows them on your screen. The only file it writes is `settings.txt`, which holds your limits and the names of networks you have used.

## Limitations

- Windows keeps about 60 days of history.
- Windows doesn't name the app for some traffic. It appears as "Not named by Windows".
- Usage is counted per app, not per website.
- Limits only warn you inside the app. They don't stop your connection or notify you while the app is closed.
- Totals can include local network traffic, such as copying files between devices.
- Screen readers can't read the window's contents yet.

## How it works

| File | Purpose |
|---|---|
| [`src/main.rs`](src/main.rs) | Window, input and timers |
| [`src/ui.rs`](src/ui.rs) | Layout, graphs and limits |
| [`src/data.rs`](src/data.rs) | Reads usage on its own thread, and finds app names and icons |
| [`src/gfx.rs`](src/gfx.rs) | Drawing helpers for Direct2D and DirectWrite |
| [`src/date.rs`](src/date.rs) | Local calendar days |
| [`src/settings.rs`](src/settings.rs) | Saves limits and known networks |

Usage comes from the Windows [`ConnectionProfile`](https://learn.microsoft.com/uwp/api/windows.networking.connectivity.connectionprofile) API: `GetNetworkUsageAsync` for daily and hourly totals, and `GetAttributedNetworkUsageAsync` for apps.

Run the tests with `cargo test`.

## Contributing

Bug reports and suggestions are welcome in [Issues](https://github.com/sharvan-m/data_usage/issues). Please include your Windows version and the version shown at the bottom left of the app.
