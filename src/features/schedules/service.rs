//! Local-time schedules for templates and workflows.
//!
//! A schedule stores a clock time and a time zone. The next run is the next
//! moment that clock time exists. A time that falls in a daylight-saving gap
//! runs shifted forward by the width of the gap, so 02:30 becomes 03:30 when
//! clocks jump from 02:00 to 03:00. A repeated local time, when the clocks go
//! back, is used once, at the earlier offset. Hourly schedules step by one
//! hour of absolute time.
//! Daily and weekly schedules step by the calendar, not by walking each day.

use std::time::Duration as StdDuration;

use jiff::civil::{Date, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Span, Timestamp};
use serde_json::Value;

use crate::db::Schedule;
use crate::error::{ApiError, AppResult};
use crate::features::jobs::{self, LaunchRequest};
use crate::Shared;

use super::model::{Action, End, Frequency, Input, Rule, Step};

const SCAN_LIMIT: u32 = 200_000;

pub(crate) fn parse(input: &Input<'_>) -> Result<Rule, &'static str> {
    let timezone =
        crate::timezone::get(input.timezone).ok_or("schedule_needs_a_known_time_zone")?;
    let start_date =
        Date::strptime("%Y-%m-%d", input.start_date).map_err(|_| "schedule_date_is_invalid")?;
    let start_time = parse_time(input.start_time)?;
    let frequency = match input.frequency {
        "once" => Frequency::Once,
        "hourly" => Frequency::Hourly,
        "daily" => Frequency::Daily,
        "weekly" => Frequency::Weekly,
        "monthly" => Frequency::Monthly,
        _ => return Err("schedule_repeat_is_invalid"),
    };
    let weekdays = parse_weekdays(frequency, input.weekdays)?;
    let end = parse_end(
        frequency,
        input.end_kind,
        input.end_count,
        input.end_date,
        start_date,
    )?;
    Ok(Rule {
        timezone,
        start_date,
        start_time,
        frequency,
        weekdays,
        end,
    })
}

fn parse_weekdays(frequency: Frequency, codes: &[String]) -> Result<Vec<Weekday>, &'static str> {
    if frequency != Frequency::Weekly {
        return Ok(Vec::new());
    }
    let mut days = Vec::new();
    for code in codes {
        let day = weekday(code).ok_or("schedule_needs_a_weekday")?;
        if !days.contains(&day) {
            days.push(day);
        }
    }
    if days.is_empty() {
        return Err("schedule_needs_a_weekday");
    }
    days.sort_by_key(|day| day.to_monday_zero_offset());
    Ok(days)
}

fn parse_end(
    frequency: Frequency,
    end_kind: &str,
    end_count: Option<i64>,
    end_date: Option<&str>,
    start_date: Date,
) -> Result<End, &'static str> {
    match (frequency, end_kind) {
        (Frequency::Once, _) => Ok(End::Never),
        (_, "never") => Ok(End::Never),
        (_, "after") => {
            let count = u32::try_from(end_count.ok_or("schedule_count_is_invalid")?)
                .map_err(|_| "schedule_count_is_invalid")?;
            if !(1..=999).contains(&count) {
                return Err("schedule_count_is_invalid");
            }
            Ok(End::After(count))
        }
        (_, "on_date") => {
            let raw = end_date.ok_or("schedule_end_date_is_invalid")?;
            let date =
                Date::strptime("%Y-%m-%d", raw).map_err(|_| "schedule_end_date_is_invalid")?;
            if date < start_date {
                return Err("schedule_end_date_is_invalid");
            }
            Ok(End::OnDate(date))
        }
        _ => Err("schedule_end_is_invalid"),
    }
}

/// A start more than one calendar year before today, or more than ten years
/// after today, in `timezone` is rejected. Stored schedules keep their
/// original start and are not checked again.
pub(crate) fn ensure_start_is_recent(
    start_date: Date,
    timezone: &TimeZone,
) -> Result<(), &'static str> {
    let today = Timestamp::now().to_zoned_datetime(timezone.clone()).date();
    start_is_recent(start_date, today)
}

