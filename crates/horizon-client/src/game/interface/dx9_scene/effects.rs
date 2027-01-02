//! DX9-only temporary diagnostic. A capture never writes options or changes
//! simulation. The only durable output is a sequence of marks in the .hzperf.
use super::{
    Game, Work,
    schedule::{Arm, LEAD_MS, Mode, Path, SETTLE_MS, SLOT_MS, Window},
};
use horizon_client::{
    client_perf::ClientPerf,
    renderer::{EffectStats, thread_cpu_time},
    spans::Span,
};
use std::fmt::Write;

#[derive(Default)]
pub(in crate::game) struct Frame {
    pub dx9: EffectStats,
    pub rain_level: u64,
    pub weather_columns: u64,
    pub particles: u64,
    pub particle_vertices: u64,
    pub particle_build_us: u64,
    pub shadow_vertices: u64,
    pub hud_vertices: u64,
    pub f3_vertices: u64,
    pub inventory_vertices: u64,
    pub gui_tab: u64,
    pub f3: bool,
    pub inventory: bool,
    pub moved: bool,
}

// Define the header and row together. Spans are nested and some (ticks,
// submissions) occur multiple times per frame. Do not add parent and child.
macro_rules! timings {
    ($($field:ident => $span:literal),+ $(,)?) => {
        const TIME_NAMES: &str = concat!($( ",", stringify!($field) ),+);
        fn write_times(row: &mut String, spans: &[Span]) {
            $(let mut $field = 0.0f32;)+
            for span in spans {
                match span.name {
                    $($span => $field += span.ms,)+
                    _ => {}
                }
            }
            $(let _ = write!(row, ",{}", us($field));)+
        }
    };
}

timings! {
    weather_source_us => "weather", particle_tick_us => "tp_engine",
    rain_tick_us => "tp_rain_campfire", shadow_build_us => "eg_shadows",
    hud_us => "pr_hud", gui_prepare_us => "d3d9_gui_prepare",
    gui_submit_us => "d3d9_gui_submit", gui_patches_us => "GUI patches",
    solid_us => "terrain solid", translucent_us => "terrain translucent",
    entities_us => "entities", effects_hand_us => "effects/hand",
    tick_us => "tick", renderer_us => "renderer", prepare_us => "prepare",
    gui_project_us => "d3d9_gui_project", gui_textures_us => "d3d9_gui_textures",
    gui_upload_us => "d3d9_gui_upload",
}

const FIELDS: &str = concat!(
    "slot,age_us,steady,arm,shown,gap_us,wall_us,cpu_us,present_us,rain,snow,",
    "weather_vertices,weather_draws,weather_build_us,weather_submit_us,",
    "sky_us,clouds_us,cloud_draws,gui_us,gui_draws,anim_us,hud_anim_updates,terrain_anim_updates,",
    "fog_dual,fog_env,fog_distance,fog_off,fog_full,rain_permille,weather_columns,",
    "particles,particle_vertices,particle_build_us,shadow_vertices,hud_vertices,",
    "f3_vertices,inventory_vertices,f3,inventory,moved,mobs,static_models,work_us,cpu_valid,",
    "optimized,synthetic,menu,snow_scene,hud_uploads,hud_bytes,compact_uploads,compact_bytes,",
    "deferred,partial,atlas_upload_us,terrain_anim_us,hud_anim_us,terrain_bytes,",
    "rows,dirty_pages,dirty_page_bytes,dirty_bounds_bytes,catchups,tracked,pinned,",
    "wrap_weather,weather_fog,weather_wrapped,weather_fallback,weather_program,",
    "lazy,hud_late_updates,hud_late_us,hud_deferred,gui_skip,gui_page,",
    "gui_commands,gui_depth_draws,gui_clears,gui_glints,gui_switches,gui_state_breaks,",
    "gui_binds,gui_hits,gui_misses,gui_vertices,gui_skipped,gui_slots,",
    "gui_page_draws,gui_page_writes,gui_page_bytes,gui_foil,gui_group,",
    "gui_merges,gui_foil_draws,gui_locks,gui_upload_bytes,gui_group_us,gui_alloc_us,gui_tab_step,gui_tab,",
    "gui_layout,gui_block,gui_capacity,gui_alloc_bytes,gui_tiles,gui_fallback_tiles,",
    "patch_group,gui_texture_budget,gui_resident_bytes,",
    "gui_patch_locks,gui_locked_bytes,gui_patch_peak,",
    "main_patch_locks,main_locked_bytes,main_patch_peak,",
    "compact_patch_locks,compact_locked_bytes,compact_patch_peak,",
    "cloud_path,cloud_fast,cloud_plane_vertices,cloud_wall_vertices,",
    "cloud_build_us,cloud_submit_us,cloud_up_draws,cloud_vb_draws,",
    "fog_path,fog_solid_draws,fog_solid_vertices,fog_solid_switches,",
    "fog_solid_dual,fog_solid_env,fog_solid_off,fog_solid_vs,",
    "fog_solid_fallback,fog_solid_xyz,fog_solid_span"
);

