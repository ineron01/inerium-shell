use std::time::SystemTime;

use inerium_i18n::Lang;
use inerium_tools::sys::posix::posix_localtime_r;

/// Local date and time broken down into calendar components.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u8,   // 1..=12
    pub day: u8,     // 1..=31
    pub weekday: u8, // 0=Mon..=6=Sun
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Single cell in a 6x7 calendar grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarCell {
    pub day: u8,
    pub in_current_month: bool,
    pub is_today: bool,
    pub is_weekend: bool,
}

/// Fixed 42-cell (6x7) calendar grid for a target month.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarGrid {
    pub year: i32,
    pub month: u8,
    pub month_title: String,
    pub weekday_headers: [&'static str; 7],
    pub cells: Vec<CalendarCell>,
}

const WEEKDAY_SHORT_RU: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
const WEEKDAY_SHORT_EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

const WEEKDAY_FULL_RU: [&str; 7] = [
    "Понедельник",
    "Вторник",
    "Среда",
    "Четверг",
    "Пятница",
    "Суббота",
    "Воскресенье",
];
const WEEKDAY_FULL_EN: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

const MONTH_SHORT_RU: [&str; 12] = [
    "янв", "фев", "мар", "апр", "май", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
];
const MONTH_SHORT_EN: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

const MONTH_NOMINATIVE_RU: [&str; 12] = [
    "Январь",
    "Февраль",
    "Март",
    "Апрель",
    "Май",
    "Июнь",
    "Июль",
    "Август",
    "Сентябрь",
    "Октябрь",
    "Ноябрь",
    "Декабрь",
];
const MONTH_NOMINATIVE_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const MONTH_GENITIVE_RU: [&str; 12] = [
    "января",
    "февраля",
    "марта",
    "апреля",
    "мая",
    "июня",
    "июля",
    "августа",
    "сентября",
    "октября",
    "ноября",
    "декабря",
];

const CAL_HEADERS_RU: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
const CAL_HEADERS_EN: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

/// Returns the current local date-time along with `(unix_secs, subsec_ms)`.
pub fn local_now() -> (LocalDateTime, u64, u32) {
    let dur = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let unix_secs = dur.as_secs();
    let subsec_ms = dur.subsec_millis();
    let secs_i64 = unix_secs as i64;
    let tm = posix_localtime_r(&secs_i64);

    let dt = LocalDateTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon.clamp(0, 11) + 1) as u8,
        day: tm.tm_mday.clamp(1, 31) as u8,
        weekday: (tm.tm_wday + 6).rem_euclid(7) as u8,
        hour: tm.tm_hour.clamp(0, 23) as u8,
        minute: tm.tm_min.clamp(0, 59) as u8,
        second: tm.tm_sec.clamp(0, 59) as u8,
    };

    (dt, unix_secs, subsec_ms)
}

/// Returns `true` if `year` is a Gregorian leap year.
pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

/// Returns the number of days in `month` (`1..=12`) of `year`.
pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Computes the weekday (`0 = Mon ..= 6 = Sun`) using Tomohiko Sakamoto's algorithm.
pub fn day_of_week_mon0(year: i32, month: u8, day: u8) -> u8 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = i32::from(month).clamp(1, 12);
    let mut y = year;
    if m < 3 {
        y -= 1;
    }
    let t_val = T.get((m - 1) as usize).copied().unwrap_or(0);
    let dow_sun0 = (y + y.div_euclid(4) - y.div_euclid(100)
        + y.div_euclid(400)
        + t_val
        + i32::from(day))
    .rem_euclid(7);
    (dow_sun0 + 6).rem_euclid(7) as u8
}

/// Shifts `(year, month)` by `offset_months` across year boundaries.
pub fn shift_year_month(year: i32, month: u8, offset_months: i32) -> (i32, u8) {
    let m0 = i64::from(month.clamp(1, 12) - 1);
    let total = i64::from(year) * 12 + m0 + i64::from(offset_months);
    let new_year = total.div_euclid(12) as i32;
    let new_month = (total.rem_euclid(12) + 1) as u8;
    (new_year, new_month)
}

fn month_idx(month: u8) -> usize {
    usize::from(month.clamp(1, 12) - 1)
}

fn weekday_idx(weekday: u8) -> usize {
    usize::from(weekday % 7)
}

/// Formats the bar clock label in compact or detailed mode.
pub fn format_clock_label(
    dt: &LocalDateTime,
    detailed: bool,
    show_seconds: bool,
    lang: Lang,
) -> String {
    let time_str = if show_seconds {
        format!("{:02}:{:02}:{:02}", dt.hour, dt.minute, dt.second)
    } else {
        format!("{:02}:{:02}", dt.hour, dt.minute)
    };

    if !detailed {
        return time_str;
    }

    let w_idx = weekday_idx(dt.weekday);
    let m_idx = month_idx(dt.month);

    match lang {
        Lang::Ru => {
            let w = WEEKDAY_SHORT_RU.get(w_idx).copied().unwrap_or("");
            let m = MONTH_SHORT_RU.get(m_idx).copied().unwrap_or("");
            format!("{w}, {} {m}  {time_str}", dt.day)
        }
        Lang::En => {
            let w = WEEKDAY_SHORT_EN.get(w_idx).copied().unwrap_or("");
            let m = MONTH_SHORT_EN.get(m_idx).copied().unwrap_or("");
            format!("{w}, {} {m}  {time_str}", dt.day)
        }
    }
}

