//! The gameplay-facing renderer. The Win7 distribution can choose its backend
//! when opening a window. Single-renderer builds keep their concrete renderer.
pub use crate::gfx::Frame;
#[cfg(all(windows, feature = "legacy-d3d9"))]
mod legacy;
#[cfg(not(all(windows, feature = "legacy-d3d9")))]
pub use crate::gfx::Renderer;
#[cfg(all(windows, feature = "legacy-d3d9-dev"))]
pub use horizon_client_d3d9::benchmark as dx9_benchmark;
#[cfg(all(windows, feature = "legacy-d3d9"))]
pub use horizon_client_d3d9::{FrameTimer, system_cpu_ticks, thread_cpu_time};
#[cfg(all(
    windows,
    feature = "legacy-d3d9",
    not(all(target_vendor = "win7", feature = "win7-wgpu"))
))]
pub use legacy::Renderer;
#[cfg(all(windows, feature = "legacy-d3d9"))]
pub use legacy::{EffectStats, ItemBufferStats, ShelfDraw, ShelfTemplate};

#[cfg(all(windows, feature = "legacy-d3d9"))]
impl legacy::Renderer {
    pub fn stage_effects(
        &mut self,
        skip_gui: bool,
        skip_animations: bool,
        skip_weather_submit: bool,
        wrap_weather: bool,
        weather_fog: bool,
    ) {
        self.effect_stats = Some(EffectStats::default());
        self.skip_gui = skip_gui;
        self.skip_animations = skip_animations;
        self.skip_weather_submit = skip_weather_submit;
        self.wrap_weather = wrap_weather;
        self.weather_fog = weather_fog;
    }

    pub fn stage_animation_trial(&mut self, demand: bool, rows: bool, skip_hud: bool, lazy: bool) {
        self.demand_uploads = demand;
        self.row_copies = rows;
        self.skip_hud_sprites = skip_hud;
        self.lazy_hud = lazy;
    }

    pub fn stage_gui_trial(
        &mut self,
        skip: bool,
        page: bool,
        foil: bool,
        group: bool,
        layout: u8,
        block: u8,
        group_patches: bool,
    ) {
        self.gui_skip = skip;
        self.gui_page = page;
        self.gui_foil = foil;
        self.gui_group = group;
        self.gui_layout = layout;
        self.gui_block = block;
        self.group_patches = group_patches;
    }

    pub fn stage_cloud_trial(&mut self, path: u8) {
        self.cloud_path = path;
    }

    pub fn finish_effects(&mut self) -> EffectStats {
        self.stage_animation_trial(true, true, false, true);
        self.stage_gui_trial(true, true, true, true, 2, 0, true);
        self.stage_cloud_trial(u8::MAX);
        self.stage_fog_trial(u8::MAX);
        self.wrap_weather = true;
        self.weather_fog = false;
        self.skip_gui = false;
        self.skip_animations = false;
        self.skip_weather_submit = false;
        self.effect_stats.take().unwrap_or_default()
    }
}
#[cfg(all(windows, target_vendor = "win7", feature = "win7-wgpu"))]
mod unified;
#[cfg(all(windows, target_vendor = "win7", feature = "win7-wgpu"))]
pub use unified::Renderer;

// The game reads the same presentation state and accepts the same requests
// from either backend. Keep those fields owned by their renderer.
macro_rules! renderer_state {
    ($renderer:ty) => {
        impl $renderer {
            pub fn config(&self) -> &wgpu::SurfaceConfiguration {
                &self.config
            }
            pub fn info(&self) -> &wgpu::AdapterInfo {
                &self.info
            }
            pub fn last_wait(&self) -> std::time::Duration {
                self.last_wait
            }
            pub fn last_encode(&self) -> std::time::Duration {
                self.last_encode
            }
            pub fn gpu_times(&self) -> &[f32] {
                &self.gpu_times
            }
            pub fn clear_gpu_times(&mut self) {
                self.gpu_times.clear();
            }
            pub fn lightmap_pixels(&self) -> &[u8; 1024] {
                &self.lightmap_pixels
            }
            pub fn multi_draw(&self) -> bool {
                self.multi_draw
            }
            pub fn drawn_sections(&self) -> usize {
                self.drawn_sections
            }
            pub fn section_draws(&self) -> usize {
                self.section_draws
            }
            pub fn section_draw_calls(&self) -> usize {
                self.section_draw_calls
            }
            pub fn uploaded_bytes(&self) -> u64 {
                self.uploaded_bytes
            }
            pub fn set_paced_elsewhere(&mut self, paced: bool) {
                self.paced_elsewhere = paced;
            }
            pub fn set_gamma(&mut self, gamma: f32) {
                self.gamma = gamma;
            }
            pub fn set_fullbright(&mut self, fullbright: bool) {
                self.fullbright = fullbright;
            }
            pub fn set_improved_transparency(&mut self, on: bool) {
                self.improved_transparency = on;
            }
            pub fn set_animated_textures(&mut self, on: bool) {
                self.animated_textures = on;
            }
            pub fn set_screenshot_quality(&mut self, quality: u32) {
                self.screenshot_quality = quality;
            }
            pub fn set_suspended(&mut self, suspended: bool) {
                self.suspended = suspended;
            }
            pub fn screenshot(&self) -> &Option<crate::gfx::ScreenshotRequest> {
                &self.screenshot
            }
            pub fn screenshot_mut(&mut self) -> &mut Option<crate::gfx::ScreenshotRequest> {
                &mut self.screenshot
            }
            pub fn screenshot_result(
                &self,
            ) -> &Option<std::result::Result<crate::gfx::PendingScreenshot, String>> {
                &self.screenshot_result
            }
            pub fn screenshot_result_mut(
                &mut self,
            ) -> &mut Option<std::result::Result<crate::gfx::PendingScreenshot, String>> {
                &mut self.screenshot_result
            }
            pub fn set_capture(&mut self, capture: crate::gfx::capture::Request) {
                self.capture = Some(capture);
            }
            pub fn take_capture_result(
                &mut self,
            ) -> Option<std::result::Result<serde_json::Value, String>> {
                self.capture_result.take()
            }
            pub fn set_hud_animations(
                &mut self,
                animations: Vec<(
                    crate::hud::Rect,
                    crate::sprites::SpriteAnimation,
                    (usize, usize, u32),
                )>,
            ) {
                self.hud.sprite_animations = animations;
            }
        }
    };
}
renderer_state!(crate::gfx::Renderer);
#[cfg(all(windows, feature = "legacy-d3d9"))]
renderer_state!(legacy::Renderer);

impl crate::gfx::Renderer {
    pub const fn is_d3d9(&self) -> bool {
        false
    }
    pub fn as_wgpu(&self) -> Option<&Self> {
        Some(self)
    }
    pub fn as_wgpu_mut(&mut self) -> Option<&mut Self> {
        Some(self)
    }
}
#[cfg(all(windows, feature = "legacy-d3d9"))]
impl legacy::Renderer {
    pub const fn is_d3d9(&self) -> bool {
        true
    }
    pub fn as_wgpu(&self) -> Option<&crate::gfx::Renderer> {
        None
    }
    pub fn as_wgpu_mut(&mut self) -> Option<&mut crate::gfx::Renderer> {
        None
    }
}