fn us(ms: f32) -> u64 {
    (ms * 1000.).round() as u64
}

pub(in crate::game) struct Trial {
    mode: Mode,
    start: f64,
    last: f64,
    thread: Option<std::time::Duration>,
    window: Option<Window>,
    previous_frames: u32,
    frames: u64,
    sent: u64,
    batch: String,
    camera: Option<[f64; 5]>,
    pub frame: Frame,
}

impl Trial {
    pub(super) fn begin_frame(&mut self) {
        let next = self
            .mode
            .window(((self.last - self.start) * 1e6).round() as u64);
        if self.window.map(|w| w.slot) != next.map(|w| w.slot) {
            self.previous_frames = 0;
        }
        self.window = next;
        self.frame = Frame::default();
    }

    pub fn synthetic(&self) -> Option<bool> {
        self.mode
            .local()
            .then(|| self.window.is_some_and(Window::snow))
    }

    pub fn with_menu(&self) -> bool {
        self.window.map_or(
            self.mode.dry() && !matches!(self.mode, Mode::CloudsAuto | Mode::FogSolid),
            Window::menu,
        )
    }

    pub fn with_f3(&self) -> bool {
        self.window.map_or(
            self.mode.dry()
                && !matches!(
                    self.mode,
                    Mode::PatchAuto | Mode::CloudsAuto | Mode::FogSolid
                ),
            Window::f3,
        )
    }

    pub fn tab_step(&self) -> Option<usize> {
        match self.window {
            Some(w) => w.tab_step(),
            None => self.mode.tab_warmup(self.visual_us()),
        }
    }

    pub fn gui_skip(&self) -> bool {
        self.window
            .map_or(self.mode.initial_gui(), Window::gui_skip)
    }

    pub fn gui_page(&self) -> bool {
        self.window.map_or(
            self.mode.initial_gui() && self.mode != Mode::PatchAuto,
            Window::gui_page,
        )
    }

    fn glint(&self) -> Path {
        self.window.map_or(self.mode.initial_glint(), Window::glint)
    }

    pub fn gui_foil(&self) -> bool {
        self.glint() != Path::A
    }

    pub fn gui_group(&self) -> bool {
        self.glint() == Path::C
    }

    pub fn gui_layout(&self) -> u8 {
        self.window.map_or(
            if self.mode.grouped_atlas() { 2 } else { 0 },
            Window::gui_layout,
        )
    }

    pub fn gui_block(&self) -> u8 {
        self.window.map_or(0, Window::gui_block)
    }

    pub fn group_patches(&self) -> bool {
        self.window
            .map_or(self.mode.grouped_atlas(), Window::group_patches)
    }

    pub fn cloud_path(&self) -> u8 {
        if self.mode == Mode::CloudsAuto {
            self.window.map_or(0, Window::cloud_path)
        } else {
            u8::MAX
        }
    }

    pub fn fog_path(&self) -> u8 {
        if self.mode == Mode::FogSolid {
            self.arm().fog_path()
        } else {
            u8::MAX
        }
    }

