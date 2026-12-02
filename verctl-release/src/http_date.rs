//! Minimal IMF-fixdate / RFC 2822 GMT timestamp parser for crates.io's
//! `429 Too Many Requests` `try again after` messages.
//!
//! `rust-lang/crates.io` (`src/util/errors/json.rs`, `TooManyRequests`) formats
//! both the `Retry-After` header and the `Please try again after …` body with
//! `HTTP_DATE_FORMAT = "%a, %d %b %Y %T GMT"`. `rust-lang/cargo`
//! (`crates/crates-io/lib.rs`, `Error::Api`) stores response headers on the
//! error variant but drops them in its `Display` output, leaving the body's
//! IMF-fixdate timestamp as the only retry time `cargo publish` emits.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Parse an IMF-fixdate / RFC 2822 GMT or UTC timestamp at the start of `raw`,
/// returning both the parsed [`SystemTime`] and the exact matched timestamp
/// slice so callers do not depend on whatever prose follows it.
#[must_use]
pub(crate) fn parse_prefix(raw: &str) -> Option<(SystemTime, &str)> {
    let trimmed = raw.trim_start();
    let mut cursor = trimmed;
    let mut matched_len = 0;

    if let Some((first, _)) = trimmed.split_once(char::is_whitespace)
        && let Some(weekday) = first.strip_suffix(',')
    {
        if !is_weekday(weekday) {
            return None;
        }
        let rest = &trimmed[first.len()..];
        let next = rest.trim_start();
        matched_len = trimmed.len() - next.len();
        cursor = next;
    }

    let (day_tok, rest) = take_token(cursor, &mut matched_len)?;
    let (month_tok, rest) = take_token(rest, &mut matched_len)?;
    let (year_tok, rest) = take_token(rest, &mut matched_len)?;
    let (time_tok, rest) = take_token(rest, &mut matched_len)?;
    let (zone_tok, _) = take_token(rest, &mut matched_len)?;

    let day: u8 = day_tok.parse().ok()?;
    let month = parse_month(month_tok)?;
    let year: i64 = year_tok.parse().ok()?;
    let (hour, minute, second) = parse_hms(time_tok)?;
    let zone = zone_tok.trim_end_matches(['.', ',', ';', ')']);
    if !matches!(zone, "GMT" | "UTC" | "+0000" | "-0000") {
        return None;
    }
    let trim_punct = zone_tok.len() - zone.len();
    let slice = trimmed.get(..matched_len - trim_punct)?.trim_end();

    let days = days_from_civil(year, month, day)?;
    let secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second))?;
    let unix = u64::try_from(secs).ok()?;
    let instant = UNIX_EPOCH.checked_add(Duration::from_secs(unix))?;
    Some((instant, slice))
}

/// Take the next whitespace-delimited token from `input`, advancing `matched`
/// to the end of that token (plus any leading whitespace skipped before it).
fn take_token<'a>(input: &'a str, matched: &mut usize) -> Option<(&'a str, &'a str)> {
    let trimmed = input.trim_start();
    let leading = input.len() - trimmed.len();
    if trimmed.is_empty() {
        return None;
    }
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    *matched += leading + end;
    Some((&trimmed[..end], &trimmed[end..]))
}

fn is_weekday(word: &str) -> bool {
    matches!(word, "Mon" | "Tue" | "Wed" | "Thu" | "Fri" | "Sat" | "Sun")
}

fn parse_month(word: &str) -> Option<u8> {
    match word {
        "Jan" => Some(1),
        "Feb" => Some(2),
        "Mar" => Some(3),
        "Apr" => Some(4),
        "May" => Some(5),
        "Jun" => Some(6),
        "Jul" => Some(7),
        "Aug" => Some(8),
        "Sep" => Some(9),
        "Oct" => Some(10),
        "Nov" => Some(11),
        "Dec" => Some(12),
        _ => None,
    }
}

fn parse_hms(raw: &str) -> Option<(u8, u8, u8)> {
    let mut parts = raw.split(':');
    let hour: u8 = parts.next()?.parse().ok()?;
    let minute: u8 = parts.next()?.parse().ok()?;
    let second: u8 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    Some((hour, minute, second.min(59)))
}

const fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

const fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Days since 1970-01-01 using Howard Hinnant's civil-from-days inverse.
fn days_from_civil(year: i64, month: u8, day: u8) -> Option<i64> {
    if year < 1970 || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    let adjusted_year = if month <= 2 { year - 1 } else { year };
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let month_num = i64::from(month);
    let march_month = if month_num > 2 {
        month_num - 3
    } else {
        month_num + 9
    };
    let day_of_year = (153 * march_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(raw: &str) -> Option<(u64, &str)> {
        let (instant, slice) = parse_prefix(raw)?;
        let secs = instant.duration_since(UNIX_EPOCH).ok()?.as_secs();
        Some((secs, slice))
    }

    #[test]
    fn parses_imf_fixdate_prefix_regardless_of_trailing_prose() {
        assert_eq!(
            parsed("Thu, 01 Jan 1970 00:00:00 GMT"),
            Some((0, "Thu, 01 Jan 1970 00:00:00 GMT"))
        );
        assert_eq!(
            parsed(
                "Wed, 02 Dec 2026 15:49:31 GMT and see https://crates.io/docs/rate-limits for more details."
            ),
            Some((1_796_226_571, "Wed, 02 Dec 2026 15:49:31 GMT"))
        );
        assert_eq!(
            parsed("Sat, 19 Oct 2026 01:23:45 GMT or email help@crates.io."),
            Some((1_792_373_025, "Sat, 19 Oct 2026 01:23:45 GMT"))
        );
        assert_eq!(
            parsed("2 Dec 2026 15:49:31 UTC, see docs"),
            Some((1_796_226_571, "2 Dec 2026 15:49:31 UTC"))
        );
    }

    #[test]
    fn validates_leap_days_and_rejects_bad_dates() {
        assert!(parse_prefix("Thu, 29 Feb 2024 12:00:00 GMT").is_some());
        assert!(parse_prefix("Fri, 29 Feb 2025 12:00:00 GMT").is_none());
        assert!(parse_prefix("Wed, 02 Dec 2026 15:49:31 PST").is_none());
        assert!(parse_prefix("not a date").is_none());
        assert!(parse_prefix("Wed, 32 Dec 2026 15:49:31 GMT").is_none());
        assert!(parse_prefix("Wed, 02 Dec 2026 24:00:00 GMT").is_none());
    }
}
