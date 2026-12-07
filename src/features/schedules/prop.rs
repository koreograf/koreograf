#![allow(
    clippy::indexing_slicing,
    clippy::too_many_lines,
    clippy::cognitive_complexity,
    reason = "test modules use fixed fixture indices and long arrange blocks"
)]
use proptest::collection::{btree_set, vec};
use proptest::prelude::*;
use proptest::string::string_regex;

use super::*;

const PAST: &str = "schedule_date_is_too_far_in_the_past";
const FUTURE: &str = "schedule_date_is_too_far_in_the_future";

fn timezone() -> impl Strategy<Value = TimeZone> {
    let mut zones: Vec<TimeZone> = jiff::tz::db()
        .available()
        .filter_map(|name| TimeZone::get(&name.to_string()).ok())
        .collect();
    if zones.is_empty() {
        zones.push(TimeZone::UTC);
    }
    proptest::sample::select(zones)
}

fn day(year: i32, month: u32, day: u32) -> Date {
    Date::new(
        i16::try_from(year).expect("valid year"),
        i8::try_from(month).expect("valid month"),
        i8::try_from(day).expect("valid day"),
    )
    .expect("valid date")
}

fn from_day_number(number: i32) -> Date {
    add_days(day(1, 1, 1), i64::from(number - 1)).expect("valid date")
}

fn date_between(first: (i32, u32, u32), last: (i32, u32, u32)) -> impl Strategy<Value = Date> {
    let first = day(first.0, first.1, first.2);
    let last = day(last.0, last.1, last.2);
    let span = last.since(first).expect("date span").get_days();
    (0..=span).prop_map(move |days| add_days(first, i64::from(days)).unwrap_or(first))
}

fn second_of_day() -> impl Strategy<Value = Time> {
    (0i32..86_400).prop_map(|seconds| {
        let hour = i8::try_from(seconds / 3_600).unwrap_or(0);
        let minute = i8::try_from((seconds % 3_600) / 60).unwrap_or(0);
        let second = i8::try_from(seconds % 60).unwrap_or(0);
        Time::new(hour, minute, second, 0).unwrap_or(Time::MIN)
    })
}

fn utc_at(date: Date, days: i64, seconds: i64) -> Timestamp {
    let midnight = TimeZone::UTC
        .to_zoned_datetime(date.to_datetime(Time::MIN))
        .map_or(Timestamp::UNIX_EPOCH, |local| local.timestamp());
    midnight
        .checked_add(SignedDuration::from_hours(days.saturating_mul(24)))
        .and_then(|at| at.checked_add(SignedDuration::from_secs(seconds)))
        .unwrap_or(Timestamp::UNIX_EPOCH)
}

fn frequency() -> impl Strategy<Value = Frequency> {
    prop_oneof![
        Just(Frequency::Once),
        Just(Frequency::Hourly),
        Just(Frequency::Daily),
        Just(Frequency::Weekly),
        Just(Frequency::Monthly),
    ]
}

fn weekday(index: u32) -> Weekday {
    match index % 7 {
        0 => Weekday::Monday,
        1 => Weekday::Tuesday,
        2 => Weekday::Wednesday,
        3 => Weekday::Thursday,
        4 => Weekday::Friday,
        5 => Weekday::Saturday,
        _ => Weekday::Sunday,
    }
}

#[derive(Clone, Debug)]
enum Ending {
    Never,
    After(u32),
    OnDate(i64),
}

fn ending() -> impl Strategy<Value = Ending> {
    prop_oneof![
        3 => Just(Ending::Never),
        3 => (1u32..=999).prop_map(Ending::After),
        2 => (0i64..=1_460).prop_map(Ending::OnDate),
    ]
}

fn rule() -> impl Strategy<Value = Rule> {
    (
        timezone(),
        date_between((2015, 1, 1), (2030, 12, 31)),
        second_of_day(),
        frequency(),
        btree_set(0u32..7, 0..7),
        ending(),
    )
        .prop_map(
            |(timezone, start_date, start_time, frequency, selected, ending)| {
                let weekdays = if frequency == Frequency::Weekly {
                    let mut days: Vec<Weekday> =
                        selected.iter().map(|index| weekday(*index)).collect();
                    if days.is_empty() {
                        days.push(Weekday::Monday);
                    }
                    days
                } else {
                    Vec::new()
                };
                let end = if frequency == Frequency::Once {
                    End::Never
                } else {
                    match ending {
                        Ending::Never => End::Never,
                        Ending::After(count) => End::After(count),
                        Ending::OnDate(days) => {
                            End::OnDate(add_days(start_date, days).unwrap_or(start_date))
                        }
                    }
                };
                Rule {
                    timezone,
                    start_date,
                    start_time,
                    frequency,
                    weekdays,
                    end,
                }
            },
        )
}

