//! Local wall time is independent of the movie tick clock. All Lingo date
//! getters read one snapshot so a midnight rollover cannot mix two dates.
use crate::c_abi::{
    LN_ABBRDATE, LN_DATE, LN_LONGDATE, LN_LONGTIME, LN_SHORTDATE, lv_runtime_t, lv_t, lv_text,
};
use crate::c_helpers::write_c_buf;
use core::ffi::c_char;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LocalTime {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    weekday: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
}

#[cfg(target_arch = "wasm32")]
pub(super) fn now() -> LocalTime {
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        fn d64_host_local_time(fields: *mut i32);
    }
    let mut fields = [0; 7];
    unsafe { d64_host_local_time(fields.as_mut_ptr()) };
    let [year, month, day, weekday, hour, minute, second] = fields;
    LocalTime {
        year,
        month,
        day,
        weekday,
        hour,
        minute,
        second,
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<libc::tm> for LocalTime {
    fn from(t: libc::tm) -> Self {
        Self {
            year: t.tm_year + 1900,
            month: t.tm_mon + 1,
            day: t.tm_mday,
            weekday: t.tm_wday,
            hour: t.tm_hour,
            minute: t.tm_min,
            second: t.tm_sec,
        }
    }
}

#[cfg(unix)]
static PROBE_DATE: std::sync::OnceLock<LocalTime> = std::sync::OnceLock::new();

/// The headless renderer runs one replay per process. Pin the same local
/// noon as the Node probe, including the weekday used by the abbreviated date.
#[cfg(unix)]
pub fn set_probe_date(date: &str) -> bool {
    if date.len() != 10 || !date.is_ascii() {
        return false;
    }
    let (Ok(year), Ok(month), Ok(day)) = (
        date[..4].parse::<i32>(),
        date[5..7].parse::<i32>(),
        date[8..].parse::<i32>(),
    ) else {
        return false;
    };
    if year < 100 || format!("{year:04}-{month:02}-{day:02}") != date {
        return false;
    }
    let mut tm: libc::tm = unsafe { core::mem::zeroed() };
    tm.tm_year = year - 1900;
    tm.tm_mon = month - 1;
    tm.tm_mday = day;
    tm.tm_hour = 12;
    tm.tm_isdst = -1;
    if unsafe { libc::mktime(&mut tm) } == -1 {
        return false;
    }
    let time = LocalTime::from(tm);
    (time.year, time.month, time.day) == (year, month, day) && PROBE_DATE.set(time).is_ok()
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn now() -> LocalTime {
    #[cfg(unix)]
    if let Some(time) = PROBE_DATE.get() {
        return *time;
    }
    unsafe {
        let seconds = libc::time(core::ptr::null_mut());
        #[cfg(unix)]
        {
            let mut tm = core::mem::MaybeUninit::uninit();
            if !libc::localtime_r(&seconds, tm.as_mut_ptr()).is_null() {
                return LocalTime::from(tm.assume_init());
            }
        }
        #[cfg(not(unix))]
        {
            let ptr = libc::localtime(&seconds);
            if !ptr.is_null() {
                return LocalTime::from(core::ptr::read(ptr));
            }
        }
    }
    LocalTime {
        year: 1970,
        month: 1,
        day: 1,
        weekday: 4,
        hour: 0,
        minute: 0,
        second: 0,
    }
}

impl LocalTime {
    fn format(self, property: u32) -> String {
        const DAYS: [&str; 7] = [
            "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
        ];
        const MONTHS: [&str; 12] = [
            "January", "February", "March", "April", "May", "June", "July", "August",
            "September", "October", "November", "December",
        ];
        match property {
            LN_ABBRDATE | LN_LONGDATE => {
                let mut day = DAYS[self.weekday as usize];
                let mut month = MONTHS[self.month as usize - 1];
                if property == LN_ABBRDATE {
                    day = &day[..3];
                    month = &month[..3];
                }
                format!("{day}, {month} {}, {}", self.day, self.year)
            }
            LN_DATE | LN_SHORTDATE => format!("{:02}.{:02}.{:04}", self.day, self.month, self.year),
            LN_LONGTIME => format!("{}:{:02}:{:02}", self.hour, self.minute, self.second),
            _ => format!("{}:{:02}", self.hour, self.minute),
        }
    }
}

pub(super) unsafe fn text(r: *mut lv_runtime_t, property: u32) -> lv_t {
    let mut buf = [0 as c_char; 40];
    write_c_buf(&mut buf, now().format(property).as_bytes());
    unsafe { lv_text(r, buf.as_ptr(), false) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::c_abi::LN_TIME;

    #[test]
    fn formats_one_host_snapshot() {
        let time = LocalTime {
            year: 2028,
            month: 2,
            day: 29,
            weekday: 2,
            hour: 23,
            minute: 5,
            second: 1,
        };
        assert_eq!(time.format(LN_ABBRDATE), "Tue, Feb 29, 2028");
        assert_eq!(time.format(LN_LONGDATE), "Tuesday, February 29, 2028");
        assert_eq!(time.format(LN_SHORTDATE), "29.02.2028");
        assert_eq!(time.format(LN_TIME), "23:05");
        assert_eq!(time.format(LN_LONGTIME), "23:05:01");
    }
}
