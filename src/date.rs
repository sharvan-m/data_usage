//! Local calendar days, counted from 1 January 1601 like Windows file times.
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Time::*;

const DAY: i64 = 864_000_000_000;
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
/// Monday first, like the days since 1601, which began on a Monday.
pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn ticks(f: FILETIME) -> i64 {
    ((f.dwHighDateTime as i64) << 32) | f.dwLowDateTime as i64
}

fn system(t: i64) -> SYSTEMTIME {
    let f = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
    let mut s = SYSTEMTIME::default();
    unsafe { let _ = FileTimeToSystemTime(&f, &mut s); }
    s
}

fn file(s: &SYSTEMTIME) -> i64 {
    let mut f = FILETIME::default();
    unsafe { let _ = SystemTimeToFileTime(s, &mut f); }
    ticks(f)
}

/// Now, in UTC ticks of 100 ns.
pub fn now() -> i64 {
    ticks(unsafe { GetSystemTimeAsFileTime() })
}

fn local(t: i64) -> i64 {
    let mut l = SYSTEMTIME::default();
    unsafe { let _ = SystemTimeToTzSpecificLocalTime(None, &system(t), &mut l); }
    file(&l)
}
fn local_now() -> i64 { local(now()) }

/// The local day and hour of a UTC time.
pub fn day_hour(t: i64) -> (i64, usize) { let l = local(t); (l / DAY, (l % DAY / (DAY / 24)) as usize) }
pub fn day_of(t: i64) -> i64 { day_hour(t).0 }
/// The Monday of a day's week.
pub fn monday(day: i64) -> i64 { day - day % 7 }
pub fn month_name(day: i64) -> String { let (y, m, _) = civil(day); format!("{} {y}", MONTHS[m as usize - 1]) }
pub fn month_short(day: i64) -> String { MONTHS[civil(day).1 as usize - 1][..3].into() }

pub fn today() -> i64 { local_now() / DAY }
pub fn hour() -> usize { (local_now() % DAY / (DAY / 24)) as usize }

pub fn clock() -> String {
    let m = local_now() % DAY / 600_000_000;
    format!("{}:{:02} {}", (m / 60 + 11) % 12 + 1, m % 60, if m < 720 { "AM" } else { "PM" })
}

/// The UTC time at which a local day starts.
pub fn start_of(day: i64) -> i64 {
    let mut u = SYSTEMTIME::default();
    unsafe { let _ = TzSpecificLocalTimeToSystemTime(None, &system(day * DAY), &mut u); }
    file(&u)
}

pub fn civil(day: i64) -> (i32, u32, u32) {
    let s = system(day * DAY);
    (s.wYear as i32, s.wMonth as u32, s.wDay as u32)
}

pub fn from_civil(y: i32, m: u32, d: u32) -> i64 {
    file(&SYSTEMTIME { wYear: y as u16, wMonth: m as u16, wDay: d as u16, ..Default::default() }) / DAY
}

pub fn add_month(day: i64, n: i32) -> i64 {
    let (y, m, d) = civil(day);
    let k = y * 12 + m as i32 - 1 + n;
    from_civil(k / 12, (k % 12) as u32 + 1, d)
}

pub fn iso(day: i64) -> String { let (y, m, d) = civil(day); format!("{y}-{m:02}-{d:02}") }
pub fn short(day: i64) -> String { let (_, m, d) = civil(day); format!("{d} {}", &MONTHS[m as usize - 1][..3]) }
pub fn long(day: i64) -> String { let (_, m, d) = civil(day); format!("{d} {}", MONTHS[m as usize - 1]) }
pub fn weekday(day: i64) -> String { format!("{} {}", WEEKDAYS[(day % 7) as usize], short(day)) }
pub fn hour_name(h: usize) -> String { format!("{} {}", (h + 11) % 12 + 1, if h % 24 < 12 { "AM" } else { "PM" }) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_round_trip() {
        let d = from_civil(2026, 12, 23);
        assert_eq!(civil(d), (2026, 12, 23));
        assert_eq!(weekday(d), "Wed 23 Dec");
        assert_eq!(weekday(monday(d)), "Mon 21 Dec");
        assert_eq!(day_hour(start_of(d) + DAY / 24 * 5 + 1), (d, 5));
        assert_eq!(long(d + 9), "1 January");
        assert_eq!(civil(add_month(from_civil(2026, 12, 5), 1)), (2027, 1, 5));
        assert_eq!(civil(add_month(from_civil(2026, 1, 5), -1)), (2025, 12, 5));
    }

    #[test]
    fn hours() {
        assert_eq!([hour_name(0), hour_name(12), hour_name(23), hour_name(24)], ["12 AM", "12 PM", "11 PM", "12 AM"]);
    }

    #[test]
    fn today_contains_now() {
        let t = today();
        assert!(start_of(t) <= now() && now() < start_of(t + 1) + 1);
    }
}
