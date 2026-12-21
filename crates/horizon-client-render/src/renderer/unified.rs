//! Select a backend once for each window. Device and world replacement stay on
//! that backend. The wgpu and Direct3D 9 resources never share a device.
use super::legacy;
use crate::{
    Result,
    block_entity_render::{StaticCacheFrameStats, StaticSectionRevision},
    chunk::ColumnLayout,
    gfx::{self, *},
    graphics::{Graphics, GraphicsApi},
    hud::Rect,
    mesher::{SectionMesh, Vertex},
    sprites::SpriteAnimation,
};
use glam::{DVec3, Mat4};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
use winit::window::Window;

pub enum Renderer {
    D3d9(Box<legacy::Renderer>),
    Wgpu(Box<gfx::Renderer>),
}

macro_rules! dispatch {
    ($(
        fn $name:ident $([$($generic:tt)+])?
            ($this:ident: $receiver:ty $(, $arg:ident: $ty:ty)* $(,)?)
            $(-> $result:ty)?;
    )*) => {$(
        pub fn $name $(<$($generic)+>)?($this: $receiver, $($arg: $ty),*) $(-> $result)? {
            match $this {
                Renderer::D3d9(renderer) => dispatch!(@value renderer.$name($($arg),*) $(, $result)?),
                Renderer::Wgpu(renderer) => dispatch!(@value renderer.$name($($arg),*) $(, $result)?),
            }
        }
    )*};
    (@value $value:expr, $ty:ty) => { $value };
    (@value $value:expr) => {{ let _ = $value; }};
}

