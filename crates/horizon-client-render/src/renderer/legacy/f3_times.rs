//! Smooth the displayed CPU breakdown over rendered frames. F3 repaints its
//! text at 20 Hz, so averaging there would miss frames between repaints.
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct PassTimes {
    last: Option<Instant>,
    pub(super) rows: Vec<(&'static str, f32)>,
}

impl PassTimes {
    pub(super) fn record(&mut self, now: Instant, sample: &[(&'static str, f32)]) {
        const TAU: Duration = Duration::from_millis(120);
        let elapsed = self.last.replace(now).map(|t| now.duration_since(t));
        let keep = match elapsed {
            Some(dt) if dt < 5 * TAU => (-dt.div_duration_f32(TAU)).exp(),
            _ => 0.0, // First frame or a pause.
        };
        // Every pass has the same weight, including a zero sample for a
        // missing pass. The sum is therefore the smoothed CPU total.
        self.rows.retain_mut(|(_, ms)| {
            *ms *= keep;
            *ms >= 0.000_001 // discard residuals below a nanosecond
        });
        for (index, &(name, ms)) in sample.iter().enumerate() {
            let contribution = ms * (1.0 - keep);
            if let Some(row) = self.rows.get_mut(index)
                && row.0 == name
            {
                row.1 += contribution;
            } else if let Some(row) = self.rows.iter_mut().find(|row| row.0 == name) {
                row.1 += contribution;
            } else {
                self.rows.push((name, contribution));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_response_depends_on_time_instead_of_frame_rate() {
        let start = Instant::now();
        for step in [10, 40, 120] {
            let mut times = PassTimes::default();
            times.record(start, &[("Present", 1.)]);
            for i in 1..=120 / step {
                times.record(start + Duration::from_millis(step * i), &[("Present", 11.)]);
            }
            // After one time constant about 63.2% of the step has appeared.
            assert!((times.rows[0].1 - 7.321_206).abs() < 0.000_01);
        }
    }

    #[test]
    fn changing_passes_share_one_average_and_count_once() {
        let mut times = PassTimes::default();
        let start = Instant::now();
        times.record(start, &[("entities", 4.), ("shared entity submit", 6.)]);
        times.record(
            start + Duration::from_millis(120),
            &[("Present", 8.), ("entities", 2.)],
        );
        let value = |name| times.rows.iter().find(|row| row.0 == name).unwrap().1;
        assert!((value("shared entity submit") - 2.207_277).abs() < 0.000_01);
        assert!(value("Present") > value("entities"));
        assert!((times.rows.iter().map(|row| row.1).sum::<f32>() - 10.).abs() < 0.000_01);
    }

    #[test]
    fn a_pause_discards_the_previous_scene() {
        let mut times = PassTimes::default();
        let start = Instant::now();
        times.record(start, &[("entities", 8.)]);
        assert_eq!(times.rows, [("entities", 8.)]);
        times.record(start + Duration::from_secs(1), &[("GUI draw", 2.)]);
        assert_eq!(times.rows, [("GUI draw", 2.)]);
    }
}
