//! Problems shown in the tab: lasting ones until cleared, passing ones for a while after they
//! last happened, so a problem that went away also leaves the tab.

use std::time::{Duration, Instant};

/// How long a passing problem stays after it last happened.
pub const RECENT: Duration = Duration::from_secs(30);
/// Most problems kept; the oldest passing one goes first.
const MAX: usize = 5;

#[derive(Debug, Clone)]
struct Entry {
    message: String,
    /// When it last happened; `None` for a lasting problem.
    at: Option<Instant>,
}

/// The current problems.
#[derive(Debug, Clone, Default)]
pub struct Problems {
    entries: Vec<Entry>,
}

impl Problems {
    /// A problem that lasts until [`Problems::clear`] (e.g. a port that cannot be opened).
    pub fn lasting(&mut self, message: String) {
        self.add(message, None);
    }

    /// A problem that happened now and stays for [`RECENT`] unless it happens again.
    pub fn passing(&mut self, message: String, now: Instant) {
        self.add(message, Some(now));
    }

    fn add(&mut self, message: String, at: Option<Instant>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.message == message) {
            e.at = at;
            return;
        }
        self.entries.push(Entry { message, at });
        if self.entries.len() > MAX {
            let oldest = self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| e.at.map(|at| (at, i)))
                .min()
                .map_or(0, |(_, i)| i);
            self.entries.remove(oldest);
        }
    }

    /// Forgets the problems whose message starts with `prefix`.
    pub fn clear(&mut self, prefix: &str) {
        self.entries.retain(|e| !e.message.starts_with(prefix));
    }

    /// The problems to show at `now`, dropping passing ones older than [`RECENT`].
    pub fn current(&mut self, now: Instant) -> Vec<String> {
        self.entries.retain(|e| {
            e.at.is_none_or(|at| now.saturating_duration_since(at) < RECENT)
        });
        self.entries.iter().map(|e| e.message.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passing_problems_expire_and_lasting_ones_stay() {
        let t0 = Instant::now();
        let mut p = Problems::default();
        p.lasting("port taken".into());
        p.passing("send failed".into(), t0);
        p.passing("send failed".into(), t0 + Duration::from_secs(20)); // happened again
        assert_eq!(
            p.current(t0 + Duration::from_secs(40)),
            ["port taken", "send failed"]
        );
        assert_eq!(p.current(t0 + Duration::from_secs(60)), ["port taken"]);
        p.clear("port");
        assert_eq!(p.current(t0), Vec::<String>::new());
    }

    #[test]
    fn the_oldest_passing_problem_makes_room() {
        let t0 = Instant::now();
        let mut p = Problems::default();
        p.lasting("lasting".into());
        for i in 0..5u64 {
            p.passing(format!("p{i}"), t0 + Duration::from_secs(i));
        }
        assert_eq!(p.current(t0), ["lasting", "p1", "p2", "p3", "p4"]);
    }
}
