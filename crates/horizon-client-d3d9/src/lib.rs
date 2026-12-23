//! Safe, render-thread-only Direct3D 9 HAL ownership.
#![deny(unsafe_op_in_unsafe_fn)]
pub const fn development_build() -> bool {
    cfg!(feature = "dev-diagnostics")
}
#[cfg(any(windows, test, feature = "dev-diagnostics"))]
const SOLID_GAP_VERTICES: u32 = 512;
#[cfg(feature = "dev-diagnostics")]
pub mod benchmark;
#[cfg(any(windows, test))]
mod menu_blur_program;
#[cfg(any(windows, test))]
mod stream_cache;
// Pass markers compile to empty inline methods in ordinary Windows builds.
#[cfg(any(windows, all(test, feature = "submit-profile")))]
mod submit_profile;
#[cfg(windows)]
pub use submit_profile::SubmitPass;
#[cfg(windows)]
mod device;
#[cfg(any(windows, test))]
mod frame_timer;
#[cfg(all(windows, feature = "dev-diagnostics"))]
mod gpu_profile;
#[cfg(any(windows, test))]
mod pacing;
#[cfg(windows)]
pub use device::*;
#[cfg(windows)]
pub use frame_timer::FrameTimer;
#[cfg(windows)]
mod thread_time;
#[cfg(windows)]
pub use thread_time::{system_cpu_ticks, thread_cpu_time, thread_cycles};

mod atlas;
pub use atlas::{AtlasLayout, AtlasSet, AtlasUv};

#[cfg(windows)]
pub mod clipboard;

mod solid_edges;
pub use solid_edges::{EdgeGroups, SolidEdges};
mod solid_fog;
pub use solid_fog::SolidFogRanges;
mod solid_faces;
pub use solid_faces::{SolidFaceBands, SolidMode, SolidWindow};
mod geometry;
pub use geometry::{IndexBatch, IndexSavings, MeshData, PaintWindow, Ring, Vertex, fog_interval};
mod preferences;
pub use preferences::{ColorDepth, Preferences, VertexProcessing};
#[cfg(any(windows, test))]
mod readback;
mod screen;
pub use screen::{GuiDepth, ScreenVertex};
mod fog;
pub use fog::{Fog, FogProgram};
mod tiles;
pub use tiles::TileImage;
mod terrain;
pub use terrain::{EncodedVertices, VertexEncoding};
mod animation;
pub use animation::AnimationCache;
mod upload_batch;
pub use upload_batch::{UploadBatch, UploadPage, UploadPart};
mod alpha;
pub use alpha::{AlphaBuilder, AlphaDraw, AlphaDraws, AlphaPlan, TsMode, TsTiming};
mod texture_pages;
pub use texture_pages::{PageOrder, TextureRange, append_texture_pages};
mod shadow_queue;
#[cfg(any(windows, test))]
mod texture_upload;
pub use shadow_queue::ShadowQueue;
mod world_size;
pub use world_size::world_buffer_size;

mod glint;
pub use glint::{ArmorGlint, glint_color, glint_pixels};

/// One policy for startup, restoration, terrain_final B and terrain_walk_b.
/// Use the VP mode of the actual device, including hardware fallback.
pub fn terrain_modes(software: bool) -> (TsMode, SolidMode) {
    if software {
        (TsMode::ViewTrim, SolidMode::default())
    } else {
        // Keep main's canonical index ranges and plan cache on the hardware path.
        (TsMode::Transfer, SolidMode::Fine)
    }
}

#[cfg(test)]
#[test]
fn default_terrain_policy_tracks_the_device() {
    let (ts, hw) = terrain_modes(false);
    assert!(ts == TsMode::Transfer && TsMode::replays(ts as u8) && TsMode::repacks(ts as u8));
    assert_eq!(hw, SolidMode::Fine);
    assert!(!hw.clips_clusters(false) && !hw.uses_face_bands() && !hw.uses_edge_index());
    assert!(!hw.direct_plan());
    let (ts, sw) = terrain_modes(true);
    assert!(ts == TsMode::ViewTrim);
    assert_eq!(sw, SolidMode::DirectScreenGap);
    assert!(sw.clips_clusters(true) && sw.uses_face_bands() && sw.uses_edge_index());
    assert!(sw.direct_plan() && sw.screen_gaps() && sw.clips_detail());
}

/// Statistics require an instrumented build.
pub fn log_stats_enabled() -> bool {
    #[cfg(feature = "submit-profile")]
    {
        std::env::var_os("HORIZON_D3D9_LOG_STATS")
            .map_or(cfg!(feature = "dev-diagnostics"), |value| value == "1")
    }
    #[cfg(not(feature = "submit-profile"))]
    {
        false
    }
}