/// Formats the full localized date header for the calendar popup.
pub fn format_full_date(dt: &LocalDateTime, lang: Lang) -> String {
    let w_idx = weekday_idx(dt.weekday);
    let m_idx = month_idx(dt.month);

    match lang {
        Lang::Ru => {
            let w = WEEKDAY_FULL_RU.get(w_idx).copied().unwrap_or("");
            let m = MONTH_GENITIVE_RU.get(m_idx).copied().unwrap_or("");
            format!("{w}, {} {m} {}", dt.day, dt.year)
        }
        Lang::En => {
            let w = WEEKDAY_FULL_EN.get(w_idx).copied().unwrap_or("");
            let m = MONTH_NOMINATIVE_EN.get(m_idx).copied().unwrap_or("");
            format!("{w}, {m} {}, {}", dt.day, dt.year)
        }
    }
}

/// Builds a fixed 42-cell (6x7) calendar grid for `today` shifted by `month_offset`.
pub fn build_calendar_grid(
    today: &LocalDateTime,
    month_offset: i32,
    lang: Lang,
) -> CalendarGrid {
    let (year, month) = shift_year_month(today.year, today.month, month_offset);
    let m_idx = month_idx(month);

    let month_name = match lang {
        Lang::Ru => MONTH_NOMINATIVE_RU.get(m_idx).copied().unwrap_or(""),
        Lang::En => MONTH_NOMINATIVE_EN.get(m_idx).copied().unwrap_or(""),
    };
    let month_title = format!("{month_name} {year}");

    let weekday_headers = match lang {
        Lang::Ru => CAL_HEADERS_RU,
        Lang::En => CAL_HEADERS_EN,
    };

    let first_wday = usize::from(day_of_week_mon0(year, month, 1));
    let (prev_year, prev_month) = shift_year_month(year, month, -1);
    let prev_days = days_in_month(prev_year, prev_month);
    let cur_days = usize::from(days_in_month(year, month));

    let mut cells = Vec::with_capacity(42);
    for idx in 0..42usize {
        let col = idx % 7;
        let is_weekend = col >= 5;

        let cell = if idx < first_wday {
            let offset_from_end = (first_wday - 1 - idx) as u8;
            let day = prev_days.saturating_sub(offset_from_end);
            CalendarCell {
                day,
                in_current_month: false,
                is_today: false,
                is_weekend,
            }
        } else if idx < first_wday + cur_days {
            let day = (idx - first_wday + 1) as u8;
            let is_today = year == today.year && month == today.month && day == today.day;
            CalendarCell {
                day,
                in_current_month: true,
                is_today,
                is_weekend,
            }
        } else {
            let day = (idx - first_wday - cur_days + 1) as u8;
            CalendarCell {
                day,
                in_current_month: false,
                is_today: false,
                is_weekend,
            }
        };
        cells.push(cell);
    }

    CalendarGrid {
        year,
        month,
        month_title,
        weekday_headers,
        cells,
    }
}