fn rule_and_time() -> impl Strategy<Value = (Rule, Timestamp)> {
    rule().prop_flat_map(|rule| {
        let hourly = rule.frequency == Frequency::Hourly;
        let (base, limit) = if hourly {
            (rule.start_date, 90)
        } else {
            (day(2015, 1, 1), 17 * 366)
        };
        (0i64..limit, 0i64..86_400)
            .prop_map(move |(days, seconds)| (rule.clone(), utc_at(base, days, seconds)))
    })
}

fn step_case() -> impl Strategy<Value = (Rule, u32, Timestamp)> {
    rule()
        .prop_filter("a rate with a startup shortcut", |rule| {
            matches!(
                rule.frequency,
                Frequency::Hourly | Frequency::Daily | Frequency::Weekly
            )
        })
        .prop_flat_map(|rule| {
            let days = match rule.frequency {
                Frequency::Hourly => 0i64..370,
                Frequency::Daily => 0i64..(8 * 366),
                _ => 0i64..(16 * 366),
            };
            (0u32..=4, days, 0i64..86_400).prop_map(move |(count, days, seconds)| {
                (rule.clone(), count, utc_at(rule.start_date, days, seconds))
            })
        })
}

fn walked(rule: &Rule, from: u32, now: Timestamp) -> Result<Step, &'static str> {
    let mut index = from;
    let mut last = None;
    let mut walked = 0u32;
    while let Some(at) = nth(rule, index)? {
        if at > now {
            break;
        }
        last = Some(at);
        index = index.checked_add(1).ok_or("schedule_has_no_occurrence")?;
        walked += 1;
        if walked > 60_000 {
            return Err("schedule_has_no_occurrence");
        }
    }
    let next_run = nth(rule, index)?;
    let action = match last {
        Some(at) if walked > 0 => Action::Miss(at),
        _ => Action::Idle,
    };
    Ok(Step {
        action,
        occurrence_count: index,
        next_run,
    })
}

fn text() -> impl Strategy<Value = String> {
    string_regex("(?s).{0,16}").expect("valid text regex")
}