fn start_is_recent(start_date: Date, today: Date) -> Result<(), &'static str> {
    let Ok(limit) = today.checked_sub(Span::new().months(12)) else {
        return Ok(());
    };
    if start_date < limit {
        return Err("schedule_date_is_too_far_in_the_past");
    }
    let Ok(limit) = today.checked_add(Span::new().months(120)) else {
        return Ok(());
    };
    if start_date > limit {
        return Err("schedule_date_is_too_far_in_the_future");
    }
    Ok(())
}

pub(crate) fn weekday_codes(days: &[Weekday]) -> String {
    days.iter()
        .map(|day| match day {
            Weekday::Monday => "MO",
            Weekday::Tuesday => "TU",
            Weekday::Wednesday => "WE",
            Weekday::Thursday => "TH",
            Weekday::Friday => "FR",
            Weekday::Saturday => "SA",
            Weekday::Sunday => "SU",
        })
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn timezone_name(timezone: &TimeZone) -> String {
    timezone.iana_name().unwrap_or("UTC").to_string()
}

pub(crate) fn format_utc(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

pub(crate) fn parse_utc(text: &str) -> Option<Timestamp> {
    text.parse().ok()
}

/// First occurrence at or after `not_before`, and its index in the series.
pub(crate) fn first_from(
    rule: &Rule,
    not_before: Timestamp,
) -> Result<(u32, Timestamp), &'static str> {
    match rule.frequency {
        Frequency::Hourly => first_hourly(rule, not_before),
        Frequency::Daily => {
            let guess = daily_guess(rule, not_before)?;
            first_near(rule, not_before, guess)
        }
        Frequency::Weekly => {
            let guess = weekly_guess(rule, not_before)?;
            first_near(rule, not_before, guess)
        }
        Frequency::Once | Frequency::Monthly => first_by_scan(rule, not_before),
    }
}

pub(crate) async fn first_from_blocking(
    rule: Rule,
    not_before: Timestamp,
) -> Result<(u32, Timestamp), &'static str> {
    tokio::task::spawn_blocking(move || first_from(&rule, not_before))
        .await
        .map_err(|_| "schedule_has_no_occurrence")?
}

pub(crate) async fn preview_blocking(
    rule: Rule,
    not_before: Timestamp,
    limit: usize,
) -> Result<Vec<Timestamp>, &'static str> {
    tokio::task::spawn_blocking(move || preview(&rule, not_before, limit))
        .await
        .map_err(|_| "schedule_has_no_occurrence")?
}

pub(crate) async fn step_blocking(
    rule: Rule,
    occurrence_count: u32,
    now: Timestamp,
    startup: bool,
) -> Result<Step, &'static str> {
    tokio::task::spawn_blocking(move || step(&rule, occurrence_count, now, startup))
        .await
        .map_err(|_| "schedule_has_no_occurrence")?
}

pub(crate) fn preview(
    rule: &Rule,
    not_before: Timestamp,
    limit: usize,
) -> Result<Vec<Timestamp>, &'static str> {
    let (mut index, first) = first_from(rule, not_before)?;
    let mut out = vec![first];
    while out.len() < limit {
        index = index.checked_add(1).ok_or("schedule_has_no_occurrence")?;
        match nth(rule, index)? {
            Some(at) => out.push(at),
            None => break,
        }
    }
    Ok(out)
}

/// `startup` is the pass when the process has just come up. Times that are
/// already due were missed and are not started. While the process is up, one
/// due occurrence is started. The caller repeats the step for the next one.
pub(crate) fn step(
    rule: &Rule,
    occurrence_count: u32,
    now: Timestamp,
    startup: bool,
) -> Result<Step, &'static str> {
    if startup {
        if matches!(
            rule.frequency,
            Frequency::Hourly | Frequency::Daily | Frequency::Weekly
        ) {
            return startup_jump(rule, occurrence_count, now);
        }
        let mut index = occurrence_count;
        let mut last = None;
        let mut walked = 0u32;
        while let Some(at) = nth(rule, index)? {
            if at > now {
                break;
            }
            last = Some(at);
            index = index.checked_add(1).ok_or("schedule_has_no_occurrence")?;
            walked += 1;
            if walked > SCAN_LIMIT {
                return Err("schedule_has_no_occurrence");
            }
        }
        let next_run = nth(rule, index)?;
        let action = match last {
            Some(at) if walked > 0 => Action::Miss(at),
            _ => Action::Idle,
        };
        return Ok(Step {
            action,
            occurrence_count: index,
            next_run,
        });
    }
    let Some(at) = nth(rule, occurrence_count)? else {
        return Ok(Step {
            action: Action::Idle,
            occurrence_count,
            next_run: None,
        });
    };
    if at > now {
        return Ok(Step {
            action: Action::Idle,
            occurrence_count,
            next_run: Some(at),
        });
    }
    let next_index = occurrence_count
        .checked_add(1)
        .ok_or("schedule_has_no_occurrence")?;
    Ok(Step {
        action: Action::Fire(at),
        occurrence_count: next_index,
        next_run: nth(rule, next_index)?,
    })
}

