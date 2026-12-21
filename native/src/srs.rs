// Review scheduling (SM-2 family), a port of src/lib/srs.ts. Keep the two in step:
// the desktop builds share one database, so a word must be scheduled the same way
// whichever build reviewed it.
//
// Grades: 1 Didn't know, 2 Unsure, 3 Knew it.

use chrono::{DateTime, Duration, Local, NaiveDateTime, Utc};

pub const MIN_EF: f64 = 1.3;
pub const MAX_EF: f64 = 3.0;
pub const MAX_INTERVAL: i64 = 365;

#[derive(Clone, Debug, Default)]
pub struct State {
    pub easiness_factor: Option<f64>,
    pub interval: Option<i64>,
    pub repetitions: Option<i64>,
    pub next_review_date: Option<String>,
    pub last_review_date: Option<String>,
    pub familiarity_level: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub easiness_factor: f64,
    pub interval: i64,
    pub repetitions: i64,
    pub next_review_date: String,
    pub level: i64,
}

/// Only "Knew it" takes a word out of the session; the others come back later.
pub fn leaves_session(grade: u8) -> bool {
    grade == 3
}

/// ISO strings and SQLite's CURRENT_TIMESTAMP ("YYYY-MM-DD HH:MM:SS", UTC).
pub fn parse_date(value: Option<&str>) -> Option<DateTime<Utc>> {
    let v = value?.trim();
    if v.is_empty() {
        return None;
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(v) {
        return Some(d.with_timezone(&Utc));
    }
    if let Ok(d) = NaiveDateTime::parse_from_str(v, "%Y-%m-%d %H:%M:%S") {
        return Some(d.and_utc());
    }
    // "YYYY-MM-DD" is UTC midnight in JavaScript
    chrono::NaiveDate::parse_from_str(v.get(..10)?, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|d| d.and_utc())
}

/// Whole local calendar days from a to b.
pub fn days_between(a: DateTime<Utc>, b: DateTime<Utc>) -> i64 {
    let da = a.with_timezone(&Local).date_naive();
    let db = b.with_timezone(&Local).date_naive();
    (db - da).num_days()
}

/// Level shown in the app, from how far out the word is scheduled.
pub fn level_from_interval(interval: i64) -> i64 {
    match interval {
        i if i <= 0 => 1,
        i if i < 3 => 2,
        i if i < 21 => 3,
        i if i < 90 => 4,
        _ => 5,
    }
}

fn iso(d: DateTime<Utc>) -> String {
    d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// `next.setDate(next.getDate() + days)`: whole local days, keeping the wall-clock time.
fn add_days(now: DateTime<Utc>, days: i64) -> String {
    let local = now.with_timezone(&Local).naive_local() + Duration::days(days);
    let back = local
        .and_local_timezone(Local)
        .earliest()
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or(now + Duration::days(days));
    iso(back)
}

fn round(x: f64) -> i64 {
    // Math.round: halves go up
    (x + 0.5).floor() as i64
}

pub fn schedule(state: &State, grade: u8, now: DateTime<Utc>) -> Update {
    let ef = state.easiness_factor.unwrap_or(2.5);
    let interval = state.interval.unwrap_or(0).max(0);
    let reps = state.repetitions.unwrap_or(0).max(0);
    let due = parse_date(state.next_review_date.as_deref());
    let last = parse_date(state.last_review_date.as_deref()).or_else(|| due.map(|d| d - Duration::days(interval)));
    let elapsed = match last {
        Some(l) => days_between(l, now).max(0),
        None => interval,
    };
    let remaining = due.map(|d| days_between(now, d).max(0)).unwrap_or(0);
    let prev_level = state.familiarity_level.unwrap_or_else(|| level_from_interval(interval));

    if grade == 1 {
        return Update {
            easiness_factor: (ef - 0.2).max(MIN_EF),
            interval: 1,
            repetitions: 0,
            next_review_date: add_days(now, 1),
            level: level_from_interval(1),
        };
    }

    // Already reviewed today: extra practice doesn't move the schedule.
    if state.last_review_date.as_deref().is_some_and(|s| !s.is_empty()) && elapsed == 0 && reps > 0 {
        return Update {
            easiness_factor: ef,
            interval,
            repetitions: reps,
            next_review_date: due.map(iso).unwrap_or_else(|| add_days(now, interval)),
            level: prev_level.max(level_from_interval(interval)),
        };
    }

    let new_reps = reps + 1;
    let new_ef = if grade == 2 { (ef - 0.15).max(MIN_EF) } else { (ef + 0.05).min(MAX_EF) };
    let mut next = if new_reps == 1 {
        1
    } else if new_reps == 2 {
        if grade == 2 {
            2
        } else {
            4
        }
    } else {
        let base = elapsed.min(interval) as f64 + (elapsed - interval).max(0) as f64 / 2.0;
        let mult = if grade == 2 { 1.2 } else { new_ef };
        remaining.max(round(base + 1.0)).max(round(base * mult))
    };
    next = next.max(1).min(MAX_INTERVAL);

    Update {
        easiness_factor: new_ef,
        interval: next,
        repetitions: new_reps,
        next_review_date: add_days(now, next),
        level: prev_level.max(level_from_interval(next)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_word_steps() {
        let now = Utc::now();
        let u = schedule(&State::default(), 3, now);
        assert_eq!((u.interval, u.repetitions, u.level), (1, 1, 2));
        let miss = schedule(
            &State {
                easiness_factor: Some(1.35),
                interval: Some(30),
                repetitions: Some(5),
                ..Default::default()
            },
            1,
            now,
        );
        assert_eq!((miss.interval, miss.repetitions), (1, 0));
        assert!((miss.easiness_factor - MIN_EF).abs() < 1e-9);
    }

    #[test]
    fn second_and_later() {
        let now = Utc::now();
        let last = iso(now - Duration::days(1));
        let s = State {
            easiness_factor: Some(2.5),
            interval: Some(1),
            repetitions: Some(1),
            last_review_date: Some(last),
            next_review_date: Some(iso(now)),
            familiarity_level: Some(2),
        };
        assert_eq!(schedule(&s, 3, now).interval, 4);
        assert_eq!(schedule(&s, 2, now).interval, 2);
        let last = iso(now - Duration::days(4));
        let s = State {
            easiness_factor: Some(2.5),
            interval: Some(4),
            repetitions: Some(2),
            last_review_date: Some(last),
            next_review_date: Some(iso(now)),
            familiarity_level: Some(3),
        };
        // base 4 × 2.55 = 10.2 → 10
        assert_eq!(schedule(&s, 3, now).interval, 10);
    }

    #[test]
    fn parses_dates() {
        assert!(parse_date(Some("2026-12-21 10:00:00")).is_some());
        assert!(parse_date(Some("2026-12-21T10:00:00.000Z")).is_some());
        assert!(parse_date(Some("2026-12-21")).is_some());
        assert!(parse_date(Some("")).is_none());
    }
}
