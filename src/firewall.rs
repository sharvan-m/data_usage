//! Blocks chosen apps with rules in Windows Firewall. Reading the rules needs no special rights; changing
//! them does, so for that the app starts itself once more as administrator and Windows asks the person.
use std::collections::BTreeSet;
use windows::core::{w, Interface, Result, BSTR, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::IEnumVARIANT;
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

const GROUP: &str = "Data Usage blocked apps";
pub const FLAG: &str = "--firewall";

/// The blocked exe files in lower case, and whether the firewall is switched on at all.
#[derive(Default, Clone, Debug)]
pub struct Blocked { pub paths: BTreeSet<String>, pub on: bool }

fn rule_name(path: &str, out: bool) -> BSTR { BSTR::from(format!("Data Usage blocks {} ({})", path.to_lowercase(), if out { "out" } else { "in" })) }

/// Parts of Windows are left alone: without them the PC itself could lose its connection.
pub fn blockable(path: &str) -> bool {
    let p = path.to_lowercase();
    let windows = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into()).to_lowercase() + "\\";
    let b = p.as_bytes();
    b.len() > 7 && b[1] == b':' && b[2] == b'\\' && p.ends_with(".exe") && !p.starts_with(&windows) && !p.contains("..") && !p.contains(['"', '/', '|'])
}

fn policy() -> Result<INetFwPolicy2> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)
    }
}

pub fn list() -> Result<Blocked> {
    unsafe {
        let p = policy()?;
        let now = p.CurrentProfileTypes()?;
        let on = [NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC].into_iter().filter(|t| now & t.0 != 0).all(|t| p.get_FirewallEnabled(t).is_ok_and(|b| b.as_bool()));
        let mut r = Blocked { on, ..Default::default() };
        let all: IEnumVARIANT = p.Rules()?._NewEnum()?.cast()?;
        loop {
            let mut v = [VARIANT::default()];
            let mut n = 0;
            if all.Next(&mut v, &mut n).is_err() || n == 0 { break }
            let Ok(rule) = IDispatch::try_from(&v[0]).and_then(|d| d.cast::<INetFwRule>()) else { continue };
            if rule.Grouping().is_ok_and(|g| g == GROUP) { if let Ok(a) = rule.ApplicationName() { r.paths.insert(String::from_utf16_lossy(&a).to_lowercase()); } }
        }
        Ok(r)
    }
}

fn rule(path: &str, out: bool) -> Result<INetFwRule> {
    unsafe {
        let r: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
        r.SetName(&rule_name(path, out))?;
        r.SetGrouping(&BSTR::from(GROUP))?;
        r.SetApplicationName(&BSTR::from(path))?;
        r.SetDirection(if out { NET_FW_RULE_DIR_OUT } else { NET_FW_RULE_DIR_IN })?;
        r.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        r.SetAction(NET_FW_ACTION_BLOCK)?;
        r.SetEnabled(VARIANT_TRUE)?;
        Ok(r)
    }
}

/// Runs in the administrator copy: `--firewall block|allow <exe>...`
pub fn change(block: bool, paths: &[String]) -> Result<()> {
    unsafe {
        let rules = policy()?.Rules()?;
        for p in paths {
            if block && !blockable(p) { return Err(E_INVALIDARG.into()) }
            for out in [true, false] {
                let _ = rules.Remove(&rule_name(p, out)); // also when blocking, so there is never a second copy
                if block { rules.Add(&rule(p, out)?)?; }
            }
        }
    }
    let now = list()?;
    if paths.iter().all(|p| now.paths.contains(&p.to_lowercase()) == block) { Ok(()) } else { Err(E_FAIL.into()) }
}

/// Asks Windows for permission and makes the change. Ok(false) means the person said no.
pub fn ask(block: bool, paths: &[String]) -> Result<bool> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let exe = HSTRING::from(std::env::current_exe().unwrap_or_default().as_path());
        let args = HSTRING::from(format!("{FLAG} {}{}", if block { "block" } else { "allow" }, paths.iter().map(|p| format!(" \"{p}\"")).collect::<String>()));
        let mut i = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_NOCLOSEPROCESS, lpVerb: w!("runas"), lpFile: PCWSTR(exe.as_ptr()), lpParameters: PCWSTR(args.as_ptr()), nShow: SW_HIDE.0, ..Default::default() };
        if let Err(e) = ShellExecuteExW(&mut i) { return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(false) } else { Err(e) } }
        WaitForSingleObject(i.hProcess, INFINITE);
        let mut code = 1;
        let r = GetExitCodeProcess(i.hProcess, &mut code);
        let _ = CloseHandle(i.hProcess);
        r?;
        if code == 0 { Ok(true) } else { Err(windows::core::HRESULT(code as i32).into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_itself_is_never_blocked() {
        assert!(blockable("C:\\Program Files\\App\\app.exe") && blockable("d:\\x\\Y.EXE"));
        for p in ["C:\\Windows\\System32\\svchost.exe", "c:\\windows\\explorer.exe", "", "app.exe", "C:\\a\\..\\windows\\x.exe", "C:\\a\\b.dll", "C:\\a\" --x\\b.exe", "\\\\pc\\share\\a.exe"] { assert!(!blockable(p), "{p}") }
    }

    #[test]
    fn rules_are_built_as_intended() {
        unsafe {
            let _ = policy().unwrap();
            let r = rule("C:\\Program Files\\App\\App.exe", true).unwrap();
            assert_eq!((r.Direction().unwrap(), r.Action().unwrap(), r.Enabled().unwrap().as_bool()), (NET_FW_RULE_DIR_OUT, NET_FW_ACTION_BLOCK, true));
            assert_eq!(String::from_utf16_lossy(&r.ApplicationName().unwrap()), "C:\\Program Files\\App\\App.exe");
        }
        list().unwrap();
    }
}
