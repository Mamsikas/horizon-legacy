//! Paired windows use elapsed time, never a fixed count of rendered frames.
//! Each comparison gets its own adjacent reference, twice in each order.
pub const LEAD_MS: u64 = 8_000;
pub const SLOT_MS: u64 = 3_500;
pub const SETTLE_MS: u64 = 500;
const ROUNDS: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arm {
    #[default]
    All,
    Control,
    NoWeather,
    NoWeatherDx9,
    NoWeatherSubmit,
    NoParticles,
    NoF3,
    NoInventory,
    NoGui,
    NoSky,
    NoClouds,
    Fancy,
    NoShadows,
    NoFog,
    NoAnimations,
    NoHudAnimations,
    DemandMenu,
    Demand,
    RowsMenu,
    Rows,
    DemandRowsMenu,
    DemandRows,
}

impl Arm {
    fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Control => "control",
            Self::NoWeather => "no_weather",
            Self::NoWeatherDx9 => "no_weather_dx9",
            Self::NoWeatherSubmit => "no_weather_submit",
            Self::NoParticles => "no_particles",
            Self::NoF3 => "no_f3",
            Self::NoInventory => "no_inventory",
            Self::NoGui => "no_gui",
            Self::NoSky => "no_sky",
            Self::NoClouds => "no_clouds",
            Self::Fancy => "fancy",
            Self::NoShadows => "no_shadows",
            Self::NoFog => "no_fog",
            Self::NoAnimations => "no_animations",
            Self::NoHudAnimations => "no_hud_animations",
            Self::DemandMenu => "b_vs_a_menu",
            Self::Demand => "b_vs_a",
            Self::RowsMenu => "c_vs_b_menu",
            Self::Rows => "c_vs_b",
            Self::DemandRowsMenu => "c_vs_a_menu",
            Self::DemandRows => "c_vs_a",
        }
    }
}

const ARMS: &[Arm] = &[
    Arm::Control,
    Arm::NoWeather,
    Arm::NoWeatherDx9,
    Arm::NoWeatherSubmit,
    Arm::NoParticles,
    Arm::NoF3,
    Arm::NoInventory,
    Arm::NoGui,
    Arm::NoSky,
    Arm::NoClouds,
    Arm::Fancy,
    Arm::NoShadows,
    Arm::NoFog,
    Arm::NoAnimations,
];

// A always uploads narrow patches. B adds demand tracking. C also
// updates CPU rows directly. "all" names the reference half of a pair,
// which can be any of A, B, or C depending on the comparison.
const LOCAL: &[Arm] = &[
    Arm::Control,
    Arm::DemandMenu,
    Arm::Demand,
    Arm::RowsMenu,
    Arm::Rows,
    Arm::DemandRowsMenu,
    Arm::DemandRows,
    Arm::NoHudAnimations,
];
const LIVE: &[Arm] = &[Arm::Control, Arm::Demand, Arm::Rows, Arm::DemandRows];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Effects,
    Weather,
    Auto,
    Live,
}

impl Mode {
    pub const ALL: [Self; 4] = [Self::Effects, Self::Weather, Self::Auto, Self::Live];

    pub fn command(self) -> &'static str {
        match self {
            Self::Effects => "effects",
            Self::Weather => "effects_weather",
            Self::Auto => "effects_auto",
            Self::Live => "effects_ab",
        }
    }

    fn arms(self) -> &'static [Arm] {
        match self {
            Self::Effects => ARMS,
            Self::Weather => &ARMS[..4],
            Self::Auto => LOCAL,
            Self::Live => LIVE,
        }
    }

    pub fn slots(self) -> usize {
        self.arms().len() * ROUNDS * 2
    }

    pub fn seconds(self) -> u32 {
        ((LEAD_MS + self.slots() as u64 * SLOT_MS) / 1000) as u32
    }

    // Use the interval start to assign long frames to the arm that actually
    // produced them, even if they finish after a boundary.
    pub fn window(self, elapsed_us: u64) -> Option<Window> {
        let us = elapsed_us.checked_sub(LEAD_MS * 1000)?;
        let slot = (us / (SLOT_MS * 1000)) as usize;
        if slot >= self.slots() {
            return None;
        }
        let n = self.arms().len();
        let pair = slot / 2;
        let round = pair / n;
        let pos = pair % n;
        let index = if round % 2 == 0 { pos } else { n - pos - 1 };
        let index = (index + (round / 2) * (n / 2)) % n;
        let arm = if (slot + round + index) % 2 == 0 {
            Arm::All
        } else {
            self.arms()[index]
        };
        Some(Window {
            slot,
            age_us: us % (SLOT_MS * 1000),
            arm,
            comparison: self.arms()[index],
        })
    }
}

