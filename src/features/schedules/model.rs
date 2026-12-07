use jiff::civil::{Date, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::Timestamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frequency {
    Once,
    Hourly,
    Daily,
    Weekly,
    Monthly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Never,
    After(u32),
    OnDate(Date),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rule {
    pub timezone: TimeZone,
    pub start_date: Date,
    pub start_time: Time,
    pub frequency: Frequency,
    pub weekdays: Vec<Weekday>,
    pub end: End,
}

#[derive(Clone, Debug)]
pub(crate) struct Input<'a> {
    pub timezone: &'a str,
    pub start_date: &'a str,
    pub start_time: &'a str,
    pub frequency: &'a str,
    pub weekdays: &'a [String],
    pub end_kind: &'a str,
    pub end_count: Option<i64>,
    pub end_date: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Idle,
    Fire(Timestamp),
    Miss(Timestamp),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pub action: Action,
    pub occurrence_count: u32,
    pub next_run: Option<Timestamp>,
}