/// Computes the delay in milliseconds until the next second or minute boundary (+15 ms guard).
pub fn next_tick_delay_ms(unix_secs: u64, subsec_ms: u32, show_seconds: bool) -> u64 {
    let sub = u64::from(subsec_ms.min(999));
    if show_seconds {
        (1000 - sub) + 15
    } else {
        let sec_in_min = unix_secs % 60;
        let ms_to_next_min = (60 - sec_in_min) * 1000 - sub;
        ms_to_next_min + 15
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dt() -> LocalDateTime {
        // 2026-12-07 is a Monday (weekday = 0)
        LocalDateTime {
            year: 2026,
            month: 12,
            day: 7,
            weekday: 0,
            hour: 18,
            minute: 14,
            second: 5,
        }
    }

    #[test]
    fn leap_year_and_days_in_month() {
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2026));
        assert!(!is_leap_year(1900));
        assert!(is_leap_year(2000));

        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(2026, 12), 31);
        assert_eq!(days_in_month(2026, 4), 30);
    }

    #[test]
    fn shift_year_month_boundaries() {
        assert_eq!(shift_year_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_year_month(2026, 1, -1), (2025, 12));
        assert_eq!(shift_year_month(2026, 12, 14), (2028, 2));
        assert_eq!(shift_year_month(2026, 2, -14), (2024, 12));
        assert_eq!(shift_year_month(2026, 7, 0), (2026, 7));
    }

    #[test]
    fn format_clock_and_full_date_en_ru() {
        let dt = sample_dt();

        assert_eq!(format_clock_label(&dt, false, false, Lang::Ru), "18:14");
        assert_eq!(format_clock_label(&dt, false, true, Lang::Ru), "18:14:05");
        assert_eq!(format_clock_label(&dt, false, false, Lang::En), "18:14");
        assert_eq!(format_clock_label(&dt, false, true, Lang::En), "18:14:05");

        assert_eq!(
            format_clock_label(&dt, true, false, Lang::Ru),
            "Пн, 7 дек  18:14"
        );
        assert_eq!(
            format_clock_label(&dt, true, true, Lang::Ru),
            "Пн, 7 дек  18:14:05"
        );
        assert_eq!(
            format_clock_label(&dt, true, false, Lang::En),
            "Mon, 7 Dec  18:14"
        );
        assert_eq!(
            format_clock_label(&dt, true, true, Lang::En),
            "Mon, 7 Dec  18:14:05"
        );

        assert_eq!(
            format_full_date(&dt, Lang::Ru),
            "Понедельник, 7 декабря 2026"
        );
        assert_eq!(
            format_full_date(&dt, Lang::En),
            "Monday, December 7, 2026"
        );
    }

    #[test]
    fn build_calendar_grid_leap_and_nonleap_february() {
        // 2024-02-01 is Thursday (col = 3), 29 days
        let feb_2024 = LocalDateTime {
            year: 2024,
            month: 2,
            day: 15,
            weekday: 3,
            hour: 12,
            minute: 0,
            second: 0,
        };
        let grid_2024 = build_calendar_grid(&feb_2024, 0, Lang::En);
        assert_eq!(grid_2024.cells.len(), 42);
        assert_eq!(grid_2024.weekday_headers, ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]);
        assert_eq!(grid_2024.month_title, "February 2024");
        // Leading days from Jan 2024: 29, 30, 31
        assert_eq!(grid_2024.cells[0].day, 29);
        assert!(!grid_2024.cells[0].in_current_month);
        assert_eq!(grid_2024.cells[3].day, 1);
        assert!(grid_2024.cells[3].in_current_month);
        // Feb 29 at index 3 + 28 = 31
        assert_eq!(grid_2024.cells[31].day, 29);
        assert!(grid_2024.cells[31].in_current_month);
        assert_eq!(grid_2024.cells[32].day, 1);
        assert!(!grid_2024.cells[32].in_current_month);

        // 2026-02-01 is Sunday (col = 6), 28 days
        let feb_2026 = LocalDateTime {
            year: 2026,
            month: 2,
            day: 10,
            weekday: 1,
            hour: 12,
            minute: 0,
            second: 0,
        };
        let grid_2026 = build_calendar_grid(&feb_2026, 0, Lang::Ru);
        assert_eq!(grid_2026.cells.len(), 42);
        assert_eq!(grid_2026.weekday_headers, ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"]);
        assert_eq!(grid_2026.month_title, "Февраль 2026");
        assert_eq!(grid_2026.cells[6].day, 1);
        assert!(grid_2026.cells[6].in_current_month);
        assert!(grid_2026.cells[6].is_weekend);
        // Feb 28 at index 6 + 27 = 33
        assert_eq!(grid_2026.cells[33].day, 28);
        assert!(grid_2026.cells[33].in_current_month);
        assert_eq!(grid_2026.cells[34].day, 1);
        assert!(!grid_2026.cells[34].in_current_month);
    }

    #[test]
    fn build_calendar_grid_today_and_weekends() {
        let dt = sample_dt(); // 2026-12-07
        let cur = build_calendar_grid(&dt, 0, Lang::Ru);
        assert_eq!(cur.cells.len(), 42);
        let today_count = cur.cells.iter().filter(|c| c.is_today).count();
        assert_eq!(today_count, 1);
        let today_cell = cur.cells.iter().find(|c| c.is_today);
        assert!(matches!(
            today_cell,
            Some(CalendarCell {
                day: 7,
                in_current_month: true,
                is_today: true,
                is_weekend: false
            })
        ));

        for (idx, cell) in cur.cells.iter().enumerate() {
            assert_eq!(cell.is_weekend, (idx % 7) >= 5);
        }

        let next = build_calendar_grid(&dt, 1, Lang::Ru);
        assert_eq!(next.cells.iter().filter(|c| c.is_today).count(), 0);
        let prev = build_calendar_grid(&dt, -1, Lang::Ru);
        assert_eq!(prev.cells.iter().filter(|c| c.is_today).count(), 0);
    }

    #[test]
    fn next_tick_delay_alignment() {
        assert_eq!(next_tick_delay_ms(100, 0, true), 1015);
        assert_eq!(next_tick_delay_ms(100, 250, true), 765);
        assert_eq!(next_tick_delay_ms(100, 999, true), 16);

        // unix_secs = 120 => sec_in_min = 0 => 60_000 - sub + 15
        assert_eq!(next_tick_delay_ms(120, 0, false), 60_015);
        // unix_secs = 179 => sec_in_min = 59 => 1_000 - 999 + 15 = 16
        assert_eq!(next_tick_delay_ms(179, 999, false), 16);
        // unix_secs = 150 => sec_in_min = 30 => 30_000 - 500 + 15 = 29_515
        assert_eq!(next_tick_delay_ms(150, 500, false), 29_515);
    }
}
