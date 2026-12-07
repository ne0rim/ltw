//! A log of sim events, cheap enough to leave on during development.
//!
//! - **Buffered.** Lines go into a memory buffer and reach the file when
//!   `flush` is called (the client does it about once a second, and when the
//!   game closes), not one slow write per line.
//! - **Repeats collapsed.** The same event from the same unit or soldier
//!   (e.g. 11A acknowledging a fire order) is written once per
//!   `REPEAT_WINDOW_S`; the rest are counted and summed up in one line:
//!
//!   ```text
//!     312.40 s  t9372    OrderAcknowledged { unit_id: 3, callsign: "11A", order: "fire" }
//!     313.40 s  t9402    ↳ order_acknowledged 11A fire ×74 more in 1.0 s
//!   ```
//!
//!   A loop that would flood the log shows up as one line a second with a
//!   big count, which is exactly what to look for.
//!
//! Writes to anything that implements `Write`: a file in the game, a
//! `Vec<u8>` in tests.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use crate::events::SimEvent;

/// Tuning for the log.
pub mod tuning {
    /// The same event from the same source is written at most once this
    /// often; repeats in between are counted (s).
    pub const REPEAT_WINDOW_S: f64 = 1.0;
}

/// What makes two events "the same" for collapsing: their kind, and who
/// (and what) they're about.
fn key(event: &SimEvent) -> (&'static str, String) {
    match event {
        SimEvent::PlayerMovementChanged { .. } => ("player_movement", "player".into()),
        SimEvent::PlatoonSpawned { unit_id, .. } => ("platoon_spawned", unit_id.to_string()),
        SimEvent::TaskAssigned { callsign, task, .. } => {
            ("task_assigned", format!("{callsign} {task}"))
        }
        SimEvent::TaskComplete { callsign, task, .. } => {
            ("task_complete", format!("{callsign} {task}"))
        }
        SimEvent::ObjectiveStarted {
            callsign,
            objective,
            ..
        } => ("objective_started", format!("{callsign} {objective}")),
        SimEvent::ObjectiveComplete {
            callsign,
            objective,
            ..
        } => ("objective_complete", format!("{callsign} {objective}")),
        SimEvent::MissionComplete { callsign, .. } => ("mission_complete", callsign.clone()),
        SimEvent::CommandHandedOver { unit_id, to_ai } => {
            ("command_handed_over", format!("{unit_id} {to_ai}"))
        }
        SimEvent::DevPlaced { unit_ids, target } => (
            "dev_placed",
            format!("units {unit_ids:?} at {:.0} {:.0}", target[0], target[2]),
        ),
        SimEvent::PlanMade {
            callsign, playbook, ..
        } => ("plan_made", format!("{callsign} {playbook}")),
        SimEvent::Reloaded { soldier_id, .. } => ("reloaded", format!("soldier {soldier_id}")),
        SimEvent::Resupplied { soldier_id, .. } => ("resupplied", format!("soldier {soldier_id}")),
        SimEvent::OrderAcknowledged {
            callsign, order, ..
        } => ("order_acknowledged", format!("{callsign} {order}")),
        SimEvent::OrderQueued {
            callsign, order, ..
        } => ("order_queued", format!("{callsign} {order}")),
        SimEvent::UnitInPosition { callsign, .. } => ("unit_in_position", callsign.clone()),
        SimEvent::FireMissionComplete { callsign, .. } => {
            ("fire_mission_complete", callsign.clone())
        }
        SimEvent::ShotFired { soldier_id, .. } => ("shot_fired", format!("soldier {soldier_id}")),
        SimEvent::SoldierKilled { soldier_id, .. } => {
            ("soldier_killed", format!("soldier {soldier_id}"))
        }
        SimEvent::OutOfAmmo { soldier_id } => ("out_of_ammo", format!("soldier {soldier_id}")),
        SimEvent::TakingCover { callsign, .. } => ("taking_cover", callsign.clone()),
        SimEvent::MovingOn { callsign, .. } => ("moving_on", callsign.clone()),
    }
}

/// Repeats of one key inside the current window.
#[derive(Debug, Clone, Copy)]
struct Recent {
    /// When the key was last written in full.
    written_tick: u64,
    /// Repeats since then, not yet summed up; first and last of them.
    extra: u32,
    first_extra: u64,
    last_extra: u64,
}

/// A buffered, repeat-collapsing log of sim events.
pub struct EventLog<W: Write> {
    out: W,
    tick_seconds: f64,
    window_ticks: u64,
    recent: HashMap<(&'static str, String), Recent>,
    last_tick: u64,
}

impl EventLog<BufWriter<File>> {
    /// Start a fresh log at `path` (replacing any log from last time, so there
    /// is always one current log), creating its folder if needed, with a
    /// header line.
    pub fn create(path: &Path, tick_seconds: f64, header: &str) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut log = Self::new(BufWriter::new(File::create(path)?), tick_seconds);
        writeln!(log.out, "{header}")?;
        log.out.flush()?;
        Ok(log)
    }
}

impl<W: Write> EventLog<W> {
    pub fn new(out: W, tick_seconds: f64) -> Self {
        let window_ticks = (tuning::REPEAT_WINDOW_S / tick_seconds.max(1e-6))
            .round()
            .max(1.0) as u64;
        Self {
            out,
            tick_seconds,
            window_ticks,
            recent: HashMap::new(),
            last_tick: 0,
        }
    }

    /// A free-text line (game started, map loaded...).
    pub fn note(&mut self, tick: u64, text: &str) {
        self.last_tick = self.last_tick.max(tick);
        let _ = writeln!(self.out, "{}  -- {text}", self.stamp(tick));
    }