proptest! {
    #[test]
    fn occurrences_are_strictly_increasing_and_stop_for_good(rule in rule()) {
        let mut previous = None;
        for index in 0..24u32 {
            match nth(&rule, index).expect("an index within the scan limit") {
                Some(at) => {
                    if let Some(previous) = previous {
                        prop_assert!(previous < at, "{} then {} at {}", previous, at, index);
                    }
                    previous = Some(at);
                }
                None => {
                    for later in index..index + 4 {
                        prop_assert_eq!(
                            nth(&rule, later).expect("an index within the scan limit"),
                            None
                        );
                    }
                    break;
                }
            }
        }
    }

    #[test]
    fn first_from_matches_the_plain_scan((rule, not_before) in rule_and_time()) {
        prop_assert_eq!(
            first_from(&rule, not_before),
            first_by_scan(&rule, not_before),
            "{:?} at {}",
            rule,
            not_before
        );
    }

    #[test]
    fn first_from_lands_on_the_first_run_at_or_after_the_bound(
        (rule, not_before) in rule_and_time()
    ) {
        match first_from(&rule, not_before) {
            Ok((index, at)) => {
                prop_assert!(at >= not_before);
                if index > 0 {
                    let previous = nth(&rule, index - 1)
                        .expect("an index within the scan limit")
                        .expect("a run before the found one");
                    prop_assert!(previous < not_before);
                }
            }
            Err(error) => prop_assert_eq!(error, "schedule_has_no_occurrence"),
        }
    }

    #[test]
    fn a_startup_step_matches_walking_every_run((rule, count, now) in step_case()) {
        prop_assert_eq!(
            step(&rule, count, now, true),
            walked(&rule, count, now),
            "{:?} from {} at {}",
            rule,
            count,
            now
        );
    }

    #[test]
    fn start_is_recent_accepts_exactly_the_window(
        today_days in 1i32..=3_652_058,
        start_days in 1i32..=3_652_058,
    ) {
        let today = from_day_number(today_days);
        let start = from_day_number(start_days);
        let earliest = today.checked_sub(Span::new().months(12)).ok();
        let latest = today.checked_add(Span::new().months(120)).ok();
        let expected = if earliest.is_some_and(|earliest| start < earliest) {
            Err(PAST)
        } else if latest.is_some_and(|latest| start > latest) {
            Err(FUTURE)
        } else {
            Ok(())
        };
        prop_assert_eq!(start_is_recent(start, today), expected, "{} against {}", start, today);
        if let Some(earliest) = earliest {
            prop_assert_eq!(start_is_recent(earliest, today), Ok(()));
            if let Ok(before) = earliest.yesterday() {
                prop_assert_eq!(start_is_recent(before, today), Err(PAST));
            }
        }
        if let Some(latest) = latest {
            prop_assert_eq!(start_is_recent(latest, today), Ok(()));
            if let Ok(after) = latest.tomorrow() {
                prop_assert_eq!(start_is_recent(after, today), Err(FUTURE));
            }
        }
    }

    #[test]
    fn rules_round_trip_through_parse(rule in rule()) {
        let timezone = rule.timezone.iana_name().unwrap_or("UTC").to_string();
        let start_date = rule.start_date.strftime("%Y-%m-%d").to_string();
        let start_time = rule.start_time.strftime("%H:%M:%S").to_string();
        let frequency = match rule.frequency {
            Frequency::Once => "once",
            Frequency::Hourly => "hourly",
            Frequency::Daily => "daily",
            Frequency::Weekly => "weekly",
            Frequency::Monthly => "monthly",
        };
        let weekdays: Vec<String> = rule
            .weekdays
            .iter()
            .map(|day| weekday_codes(&[*day]))
            .collect();
        let (end_kind, end_count, end_date) = match rule.end {
            End::Never => ("never", None, None),
            End::After(count) => ("after", Some(i64::from(count)), None),
            End::OnDate(date) => ("on_date", None, Some(date.strftime("%Y-%m-%d").to_string())),
        };
        let parsed = parse(&Input {
            timezone: &timezone,
            start_date: &start_date,
            start_time: &start_time,
            frequency,
            weekdays: &weekdays,
            end_kind,
            end_count,
            end_date: end_date.as_deref(),
        })
        .expect("a generated rule parses");
        prop_assert_eq!(parsed, rule);
    }

    #[test]
    fn preview_stays_bounded_and_ordered(
        (rule, not_before) in rule_and_time(),
        limit in 1usize..20,
    ) {
        match preview(&rule, not_before, limit) {
            Ok(runs) => {
                prop_assert!(!runs.is_empty());
                prop_assert!(runs.len() <= limit);
                prop_assert!(runs[0] >= not_before);
                for pair in runs.windows(2) {
                    prop_assert!(pair[0] < pair[1]);
                }
            }
            Err(error) => prop_assert_eq!(error, "schedule_has_no_occurrence"),
        }
    }

    #[test]
    fn a_far_after_count_still_finishes(
        timezone in timezone(),
        start_date in date_between((2015, 1, 1), (2030, 12, 31)),
        start_time in second_of_day(),
        monthly in any::<bool>(),
    ) {
        let rule = Rule {
            timezone,
            start_date,
            start_time,
            frequency: if monthly { Frequency::Monthly } else { Frequency::Daily },
            weekdays: Vec::new(),
            end: End::After(u32::MAX),
        };
        let not_before = utc_at(start_date, 0, 0);
        let runs = preview(&rule, not_before, 10).expect("a long series");
        prop_assert_eq!(runs.len(), 10);
    }

    #[test]
    fn parse_and_preview_survive_arbitrary_input(
        timezone in text(),
        start_date in text(),
        start_time in text(),
        frequency in prop_oneof![
            Just("once".to_string()),
            Just("hourly".to_string()),
            Just("daily".to_string()),
            Just("weekly".to_string()),
            Just("monthly".to_string()),
            text(),
        ],
        weekdays in vec(text(), 0..3),
        end_kind in prop_oneof![
            Just("never".to_string()),
            Just("after".to_string()),
            Just("on_date".to_string()),
            text(),
        ],
        end_count in proptest::option::of(any::<i64>()),
        end_date in proptest::option::of(string_regex("[0-9-]{0,10}").expect("valid date regex")),
        now_days in 0i64..(20 * 366),
        limit in 0usize..12,
    ) {
        let input = Input {
            timezone: &timezone,
            start_date: &start_date,
            start_time: &start_time,
            frequency: &frequency,
            weekdays: &weekdays,
            end_kind: &end_kind,
            end_count,
            end_date: end_date.as_deref(),
        };
        if let Ok(rule) = parse(&input) {
            let now = utc_at(day(2015, 1, 1), now_days, 0);
            if let Ok(runs) = preview(&rule, now, limit) {
                prop_assert!(runs.len() <= limit);
            }
        }
    }
}

