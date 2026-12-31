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
    GuiSkip,
    GuiBoth,
    GuiPage,
    GuiBothVsPage,
    GuiCreative,
    GuiF3,
    GuiHud,
    GlintFoil,
    GlintGroup,
    GlintBoth,
    GlintCreative,
    GlintHud,
    GlintFoilHud,
    GlintGroupHud,
    GuiTabs,
    PatchMain,
    PatchSmall,
    PatchWide,
    PatchSmallVsMain,
    PatchWideVsMain,
    CloudFastPlane,
    CloudFancyPlane,
    CloudFancyWalls,
    CloudFancyBoth,
    WallSplit,
    WallSplit2k,
    WallColor,
    WallColor2k,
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
            Self::GuiSkip => "gui_b_vs_a",
            Self::GuiBoth => "gui_c_vs_a",
            Self::GuiPage => "gui_d_vs_a",
            Self::GuiBothVsPage => "gui_c_vs_d",
            Self::GuiCreative => "gui_c_vs_a_creative",
            Self::GuiF3 => "gui_c_vs_a_f3",
            Self::GuiHud => "gui_c_vs_a_hud",
            Self::GlintFoil => "glint_b_vs_a",
            Self::GlintGroup => "glint_c_vs_b",
            Self::GlintBoth => "glint_c_vs_a",
            Self::GlintCreative => "glint_c_vs_a_creative",
            Self::GlintHud => "glint_c_vs_a_hud",
            Self::GlintFoilHud => "glint_b_vs_a_hud",
            Self::GlintGroupHud => "glint_c_vs_b_hud",
            Self::GuiTabs => "gui_tabs",
            Self::PatchMain => "patch_main",
            Self::PatchSmall => "patch_small",
            Self::PatchWide => "patch_wide",
            Self::PatchSmallVsMain => "patch_small_vs_main",
            Self::PatchWideVsMain => "patch_wide_vs_main",
            Self::CloudFastPlane => "cloud_fast_plane",
            Self::CloudFancyPlane => "cloud_fancy_plane",
            Self::CloudFancyWalls => "cloud_fancy_walls",
            Self::CloudFancyBoth => "cloud_fancy_both",
            Self::WallSplit => "wall_split",
            Self::WallSplit2k => "wall_split_2k",
            Self::WallColor => "wall_color",
            Self::WallColor2k => "wall_color_2k",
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

// A is the original GUI. B drops degenerate triangles, D uses a dedicated
// texture page and C combines both. Keep the HUD identical within a pair.
const GUI_LOCAL: &[Arm] = &[
    Arm::Control,
    Arm::GuiSkip,
    Arm::GuiBoth,
    Arm::GuiPage,
    Arm::GuiBothVsPage,
    Arm::GuiCreative,
    Arm::GuiF3,
    Arm::GuiHud,
];

// A keeps both GUI optimizations. B requests preprojected TEX2 on SWVP.
// C also groups compatible flat glint draws on either vertex path.
const GLINT_LOCAL: &[Arm] = &[
    Arm::Control,
    Arm::GlintFoil,
    Arm::GlintGroup,
    Arm::GlintBoth,
    Arm::GlintCreative,
    Arm::GlintHud,
    Arm::GlintFoilHud,
    Arm::GlintGroupHud,
    Arm::GuiTabs,
];
// Run the four tab pairs separately so their changing working set does
// not affect the preceding comparisons, including on a small atlas.
const GLINT_FIXED_SLOTS: usize = (GLINT_LOCAL.len() - 1) * 4 * 2;
const TAB_MS: u64 = 500;

// Isolate grouped texture updates on each layout, then compare the
// layouts with grouped updates throughout. Repeat in reverse block order.
const PATCH_PAIRS: &[Arm] = &[
    Arm::PatchMain,
    Arm::PatchSmall,
    Arm::PatchWide,
    Arm::PatchSmallVsMain,
    Arm::PatchWideVsMain,
];
const TAB_BLOCK_SLOTS: usize = 8;

const CLOUD_PAIRS: &[Arm] = &[
    Arm::Control,
    Arm::CloudFastPlane,
    Arm::CloudFancyPlane,
    Arm::CloudFancyWalls,
    Arm::CloudFancyBoth,
];