fn nth(rule: &Rule, index: u32) -> Result<Option<Timestamp>, &'static str> {
    if index > SCAN_LIMIT {
        return Err("schedule_has_no_occurrence");
    }
    match rule.frequency {
        Frequency::Once => {
            if index > 0 {
                return Ok(None);
            }
            Ok(resolve(rule, rule.start_date, rule.start_time))
        }
        Frequency::Hourly => {
            let start = resolve(rule, rule.start_date, rule.start_time)
                .ok_or("schedule_time_does_not_exist")?;
            let at = start
                .checked_add(SignedDuration::from_hours(i64::from(index)))
                .map_err(|_| "schedule_has_no_occurrence")?;
            Ok(kept(rule, index, at))
        }
        Frequency::Daily => nth_daily(rule, index),
        Frequency::Weekly => nth_weekly(rule, index),
        Frequency::Monthly => scan_months(rule, index),
    }
}

fn first_hourly(rule: &Rule, not_before: Timestamp) -> Result<(u32, Timestamp), &'static str> {
    let start =
        resolve(rule, rule.start_date, rule.start_time).ok_or("schedule_time_does_not_exist")?;
    if start >= not_before {
        return Ok((0, start));
    }
    let hours = not_before.duration_since(start).as_secs() / 3_600;
    let index = u32::try_from(hours).map_err(|_| "schedule_has_no_occurrence")?;
    first_near(rule, not_before, index.saturating_sub(1))
}

fn first_by_scan(rule: &Rule, not_before: Timestamp) -> Result<(u32, Timestamp), &'static str> {
    for index in 0..SCAN_LIMIT {
        match nth(rule, index)? {
            Some(at) if at >= not_before => return Ok((index, at)),
            Some(_) => {}
            None => return Err("schedule_has_no_occurrence"),
        }
    }
    Err("schedule_has_no_occurrence")
}

fn first_near(
    rule: &Rule,
    not_before: Timestamp,
    guess: u32,
) -> Result<(u32, Timestamp), &'static str> {
    let mut index = guess;
    for _ in 0..8 {
        match nth(rule, index)? {
            Some(at) if at >= not_before => return Ok((index, at)),
            Some(_) => index = index.checked_add(1).ok_or("schedule_has_no_occurrence")?,
            None => return Err("schedule_has_no_occurrence"),
        }
    }
    Err("schedule_has_no_occurrence")
}

fn daily_guess(rule: &Rule, not_before: Timestamp) -> Result<u32, &'static str> {
    let local = not_before.to_zoned_datetime(rule.timezone.clone()).date();
    if local <= rule.start_date {
        return Ok(0);
    }
    let calendar = i64::from(
        local
            .since(rule.start_date)
            .map_err(|_| "schedule_has_no_occurrence")?
            .get_days(),
    )
    .max(0);
    let guess = u32::try_from(calendar).unwrap_or(u32::MAX);
    Ok(guess.saturating_sub(1))
}

fn weekly_guess(rule: &Rule, not_before: Timestamp) -> Result<u32, &'static str> {
    let local = not_before.to_zoned_datetime(rule.timezone.clone()).date();
    if local <= rule.start_date {
        return Ok(0);
    }
    let before = count_selected(rule.start_date, local, &rule.weekdays);
    let guess = u32::try_from(before).unwrap_or(u32::MAX);
    Ok(guess.saturating_sub(1))
}