    pub fn cloud_trial(&self) -> Option<(&'static str, i64, f64)> {
        if self.mode != Mode::CloudsAuto {
            return None;
        }
        let (style, us) = self
            .window
            .map_or_else(|| ("fast", self.visual_us()), Window::cloud_phase);
        Some((style, (us / 50_000) as i64, (us % 50_000) as f64 / 50_000.0))
    }

    // A clear comparison keeps the same animation and weather paths. Only
    // the alternate half suppresses precipitation. The atlas trial stays dry.
    pub(super) fn scene_arm(&self) -> Arm {
        match self.arm() {
            Arm::ClearRain | Arm::ClearSnow => Arm::NoWeather,
            _ if self.mode.dry() => Arm::NoWeather,
            arm => arm,
        }
    }

    // Both halves replay the same 3.5 s interval at normal speed. This affects
    // visual inputs only, including when the level's tick clock is frozen.
    fn visual_us(&self) -> u64 {
        self.window
            .map_or_else(|| ((self.last - self.start) * 1e6) as u64, |w| w.age_us)
    }

    pub fn animation_ticks(&self) -> u64 {
        self.visual_us() / 50_000
    }

    pub fn weather_time(&self) -> horizon_client::weather::Time {
        horizon_client::weather::Time::new(
            self.animation_ticks() as i64,
            (self.visual_us() % 50_000) as f32 / 50_000.,
        )
    }

    fn animation(&self) -> Path {
        self.window
            .map_or(self.mode.initial_animation(), Window::animation)
    }

    pub fn optimized(&self) -> bool {
        self.animation() != Path::A
    }

    pub fn rows(&self) -> bool {
        self.animation() == Path::C
    }

    pub fn lazy(&self) -> bool {
        self.window.map_or(self.mode.initial_lazy(), Window::lazy)
    }

    pub fn wrap_weather(&self) -> bool {
        self.window
            .map_or(self.mode != Mode::WeatherAuto, |w| w.weather() != Path::A)
    }

    pub fn weather_fog(&self) -> bool {
        self.window.is_some_and(|w| w.weather() == Path::C)
    }

    pub fn skip_hud_animations(&self) -> bool {
        self.arm() == Arm::NoHudAnimations
    }

    pub fn view(&mut self, camera: [f64; 5]) {
        self.frame.moved = self.camera.replace(camera).is_some_and(|old| old != camera);
    }

    pub fn arm(&self) -> Arm {
        self.window.map_or(Arm::All, |w| w.arm)
    }

