use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

pub const DAY: i64 = 24 * 3600;

pub fn unix() -> i64 {
    Timestamp::now().as_second()
}

pub fn millis() -> i64 {
    Timestamp::now().as_millisecond()
}

pub fn now() -> DateTime {
    ZonedDateTime::now().datetime()
}

pub fn today() -> Date {
    ZonedDateTime::now().date()
}

pub fn text(format: &str) -> String {
    ZonedDateTime::now().strftime(format).to_string()
}

pub fn local(at: i64) -> Option<ZonedDateTime> {
    Some(Timestamp::from_second(at).ok()?.to_zoned_datetime(TimeZone::system()))
}

pub fn utc_day(at: i64) -> Option<Date> {
    Some(Timestamp::from_second(at).ok()?.to_zoned_datetime(TimeZone::UTC).date())
}

pub fn text_of(at: i64, format: &str) -> String {
    local(at).map(|t| t.strftime(format).to_string()).unwrap_or_default()
}

pub fn minute_of(at: i64) -> String {
    text_of(at, "%Y-%m-%d %H:%M")
}

pub fn read(text: &str) -> Option<DateTime> {
    DateTime::strptime("%Y-%m-%d %H:%M:%S", text).ok()
}

pub fn read_day(text: &str) -> Option<Date> {
    Date::strptime("%Y-%m-%d", text.get(..10)?).ok()
}

pub fn read_openssl(text: &str) -> Option<DateTime> {
    let words: Vec<&str> = text.trim_end_matches(" GMT").split_whitespace().collect();
    DateTime::strptime("%b %d %H:%M:%S %Y", words.join(" ")).ok()
}

pub fn utc(t: DateTime) -> Option<i64> {
    Some(t.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp().as_second())
}

pub fn seconds_since(text: &str) -> Option<f32> {
    Some(now().duration_since(read(text)?).as_secs_f32())
}

pub fn minutes_between(from: DateTime, to: DateTime) -> i64 {
    to.duration_since(from).as_mins()
}

pub fn days_until(at: i64) -> i64 {
    (at - unix()) / DAY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_dates_other_programs_write() {
        let t = read_openssl("Mar  1 12:00:00 2027 GMT").unwrap();
        assert_eq!(t, read_openssl("Mar 01 12:00:00 2027 GMT").unwrap());
        assert_eq!(utc(t), Some(1_803_902_400));
        assert_eq!(read("2026-12-02 12:00:00").map(|t| t.strftime("%a %-d %b %H:%M").to_string()).as_deref(), Some("Wed 2 Dec 12:00"));
        assert_eq!(read_day("2027-03-04T05:06:07Z").map(|d| d.to_string()).as_deref(), Some("2027-03-04"));
        for bad in ["", "soon", "2026-13-40 00:00:00", "2026-12-02"] {
            assert!(read(bad).is_none(), "{bad}");
        }
        assert_eq!(minute_of(i64::MAX), "");
    }

    #[test]
    fn writes_the_same_text_as_before() {
        assert_eq!(text("%Y-%m-%d %H:%M:%S").len(), 19);
        assert_eq!(text("%Y%m%d%H%M%S%6f").len(), 20);
        assert_eq!(text("%H.%M.%S%.3f").len(), 12);
        let at = unix();
        assert_eq!(read(&text_of(at, "%Y-%m-%d %H:%M:%S")).unwrap().strftime("%H:%M").to_string(), text_of(at, "%H:%M"));
        assert!(seconds_since(&text("%Y-%m-%d %H:%M:%S")).unwrap() < 5.0);
    }
}
