//! Modification times as ZIP records them.

/// Seconds in a day.
const DAY: i64 = 86_400;

/// A modification time as a ZIP archive records it (an MS-DOS date and time): a calendar date
/// and time of day between 1980 and 2107, to the even second, in no particular time zone.
///
/// Libraries cannot read the clock on every platform (WebAssembly in a browser has none they can
/// reach), so callers supply times; [`ZipTime::MIN`] is the default and makes archives
/// reproducible.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ZipTime {
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
}

impl Default for ZipTime {
    fn default() -> Self {
        Self::MIN
    }
}

impl ZipTime {
    /// The earliest time ZIP can record: 1980-01-01 00:00:00.
    pub const MIN: Self = Self { year: 1980, month: 1, day: 1, hour: 0, minute: 0, second: 0 };

    /// The latest time ZIP can record: 2107-12-31 23:59:58.
    pub const MAX: Self = Self { year: 2107, month: 12, day: 31, hour: 23, minute: 59, second: 58 };

    /// The time with these fields, or `None` if it is not a real date and time or is outside
    /// what ZIP can record. Odd seconds are rounded down.
    pub fn new(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Option<Self> {
        let valid = (1980..=2107).contains(&year)
            && (1..=12).contains(&month)
            && day >= 1
            && day <= days_in_month(year, month)
            && hour < 24
            && minute < 60
            && second < 60;

        valid.then_some(Self { year, month, day, hour, minute, second: second & !1 })
    }

    /// The time `seconds` after 1970-01-01 00:00:00 UTC, as a UTC time, limited to what ZIP can
    /// record.
    pub fn from_unix_seconds(seconds: i64) -> Self {
        let seconds = seconds.clamp(Self::MIN.to_unix_seconds(), Self::MAX.to_unix_seconds());
        let (days, time) = (seconds.div_euclid(DAY), seconds.rem_euclid(DAY));
        let (year, month, day) = civil_from_days(days);

        // The clamp keeps every field in range.
        Self {
            year: u16::try_from(year).unwrap_or(1980),
            month: u8::try_from(month).unwrap_or(1),
            day: u8::try_from(day).unwrap_or(1),
            hour: u8::try_from(time / 3600).unwrap_or(0),
            minute: u8::try_from(time / 60 % 60).unwrap_or(0),
            second: u8::try_from(time % 60).unwrap_or(0) & !1,
        }
    }

    /// Seconds after 1970-01-01 00:00:00 UTC, reading this as a UTC time.
    pub fn to_unix_seconds(self) -> i64 {
        let days =
            days_from_civil(i64::from(self.year), i64::from(self.month), i64::from(self.day));
        days * DAY
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }

    /// The year, 1980 to 2107.
    pub fn year(self) -> u16 {
        self.year
    }

    /// The month, 1 to 12.
    pub fn month(self) -> u8 {
        self.month
    }

    /// The day of the month, from 1.
    pub fn day(self) -> u8 {
        self.day
    }

    /// The hour, 0 to 23.
    pub fn hour(self) -> u8 {
        self.hour
    }

    /// The minute, 0 to 59.
    pub fn minute(self) -> u8 {
        self.minute
    }

    /// The second, 0 to 58 (always even).
    pub fn second(self) -> u8 {
        self.second
    }

    /// Reads an MS-DOS time and date. Fields out of range (which some tools write) are limited
    /// to the nearest valid value.
    pub(crate) fn from_dos(time: u16, date: u16) -> Self {
        let year = 1980 + (date >> 9);
        let month = ((date >> 5) & 0x0f).clamp(1, 12) as u8;
        let day = ((date & 0x1f) as u8).clamp(1, days_in_month(year, month));

        Self {
            year,
            month,
            day,
            hour: ((time >> 11) as u8).min(23),
            minute: (((time >> 5) & 0x3f) as u8).min(59),
            second: (((time & 0x1f) * 2) as u8).min(58),
        }
    }

    /// The MS-DOS time and date.
    pub(crate) fn to_dos(self) -> (u16, u16) {
        let time =
            u16::from(self.hour) << 11 | u16::from(self.minute) << 5 | u16::from(self.second / 2);
        let date = (self.year - 1980) << 9 | u16::from(self.month) << 5 | u16::from(self.day);
        (time, date)
    }
}

fn is_leap(year: u16) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date `days` after 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_conversions() {
        assert_eq!(ZipTime::MIN.to_unix_seconds(), 315_532_800);
        assert_eq!(ZipTime::from_unix_seconds(0), ZipTime::MIN);
        assert_eq!(ZipTime::from_unix_seconds(i64::MAX), ZipTime::MAX);

        // 2026-11-29 13:45:31 UTC.
        let time = ZipTime::from_unix_seconds(1_795_959_931);
        assert_eq!(time, ZipTime::new(2026, 11, 29, 13, 45, 30).unwrap());
        assert_eq!(time.to_unix_seconds(), 1_795_959_930);

        // Every day of a leap year comes back unchanged.
        for day in 0..366 {
            let seconds = ZipTime::new(2024, 1, 1, 0, 0, 0).unwrap().to_unix_seconds() + day * DAY;
            assert_eq!(ZipTime::from_unix_seconds(seconds).to_unix_seconds(), seconds);
        }
    }

    #[test]
    fn validation_and_dos_fields() {
        assert!(ZipTime::new(2023, 2, 29, 0, 0, 0).is_none());
        assert!(ZipTime::new(2024, 2, 29, 0, 0, 0).is_some());
        assert!(ZipTime::new(1979, 12, 31, 0, 0, 0).is_none());
        assert_eq!(ZipTime::new(2000, 1, 1, 0, 0, 59).unwrap().second(), 58);

        let time = ZipTime::new(2107, 12, 31, 23, 59, 58).unwrap();
        let (t, d) = time.to_dos();
        assert_eq!(ZipTime::from_dos(t, d), time);

        // A zero date, as some tools write, reads as the earliest.
        assert_eq!(ZipTime::from_dos(0, 0), ZipTime::MIN);
    }
}