mod actor_props {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use proptest::prelude::*;
    use proptest::test_runner::{Config as ProptestConfig, TestRunner};

    use super::super::*;
    use crate::backend::Backend;
    use crate::config::DatabaseConfig;
    use crate::features::identity::Role;

    fn actor_text() -> impl Strategy<Value = String> {
        proptest::string::string_regex("[ -~]{0,20}").expect("valid actor regex")
    }

    fn role() -> impl Strategy<Value = Option<Role>> {
        prop_oneof![
            Just(None),
            Just(Some(Role::Viewer)),
            Just(Some(Role::Operator)),
            Just(Some(Role::Owner)),
        ]
    }

    fn temp_backend(label: &str) -> (Box<dyn Backend>, PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("koreograf-{label}-{nanos}"));
        std::fs::create_dir_all(&dir).expect("temp directory");
        let store = crate::backend::open(&DatabaseConfig::Sqlite, &dir).expect("database");
        (store, dir)
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    fn schedule(created_by: &str, updated_by: &str) -> Schedule {
        Schedule {
            id: "schedule".into(),
            team_id: "team".into(),
            name: "Schedule".into(),
            target_kind: "template".into(),
            target_id: "template".into(),
            timezone: "Europe/Berlin".into(),
            start_date: "2026-01-05".into(),
            start_time: "10:00".into(),
            frequency: "daily".into(),
            weekdays: String::new(),
            end_kind: "never".into(),
            end_count: None,
            end_date: None,
            enabled: true,
            next_run_at: None,
            missed_at: None,
            occurrence_count: 0,
            created_by: created_by.into(),
            updated_by: updated_by.into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            launch_block: None,
        }
    }

    #[test]
    fn a_scheduled_run_needs_an_active_operator() {
        let (store, dir) = temp_backend("prop-schedule-actor");
        let counter = AtomicUsize::new(0);
        let mut runner = TestRunner::new(ProptestConfig {
            cases: 256,
            max_shrink_iters: 64,
            ..ProptestConfig::default()
        });
        runner
            .run(
                &(any::<bool>(), any::<bool>(), any::<bool>(), role()),
                |(exists, disabled, is_admin, member)| {
                    let unique = counter.fetch_add(1, Ordering::Relaxed);
                    let username = format!("actor-{unique}");
                    let user_id = format!("user-{unique}");
                    let team_id = format!("team-{unique}");
                    if exists {
                        store
                            .insert_user(&user_id, &username, "Actor", None, "local", is_admin)
                            .expect("user");
                        if disabled {
                            if is_admin {
                                store
                                    .insert_user(
                                        &format!("keeper-{unique}"),
                                        &format!("keeper-{unique}"),
                                        "Keeper",
                                        None,
                                        "local",
                                        true,
                                    )
                                    .expect("keeper");
                            }
                            store
                                .update_user(&user_id, "Actor", is_admin, true, None)
                                .expect("disable");
                        }
                        if let Some(role) = member {
                            store
                                .insert_team(&team_id, "org", &format!("Team {unique}"), "", None)
                                .expect("team");
                            store
                                .upsert_membership(&team_id, &user_id, role.as_str(), "manual")
                                .expect("membership");
                        }
                    }
                    let allowed = exists
                        && !disabled
                        && (is_admin || member.is_some_and(|role| role >= Role::Operator));
                    let result = actor_may_launch(&*store, &team_id, &username);
                    prop_assert_eq!(result.is_ok_and(|value| value), allowed);
                    Ok(())
                },
            )
            .expect("a scheduled run follows the editor's role");
        drop(store);
        cleanup(&dir);
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 128, max_shrink_iters: 64, ..ProptestConfig::default() })]

        #[test]
        fn the_last_editor_is_the_actor(
            created_by in actor_text(),
            updated_by in actor_text(),
        ) {
        let item = schedule(&created_by, &updated_by);
        let expected = if updated_by.is_empty() {
            if created_by.is_empty() {
                "schedule"
            } else {
                created_by.as_str()
            }
        } else {
            updated_by.as_str()
        };
            prop_assert_eq!(launch_actor(&item), expected);
        }
    }
}
