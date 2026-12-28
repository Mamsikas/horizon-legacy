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
    NoTerrainAnimations,
    PatchRain,
    PatchSnow,
    PatchMenu,
    PatchLive,
    ClearRain,
    ClearSnow,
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
            Self::NoTerrainAnimations => "no_terrain_animations",
            Self::PatchRain => "patch_rain",
            Self::PatchSnow => "patch_snow",
            Self::PatchMenu => "patch_menu",
            Self::PatchLive => "patch_live",
            Self::ClearRain => "clear_rain",
            Self::ClearSnow => "clear_snow",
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

// Both halves of a pair use the same scene. The clear controls use the
// candidate upload path throughout, so they isolate precipitation alone.
const LOCAL: &[Arm] = &[
    Arm::Control,
    Arm::PatchMenu,
    Arm::PatchRain,
    Arm::PatchSnow,
    Arm::ClearRain,
    Arm::ClearSnow,
    Arm::NoHudAnimations,
    Arm::NoTerrainAnimations,
];
const LIVE: &[Arm] = &[
    Arm::Control,
    Arm::PatchLive,
    Arm::NoHudAnimations,
    Arm::NoTerrainAnimations,
];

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
        !matches!(
            self.comparison,
            Arm::PatchRain | Arm::PatchSnow | Arm::ClearRain | Arm::ClearSnow
        )
    }
    pub fn snow(self) -> bool {
        matches!(self.comparison, Arm::PatchSnow | Arm::ClearSnow)
    }
    pub fn optimized(self) -> bool {
        matches!(
            self.arm,
            Arm::PatchMenu | Arm::PatchRain | Arm::PatchSnow | Arm::PatchLive
        ) || matches!(self.comparison, Arm::ClearRain | Arm::ClearSnow)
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
                    assert_eq!(
                        (a.comparison, a.menu(), a.snow()),
                        (b.comparison, b.menu(), b.snow())
                    );
                    assert_eq!(
                        a.optimized() != b.optimized(),
                        matches!(
                            a.comparison,
                            Arm::PatchMenu | Arm::PatchRain | Arm::PatchSnow | Arm::PatchLive
                        )
                    );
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