impl Renderer {
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        window: Arc<Window>,
        offscreen: bool,
        sprite_pixels: &[u8],
        sprite_size: u32,
        sprite_minimum_size: u32,
        layers: u32,
        sprite_mips: &[crate::mipmap::Settings],
        animations: &[SpriteAnimation],
        hud_atlas: (&[u8], u32, u32),
        glint: (&[u8], u32, u32),
        glint_armor: (&[u8], u32, u32),
        forcefield: (&[u8], u32),
        panorama: Arc<panorama::Faces>,
        prepared: Option<PreparedTextures>,
        previous: Option<&Self>,
        api: GraphicsApi,
        translucent_batching: bool,
        shader_pack: (bool, bool),
        settings: &Graphics,
        request: output::FrameRequest,
        display: output::DisplayReading,
        sprite_layers: Option<&BTreeMap<String, u32>>,
        model_atlas: Option<&crate::hud::HudAtlas>,
    ) -> Result<Self> {
        let api = if api == GraphicsApi::LegacyD3d9 {
            api
        } else {
            api.with_env()
        };
        if previous.map_or(api != GraphicsApi::LegacyD3d9, |r| !r.is_d3d9()) {
            let opened = gfx::Renderer::new(
                window.clone(),
                offscreen,
                sprite_pixels,
                sprite_size,
                sprite_minimum_size,
                layers,
                sprite_mips,
                animations,
                hud_atlas,
                glint,
                glint_armor,
                forcefield,
                panorama.clone(),
                prepared,
                previous.and_then(Self::as_wgpu),
                api,
                translucent_batching,
                shader_pack,
                settings,
                request,
                display,
            )
            .await;
            match opened {
                Ok(renderer) => return Ok(Self::Wgpu(Box::new(renderer))),
                Err(error) if previous.is_none() && error.is::<gfx::NoHardwareDevice>() => {
                    log::warn!("Horizon renderer: {error}. Trying Direct3D 9 HAL.");
                }
                Err(error) => return Err(error),
            }
        }
        let renderer = legacy::Renderer::new(
            window,
            offscreen,
            sprite_pixels,
            sprite_size,
            sprite_minimum_size,
            layers,
            sprite_mips,
            animations,
            hud_atlas,
            glint,
            glint_armor,
            forcefield,
            panorama,
            None,
            previous.and_then(Self::as_d3d9),
            api,
            translucent_batching,
            shader_pack,
            settings,
            request,
            display,
            sprite_layers,
            model_atlas,
        )
        .await?;
        Ok(Self::D3d9(Box::new(renderer)))
    }

    pub fn is_d3d9(&self) -> bool {
        matches!(self, Self::D3d9(_))
    }
    pub fn dx9_item_stats(&self) -> legacy::ItemBufferStats {
        self.as_d3d9()
            .map_or_else(Default::default, legacy::Renderer::dx9_item_stats)
    }
    pub fn stage_dx9_shelves(
        &mut self,
        items: &mut Vec<legacy::ShelfDraw>,
        profile: Option<[std::ops::Range<usize>; 7]>,
    ) {
        if let Self::D3d9(renderer) = self {
            renderer.stage_dx9_shelves(items, profile);
        }
    }
    pub fn set_d3d9_block_entity_ranges(&mut self, vertices: Option<[std::ops::Range<usize>; 2]>) {
        if let Self::D3d9(renderer) = self {
            renderer.set_block_entity_ranges(vertices);
        }
    }
    pub fn as_wgpu(&self) -> Option<&gfx::Renderer> {
        match self {
            Self::Wgpu(renderer) => Some(renderer),
            _ => None,
        }
    }
    pub fn as_wgpu_mut(&mut self) -> Option<&mut gfx::Renderer> {
        match self {
            Self::Wgpu(renderer) => Some(renderer),
            _ => None,
        }
    }
    fn as_d3d9(&self) -> Option<&legacy::Renderer> {
        match self {
            Self::D3d9(renderer) => Some(renderer),
            _ => None,
        }
    }
    pub fn take_world(&mut self, from: &mut Self) -> bool {
        match (self, from) {
            (Self::Wgpu(to), Self::Wgpu(from)) => to.take_world(from),
            (Self::D3d9(to), Self::D3d9(from)) => to.take_world(from),
            _ => false,
        }
    }

    pub fn block_model_columns(camera: DVec3, radius: i32) -> impl Fn(i32, i32) -> bool + Copy {
        legacy::Renderer::block_model_columns(camera, radius)
    }
    pub fn block_entities(&self) -> impl Iterator<Item = &([i32; 3], u32)> {
        self.as_wgpu()
            .into_iter()
            .flat_map(|r| r.block_entities())
            .chain(self.as_d3d9().into_iter().flat_map(|r| r.block_entities()))
    }
    pub fn visible_block_entities(&self, fade: f32) -> impl Iterator<Item = &([i32; 3], u32)> {
        self.as_wgpu()
            .into_iter()
            .flat_map(move |r| r.visible_block_entities(fade))
            .chain(
                self.as_d3d9()
                    .into_iter()
                    .flat_map(move |r| r.visible_block_entities(fade)),
            )
    }
    pub fn visible_block_entities_in_frustum<'a>(
        &'a self,
        fade: f32,
        camera: DVec3,
        frustum: Option<gfx::JoinedFrusta>,
        marks: Option<&'a Arc<[u8]>>,
    ) -> impl Iterator<Item = (&'a ([i32; 3], u32), bool)> + 'a {
        self.as_wgpu()
            .into_iter()
            .flat_map(move |r| r.visible_block_entities_in_frustum(fade, camera, frustum, marks))
            .chain(self.as_d3d9().into_iter().flat_map(move |r| {
                r.visible_block_entities_in_frustum(fade, camera, frustum, marks)
            }))
    }
    pub fn shadow_pass_block_entities(
        &self,
        camera: DVec3,
    ) -> impl Iterator<Item = &([i32; 3], u32)> {
        self.as_wgpu()
            .into_iter()
            .flat_map(move |r| r.shadow_pass_block_entities(camera))
            .chain(
                self.as_d3d9()
                    .into_iter()
                    .flat_map(move |r| r.shadow_pass_block_entities(camera)),
            )
    }
    pub fn cpu_census(&self) -> smallvec::SmallVec<[(&'static str, usize); 7]> {
        match self {
            Self::Wgpu(renderer) => smallvec::SmallVec::from_slice(&renderer.cpu_census()),
            Self::D3d9(renderer) => smallvec::SmallVec::from_buf(renderer.cpu_census()),
        }
    }
    pub fn cpu_pass_times(&self) -> Vec<(String, f32)> {
        self.as_d3d9()
            .map_or_else(Vec::new, legacy::Renderer::cpu_pass_times)
    }
    pub fn lod_detail_columns(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.as_wgpu()
            .into_iter()
            .flat_map(|r| r.lod_detail_columns())
    }
    pub fn set_dx9_fullscreen(&mut self, exclusive: bool, preferred: Option<(u32, u32, u32)>) {
        if let Self::D3d9(r) = self {
            r.set_fullscreen(exclusive, preferred);
        }
    }
    pub fn dx9_exclusive_active(&self) -> bool {
        self.as_d3d9()
            .is_some_and(legacy::Renderer::exclusive_active)
    }
    pub fn dx9_hardware_vp(&self) -> bool {
        self.as_d3d9().is_some_and(legacy::Renderer::hardware_vp)
    }
    pub fn restore_terrain_modes(&mut self) -> bool {
        if let Self::D3d9(r) = self {
            r.restore_terrain_modes()
        } else {
            false
        }
    }
    pub fn take_pacing(&mut self, enable: bool) -> Option<String> {
        match self {
            Self::D3d9(r) => r.take_pacing(enable),
            _ => None,
        }
    }
    pub fn take_terrain_window(&mut self, enable: bool) -> Option<String> {
        match self {
            Self::D3d9(r) => r.take_terrain_window(enable),
            _ => None,
        }
    }
    pub fn terrain_inventory(&self) -> String {
        self.as_d3d9()
            .map(legacy::Renderer::terrain_inventory)
            .unwrap_or_default()
    }
    pub fn ts_uploads_ready(&self) -> bool {
        self.as_d3d9()
            .is_some_and(legacy::Renderer::ts_uploads_ready)
    }
    pub fn ts_plan_inventory(&self) -> (usize, usize, std::time::Duration, std::time::Duration) {
        self.as_d3d9()
            .map(legacy::Renderer::ts_plan_inventory)
            .unwrap_or_default()
    }
    pub fn take_ts_timing(&mut self, enable: bool) -> super::TsTiming {
        match self {
            Self::D3d9(r) => r.take_ts_timing(enable),
            _ => Default::default(),
        }
    }
    pub fn ts_workload(&self) -> [u64; 4] {
        self.as_d3d9().map_or([0; 4], legacy::Renderer::ts_workload)
    }
    pub fn set_solid_mode(&mut self, mode: super::SolidMode) -> bool {
        if let Self::D3d9(r) = self {
            r.set_solid_mode(mode)
        } else {
            false
        }
    }
    pub fn solid_face_bytes(&self) -> usize {
        self.as_d3d9().map_or(0, legacy::Renderer::solid_face_bytes)
    }
    pub fn supports_solid_faces(&self) -> bool {
        self.as_d3d9()
            .is_some_and(legacy::Renderer::supports_solid_faces)
    }
    pub fn solid_edge_bytes(&self) -> usize {
        self.as_d3d9().map_or(0, legacy::Renderer::solid_edge_bytes)
    }
    pub fn solid_detail_bytes(&self) -> usize {
        self.as_d3d9()
            .map_or(0, legacy::Renderer::solid_detail_bytes)
    }
    pub fn solid_motion_workload(&self) -> [u64; 4] {
        self.as_d3d9()
            .map_or([0; 4], legacy::Renderer::solid_motion_workload)
    }
    pub fn solid_detail_workload(&self) -> [u64; 5] {
        self.as_d3d9()
            .map_or([0; 5], legacy::Renderer::solid_detail_workload)
    }
    pub fn dx9_profile_graphics(&self) -> Option<String> {
        self.as_d3d9().map(legacy::Renderer::dx9_profile_graphics)
    }
    pub fn solid_fog_workload(&self) -> [u64; 5] {
        self.as_d3d9()
            .map_or([0; 5], legacy::Renderer::solid_fog_workload)
    }
    pub fn set_walk_trace(&mut self, enabled: bool) {
        if let Self::D3d9(r) = self {
            r.set_walk_trace(enabled);
        }
    }
    pub fn walk_totals(&self) -> Option<[u64; 18]> {
        self.as_d3d9().and_then(legacy::Renderer::walk_totals)
    }
    pub fn solid_workload(&self) -> [u64; 10] {
        self.as_d3d9()
            .map_or([0; 10], legacy::Renderer::solid_workload)
    }
    pub fn set_ts_mode(&mut self, mode: super::TsMode) -> bool {
        if let Self::D3d9(r) = self {
            r.set_ts_mode(mode)
        } else {
            false
        }
    }
    pub fn urgent_upload(&self, key: SectionKey) -> bool {
        self.as_d3d9().is_some_and(|r| r.urgent_upload(key))
    }
    pub fn upload_room(&self, key: SectionKey, mesh: &SectionMesh) -> bool {
        self.as_d3d9().is_none_or(|r| r.upload_room(key, mesh))
    }
    pub fn upload_owned(
        &mut self,
        key: SectionKey,
        mesh: SectionMesh,
        recycler: crate::streaming::MeshRecycler,
    ) -> Option<SectionMesh> {
        match self {
            Self::D3d9(renderer) => renderer.upload_owned(key, mesh, recycler),
            Self::Wgpu(renderer) => {
                renderer.upload(key, &mesh);
                Some(mesh)
            }
        }
    }

    #[cfg(feature = "legacy-d3d9-dev")]
    pub fn supports_benchmark(&self) -> bool {
        self.as_d3d9()
            .is_some_and(legacy::Renderer::supports_benchmark)
    }
    #[cfg(feature = "legacy-d3d9-dev")]
    pub fn set_benchmark_slot(&mut self, slot: Option<super::dx9_benchmark::Slot>) -> bool {
        match self {
            Self::D3d9(renderer) => renderer.set_benchmark_slot(slot),
            Self::Wgpu(_) => false,
        }
    }

    dispatch! {
        fn config(self: &Self) -> &wgpu::SurfaceConfiguration;
        fn info(self: &Self) -> &wgpu::AdapterInfo;
        fn last_wait(self: &Self) -> Duration;
        fn last_encode(self: &Self) -> Duration;
        fn gpu_times(self: &Self) -> &[f32];
        fn clear_gpu_times(self: &mut Self);
        fn lightmap_pixels(self: &Self) -> &[u8; 1024];
        fn multi_draw(self: &Self) -> bool;
        fn drawn_sections(self: &Self) -> usize;
        fn section_draws(self: &Self) -> usize;
        fn section_draw_calls(self: &Self) -> usize;
        fn uploaded_bytes(self: &Self) -> u64;
        fn set_paced_elsewhere(self: &mut Self, paced: bool);
        fn set_gamma(self: &mut Self, gamma: f32);
        fn set_fullbright(self: &mut Self, fullbright: bool);
        fn set_improved_transparency(self: &mut Self, on: bool);
        fn set_animated_textures(self: &mut Self, on: bool);
        fn set_screenshot_quality(self: &mut Self, quality: u32);
        fn set_suspended(self: &mut Self, suspended: bool);
        fn take_msaa_rebuild(self: &mut Self) -> bool;
        fn screenshot(self: &Self) -> &Option<ScreenshotRequest>;
        fn screenshot_mut(self: &mut Self) -> &mut Option<ScreenshotRequest>;
        fn screenshot_result(self: &Self) -> &Option<std::result::Result<PendingScreenshot, String>>;
        fn screenshot_result_mut(self: &mut Self) -> &mut Option<std::result::Result<PendingScreenshot, String>>;
        fn set_capture(self: &mut Self, capture: capture::Request);
        fn take_capture_result(self: &mut Self) -> Option<std::result::Result<serde_json::Value, String>>;
        fn set_hud_animations(self: &mut Self, animations: Vec<(Rect, SpriteAnimation, (usize, usize, u32))>);
        fn lod_quads(self: &Self) -> u64;
        fn lod_levels(self: &Self) -> Vec<[u64; 2]>;
        fn packed_layout(self: &Self) -> [bool; 2];
        fn vertex_bytes_split(self: &Self) -> [u64; 2];
        fn section_vertex_bytes(self: &Self) -> [u64; 2];
        fn gpu_memory_by_label(self: &Self) -> Option<gfx::GpuMemory>;
        fn set_shared_material_maps(self: &mut Self, maps: &[Option<crate::paged_maps::PagedMap>; 2]);
        fn set_custom_sky(self: &mut Self, pack: &dyn crate::custom_sky::SkyLayers);
        fn custom_sky_draws(self: &mut Self) -> &mut Vec<crate::custom_sky::Draw>;
        fn set_lines_shader(self: &mut Self, program: Option<&crate::core_shader::CoreProgram>);
        fn set_sky_shaders(self: &mut Self,
            disc: Option<&crate::core_shader::CoreProgram>,
            stars: Option<&crate::core_shader::CoreProgram>);
        fn release_surface(self: &mut Self);
        fn recreate_surface(self: &mut Self) -> Result<()>;
        fn set_present_mode(self: &mut Self, vsync: bool, mode: crate::graphics::PresentMode);
        fn resize(self: &mut Self, width: u32, height: u32);
        fn flat_draws(self: &Self) -> bool;
        fn set_flat_draws(self: &mut Self, on: bool) -> Result<()>;
        fn wants_water_plane(self: &Self) -> bool;
        fn section_sides(self: &Self) -> bool;
        fn set_section_sides(self: &mut Self, on: bool);
        fn section_cull(self: &Self) -> bool;
        fn set_section_cull(self: &mut Self, on: bool) -> Result<()>;
        fn culled_sections(self: &Self) -> Option<([usize; 2], f32)>;
        fn gpu_culling(self: &Self) -> bool;
        fn gpu_occluding(self: &Self) -> bool;
        fn gpu_frame(self: &Self) -> bool;
        fn gpu_fading(self: &Self) -> Option<u32>;
        fn set_gpu_culling(self: &mut Self, on: bool) -> Result<()>;
        fn gpu_culling_offer(self: &Self) -> crate::graphics::GpuCullingOffer;
        fn has_light_colors(self: &Self) -> bool;
        fn light_color(self: &Self, name: &str) -> Option<[f32; 3]>;
        fn particle_lights(self: &Self) -> Option<&[horizon_shader_api::manifest::ParticleLight]>;
        fn native_shadow(self: &Self) -> bool;
        fn pack_shadow_casters(self: &Self) -> (bool, bool);
        fn pack_entity_shadows(self: &Self) -> bool;
        fn start_occlusion(self: &mut Self, camera: DVec3, distance: f32);
        fn section_occlusion_visible(self: &Self,
            key: SectionKey,
            camera_section: SectionKey) -> Option<bool>;
        fn shadow_pass_drew(self: &Self, pos: [i32; 3]) -> bool;
        fn static_block_entity_frame_stats(self: &Self) -> StaticCacheFrameStats;
        fn set_packed_layout(self: &mut Self, on: bool) -> bool;
        fn take_dropped_sections(self: &mut Self) -> bool;
        fn set_terrain_loading(self: &mut Self, loading: bool);
        fn lod_detail_revision(self: &Self) -> u64;
        fn set_hdr_calibration(self: &mut Self, calibration: Option<gfx::HdrCalibration>);
        fn output(self: &Self) -> output::EffectiveOutput;
        fn display_reading(self: &Self) -> output::DisplayReading;
        fn hdr_on(self: &Self) -> bool;
        fn hdr_line(self: &Self) -> String;
        fn set_hdr_lighting(self: &mut Self, on: bool);
        fn frame_follows(self: &Self,
            settings: &crate::graphics::Graphics,
            request: output::FrameRequest) -> bool;
        fn requested_frame(self: &Self,
            settings: &crate::graphics::Graphics,
            request: output::FrameRequest) -> output::FrameConfiguration;
        fn skinned_models(self: &Self) -> Option<u32>;
        fn terrain_looks(self: &Self) -> bool;
        fn queue_upload_retries(self: &mut Self,
            _dirty: &mut crate::world::DirtySections,
            _now: Instant) -> usize;
        fn stage_prepared_draws(self: &mut Self, _draws: &[gfx::PreparedModelDraw]);
        fn translucent_cracks_transparent(self: &Self) -> bool;
        fn native_pack_name(self: &Self) -> Option<&str>;
        fn release_world(self: &mut Self);
        fn set_world_view_own_level(self: &mut Self, _level: Option<mod_api::LevelRef>);
        fn prepared_generation(self: &Self) -> Option<u64>;
        fn prepared_instance_room(self: &Self, _already: u64, _incoming: usize) -> usize;
        fn names_entity_runs(self: &Self) -> bool;
        fn ray_entity_reach(self: &Self, _camera: DVec3) -> Option<gfx::Frustum>;
        fn take_entity_runs(self: &mut Self,
            runs: &mut gfx::native_entity::EntityRuns,
            posed: &mut gfx::native_entity::EntityRuns);
        fn take_ray_only(self: &mut Self,
            vertices: &mut Vec<Vertex>,
            runs: &mut gfx::native_entity::EntityRuns);
        fn build_mod_pipelines(self: &mut Self,
            set: &crate::mod_pipelines::Pipelines,
            _sprite: &dyn Fn(&str) -> Option<[f32; 4]>) -> std::result::Result<(), String>;
        fn skins_entities(self: &Self) -> bool;
        fn skins_tagged(self: &Self) -> bool;
        fn frame_generation_share(self: &Self) -> Option<f32>;
        fn set_frame_generation(self: &mut Self, on: bool);
        fn set_world_post(self: &mut Self,
            scale: f32,
            antialias: bool,
            taa: bool,
            upscale: f32,
            sharpness: f32);
        fn set_shader_pack(self: &mut Self,
            dimension: i32,
            pack: Option<horizon_shaders::Post>,
            block_ids: &[i32]) -> std::result::Result<Option<(Vec<String>, Vec<String>)>, Refused>;
        fn reset_shader_pack_history(self: &mut Self);
        fn shader_pack_kind(self: &Self) -> Option<&'static str>;
        fn finish_sequence_frame(self: &mut Self) -> Result<()>;
        fn load_shader_pack(self: &mut Self,
            dimension: i32,
            pack: horizon_shaders::Post,
            block_ids: Vec<i32>,
            label: String,
            started: std::time::Instant);
        fn poll_shader_pack(self: &mut Self) -> Option<(
            i32,
            String,
            std::time::Instant,
            std::result::Result<Option<(Vec<String>, Vec<String>)>, Refused>,
        )>;
        fn drop_shader_packs(self: &mut Self);
        fn set_separate_ao(self: &mut Self, separate_ao: bool);
        fn set_pack_lava_layers(self: &mut Self, layers: Vec<u16>);
        fn set_native_shader_pack(self: &mut Self,
            pack: Option<(
                horizon_shader_api::Report,
                Vec<(String, f64)>,
                Vec<(u32, u32)>,
                Vec<(u32, u32)>,
                (block_light::LightTable, ray_lights::Sources),
            )>) -> std::result::Result<Vec<String>, String>;
        fn pack_inputs(self: &mut Self) -> horizon_shaders::GameInputs;
        fn set_pass_timing(self: &mut Self, on: bool);
        fn set_pass_detail(self: &mut Self, on: bool);
        fn set_keep_timed_frames(self: &mut Self, on: bool);
        fn take_timed_frames(self: &mut Self) -> gfx::pack_timing::TimedFrames;
        fn gpu_readout(self: &Self) -> Option<gfx::pack_timing::GpuReadout>;
        fn pass_detail(self: &Self) -> bool;
        fn pass_detail_support(self: &Self) -> Option<gfx::pack_timing::DetailSupport>;
        fn own_pass_parts(self: &Self) -> Vec<(String, Vec<(String, f32)>)>;
        fn own_pass_counters(self: &Self) -> Vec<(String, gfx::pack_timing::PassCounters)>;
        fn set_world_text_shaders(self: &mut Self, shaders: &gfx::core_text::TextShaders);
        fn set_pass_timing_gap(self: &mut Self, gap: std::time::Duration);
        fn shader_pass_times(self: &Self) -> Vec<(String, f32)>;
        fn own_pass_times(self: &Self) -> Vec<(String, f32)>;
        fn define_pack_macros(self: &Self, macros: &mut horizon_shaders::Macros);
        fn shader_pack_dimension(self: &Self) -> Option<i32>;
        fn set_texture_filtering(self: &mut Self, filtering: i32, bit: i32);
        fn sprite_split(self: &Self) -> u32;
        fn set_mipmap_levels(self: &mut Self, levels: u32);
        fn device_lost(self: &Self) -> bool;
        fn not_drawn(self: &Self) -> Option<NotDrawn>;
        fn mark_device_lost(self: &Self, marker: &std::path::Path) -> bool;
        fn msaa_samples(self: &Self) -> u32;
        fn msaa_requested(self: &Self) -> bool;
        fn set_msaa4x(self: &mut Self, requested: bool);
        fn set_msaa_rebuildable(self: &mut Self, rebuildable: bool);
        fn ray_queries(self: &Self) -> bool;
        fn ray_looks(self: &Self) -> bool;
        fn screenshot_in_flight(self: &Self) -> bool;
        fn supports_frame_export(self: &Self) -> bool;
        fn begin_frame_export(self: &mut Self,
            size: [u32; 2],
            out: std::sync::mpsc::SyncSender<gfx::ExportFrame>) -> Result<()>;
        fn export_adapter_name(self: &Self) -> String;
        fn try_arm_export_frame(self: &mut Self, index: u32) -> Result<bool>;
        fn disarm_export_frame(self: &mut Self) -> bool;
        fn frame_export_failed(self: &Self) -> bool;
        fn frame_export_recycler(self: &Self) -> Option<std::sync::mpsc::SyncSender<Vec<u8>>>;
        fn flush_frame_export_uploads(self: &mut Self);
        fn begin_finish_frame_export(self: &mut Self);
        fn poll_finish_frame_export(self: &mut Self) -> Result<bool>;
        fn abort_frame_export(self: &mut Self) -> Result<()>;
        fn stats_lag(self: &Self) -> u64;
        fn wait_in_flight(self: &mut Self);
        fn wait_submissions(self: &mut Self);
        fn max_texture_dimension(self: &Self) -> u32;
        fn clear_lods(self: &mut Self);
        fn queue_lods(self: &mut Self,
            _meshes: Vec<(crate::lod::TileKey, SectionMesh)>,
            _removed: Vec<crate::lod::TileKey>,
            _cutout: Option<crate::fast_hash::FxHashSet<(i32, i32)>>);
        fn upload_lods(self: &mut Self, _budget: Duration);
        fn keeps_capture_copies(self: &Self) -> bool;
        fn keep_capture_copies(self: &mut Self, _on: bool);
        fn hdr_driver(self: &Self) -> Option<&str>;
        fn drop_hdr_marker(self: &mut Self);
        fn display_changed(self: &mut Self) -> bool;
        fn update_output(self: &mut Self,
            _settings: &crate::graphics::Graphics,
            _marker: &std::path::Path);
        fn set_animation_inputs(self: &mut Self,
            _day_time: i64,
            _weather: [f32; 2],
            _frame: Option<&crate::environment::Frame>,
            _screen: Option<u64>);
        fn compositor(self: &Self, _window: Arc<Window>) -> Result<gfx::compositor::Compositor>;
        fn offscreen_frame(self: &Self) -> Option<&wgpu::Texture>;
        fn take_back(self: &Self, _compositor: gfx::compositor::Compositor);
        fn views(self: &Self, frame: &Frame) -> ViewSet;
        fn camera_frustum(self: &mut Self,
            _camera: DVec3,
            fov_degrees: f32,
            yaw: f32,
            pitch: f32,
            bob: Mat4,
            depth_far: f32) -> gfx::JoinedFrusta;
        fn camera_frustum_with_jitter(self: &Self,
            fov_degrees: f32,
            yaw: f32,
            pitch: f32,
            bob: Mat4,
            depth_far: f32) -> gfx::JoinedFrusta;
        fn render(self: &mut Self, frame: &Frame) -> Result<bool>;
        fn upload(self: &mut Self, key: SectionKey, mesh: &SectionMesh);
        fn clear_sections(self: &mut Self, layout: ColumnLayout);
        fn remove_columns(self: &mut Self, columns: impl IntoIterator<Item = (i32, i32)>);
        fn has_section(self: &Self, key: SectionKey) -> bool;
        fn section_count(self: &Self) -> usize;
        fn resident_sections(self: &Self) -> usize;
        fn block_entity_revision(self: &Self) -> u64;
        fn invalidate_block_entity_position(self: &mut Self, pos: [i32; 3]);
        fn block_entity_section_revision(self: &Self,
            section: [i32; 3]) -> Option<StaticSectionRevision>;
    }
}
