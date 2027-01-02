//! The gameplay-facing renderer. The Win7 distribution can choose its backend
//! when opening a window. Single-renderer builds keep their concrete renderer.
pub use crate::gfx::Frame;
#[cfg(all(windows, feature = "legacy-d3d9"))]
mod legacy;

#[cfg(all(windows, feature = "legacy-d3d9"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkArm {
    Walk,
    Scene,
}

// Walk 27 fixes the policy before the menu and the first worker job. Changing
// it in a live world would measure a mixture of resources from both policies.
#[cfg(all(windows, feature = "legacy-d3d9"))]
pub const CHUNK_OPTIMIZED: bool = option_env!("HORIZON_DX9_CHUNKS_B").is_some();

#[cfg(all(windows, feature = "legacy-d3d9"))]
pub const EDIT_VB: bool = CHUNK_OPTIMIZED && option_env!("HORIZON_DX9_EDIT_VB").is_some();

#[cfg(all(windows, feature = "legacy-d3d9"))]
pub const DX9_CHUNK_FIELDS: usize = 320;

#[cfg(all(windows, feature = "legacy-d3d9"))]
std::thread_local! {
    // Only the DX9 walk's frame thread should trace cold font loads.
    pub(crate) static DX9_WALK_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(not(all(windows, feature = "legacy-d3d9")))]
pub use crate::gfx::Renderer;
#[cfg(all(windows, feature = "legacy-d3d9-dev"))]
pub use horizon_client_d3d9::benchmark as dx9_benchmark;
#[cfg(all(windows, feature = "legacy-d3d9"))]
pub use horizon_client_d3d9::{FrameTimer, memory_headroom, system_cpu_ticks, thread_cycles};
#[cfg(all(
    windows,
    feature = "legacy-d3d9",
    not(all(target_vendor = "win7", feature = "win7-wgpu"))
))]
pub use legacy::Renderer;
#[cfg(all(windows, feature = "legacy-d3d9"))]
pub use legacy::{ItemBufferStats, ShelfDraw, ShelfTemplate};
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