fn startup_jump(rule: &Rule, occurrence_count: u32, now: Timestamp) -> Result<Step, &'static str> {
    let just_after = now
        .checked_add(SignedDuration::from_nanos(1))
        .map_err(|_| "schedule_has_no_occurrence")?;
    if let Ok((index, _)) = first_from(rule, just_after) {
        let index = index.max(occurrence_count);
        let last = if index > occurrence_count {
            nth(rule, index - 1)?
        } else {
            None
        };
        let action = match last {
            Some(at) if at <= now => Action::Miss(at),
            _ => Action::Idle,
        };
        return Ok(Step {
            action,
            occurrence_count: index,
            next_run: nth(rule, index)?,
        });
    }
    let Some(at) = nth(rule, occurrence_count)? else {
        return Ok(Step {
            action: Action::Idle,
            occurrence_count,
            next_run: None,
        });
    };
    if at > now {
        return Ok(Step {
            action: Action::Idle,
            occurrence_count,
            next_run: Some(at),
        });
    }
    let last_index = last_existing(rule, occurrence_count)?;
    let last_at = nth(rule, last_index)?.ok_or("schedule_has_no_occurrence")?;
    let next_index = last_index
        .checked_add(1)
        .ok_or("schedule_has_no_occurrence")?;
    Ok(Step {
        action: Action::Miss(last_at),
        occurrence_count: next_index,
        next_run: nth(rule, next_index)?,
    })
}

fn last_existing(rule: &Rule, from: u32) -> Result<u32, &'static str> {
    if nth(rule, from)?.is_none() {
        return Err("schedule_has_no_occurrence");
    }
    let mut lo = from;
    let mut hi = from;
    loop {
        if hi >= SCAN_LIMIT {
            break;
        }
        let next = hi.saturating_mul(2).saturating_add(1).min(SCAN_LIMIT);
        if nth(rule, next)?.is_some() {
            lo = next;
            if next == SCAN_LIMIT {
                break;
            }
            hi = next;
        } else {
            hi = next;
            break;
        }
    }
    while lo < hi {
        let mid = lo + (hi - lo) / 2 + 1;
        if nth(rule, mid)?.is_some() {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Ok(lo)
}

fn nth_daily(rule: &Rule, index: u32) -> Result<Option<Timestamp>, &'static str> {
    for offset in (i64::from(index)..).take(6) {
        let Some(date) = add_days(rule.start_date, offset) else {
            return Err("schedule_has_no_occurrence");
        };
        if let Some(at) = resolve(rule, date, rule.start_time) {
            return Ok(kept(rule, index, at));
        }
    }
    Err("schedule_has_no_occurrence")
}

fn nth_weekly(rule: &Rule, index: u32) -> Result<Option<Timestamp>, &'static str> {
    for raw in (index..).take(6) {
        let Some(date) = weekly_date(rule.start_date, &rule.weekdays, raw) else {
            return Err("schedule_has_no_occurrence");
        };
        if let Some(at) = resolve(rule, date, rule.start_time) {
            return Ok(kept(rule, index, at));
        }
    }
    Err("schedule_has_no_occurrence")
}

fn weekly_date(start: Date, days: &[Weekday], index: u32) -> Option<Date> {
    if days.is_empty() {
        return None;
    }
    let start_wd = u32::try_from(start.weekday().to_monday_zero_offset()).unwrap_or(0);
    let nums: Vec<u32> = days
        .iter()
        .map(|day| u32::try_from(day.to_monday_zero_offset()).unwrap_or(0))
        .collect();
    let first_week: Vec<u32> = nums
        .iter()
        .copied()
        .filter(|day| *day >= start_wd)
        .collect();
    let first_len = u32::try_from(first_week.len()).unwrap_or(0);
    if index < first_len {
        let day = first_week.get(index as usize).copied()?;
        let delta = i64::from(day - start_wd);
        return add_days(start, delta);
    }
    let rest = index - first_len;
    let width = u32::try_from(nums.len()).unwrap_or(1).max(1);
    let week = i64::from(rest / width);
    let slot = (rest % width) as usize;
    let next_monday = add_days(start, i64::from(7 - start_wd))?;
    let day = nums.get(slot).copied()?;
    add_days(next_monday, week * 7 + i64::from(day))
}

fn add_days(date: Date, days: i64) -> Option<Date> {
    Span::new()
        .try_days(days)
        .ok()
        .and_then(|span| date.checked_add(span).ok())
}