    pub(super) fn record(
        &mut self,
        now: f64,
        shown: bool,
        wall: f32,
        cpu: f32,
        spans: &[Span],
        work: &Work,
    ) {
        // On Windows the client calls elapsed time minus Present "CPU". Keep
        // that as work_us and measure actual thread execution separately.
        // GetThreadTimes is coarse on Win7. Compare sums over whole windows.
        let current = thread_cpu_time();
        let executed = current
            .zip(self.thread)
            .and_then(|(new, old)| new.checked_sub(old));
        self.thread = current;
        let gap = ((now - self.last) * 1e6).round() as u64;
        self.last = now;
        let Some(w) = self.window else { return };
        let steady = w.steady(self.previous_frames);
        self.previous_frames += 1;
        let f = &self.frame;
        let d = f.dx9;
        let present: f32 = spans
            .iter()
            .filter(|s| s.name == "d3d9_present")
            .map(|s| s.ms)
            .sum();
        let _ = write!(
            self.batch,
            "{},{},{},{},{}",
            w.slot,
            w.age_us,
            u8::from(steady),
            w.name(),
            u8::from(shown)
        );
        for value in [
            gap,
            us(wall),
            executed.map_or(0, |d| d.as_micros() as u64),
            us(present),
            d.rain,
            d.snow,
            d.weather_vertices,
            d.weather_draws,
            d.weather_build_us,
            d.weather_submit_us,
            d.sky_us,
            d.clouds_us,
            d.cloud_draws,
            d.gui_us,
            d.gui_draws,
            d.anim_us,
            d.hud_anim_updates,
            d.terrain_anim_updates,
            d.fog_draws[0],
            d.fog_draws[1],
            d.fog_draws[2],
            d.fog_draws[3],
            d.fog_draws[4],
            f.rain_level,
            f.weather_columns,
            f.particles,
            f.particle_vertices,
            f.particle_build_us,
            f.shadow_vertices,
            f.hud_vertices,
            f.f3_vertices,
            f.inventory_vertices,
            f.f3 as u64,
            f.inventory as u64,
            f.moved as u64,
            work.mob_sent,
            work.static_models,
            us(cpu),
            u64::from(executed.is_some()),
            self.optimized() as u64,
            self.synthetic().is_some() as u64,
            self.with_menu() as u64,
            self.synthetic().unwrap_or(false) as u64,
            d.hud_uploads,
            d.hud_bytes,
            d.compact_uploads,
            d.compact_bytes,
            d.deferred,
            d.partial,
            d.atlas_upload_us,
            d.terrain_anim_us,
            d.hud_anim_us,
            d.terrain_bytes,
            self.rows() as u64,
            d.dirty_pages,
            d.dirty_page_bytes,
            d.dirty_bounds_bytes,
            d.catchups,
            d.tracked,
            d.pinned,
            self.wrap_weather() as u64,
            self.weather_fog() as u64,
            d.weather_wrapped,
            d.weather_fallback,
            d.weather_program,
            self.lazy() as u64,
            d.hud_late_updates,
            d.hud_late_us,
            d.hud_deferred,
            self.gui_skip() as u64,
            self.gui_page() as u64,
            d.gui_commands,
            d.gui_depth_draws,
            d.gui_clears,
            d.gui_glints,
            d.gui_switches,
            d.gui_state_breaks,
            d.gui_binds,
            d.gui_hits,
            d.gui_misses,
            d.gui_vertices,
            d.gui_skipped,
            d.gui_slots,
            d.gui_page_draws,
            d.gui_page_writes,
            d.gui_page_bytes,
            self.gui_foil() as u64,
            self.gui_group() as u64,
            d.gui_merges,
            d.gui_foil_draws,
            d.gui_locks,
            d.gui_upload_bytes,
            d.gui_group_us,
            d.gui_alloc_us,
            // One-based sequence and resolved tab. Zero means no sweep
            // or no regular tab available, respectively.
            self.tab_step().map_or(0, |step| step as u64 + 1),
            f.gui_tab,
            u64::from(self.gui_layout()),
            u64::from(self.gui_block()),
            d.gui_capacity,
            d.gui_alloc_bytes,
            d.gui_tiles,
            d.gui_fallback_tiles,
            u64::from(self.group_patches()),
            d.gui_texture_budget,
            d.gui_resident_bytes,
            d.gui_patch_locks,
            d.gui_locked_bytes,
            d.gui_patch_peak,
            d.main_patch_locks,
            d.main_locked_bytes,
            d.main_patch_peak,
            d.compact_patch_locks,
            d.compact_locked_bytes,
            d.compact_patch_peak,
            u64::from(self.cloud_path()),
            d.cloud_fast,
            d.cloud_plane_vertices,
            d.cloud_wall_vertices,
            d.cloud_build_us,
            d.cloud_submit_us,
            d.cloud_up_draws,
            d.cloud_vb_draws,
            u64::from(self.fog_path()),
            d.fog_solid_draws,
            d.fog_solid_vertices,
            d.fog_solid_switches,
            d.fog_solid_dual,
            d.fog_solid_env,
            d.fog_solid_off,
            d.fog_solid_vs,
            d.fog_solid_fallback,
            d.fog_solid_xyz,
            d.fog_solid_span,
        ] {
            let _ = write!(self.batch, ",{value}");
        }
        write_times(&mut self.batch, spans);
        self.batch.push(';');
        self.frames += 1;
    }

