#![windows_subsystem = "windows"]
// With `--cfg soft` only the tests of the Linux drawing are of interest.
#![cfg_attr(all(windows, soft), allow(dead_code, unused_imports))]
// The Linux app leaves out blocking, the mini window and the icon next to the clock.
#![cfg_attr(target_os = "linux", allow(dead_code))]
mod data;
mod date;
#[cfg_attr(target_os = "linux", path = "linux/firewall.rs")]
mod firewall;
mod gfx;
mod history;
mod motion;
#[cfg_attr(windows, path = "os_win.rs")]
#[cfg_attr(target_os = "linux", path = "linux/os.rs")]
mod os;
mod settings;
mod ui;
mod update;
#[cfg(all(windows, not(soft)))]
#[path = "win.rs"]
mod app;
#[cfg(target_os = "linux")]
#[path = "linux/app.rs"]
mod app;

/// The word after an option on the command line.
fn arg(name: &str) -> Option<String> {
    let mut a = std::env::args().skip_while(|a| a != name);
    a.next().and_then(|_| a.next())
}

#[cfg(not(all(windows, soft)))]
fn main() { app::main() }
#[cfg(all(windows, soft))]
fn main() {}