// Keep both visibility checks and the Fancy style throughout this comparison.
// Only the submission of the original ordered geometry changes.
const WALL_PAIRS: &[Arm] = &[
    Arm::Control,
    Arm::WallSplit,
    Arm::WallSplit2k,
    Arm::WallColor,
    Arm::WallColor2k,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Effects,
    Weather,
    Auto,
    Live,
    WeatherAuto,
    AtlasAuto,
    GuiAuto,
    GlintAuto,
    PatchAuto,
    CloudsAuto,
    CloudWalls,
}

impl Mode {
    pub const ALL: [Self; 11] = [
        Self::Effects,
        Self::Weather,
        Self::Auto,
        Self::Live,
        Self::WeatherAuto,
        Self::AtlasAuto,
        Self::GuiAuto,
        Self::GlintAuto,
        Self::PatchAuto,
        Self::CloudsAuto,
        Self::CloudWalls,
    ];

    pub fn local(self) -> bool {
        self.dry() || self == Self::WeatherAuto
    }

    pub fn dry(self) -> bool {
        matches!(
            self,
            Self::Auto
                | Self::AtlasAuto
                | Self::GuiAuto
                | Self::GlintAuto
                | Self::PatchAuto
                | Self::CloudsAuto
                | Self::CloudWalls
        )
    }

    // Keep the earlier experiments on their original texture paths.
    pub fn grouped_atlas(self) -> bool {
        matches!(
            self,
            Self::Effects | Self::Weather | Self::CloudsAuto | Self::CloudWalls
        )
    }

    pub fn initial_lazy(self) -> bool {
        self.initial_gui() || self == Self::GuiAuto
    }

    pub fn initial_gui(self) -> bool {
        self.initial_glint() == Path::C || self == Self::GlintAuto
    }

    pub fn initial_glint(self) -> Path {
        match self {
            Self::Effects
            | Self::Weather
            | Self::PatchAuto
            | Self::CloudsAuto
            | Self::CloudWalls => Path::C,
            _ => Path::A,
        }
    }

    // Warm the shared atlas once through both sequences, then settle on
    // the first tab for the last second. Each candidate still starts cold.
    pub fn tab_warmup(self, elapsed_us: u64) -> Option<usize> {
        if self != Self::PatchAuto || elapsed_us >= LEAD_MS * 1000 {
            return None;
        }
        if elapsed_us < 2 * SLOT_MS * 1000 {
            Some((elapsed_us / (TAB_MS * 1000)) as usize)
        } else {
            Some(0)
        }
    }