fn count_selected(start: Date, end: Date, days: &[Weekday]) -> i64 {
    if end <= start || days.is_empty() {
        return 0;
    }
    let total = end
        .since(start)
        .map(|span| i64::from(span.get_days()))
        .unwrap_or(0);
    let weeks = total / 7;
    let extra = total % 7;
    let mut count = weeks * i64::try_from(days.len()).unwrap_or(0);
    let Some(partial) = add_days(start, weeks * 7) else {
        return count;
    };
    for offset in 0..extra {
        let Some(date) = add_days(partial, offset) else {
            break;
        };
        if days.contains(&date.weekday()) {
            count += 1;
        }
    }
    count
}

fn scan_months(rule: &Rule, index: u32) -> Result<Option<Timestamp>, &'static str> {
    let day = rule.start_date.day();
    let mut year = rule.start_date.year();
    let mut month = rule.start_date.month();
    let mut seen = 0u32;
    for _ in 0..SCAN_LIMIT {
        if let Ok(date) = Date::new(year, month, day) {
            if date >= rule.start_date {
                if let Some(at) = resolve(rule, date, rule.start_time) {
                    if !within_end(rule, seen, at) {
                        return Ok(None);
                    }
                    if seen == index {
                        return Ok(Some(at));
                    }
                    seen += 1;
                }
            }
        }
        if month == 12 {
            month = 1;
            year = year.checked_add(1).ok_or("schedule_has_no_occurrence")?;
        } else {
            month += 1;
        }
    }
    Err("schedule_has_no_occurrence")
}

fn kept(rule: &Rule, index: u32, at: Timestamp) -> Option<Timestamp> {
    within_end(rule, index, at).then_some(at)
}

fn within_end(rule: &Rule, index: u32, at: Timestamp) -> bool {
    match rule.end {
        End::Never => true,
        End::After(count) => index < count,
        End::OnDate(date) => at.to_zoned_datetime(rule.timezone.clone()).date() <= date,
    }
}

fn resolve(rule: &Rule, date: Date, time: Time) -> Option<Timestamp> {
    rule.timezone
        .to_zoned_datetime(date.to_datetime(time))
        .ok()
        .map(|local| local.timestamp())
}

fn parse_time(text: &str) -> Result<Time, &'static str> {
    Time::strptime("%H:%M", text)
        .or_else(|_| Time::strptime("%H:%M:%S", text))
        .map_err(|_| "schedule_time_is_invalid")
}

pub(crate) async fn spawn(state: Shared) {
    let lease = match state.store().try_schedule_lock() {
        Ok(Some(lease)) => lease,
        Ok(None) => {
            tracing::info!("schedule worker left to the process that holds the schedule lock");
            return;
        }
        Err(err) => {
            tracing::error!(error = %err, "schedule lock");
            return;
        }
    };
    tokio::spawn(async move {
        let _lease = lease;
        let mut claims_reset = reset_schedule_claims(&state);
        if let Err(err) = pass(&state, true).await {
            tracing::error!(error = %err, "schedule startup");
        }
        loop {
            tokio::time::sleep(StdDuration::from_secs(15)).await;
            if !claims_reset {
                claims_reset = reset_schedule_claims(&state);
            }
            if let Err(err) = pass(&state, false).await {
                tracing::error!(error = %err, "schedule");
            }
        }
    });
}

fn reset_schedule_claims(state: &Shared) -> bool {
    match state.store().clear_schedule_claims() {
        Ok(()) => true,
        Err(err) => {
            tracing::error!(error = %err, "schedule claim reset");
            false
        }
    }
}

pub(crate) async fn run_pass(state: &Shared) -> AppResult<()> {
    pass(state, false).await
}

async fn pass(state: &Shared, startup: bool) -> AppResult<()> {
    if state.in_maintenance() {
        return Ok(());
    }
    let now = Timestamp::now();
    let due = {
        let db = state.store();
        db.due_schedules(&format_utc(now))?
    };
    hold_after_due_load().await;
    for item in due {
        if let Err(err) = one(state, &item, now, startup).await {
            tracing::error!(schedule = %item.id, error = %err, "schedule");
        }
    }
    Ok(())
}

