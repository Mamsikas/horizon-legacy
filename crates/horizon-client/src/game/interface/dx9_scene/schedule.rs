//! Paired windows use elapsed time, never a fixed count of rendered frames.
//! Each comparison gets its own adjacent reference, equally often in each order.
pub const LEAD_MS: u64 = 8_000;
pub const SLOT_MS: u64 = 3_500;
pub const SETTLE_MS: u64 = 500;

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
    WrapRain,
    WrapSnow,
    FogRain,
    FogSnow,
    WrapFogRain,
    WrapFogSnow,
    ClearRain,
    ClearSnow,
    Lazy,
    LazyMenu,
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
            Self::WrapRain => "rain_b_vs_a",
            Self::WrapSnow => "snow_b_vs_a",
            Self::FogRain => "rain_c_vs_b",
            Self::FogSnow => "snow_c_vs_b",
            Self::WrapFogRain => "rain_c_vs_a",
            Self::WrapFogSnow => "snow_c_vs_a",
            Self::ClearRain => "clear_rain",
            Self::ClearSnow => "clear_snow",
            Self::Lazy => "lazy",
            Self::LazyMenu => "lazy_menu",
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
// Keep the selected upload path (C) throughout. Only the timing of the
// CPU pixel work changes. Repeat the pairs to resolve sub-millisecond costs.
const ATLAS_LOCAL: &[Arm] = &[Arm::Control, Arm::Lazy, Arm::LazyMenu];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    A,
    B,
    C,
}

// Weather A uses the existing atlas, B wraps a dedicated texture, C adds
// the weather fog path. The final pair compares atlas A/C with weather A.
const WEATHER_LOCAL: &[Arm] = &[
    Arm::Control,
    Arm::WrapRain,
    Arm::WrapSnow,
    Arm::FogRain,
    Arm::FogSnow,
    Arm::WrapFogRain,
    Arm::WrapFogSnow,
    Arm::ClearRain,
    Arm::ClearSnow,
    Arm::DemandRowsMenu,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Effects,
    Weather,
    Auto,
    Live,
    WeatherAuto,
    AtlasAuto,
}

impl Mode {
    pub const ALL: [Self; 6] = [
        Self::Effects,
        Self::Weather,
        Self::Auto,
        Self::Live,
        Self::WeatherAuto,
        Self::AtlasAuto,
    ];

    pub fn local(self) -> bool {
        self.dry() || self == Self::WeatherAuto
    }

    pub fn dry(self) -> bool {
        matches!(self, Self::Auto | Self::AtlasAuto)
    }

    pub fn initial_animation(self) -> Path {
        match self {
            Self::Auto | Self::Live => Path::A,
            _ => Path::C,
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Self::Effects => "effects",
            Self::Weather => "effects_weather",
            Self::Auto => "effects_auto",
            Self::Live => "effects_ab",
            Self::WeatherAuto => "weather_auto",
            Self::AtlasAuto => "atlas_auto",
        }
    }

    fn arms(self) -> &'static [Arm] {
        match self {
            Self::Effects => ARMS,
            Self::Weather => &ARMS[..4],
            Self::Auto => LOCAL,
            Self::Live => LIVE,
            Self::WeatherAuto => WEATHER_LOCAL,
            Self::AtlasAuto => ATLAS_LOCAL,
        }
    }

    pub fn slots(self) -> usize {
        let rounds = if self == Self::AtlasAuto { 8 } else { 4 };
        self.arms().len() * rounds * 2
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
            mode: self,
            slot,
            age_us: us % (SLOT_MS * 1000),
            arm,
            comparison: self.arms()[index],
        })
    }
}

#[derive(Clone, Copy)]
pub struct Window {
    mode: Mode,
    pub slot: usize,
    pub age_us: u64,
    pub arm: Arm,
    pub comparison: Arm,
}

impl Window {
    pub fn menu(self) -> bool {
        match self.comparison {
            Arm::Control => self.mode == Mode::Auto,
            Arm::DemandMenu
            | Arm::RowsMenu
            | Arm::DemandRowsMenu
            | Arm::NoHudAnimations
            | Arm::LazyMenu => true,
            _ => false,
        }
    }

    pub fn snow(self) -> bool {
        matches!(
            self.comparison,
            Arm::WrapSnow | Arm::FogSnow | Arm::WrapFogSnow | Arm::ClearSnow
        )
    }