    pub fn cloud_style(self) -> Option<&'static str> {
        match self {
            Self::CloudsAuto => Some("fast"),
            Self::CloudWalls => Some("fancy"),
            _ => None,
        }
    }

    pub fn base_cloud_path(self) -> u8 {
        match self {
            Self::CloudsAuto => 0,
            Self::CloudWalls => 3,
            _ => u8::MAX, // Let the renderer choose from the actual cloud style.
        }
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
            Self::GuiAuto => "gui_auto",
            Self::GlintAuto => "glint_auto",
            Self::PatchAuto => "patch_auto",
            Self::CloudsAuto => "clouds_auto",
            Self::CloudWalls => "cloud_walls",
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
            Self::GuiAuto => GUI_LOCAL,
            Self::GlintAuto => GLINT_LOCAL,
            Self::PatchAuto => PATCH_PAIRS,
            Self::CloudsAuto => CLOUD_PAIRS,
            Self::CloudWalls => WALL_PAIRS,
        }
    }

    pub fn slots(self) -> usize {
        if self == Self::PatchAuto {
            return PATCH_PAIRS.len() * TAB_BLOCK_SLOTS * 2;
        }
        let rounds = if matches!(self, Self::AtlasAuto | Self::CloudsAuto | Self::CloudWalls) {
            8
        } else {
            4
        };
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
        let (comparison, order) = if self == Self::PatchAuto {
            let block = slot / TAB_BLOCK_SLOTS;
            let reverse = block >= PATCH_PAIRS.len();
            let index = if reverse {
                2 * PATCH_PAIRS.len() - 1 - block
            } else {
                block
            };
            // AB, BA, BA, AB on the outward pass, opposite on return.
            let pair = slot % TAB_BLOCK_SLOTS / 2;
            (
                PATCH_PAIRS[index],
                pair % 2 + pair / 2 + usize::from(reverse),
            )
        } else if self == Self::GlintAuto && slot >= GLINT_FIXED_SLOTS {
            // The two tab sequences each run once in either order.
            let pair = (slot - GLINT_FIXED_SLOTS) / 2;
            (Arm::GuiTabs, pair % 2 + pair / 2)
        } else {
            let n = self.arms().len() - usize::from(self == Self::GlintAuto);
            let pair = slot / 2;
            let round = pair / n;
            let pos = pair % n;
            let index = if round % 2 == 0 { pos } else { n - pos - 1 };
            let index = (index + (round / 2) * (n / 2)) % n;
            (self.arms()[index], round + index)
        };
        let arm = if (slot + order) % 2 == 0 {
            Arm::All
        } else {
            comparison
        };
        Some(Window {
            mode: self,
            slot,
            age_us: us % (SLOT_MS * 1000),
            arm,
            comparison,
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
        if self.mode == Mode::PatchAuto {
            return true;
        }
        if self.mode == Mode::GuiAuto {
            return !matches!(self.comparison, Arm::GuiF3 | Arm::GuiHud);
        }
        match self.comparison {
            Arm::Control => matches!(self.mode, Mode::Auto | Mode::GlintAuto),
            Arm::GlintFoil
            | Arm::GlintGroup
            | Arm::GlintBoth
            | Arm::GlintCreative
            | Arm::GuiTabs => true,
            Arm::DemandMenu
            | Arm::RowsMenu
            | Arm::DemandRowsMenu
            | Arm::NoHudAnimations
            | Arm::LazyMenu => true,
            _ => false,
        }
    }

    pub fn f3(self) -> bool {
        if self.mode == Mode::GuiAuto {
            return !matches!(self.comparison, Arm::GuiCreative | Arm::GuiHud);
        }
        self.mode != Mode::PatchAuto
            && self.menu()
            && !matches!(self.comparison, Arm::GlintCreative | Arm::GuiTabs)
    }

    pub fn tab_step(self) -> Option<usize> {
        (self.mode == Mode::PatchAuto || self.comparison == Arm::GuiTabs).then(|| {
            let sequence = (self.slot / 2) % 2;
            sequence * (SLOT_MS / TAB_MS) as usize + (self.age_us / (TAB_MS * 1000)) as usize
        })
    }

    // Both halves share a layout and its lifetime, even when one uses
    // the main atlas alone. Start each block with a fresh optional page.
    pub fn gui_layout(self) -> u8 {
        match self.comparison {
            Arm::PatchMain | Arm::PatchSmall | Arm::PatchSmallVsMain => 1,
            Arm::PatchWide | Arm::PatchWideVsMain => 2,
            _ if self.mode.grouped_atlas() => 2,
            _ => 0,
        }
    }

    pub fn gui_block(self) -> u8 {
        if self.mode == Mode::PatchAuto {
            (self.slot / TAB_BLOCK_SLOTS + 1) as u8
        } else {
            0
        }
    }

    fn gui_combined(self) -> bool {
        matches!(
            self.arm,
            Arm::GuiBoth | Arm::GuiBothVsPage | Arm::GuiCreative | Arm::GuiF3 | Arm::GuiHud
        )
    }

    pub fn gui_skip(self) -> bool {
        self.mode.initial_gui() || self.arm == Arm::GuiSkip || self.gui_combined()
    }

    pub fn gui_page(self) -> bool {
        match self.comparison {
            Arm::PatchMain => false,
            Arm::PatchSmall | Arm::PatchWide => true,
            Arm::PatchSmallVsMain | Arm::PatchWideVsMain | Arm::GuiTabs => self.arm != Arm::All,
            _ => {
                self.mode.initial_gui()
                    || self.comparison == Arm::GuiBothVsPage
                    || self.arm == Arm::GuiPage
                    || self.gui_combined()
            }
        }
    }

    pub fn group_patches(self) -> bool {
        match self.comparison {
            Arm::PatchMain | Arm::PatchSmall | Arm::PatchWide => self.arm != Arm::All,
            Arm::PatchSmallVsMain | Arm::PatchWideVsMain => true,
            _ => self.mode.grouped_atlas(),
        }
    }

    // Both halves use the same cloud style and travel through the same
    // interval. Advance the visual clock once per pair, even on frozen ticks.
    pub fn cloud_phase(self) -> (&'static str, u64) {
        let mode = match self.comparison {
            Arm::CloudFancyPlane | Arm::CloudFancyWalls | Arm::CloudFancyBoth => "fancy",
            _ => self.mode.cloud_style().unwrap_or("fast"),
        };
        let start_ms = LEAD_MS + self.slot as u64 / 2 * SLOT_MS;
        (mode, start_ms * 1000 + self.age_us)
    }

    pub fn cloud_path(self) -> u8 {
        match self.arm {
            Arm::CloudFastPlane | Arm::CloudFancyPlane => 1,
            Arm::CloudFancyWalls => 2,
            Arm::CloudFancyBoth => 3,
            // Add separate wall draws (4), 2048-vertex chunks (8), or
            // position + colour only (16) to the Fancy reference (3).
            Arm::WallSplit => 3 | 4,
            Arm::WallSplit2k => 3 | 4 | 8,
            Arm::WallColor => 3 | 4 | 16,
            Arm::WallColor2k => 3 | 4 | 8 | 16,
            _ => self.mode.base_cloud_path(),
        }
    }

    pub fn glint(self) -> Path {
        match self.comparison {
            Arm::GlintFoil | Arm::GlintFoilHud => self.path(Path::A, Path::B),
            Arm::GlintGroup | Arm::GlintGroupHud => self.path(Path::B, Path::C),
            Arm::GlintBoth | Arm::GlintCreative | Arm::GlintHud => self.path(Path::A, Path::C),
            _ => self.mode.initial_glint(),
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
        self.mode.initial_lazy() || matches!(self.arm, Arm::Lazy | Arm::LazyMenu)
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
        for (mode, seconds) in Mode::ALL
            .into_iter()
            .zip([400, 120, 232, 120, 288, 176, 232, 260, 288, 288, 288])
        {
            assert_eq!(mode.seconds(), seconds);
            assert_eq!(
                mode.local(),
                matches!(
                    mode.command(),
                    "effects_auto"
                        | "weather_auto"
                        | "atlas_auto"
                        | "gui_auto"
                        | "glint_auto"
                        | "patch_auto"
                        | "clouds_auto"
                        | "cloud_walls"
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
                        (a.comparison, a.menu(), a.f3(), a.snow()),
                        (b.comparison, b.menu(), b.f3(), b.snow())
                    );
                    let pair = [a.arm, b.arm];
                    assert_eq!(pair.iter().filter(|&&a| a == Arm::All).count(), 1);
                    if let Some(pos) = pair.iter().position(|&a| a == arm) {
                        order[pos] += 1;
                    }
                }
                let each = if matches!(
                    mode,
                    Mode::AtlasAuto | Mode::PatchAuto | Mode::CloudsAuto | Mode::CloudWalls
                ) {
                    4
                } else {
                    2
                };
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
                    Mode::GuiAuto => (C, C, i < 6),
                    Mode::GlintAuto => (C, C, i < 5 || i == 8),
                    Mode::PatchAuto => (C, C, true),
                    _ => (C, C, false),
                };
                let weather = if mode == Mode::WeatherAuto {
                    weather_pairs[i]
                } else {
                    (B, B, false)
                };
                assert_eq!((base.animation(), test.animation(), test.menu()), atlas);
                assert_eq!((base.weather(), test.weather(), test.snow()), weather);
                let optimized_gui = matches!(
                    mode,
                    Mode::Effects
                        | Mode::Weather
                        | Mode::GlintAuto
                        | Mode::PatchAuto
                        | Mode::CloudsAuto
                        | Mode::CloudWalls
                );
                assert_eq!(mode.initial_gui(), optimized_gui);
                let lazy = optimized_gui || mode == Mode::GuiAuto;
                assert_eq!(base.lazy(), lazy);
                assert_eq!(test.lazy(), lazy || (mode == Mode::AtlasAuto && i != 0));
                let gui = |w: Window| match (w.gui_skip(), w.gui_page()) {
                    (false, false) => 'A',
                    (true, false) => 'B',
                    (true, true) => 'C',
                    (false, true) => 'D',
                };
                if mode == Mode::GuiAuto {
                    assert_eq!(test.f3(), !matches!(i, 5 | 7));
                    assert_eq!(gui(base), if i == 4 { 'D' } else { 'A' });
                    assert_eq!(gui(test), ['A', 'B', 'C', 'D', 'C', 'C', 'C', 'C'][i]);
                } else if mode == Mode::PatchAuto {
                    let layouts = [('B', 'B'), ('C', 'C'), ('C', 'C'), ('B', 'C'), ('B', 'C')];
                    assert_eq!((gui(base), gui(test)), layouts[i]);
                    assert_eq!((base.group_patches(), test.group_patches()), (i >= 3, true));
                    assert!(!test.f3());
                } else if test.arm == Arm::GuiTabs {
                    assert_eq!((gui(base), gui(test)), ('B', 'C'));
                    assert!(!test.f3());
                } else {
                    let f3 = if mode == Mode::GlintAuto {
                        i < 4
                    } else {
                        test.menu()
                    };
                    assert_eq!(test.f3(), f3);
                    let expected = if optimized_gui { 'C' } else { 'A' };
                    assert_eq!((gui(base), gui(test)), (expected, expected));
                }
                let glint = if mode == Mode::GlintAuto {
                    [
                        (A, A),
                        (A, B),
                        (B, C),
                        (A, C),
                        (A, C),
                        (A, C),
                        (A, B),
                        (B, C),
                        (A, A),
                    ][i]
                } else if matches!(
                    mode,
                    Mode::Effects
                        | Mode::Weather
                        | Mode::PatchAuto
                        | Mode::CloudsAuto
                        | Mode::CloudWalls
                ) {
                    (C, C)
                } else {
                    (A, A)
                };
                assert_eq!((base.glint(), test.glint()), glint);
                if mode != Mode::PatchAuto {
                    for w in [base, test] {
                        let grouped = matches!(
                            mode,
                            Mode::Effects | Mode::Weather | Mode::CloudsAuto | Mode::CloudWalls
                        );
                        assert_eq!(
                            (w.gui_layout(), w.gui_block()),
                            (if grouped { 2 } else { 0 }, 0)
                        );
                        assert_eq!(w.group_patches(), grouped);
                    }
                }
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
    fn glint_trial_includes_the_last_frame_and_never_changes_scene_mid_pair() {
        let mode = Mode::GlintAuto;
        assert!(mode.dry());
        assert_eq!(mode.command(), "glint_auto");
        assert_eq!(mode.slots(), 72);
        assert_eq!(mode.seconds(), 260);
        let end = 260_000_000;
        let last = mode.window(end - 1).unwrap();
        assert_eq!(last.slot, 71);
        assert_eq!(last.age_us, SLOT_MS * 1000 - 1);
        assert!(last.steady(2));
        assert!(mode.window(end).is_none());
        for slot in (0..mode.slots()).step_by(2) {
            let start = (LEAD_MS + slot as u64 * SLOT_MS) * 1000;
            let a = mode.window(start).unwrap();
            let b = mode.window(start + 2 * SLOT_MS * 1000 - 1).unwrap();
            assert_eq!((a.menu(), a.f3()), (b.menu(), b.f3()));
            assert_eq!(b.slot, slot + 1);
        }
    }

    #[test]
    fn tab_sweep_repeats_both_sequences_in_both_orders_after_the_fixed_comparisons() {
        let at = |us| Mode::GlintAuto.window(us).unwrap();
        let start = 232_000_000;
        assert_eq!(at(start - 1).slot, 63);
        assert_eq!(at(start - 1).tab_step(), None);
        for pair in 0..4 {
            for half in 0..2 {
                let page_first = matches!(pair, 1 | 2);
                for step in 0..7 {
                    let t = start + (pair * 2 + half) * 3_500_000 + step * 500_000;
                    for w in [at(t), at(t + 499_999)] {
                        assert_eq!(w.tab_step(), Some((7 * (pair % 2) + step) as usize));
                        assert!(w.menu() && !w.f3() && w.gui_skip());
                        assert_eq!(w.gui_page(), page_first == (half == 0));
                        assert_eq!(w.glint(), Path::A);
                    }
                }
            }
        }
    }

    #[test]
    fn patch_pairs_keep_identical_content_and_reverse_the_second_pass() {
        let mode = Mode::PatchAuto;
        assert_eq!(mode.command(), "patch_auto");
        assert_eq!(mode.slots(), 80);
        assert_eq!(mode.seconds(), 288);
        for step in 0..14 {
            assert_eq!(mode.tab_warmup(step * 500_000), Some(step as usize));
        }
        assert_eq!(mode.tab_warmup(7_000_000), Some(0));
        assert_eq!(mode.tab_warmup(7_999_999), Some(0));
        assert_eq!(mode.tab_warmup(8_000_000), None);
        for other in Mode::ALL {
            if other != mode {
                assert_eq!(other.tab_warmup(0), None);
            }
        }
        for (block, layout) in [1, 1, 2, 1, 2, 2, 1, 2, 1, 1].into_iter().enumerate() {
            for local in 0..8 {
                let slot = block * 8 + local;
                let alternate = matches!(local, 1 | 2 | 4 | 7) != (block >= 5);
                let start = (LEAD_MS + slot as u64 * SLOT_MS) * 1000;
                for step in 0..7 {
                    let t = start + step as u64 * 500_000;
                    for w in [mode.window(t).unwrap(), mode.window(t + 499_999).unwrap()] {
                        assert_eq!(w.slot, slot);
                        assert_eq!((w.gui_layout(), w.gui_block()), (layout, block as u8 + 1));
                        assert_eq!(w.tab_step(), Some((local / 2 % 2) * 7 + step));
                        assert_eq!(w.arm != Arm::All, alternate);
                        assert!(w.menu() && !w.f3() && w.gui_skip() && w.glint() == Path::C);
                    }
                }
            }
        }
    }

    #[test]
    fn cloud_pairs_hold_style_and_drift_constant_while_testing_one_path() {
        for (mode, reference, initial) in [
            (Mode::CloudsAuto, 0, "fast"),
            (Mode::CloudWalls, 3, "fancy"),
        ] {
            assert_eq!(mode.base_cloud_path(), reference);
            assert_eq!(mode.cloud_style(), Some(initial));
            assert_eq!(mode.slots(), 80);
            let mut phase = LEAD_MS * 1000;
            for pair in 0..40 {
                let t = (LEAD_MS + pair * 2 * SLOT_MS) * 1000;
                let first = mode.window(t).unwrap();
                let (style, path) = match first.comparison {
                    Arm::Control => (initial, reference),
                    Arm::WallSplit => ("fancy", 7),
                    Arm::WallSplit2k => ("fancy", 15),
                    Arm::WallColor => ("fancy", 23),
                    Arm::WallColor2k => ("fancy", 31),
                    Arm::CloudFastPlane => ("fast", 1),
                    Arm::CloudFancyPlane => ("fancy", 1),
                    Arm::CloudFancyWalls => ("fancy", 2),
                    Arm::CloudFancyBoth => ("fancy", 3),
                    _ => unreachable!(),
                };
                for offset in [0, 499_999, 1_165_412, SLOT_MS * 1000 - 1] {
                    for half in [0, SLOT_MS * 1000] {
                        let w = mode.window(t + offset + half).unwrap();
                        assert_eq!(w.cloud_phase(), (style, phase + offset));
                        assert_eq!(
                            w.cloud_path(),
                            if w.arm == Arm::All { reference } else { path }
                        );
                        assert!(!w.menu() && !w.f3() && !w.snow());
                        assert_eq!(w.tab_step(), None);
                    }
                }
                phase += SLOT_MS * 1000;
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
