use proptest::collection::{btree_set, vec};
use proptest::prelude::*;
use proptest::string::string_regex;

use super::*;

const PAST: &str = "schedule_date_is_too_far_in_the_past";
const FUTURE: &str = "schedule_date_is_too_far_in_the_future";

fn timezone() -> impl Strategy<Value = Tz> {
    (0..chrono_tz::TZ_VARIANTS.len()).prop_map(|index| chrono_tz::TZ_VARIANTS[index])
}

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("valid date")
}

fn date_between(first: (i32, u32, u32), last: (i32, u32, u32)) -> impl Strategy<Value = NaiveDate> {
    let first = day(first.0, first.1, first.2);
    let last = day(last.0, last.1, last.2);
    (first.num_days_from_ce()..=last.num_days_from_ce())
        .prop_map(move |days| NaiveDate::from_num_days_from_ce_opt(days).unwrap_or(first))
}

fn second_of_day() -> impl Strategy<Value = NaiveTime> {
    (0u32..86_400).prop_map(|seconds| {
        NaiveTime::from_num_seconds_from_midnight_opt(seconds, 0).unwrap_or(NaiveTime::MIN)
    })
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
        0 => Weekday::Mon,
        1 => Weekday::Tue,
        2 => Weekday::Wed,
        3 => Weekday::Thu,
        4 => Weekday::Fri,
        5 => Weekday::Sat,
        _ => Weekday::Sun,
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
                        days.push(Weekday::Mon);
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
                        Ending::OnDate(days) => End::OnDate(
                            start_date
                                .checked_add_signed(Duration::days(days))
                                .unwrap_or(start_date),
                        ),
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

fn rule_and_time() -> impl Strategy<Value = (Rule, DateTime<Utc>)> {
    rule().prop_flat_map(|rule| {
        let hourly = rule.frequency == Frequency::Hourly;
        let base = if hourly {
            rule.start_date.and_time(NaiveTime::MIN)
        } else {
            day(2015, 1, 1).and_time(NaiveTime::MIN)
        };
        let days = if hourly { 0i64..90 } else { 0i64..(17 * 366) };
        (days, 0i64..86_400).prop_map(move |(days, seconds)| {
            let at =
                Utc.from_utc_datetime(&(base + Duration::days(days))) + Duration::seconds(seconds);
            (rule.clone(), at)
        })
    })
}

fn step_case() -> impl Strategy<Value = (Rule, u32, DateTime<Utc>)> {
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
            let base = rule.start_date.and_time(NaiveTime::MIN);
            (0u32..=4, days, 0i64..86_400).prop_map(move |(count, days, seconds)| {
                let now = Utc.from_utc_datetime(&(base + Duration::days(days)))
                    + Duration::seconds(seconds);
                (rule.clone(), count, now)
            })
        })
}

fn walked(rule: &Rule, from: u32, now: DateTime<Utc>) -> Result<Step, &'static str> {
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
        let today = NaiveDate::from_num_days_from_ce_opt(today_days).expect("valid today");
        let start = NaiveDate::from_num_days_from_ce_opt(start_days).expect("valid start");
        match (
            today.checked_sub_months(Months::new(12)),
            today.checked_add_months(Months::new(120)),
        ) {
            (Some(earliest), Some(latest)) => {
                let expected = if start < earliest {
                    Err(PAST)
                } else if start > latest {
                    Err(FUTURE)
                } else {
                    Ok(())
                };
                prop_assert_eq!(start_is_recent(start, today), expected, "{} against {}", start, today);
                prop_assert_eq!(start_is_recent(earliest, today), Ok(()));
                prop_assert_eq!(start_is_recent(latest, today), Ok(()));
                if let Some(before) = earliest.pred_opt() {
                    prop_assert_eq!(start_is_recent(before, today), Err(PAST));
                }
                if let Some(after) = latest.succ_opt() {
                    prop_assert_eq!(start_is_recent(after, today), Err(FUTURE));
                }
            }
            _ => prop_assert_eq!(start_is_recent(start, today), Ok(())),
        }
    }

    #[test]
    fn rules_round_trip_through_parse(rule in rule()) {
        let timezone = rule.timezone.name().to_string();
        let start_date = rule.start_date.format("%Y-%m-%d").to_string();
        let start_time = rule.start_time.format("%H:%M:%S").to_string();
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
            End::After(count) => ("after", Some(count), None),
            End::OnDate(date) => ("on_date", None, Some(date.format("%Y-%m-%d").to_string())),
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
        let not_before = Utc.from_utc_datetime(&start_date.and_time(NaiveTime::MIN));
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
        end_count in proptest::option::of(any::<u32>()),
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
            let now = Utc.from_utc_datetime(
                &(day(2015, 1, 1).and_time(NaiveTime::MIN) + Duration::days(now_days)),
            );
            if let Ok(runs) = preview(&rule, now, limit) {
                prop_assert!(runs.len() <= limit);
            }
        }
    }
}