#[derive(Clone, Copy)]
pub struct Window {
    pub slot: usize,
    pub age_us: u64,
    pub arm: Arm,
    pub comparison: Arm,
}

impl Window {
    pub fn menu(self) -> bool {
        matches!(
            self.comparison,
            Arm::Control
                | Arm::DemandMenu
                | Arm::RowsMenu
                | Arm::DemandRowsMenu
                | Arm::NoHudAnimations
        )
    }

    pub fn optimized(self) -> bool {
        matches!(
            self.comparison,
            Arm::Rows | Arm::RowsMenu | Arm::NoHudAnimations
        ) || matches!(
            self.arm,
            Arm::Demand | Arm::DemandMenu | Arm::DemandRows | Arm::DemandRowsMenu
        )
    }

    pub fn rows(self) -> bool {
        self.comparison == Arm::NoHudAnimations
            || matches!(
                self.arm,
                Arm::Rows | Arm::RowsMenu | Arm::DemandRows | Arm::DemandRowsMenu
            )
    }

    pub fn name(self) -> &'static str {
        self.arm.name()
    }

    pub fn steady(self, previous_frames: u32) -> bool {
        self.age_us >= SETTLE_MS * 1000 && previous_frames >= 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_adjacent_pairs_and_exact_duration() {
        for (mode, seconds) in Mode::ALL.into_iter().zip([400, 120, 232, 120]) {
            assert_eq!(mode.seconds(), seconds);
            let at = |slot| mode.window((LEAD_MS + slot as u64 * SLOT_MS) * 1000);
            assert!(mode.window(LEAD_MS * 1000 - 1).is_none());
            assert!(at(mode.slots()).is_none());
            for &arm in mode.arms() {
                let mut order = [0, 0];
                for slot in (0..mode.slots()).step_by(2) {
                    let (a, b) = (at(slot).unwrap(), at(slot + 1).unwrap());
                    assert_eq!((a.comparison, a.menu()), (b.comparison, b.menu()));
                    let pair = [a.arm, b.arm];
                    assert_eq!(pair.iter().filter(|&&a| a == Arm::All).count(), 1);
                    if let Some(pos) = pair.iter().position(|&a| a == arm) {
                        order[pos] += 1;
                    }
                }
                assert_eq!(order, [2, 2], "{}", arm.name());
            }
        }
    }

    #[test]
    fn animated_atlas_paths_are_paired_in_the_same_scene() {
        for mode in Mode::ALL {
            let path = |w: Window| match (w.optimized(), w.rows()) {
                (false, false) => 'A',
                (true, false) => 'B',
                (true, true) => 'C',
                _ => panic!("rows without demand tracking"),
            };
            let mut pairs = Vec::new();
            for slot in (0..mode.slots()).step_by(2) {
                let at = |i: usize| mode.window((LEAD_MS + i as u64 * SLOT_MS) * 1000).unwrap();
                let (first, second) = (at(slot), at(slot + 1));
                let (base, test) = if first.arm == Arm::All {
                    (first, second)
                } else {
                    (second, first)
                };
                assert_eq!(base.comparison, test.arm);
                if matches!(mode, Mode::Effects | Mode::Weather) {
                    assert_eq!((path(base), path(test)), ('A', 'A'));
                } else if slot < mode.arms().len() * 2 {
                    pairs.push((
                        path(base),
                        path(test),
                        mode == Mode::Auto && test.menu(),
                        test.arm == Arm::NoHudAnimations,
                    ));
                }
            }
            if mode == Mode::Auto {
                assert_eq!(
                    pairs,
                    [
                        ('A', 'A', true, false),
                        ('A', 'B', true, false),
                        ('A', 'B', false, false),
                        ('B', 'C', true, false),
                        ('B', 'C', false, false),
                        ('A', 'C', true, false),
                        ('A', 'C', false, false),
                        ('C', 'C', true, true),
                    ]
                );
            } else if mode == Mode::Live {
                assert_eq!(
                    pairs,
                    [
                        ('A', 'A', false, false),
                        ('A', 'B', false, false),
                        ('B', 'C', false, false),
                        ('A', 'C', false, false),
                    ]
                );
            }
        }
    }

    #[test]
    fn both_time_and_pipeline_must_settle() {
        let begin = (LEAD_MS + SLOT_MS + SETTLE_MS) * 1000;
        let w = Mode::Weather.window(begin).unwrap();
        assert_eq!(w.slot, 1);
        assert_eq!(w.name(), "control");
        assert!(!Mode::Weather.window(begin - 1).unwrap().steady(10));
        assert!(!w.steady(1));
        assert!(w.steady(2));
    }
}