    /// Log one event that happened on `tick`.
    pub fn record(&mut self, tick: u64, event: &SimEvent) {
        self.last_tick = self.last_tick.max(tick);
        let key = key(event);
        if let Some(r) = self.recent.get_mut(&key) {
            if tick.saturating_sub(r.written_tick) < self.window_ticks {
                if r.extra == 0 {
                    r.first_extra = tick;
                }
                r.extra += 1;
                r.last_extra = tick;
                return;
            }
            let r = *r;
            self.summarise(&key, r);
        }
        self.recent.insert(
            key,
            Recent {
                written_tick: tick,
                extra: 0,
                first_extra: tick,
                last_extra: tick,
            },
        );
        let _ = writeln!(self.out, "{}  {event:?}", self.stamp(tick));
    }

    /// Sum up repeats whose window has ended, forget quiet sources, and push
    /// everything buffered to the writer. Call about once a second.
    pub fn flush(&mut self, tick: u64) -> io::Result<()> {
        self.last_tick = self.last_tick.max(tick);
        let window = self.window_ticks;
        let mut ended: Vec<((&'static str, String), Recent)> = self
            .recent
            .iter()
            .filter(|(_, r)| tick.saturating_sub(r.written_tick) >= window)
            .map(|(k, r)| (k.clone(), *r))
            .collect();
        // In time order (then by name), so the file reads the same every run.
        ended.sort_by(|a, b| (a.1.last_extra, &a.0).cmp(&(b.1.last_extra, &b.0)));
        for (k, r) in ended {
            self.summarise(&k, r);
            self.recent.remove(&k);
        }
        self.out.flush()
    }

    /// The writer (tests read back what was logged).
    pub fn writer(&self) -> &W {
        &self.out
    }

    /// One line for the repeats of `key` counted in `r`, if there were any.
    fn summarise(&mut self, key: &(&'static str, String), r: Recent) {
        if r.extra == 0 {
            return;
        }
        let ticks = r.last_extra.saturating_sub(r.written_tick);
        let when = if ticks == 0 {
            "the same tick".to_string()
        } else {
            format!("{:.1} s", ticks as f64 * self.tick_seconds)
        };
        let _ = writeln!(
            self.out,
            "{}  ↳ {} {} ×{} more in {when}",
            self.stamp(r.last_extra),
            key.0,
            key.1,
            r.extra,
        );
    }

    /// "  312.40 s  t9372   "
    fn stamp(&self, tick: u64) -> String {
        format!("{:>9.2} s  t{tick:<7}", tick as f64 * self.tick_seconds)
    }
}

impl<W: Write> Drop for EventLog<W> {
    /// Closing: sum up every repeat still being counted, then write it all.
    fn drop(&mut self) {
        let mut pending: Vec<((&'static str, String), Recent)> =
            self.recent.drain().filter(|(_, r)| r.extra > 0).collect();
        pending.sort_by(|a, b| (a.1.last_extra, &a.0).cmp(&(b.1.last_extra, &b.0)));
        for (k, r) in pending {
            self.summarise(&k, r);
        }
        let _ = self.out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::EventLog;
    use crate::events::SimEvent;

    const DT: f64 = 1.0 / 30.0;

    fn ack(unit: &str) -> SimEvent {
        SimEvent::OrderAcknowledged {
            unit_id: 3,
            callsign: unit.into(),
            order: "fire",
        }
    }

    fn text(log: &EventLog<Vec<u8>>) -> String {
        String::from_utf8(log.writer().clone()).unwrap()
    }

    #[test]
    fn a_flood_of_the_same_event_becomes_one_line_and_a_count() {
        let mut log = EventLog::new(Vec::new(), DT);
        // 11A acknowledges a fire order every other tick for one second.
        for tick in (0..30).step_by(2) {
            log.record(tick, &ack("11A"));
        }
        log.flush(31).unwrap();
        let out = text(&log);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2, "{out}");
        assert!(lines[0].contains("OrderAcknowledged") && lines[0].contains("11A"));
        assert!(
            lines[1].contains("↳ order_acknowledged 11A fire ×14 more"),
            "{out}"
        );
    }

    #[test]
    fn different_sources_and_later_repeats_are_written_in_full() {
        let mut log = EventLog::new(Vec::new(), DT);
        log.record(0, &ack("11A"));
        log.record(0, &ack("11B")); // another unit: its own line
        log.record(45, &ack("11A")); // a window later: written again
        log.flush(100).unwrap();
        let out = text(&log);
        assert_eq!(out.matches("OrderAcknowledged").count(), 3, "{out}");
        assert!(!out.contains('↳'), "{out}");
    }

    #[test]
    fn nothing_reaches_the_writer_until_flushed_and_closing_sums_up() {
        let mut out = Vec::new();
        {
            let mut log = EventLog::new(std::io::BufWriter::new(&mut out), DT);
            log.note(0, "game started");
            log.record(1, &ack("11A"));
            log.record(2, &ack("11A"));
            log.record(3, &ack("11A"));
        } // dropped: like the game closing
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("-- game started"), "{out}");
        assert!(out.contains("×2 more"), "{out}");
    }

    #[test]
    fn a_new_log_replaces_the_old_one() {
        let path = std::env::temp_dir()
            .join(format!("ltw-log-test-{}", std::process::id()))
            .join("logs")
            .join("sim_events.log");
        {
            let mut log = EventLog::create(&path, DT, "first run").unwrap();
            log.record(0, &ack("11A"));
        }
        {
            let _log = EventLog::create(&path, DT, "second run").unwrap();
        }
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(
            out.starts_with("second run") && !out.contains("first run"),
            "{out}"
        );
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).ok();
    }
}