async fn one(state: &Shared, item: &Schedule, now: Timestamp, startup: bool) -> AppResult<()> {
    let Some(item) = current_due(state, &item.id, now)? else {
        return Ok(());
    };
    let rule = rule_from(&item).map_err(ApiError::bad)?;
    let count = u32::try_from(item.occurrence_count).unwrap_or(0);
    let decided = step_blocking(rule, count, now, startup)
        .await
        .map_err(ApiError::bad)?;
    let next = decided.next_run.map(format_utc);
    if let (Some(old), Some(new)) = (item.next_run_at.as_deref(), next.as_deref()) {
        debug_assert!(new > old);
    }
    let count = i64::from(decided.occurrence_count);
    match decided.action {
        Action::Idle => advance_idle(state, &item, next.as_deref(), count),
        Action::Miss(at) => record_miss(state, &item, next.as_deref(), count, at),
        Action::Fire(at) => fire(state, &item, next.as_deref(), count, at, now).await,
    }
}

fn current_due(state: &Shared, id: &str, now: Timestamp) -> AppResult<Option<Schedule>> {
    let db = state.store();
    let Some(item) = db.schedule(id)? else {
        return Ok(None);
    };
    if still_due(&item, now) {
        Ok(Some(item))
    } else {
        Ok(None)
    }
}

fn still_due(item: &Schedule, now: Timestamp) -> bool {
    if !item.enabled {
        return false;
    }
    let Some(next) = item.next_run_at.as_deref() else {
        return false;
    };
    next <= format_utc(now).as_str()
}

fn advance_idle(state: &Shared, item: &Schedule, next: Option<&str>, count: i64) -> AppResult<()> {
    if item.next_run_at.as_deref() != next || item.occurrence_count != count {
        try_advance(state, item, next, count)?;
    }
    Ok(())
}

fn record_miss(
    state: &Shared,
    item: &Schedule,
    next: Option<&str>,
    count: i64,
    at: Timestamp,
) -> AppResult<()> {
    if !try_advance(state, item, next, count)? {
        return Ok(());
    }
    let db = state.store();
    db.note_miss(&item.id, Some(&format_utc(at)))?;
    Ok(())
}

fn try_advance(state: &Shared, item: &Schedule, next: Option<&str>, count: i64) -> AppResult<bool> {
    let Some(expected) = item.next_run_at.as_deref() else {
        return Ok(false);
    };
    let db = state.store();
    db.advance_schedule(&item.id, expected, next, count)
}

fn try_claim(state: &Shared, item: &Schedule) -> AppResult<bool> {
    let Some(expected) = item.next_run_at.as_deref() else {
        return Ok(false);
    };
    let db = state.store();
    db.claim_schedule(&item.id, expected)
}

fn try_finish_claim(
    state: &Shared,
    item: &Schedule,
    next: Option<&str>,
    count: i64,
) -> AppResult<bool> {
    let Some(expected) = item.next_run_at.as_deref() else {
        return Ok(false);
    };
    let db = state.store();
    db.finish_schedule_claim(&item.id, expected, next, count)
}

async fn fire(
    state: &Shared,
    item: &Schedule,
    next: Option<&str>,
    count: i64,
    at: Timestamp,
    now: Timestamp,
) -> AppResult<()> {
    let Some(fresh) = current_due(state, &item.id, now)? else {
        return Ok(());
    };
    if fresh.next_run_at != item.next_run_at {
        return Ok(());
    }
    let item = fresh;
    hold_before_start().await;
    if !try_claim(state, &item)? {
        return Ok(());
    }
    let mut claim = HeldClaim::new(state, &item);
    if let Err(err) = fail_after_claim() {
        claim.release()?;
        return Err(err);
    }
    if !still_claimed_due(state, &item, now)? {
        claim.release()?;
        return Ok(());
    }
    finish_claim(state, &item, next, count, at, &mut claim)
}

struct HeldClaim<'a> {
    state: &'a Shared,
    id: String,
    next_run_at: String,
    active: bool,
}

impl<'a> HeldClaim<'a> {
    fn new(state: &'a Shared, item: &Schedule) -> Self {
        Self {
            state,
            id: item.id.clone(),
            next_run_at: item.next_run_at.clone().unwrap_or_default(),
            active: true,
        }
    }

    fn release(&mut self) -> AppResult<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        self.state
            .store()
            .release_schedule_claim(&self.id, &self.next_run_at)
    }

    fn keep(&mut self) {
        self.active = false;
    }
}

impl Drop for HeldClaim<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = self
                .state
                .store()
                .release_schedule_claim(&self.id, &self.next_run_at);
        }
    }
}

