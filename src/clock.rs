//! Local time and a small `strftime`-like formatter, so a clock module needs no process.
//!
//! Only the specifiers a bar actually writes are supported; the numeric ones honour the
//! `-` modifier (`%-I` for an hour with no leading zero), which is what the design's
//! `5:52 AM` needs.

const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const WEEKDAYS_LONG: [&str; 7] = [
    "SUNDAY",
    "MONDAY",
    "TUESDAY",
    "WEDNESDAY",
    "THURSDAY",
    "FRIDAY",
    "SATURDAY",
];
const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const MONTHS_LONG: [&str; 12] = [
    "JANUARY",
    "FEBRUARY",
    "MARCH",
    "APRIL",
    "MAY",
    "JUNE",
    "JULY",
    "AUGUST",
    "SEPTEMBER",
    "OCTOBER",
    "NOVEMBER",
    "DECEMBER",
];

/// A broken-down local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tm {
    pub year: i32,
    pub month: u32, // 1-12
    pub day: u32,   // 1-31
    pub hour: u32,  // 0-23
    pub min: u32,
    pub sec: u32,
    pub wday: u32, // 0 = Sunday
}

/// Break a Unix timestamp into local time.
pub fn local(secs: i64) -> Tm {
    let t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // Safety: `t` and `tm` are valid pointers to a time_t and a tm for the call.
    let ok = unsafe { libc::localtime_r(&t, &mut tm) };
    if ok.is_null() {
        return Tm {
            year: 1970,
            month: 1,
            day: 1,
            hour: 0,
            min: 0,
            sec: 0,
            wday: 4,
        };
    }
    Tm {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        min: tm.tm_min as u32,
        sec: tm.tm_sec as u32,
        wday: tm.tm_wday as u32,
    }
}

fn padded(value: u32, width: usize, pad: bool) -> String {
    if pad {
        format!("{value:0width$}")
    } else {
        value.to_string()
    }
}

/// Format a broken-down time. Unsupported specifiers are passed through untouched.
pub fn format(tm: &Tm, fmt: &str) -> String {
    let mut out = String::new();
    let mut chars = fmt.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        let mut pad = true;
        if let Some('-') = chars.peek() {
            chars.next();
            pad = false;
        }
        let Some(spec) = chars.next() else {
            out.push('%');
            break;
        };
        let hour12 = match tm.hour % 12 {
            0 => 12,
            h => h,
        };
        match spec {
            'a' => out.push_str(WEEKDAYS[tm.wday.min(6) as usize]),
            'A' => out.push_str(WEEKDAYS_LONG[tm.wday.min(6) as usize]),
            'b' | 'h' => out.push_str(MONTHS[(tm.month.saturating_sub(1)).min(11) as usize]),
            'B' => out.push_str(MONTHS_LONG[(tm.month.saturating_sub(1)).min(11) as usize]),
            'd' => out.push_str(&padded(tm.day, 2, pad)),
            'e' => {
                if pad {
                    out.push_str(&format!("{:>2}", tm.day));
                } else {
                    out.push_str(&tm.day.to_string());
                }
            }
            'H' => out.push_str(&padded(tm.hour, 2, pad)),
            'I' => out.push_str(&padded(hour12, 2, pad)),
            'l' => out.push_str(&if pad {
                format!("{:>2}", hour12)
            } else {
                hour12.to_string()
            }),
            'M' => out.push_str(&padded(tm.min, 2, pad)),
            'S' => out.push_str(&padded(tm.sec, 2, pad)),
            'm' => out.push_str(&padded(tm.month, 2, pad)),
            'y' => out.push_str(&padded((tm.year.rem_euclid(100)) as u32, 2, pad)),
            'Y' => out.push_str(&tm.year.to_string()),
            'p' => out.push_str(if tm.hour < 12 { "AM" } else { "PM" }),
            'P' => out.push_str(if tm.hour < 12 { "am" } else { "pm" }),
            'w' => out.push_str(&tm.wday.to_string()),
            '%' => out.push('%'),
            other => {
                out.push('%');
                out.push(other);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: u32, min: u32) -> Tm {
        Tm {
            year: 2026,
            month: 12,
            day: 6,
            hour,
            min,
            sec: 0,
            wday: 0,
        }
    }

    #[test]
    fn the_briefs_date_and_time_render_as_written() {
        let tm = at(5, 52);
        assert_eq!(format(&tm, "%a %d %b %y"), "SUN 06 DEC 26");
        assert_eq!(format(&tm, "%-I:%M %p"), "5:52 AM");
    }

    #[test]
    fn a_two_digit_hour_keeps_its_leading_zero_only_when_asked() {
        let tm = at(5, 7);
        assert_eq!(format(&tm, "%I:%M"), "05:07");
        assert_eq!(format(&tm, "%-I:%-M"), "5:7");
        // `%l` is the space-padded hour; the `-` modifier drops the padding here too.
        assert_eq!(format(&tm, "%l:%M"), " 5:07");
        assert_eq!(format(&tm, "%-l:%M"), "5:07");
    }

    #[test]
    fn noon_and_midnight_are_twelve_not_zero() {
        assert_eq!(format(&at(0, 0), "%-I %p"), "12 AM");
        assert_eq!(format(&at(12, 0), "%-I %p"), "12 PM");
        assert_eq!(format(&at(13, 0), "%-I %p"), "1 PM");
    }

    #[test]
    fn an_unknown_specifier_is_left_alone() {
        assert_eq!(format(&at(0, 0), "%q"), "%q");
        assert_eq!(format(&at(0, 0), "100%"), "100%");
    }
}
