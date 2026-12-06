//! Wall-clock ticks, aligned so the minute flips exactly when it should.

use std::time::Duration;

use calloop::channel::SyncSender;

use crate::sources::{Event, thread};

/// How long to wait before the next reading, given the formats in use.
///
/// A format that shows seconds is read every second; anything else is read on the minute
/// boundary, so a clock without seconds costs one wake a minute.
pub fn next_wait(now: i64, wants_seconds: bool) -> u64 {
    if wants_seconds {
        1
    } else {
        (60 - now.rem_euclid(60)) as u64
    }
}

pub fn spawn(formats: Vec<String>, tx: SyncSender<Event>) {
    let wants_seconds = formats.iter().any(|f| f.contains("%S"));
    thread("clock", move || {
        loop {
            let now = crate::app::now_secs();
            if tx.send(Event::Clock(now)).is_err() {
                return;
            }
            let wait = next_wait(now, wants_seconds);
            std::thread::sleep(Duration::from_secs(wait.max(1)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minute_clock_wakes_on_the_boundary() {
        assert_eq!(next_wait(0, false), 60);
        assert_eq!(next_wait(59, false), 1);
        assert_eq!(next_wait(60, false), 60);
        assert_eq!(next_wait(125, false), 55);
    }

    #[test]
    fn a_seconds_clock_wakes_every_second() {
        assert_eq!(next_wait(125, true), 1);
    }
}