fn still_claimed_due(state: &Shared, item: &Schedule, now: Timestamp) -> AppResult<bool> {
    let Some(fresh) = current_due(state, &item.id, now)? else {
        return Ok(false);
    };
    Ok(fresh.next_run_at == item.next_run_at)
}

fn finish_claim(
    state: &Shared,
    item: &Schedule,
    next: Option<&str>,
    count: i64,
    at: Timestamp,
    claim: &mut HeldClaim<'_>,
) -> AppResult<()> {
    let actor = launch_actor(item);
    let allowed = match launch_allowed(state, item, actor) {
        Ok(value) => value,
        Err(err) => {
            claim.release()?;
            return Err(err);
        }
    };
    if !allowed {
        tracing::warn!(
            schedule = %item.id,
            user = actor,
            "scheduled run skipped because that user cannot start runs for this team"
        );
    }
    #[cfg(feature = "test-helpers")]
    crate::wait_schedule_start_gate(state);
    let started = if allowed {
        start(state, item, actor)
    } else {
        Err(ApiError::bad("schedule_needs_a_new_owner"))
    };
    if let Err(err) = &started {
        if maintenance_refused(err) {
            claim.release()?;
            return Ok(());
        }
        if allowed {
            tracing::warn!(schedule = %item.id, error = %err, "schedule did not start");
        }
    }
    match try_finish_claim(state, item, next, count) {
        Ok(true) => claim.keep(),
        Ok(false) => {
            claim.release()?;
            return Ok(());
        }
        Err(err) => {
            claim.release()?;
            return Err(err);
        }
    }
    note_claim_result(state, item, at, allowed, started.is_err())
}

fn launch_allowed(state: &Shared, item: &Schedule, actor: &str) -> AppResult<bool> {
    let db = state.store();
    actor_may_launch(db, &item.team_id, actor)
}

fn note_claim_result(
    state: &Shared,
    item: &Schedule,
    at: Timestamp,
    allowed: bool,
    missed: bool,
) -> AppResult<()> {
    let db = state.store();
    if missed {
        db.note_miss(&item.id, Some(&format_utc(at)))?;
    }
    let block = if allowed {
        None
    } else {
        Some("schedule_needs_a_new_owner")
    };
    if item.launch_block.as_deref() != block {
        db.set_launch_block(&item.id, block)?;
    }
    Ok(())
}

async fn hold_after_due_load() {
    #[cfg(any(test, feature = "test-helpers"))]
    hold_gate::due().hold_if_armed().await;
}

async fn hold_before_start() {
    #[cfg(any(test, feature = "test-helpers"))]
    hold_gate::before_start().hold_if_armed().await;
}

fn fail_after_claim() -> AppResult<()> {
    #[cfg(any(test, feature = "test-helpers"))]
    if claim_fail::take() {
        return Err(ApiError::bad("schedule_has_no_occurrence"));
    }
    Ok(())
}

#[cfg(any(test, feature = "test-helpers"))]
mod hold_gate {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;

    use tokio::sync::Notify;

    pub(super) struct Gate {
        armed: AtomicBool,
        loaded: Notify,
        resume: Notify,
    }

    impl Gate {
        fn new() -> Self {
            Self {
                armed: AtomicBool::new(false),
                loaded: Notify::new(),
                resume: Notify::new(),
            }
        }

        pub(super) fn arm(&self) {
            self.armed.store(true, Ordering::SeqCst);
        }

        pub(super) async fn wait_loaded(&self) {
            self.loaded.notified().await;
        }

        pub(super) fn release(&self) {
            self.armed.store(false, Ordering::SeqCst);
            self.resume.notify_waiters();
        }

        pub(super) async fn hold_if_armed(&self) {
            if !self.armed.load(Ordering::SeqCst) {
                return;
            }
            let resume = self.resume.notified();
            if !self.armed.load(Ordering::SeqCst) {
                return;
            }
            self.loaded.notify_one();
            resume.await;
        }
    }