    fn path(self, reference: Path, candidate: Path) -> Path {
        if self.arm == Arm::All {
            reference
        } else {
            candidate
        }
    }

    pub fn animation(self) -> Path {
        match self.comparison {
            Arm::Demand | Arm::DemandMenu => self.path(Path::A, Path::B),
            Arm::Rows | Arm::RowsMenu => self.path(Path::B, Path::C),
            Arm::DemandRows | Arm::DemandRowsMenu => self.path(Path::A, Path::C),
            Arm::NoHudAnimations => Path::C,
            _ => self.mode.initial_animation(),
        }
    }

    pub fn lazy(self) -> bool {
        matches!(self.arm, Arm::Lazy | Arm::LazyMenu)
    }

    pub fn weather(self) -> Path {
        match self.comparison {
            Arm::WrapRain | Arm::WrapSnow => self.path(Path::A, Path::B),
            Arm::FogRain | Arm::FogSnow => self.path(Path::B, Path::C),
            Arm::WrapFogRain | Arm::WrapFogSnow => self.path(Path::A, Path::C),
            Arm::ClearRain | Arm::ClearSnow => Path::C,
            _ if self.mode == Mode::WeatherAuto => Path::A,
            _ => Path::B,
        }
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
        for (mode, seconds) in Mode::ALL.into_iter().zip([400, 120, 232, 120, 288, 176]) {
            assert_eq!(mode.seconds(), seconds);
            assert_eq!(
                mode.local(),
                matches!(
                    mode.command(),
                    "effects_auto" | "weather_auto" | "atlas_auto"
                )
            );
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
                    let pair = [a.arm, b.arm];
                    assert_eq!(pair.iter().filter(|&&a| a == Arm::All).count(), 1);
                    if let Some(pos) = pair.iter().position(|&a| a == arm) {
                        order[pos] += 1;
                    }
                }
                let each = if mode == Mode::AtlasAuto { 4 } else { 2 };
                assert_eq!(order, [each, each], "{}", arm.name());
            }
        }
    }

    #[test]
    fn only_the_selected_effect_changes_in_each_pair() {
        use Path::*;
        let atlas_pairs = [
            (A, A, true),
            (A, B, true),
            (A, B, false),
            (B, C, true),
            (B, C, false),
            (A, C, true),
            (A, C, false),
            (C, C, true),
        ];
        let live_pairs = [(A, A, false), (A, B, false), (B, C, false), (A, C, false)];
        let weather_pairs = [
            (A, A, false),
            (A, B, false),
            (A, B, true),
            (B, C, false),
            (B, C, true),
            (A, C, false),
            (A, C, true),
            (C, C, false),
            (C, C, true),
            (A, A, false),
        ];
        for mode in Mode::ALL {
            for slot in (0..mode.slots()).step_by(2) {
                let at = |i: usize| mode.window((LEAD_MS + i as u64 * SLOT_MS) * 1000).unwrap();
                let (first, second) = (at(slot), at(slot + 1));
                let (base, test) = if first.arm == Arm::All {
                    (first, second)
                } else {
                    (second, first)
                };
                assert_eq!(base.comparison, test.arm);
                let i = mode.arms().iter().position(|&arm| arm == test.arm).unwrap();
                let atlas = match mode {
                    Mode::Auto => atlas_pairs[i],
                    Mode::Live => live_pairs[i],
                    Mode::WeatherAuto if test.arm == Arm::DemandRowsMenu => (A, C, true),
                    Mode::AtlasAuto => (C, C, i == 2),
                    _ => (C, C, false),
                };
                let weather = if mode == Mode::WeatherAuto {
                    weather_pairs[i]
                } else {
                    (B, B, false)
                };
                assert_eq!((base.animation(), test.animation(), test.menu()), atlas);
                assert_eq!((base.weather(), test.weather(), test.snow()), weather);
                assert!(!base.lazy());
                assert_eq!(test.lazy(), mode == Mode::AtlasAuto && i != 0);
                assert_eq!(
                    test.arm == Arm::NoHudAnimations,
                    mode == Mode::Auto && i == 7
                );
                assert_eq!(
                    matches!(test.arm, Arm::ClearRain | Arm::ClearSnow),
                    mode == Mode::WeatherAuto && matches!(i, 7 | 8)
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
