//! A short fading trail behind the cursor when it jumps.

use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Trail {
    pub start: (u16, u16),
    pub end: (u16, u16),
    pub started: Option<Instant>,
    pub duration: Duration,
    pub len: u8,
}

impl Trail {
    pub fn new(len: u8, duration: Duration) -> Self {
        Trail {
            start: (0, 0),
            end: (0, 0),
            started: None,
            duration,
            len,
        }
    }

    /// Starts a trail for jumps longer than one cell.
    pub fn on_cursor_move(&mut self, from: (u16, u16), to: (u16, u16), now: Instant) {
        let dist = from.0.abs_diff(to.0).max(from.1.abs_diff(to.1));
        if dist > 1 {
            self.start = from;
            self.end = to;
            self.started = Some(now);
        }
    }

    pub fn active(&self, now: Instant) -> bool {
        self.started
            .is_some_and(|s| now.duration_since(s) < self.duration)
    }

    /// Trail cells with intensity 0..=3 (3 = brightest), nearest the cursor
    /// brightest, all fading with age.
    pub fn cells(&self, now: Instant) -> Vec<((u16, u16), u8)> {
        let Some(s) = self.started else {
            return Vec::new();
        };
        let age = now.duration_since(s);
        if age >= self.duration || self.len == 0 {
            return Vec::new();
        }
        let life = 1.0 - age.as_secs_f32() / self.duration.as_secs_f32();
        let n = self.len as usize;
        let (x0, y0) = (self.start.0 as f32, self.start.1 as f32);
        let (x1, y1) = (self.end.0 as f32, self.end.1 as f32);
        let mut out: Vec<((u16, u16), u8)> = Vec::new();
        for i in 0..n {
            // i = 0 sits next to the cursor; points spread back toward the start
            let t = 1.0 - (i as f32 + 1.0) / (n as f32 + 1.0);
            let p = (
                (x0 + (x1 - x0) * t).round() as u16,
                (y0 + (y1 - y0) * t).round() as u16,
            );
            if p == self.end || out.iter().any(|(q, _)| *q == p) {
                continue;
            }
            let level = (life * 4.0 * (1.0 - i as f32 / n as f32))
                .floor()
                .clamp(0.0, 3.0) as u8;
            out.push((p, level));
        }
        out
    }
}

pub const GLYPHS: [&str; 4] = ["░", "▒", "▓", "█"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trail_fades_and_ends() {
        let t0 = Instant::now();
        let mut t = Trail::new(8, Duration::from_millis(150));
        t.on_cursor_move((0, 0), (1, 0), t0);
        assert!(!t.active(t0), "one-cell moves start nothing");
        t.on_cursor_move((0, 0), (20, 5), t0);
        assert!(t.active(t0));
        let early = t.cells(t0);
        assert!(!early.is_empty());
        assert!(early.iter().all(|(p, _)| *p != (20, 5)));
        let late = t.cells(t0 + Duration::from_millis(140));
        let sum = |c: &[((u16, u16), u8)]| c.iter().map(|(_, l)| *l as u32).sum::<u32>();
        assert!(sum(&late) < sum(&early));
        assert!(t.cells(t0 + Duration::from_millis(150)).is_empty());
        assert!(!t.active(t0 + Duration::from_millis(150)));
    }
}