    pub(super) fn due() -> &'static Gate {
        static GATE: OnceLock<Gate> = OnceLock::new();
        GATE.get_or_init(Gate::new)
    }

    pub(super) fn before_start() -> &'static Gate {
        static GATE: OnceLock<Gate> = OnceLock::new();
        GATE.get_or_init(Gate::new)
    }
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn arm_due_gate() {
    hold_gate::due().arm();
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) async fn wait_due_gate() {
    hold_gate::due().wait_loaded().await;
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn release_due_gate() {
    hold_gate::due().release();
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn arm_start_gate() {
    hold_gate::before_start().arm();
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) async fn wait_start_gate() {
    hold_gate::before_start().wait_loaded().await;
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn release_start_gate() {
    hold_gate::before_start().release();
}

#[cfg(any(test, feature = "test-helpers"))]
mod claim_fail {
    use std::sync::atomic::{AtomicBool, Ordering};

    static ARMED: AtomicBool = AtomicBool::new(false);

    pub(super) fn arm() {
        ARMED.store(true, Ordering::SeqCst);
    }

    pub(super) fn take() -> bool {
        ARMED.swap(false, Ordering::SeqCst)
    }
}

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) fn arm_claim_fail() {
    claim_fail::arm();
}

fn actor_may_launch(
    store: &dyn crate::backend::Backend,
    team_id: &str,
    actor: &str,
) -> AppResult<bool> {
    let Some(user) = store.user_by_username(actor)? else {
        return Ok(false);
    };
    if user.disabled {
        return Ok(false);
    }
    match crate::features::identity::authorize(
        store,
        &user.into(),
        team_id,
        crate::features::identity::Role::Operator,
    ) {
        Ok(()) => Ok(true),
        Err(ApiError::Forbidden) => Ok(false),
        Err(err) => Err(err),
    }
}

/// The user who last saved the schedule. An older row with no editor falls
/// back to the creator, and a blank name stays the synthetic `schedule` actor.
fn launch_actor(item: &Schedule) -> &str {
    let name = if item.updated_by.is_empty() {
        item.created_by.as_str()
    } else {
        item.updated_by.as_str()
    };
    if name.is_empty() {
        "schedule"
    } else {
        name
    }
}

fn maintenance_refused(err: &ApiError) -> bool {
    matches!(
        err,
        ApiError::BadRequest(message) if message.key == "maintenance_mode_is_active"
    )
}

pub(crate) fn start(state: &Shared, item: &Schedule, actor: &str) -> AppResult<()> {
    if state.in_maintenance() {
        return Err(ApiError::bad("maintenance_mode_is_active"));
    }
    let actor = if actor.is_empty() { "schedule" } else { actor };
    match item.target_kind.as_str() {
        "template" => {
            jobs::launch(
                state,
                LaunchRequest {
                    team_id: item.team_id.clone(),
                    template_id: item.target_id.clone(),
                    extra_vars: Value::Object(serde_json::Map::new()),
                    launched_by: actor.to_string(),
                    trigger: "schedule".to_string(),
                    workflow_job_id: None,
                    workflow_node_id: None,
                    parameters_override: None,
                    overrides: jobs::LaunchOverrides::default(),
                },
            )?;
        }
        "workflow" => {
            jobs::launch_workflow(
                state,
                &item.team_id,
                &item.target_id,
                Value::Object(serde_json::Map::new()),
                actor,
                "schedule",
            )?;
        }
        _ => return Err(ApiError::bad("schedule_repeat_is_invalid")),
    }
    Ok(())
}

pub(crate) fn rule_from(item: &Schedule) -> Result<Rule, &'static str> {
    let days: Vec<String> = item
        .weekdays
        .split(',')
        .filter(|day| !day.is_empty())
        .map(str::to_string)
        .collect();
    parse(&Input {
        timezone: &item.timezone,
        start_date: &item.start_date,
        start_time: &item.start_time,
        frequency: &item.frequency,
        weekdays: &days,
        end_kind: &item.end_kind,
        end_count: item.end_count,
        end_date: item.end_date.as_deref(),
    })
}

fn weekday(code: &str) -> Option<Weekday> {
    match code {
        "MO" => Some(Weekday::Monday),
        "TU" => Some(Weekday::Tuesday),
        "WE" => Some(Weekday::Wednesday),
        "TH" => Some(Weekday::Thursday),
        "FR" => Some(Weekday::Friday),
        "SA" => Some(Weekday::Saturday),
        "SU" => Some(Weekday::Sunday),
        _ => None,
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "prop.rs"]
mod prop;