    pub(super) fn flush(&mut self, perf: &mut ClientPerf, now: f64, end: bool) {
        if !self.batch.is_empty() && (end || self.frames - self.sent >= 32) {
            perf.mark(
                now,
                &format!(
                    "DX9 fx frames v=1 first={} samples={}",
                    self.sent, self.batch
                ),
            );
            self.batch.clear();
            self.sent = self.frames;
        }
        if end {
            let complete = perf.window_ends(now)
                && self.window.is_some_and(|w| w.slot + 1 == self.mode.slots());
            perf.mark(
                now,
                &format!(
                    "DX9 fx stop v=1 complete={} frames={}",
                    u8::from(complete),
                    self.frames
                ),
            );
        }
    }
}

impl Game<'_> {
    pub(in crate::game) fn begin_dx9_effects(&mut self, mode: Mode) {
        let Some(r) = self.renderer.as_ref().filter(|r| r.is_d3d9()) else {
            return;
        };
        let perf = &mut self.profile.perf;
        let now = perf.now();
        let start = now - perf.status(now).map_or(0., |s| s.elapsed_s);
        let s = &self.settings;
        let g = &s.horizon;
        let adapter = r.info();
        perf.mark(now, &format!(concat!(
            "DX9 fx start v=1 mode={} slots={} lead_ms={} slot_ms={} settle_ms={} ",
            "sha={} vendor={} device={} driver={} width={} height={} distance={} fov={} max_fps={} vsync={} ",
            "clouds={} cloud_range={} sky={} fog={} weather={} radius={} particles={} shadows={} animations={} fields={}{}"
        ), mode.command(), mode.slots(), LEAD_MS, SLOT_MS, SETTLE_MS,
            option_env!("HORIZON_D3D9_BUILD_SHA").unwrap_or("unknown"), adapter.vendor, adapter.device,
            adapter.driver_info.replace(' ', "_"), r.config().width, r.config().height,
            s.render_distance, s.fov, s.max_fps, s.vsync, s.clouds, s.cloud_range,
            g.sky, g.fog, g.weather, s.weather_radius, s.particles, s.entity_shadows,
            g.animated_textures, FIELDS, TIME_NAMES));
        if mode.local() && g.animated_textures {
            perf.mark(now, &atlas_schedule(&self.gui.atlas));
        }
        self.dx9_scene.get_mut().trial = Some(Trial {
            mode,
            start,
            last: start,
            thread: None,
            window: None,
            previous_frames: 0,
            frames: 0,
            sent: 0,
            batch: String::with_capacity(8192),
            camera: None,
            frame: Frame::default(),
        });
    }
}

// Explain the animation counter without doing any classification inside
// timed frames. These are scheduled changes at 20 Hz. A slow frame can
// skip steps, so hud_anim_updates still counts actual work separately.
fn atlas_schedule(atlas: &horizon_client::hud::HudAtlas) -> String {
    use horizon_client::hud::Rect;
    let key = |r: &Rect| [r.u0, r.v0, r.u1, r.v1].map(f32::to_bits);
    let mut kinds: std::collections::HashMap<_, _> = atlas
        .sprite_animations
        .iter()
        .map(|(rect, _)| (key(rect), 2usize))
        .collect();
    for (name, rect) in &atlas.sprites {
        if let Some(kind) = kinds.get_mut(&key(rect)) {
            let path = name.split_once(':').map_or(name.as_str(), |(_, path)| path);
            if path.starts_with("block/") {
                *kind = 0;
            } else if path.starts_with("item/") {
                *kind = 1;
            }
        }
    }
    let mut counts = [0; 3];
    let mut changes = [0u64; 3];
    let mut blends = 0u64;
    let first = SETTLE_MS / 50;
    let end = SLOT_MS / 50;
    for (rect, animation) in &atlas.sprite_animations {
        let kind = kinds[&key(rect)];
        counts[kind] += 1;
        let mut previous = animation.blend(first - 1);
        for step in first..end {
            let state = animation.blend(step);
            if previous != state {
                changes[kind] += 1;
                blends += u64::from(state.millis != 0);
                previous = state;
            }
        }
    }
    format!(
        "DX9 atlas v=1 steps={} blocks={} items={} other={} block_changes={} item_changes={} other_changes={} blended_changes={}",
        end - first,
        counts[0],
        counts[1],
        counts[2],
        changes[0],
        changes[1],
        changes[2],
        blends
    )
}
