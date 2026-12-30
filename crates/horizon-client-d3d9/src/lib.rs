//! Safe, render-thread-only Direct3D 9 HAL ownership.
#![deny(unsafe_op_in_unsafe_fn)]
pub const fn development_build() -> bool {
    cfg!(feature = "dev-diagnostics")
}
#[cfg(feature = "dev-diagnostics")]
const SOLID_GAP_VERTICES: u32 = 512;
#[cfg(feature = "dev-diagnostics")]
pub mod benchmark;
#[cfg(any(windows, test))]
mod index_pages;
#[cfg(windows)]
pub use index_pages::walk_index_limit;
#[cfg(any(windows, test))]
mod menu_blur_program;
#[cfg(any(windows, test))]
mod stream_cache;
// Pass markers compile to empty inline methods in ordinary Windows builds.
#[cfg(any(windows, all(test, feature = "submit-profile")))]
mod submit_profile;
#[cfg(windows)]
pub use submit_profile::SubmitPass;
#[cfg(any(windows, test))]
mod adapter_memory;
#[cfg(windows)]
pub use adapter_memory::AdapterMemory;
#[cfg(windows)]
mod device;
#[cfg(any(windows, test))]
mod frame_timer;
#[cfg(all(windows, feature = "dev-diagnostics"))]
mod gpu_profile;
#[cfg(windows)]
pub use device::*;
#[cfg(windows)]
pub use frame_timer::FrameTimer;
#[cfg(windows)]
mod thread_time;
#[cfg(windows)]
pub use thread_time::{memory_headroom, system_cpu_ticks, thread_cpu_time, thread_cycles};

mod atlas;
pub use atlas::{AtlasLayout, AtlasSet, AtlasUv};

#[cfg(windows)]
pub mod clipboard;

mod solid_edges;
pub use solid_edges::{EdgeGroups, SolidEdges};
mod solid_faces;
pub use solid_faces::{SolidFaceBands, SolidWindow};
mod geometry;
pub use geometry::{
    IndexBatch, IndexSavings, MeshData, PaintWindow, Ring, ShadowReads, Vertex, fog_interval,
};
mod preferences;
pub use preferences::{ColorDepth, Preferences, VertexProcessing};
#[cfg(any(windows, test))]
mod readback;
mod screen;
pub use screen::{GuiDepth, ScreenVertex};
mod fog;
pub use fog::{Fog, FogProgram};
mod tiles;
pub use tiles::{CoverageStamp, TileImage};
mod terrain;
pub use terrain::{EncodedVertices, ShadowBudget, VertexEncoding};
mod animation;
pub use animation::AnimationCache;
mod upload_batch;
pub use upload_batch::{UploadBatch, UploadPage, UploadPart};
mod alpha;
pub use alpha::{AlphaBuilder, AlphaDraw, AlphaDraws, AlphaPlan};
mod shadow_queue;
#[cfg(any(windows, test))]
mod texture_upload;
pub use shadow_queue::ShadowQueue;
mod world_size;
pub use world_size::world_buffer_size;

mod glint;
pub use glint::{ArmorGlint, glint_color, glint_pixels};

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
