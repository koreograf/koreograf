//! Time zone lookup against the bundled IANA database.
//!
//! The lookup stays independent of the host zoneinfo files, so a stored
//! schedule resolves the same names and the same transitions everywhere.

use std::sync::OnceLock;

use jiff::tz::{TimeZone, TimeZoneDatabase};

fn database() -> &'static TimeZoneDatabase {
    static DATABASE: OnceLock<TimeZoneDatabase> = OnceLock::new();
    DATABASE.get_or_init(TimeZoneDatabase::bundled)
}

pub(crate) fn get(name: &str) -> Option<TimeZone> {
    database().get(name).ok()
}

#[cfg(test)]
pub(crate) fn zones() -> Vec<TimeZone> {
    database()
        .available()
        .filter_map(|name| database().get(&name.to_string()).ok())
        .collect()
}
