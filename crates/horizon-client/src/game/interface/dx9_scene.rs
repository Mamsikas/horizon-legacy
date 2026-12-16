// game-module-cfg: all(windows, feature = "legacy-d3d9")
//! Counts for a client capture. Geometry counts are after occlusion, before DX9
//! tile clipping. One-second marks use sums, so a moving scene can be averaged.
use super::Game;
use horizon_client::{client_perf::ClientPerf, renderer::ItemBufferStats};
use std::{collections::HashMap, fmt::Write, ops::Range, sync::Arc};

macro_rules! metrics {
    ($($field:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Default)]
        pub(super) struct Work {
            $(pub(super) $field: u64,)+
        }
        impl Work {
            pub(super) fn add(&mut self, other: Self) {
                $(self.$field += other.$field;)+
            }
            pub(super) fn report(&self) -> String {
                let mut s = String::new();
                $(let _ = write!(s, concat!(" ", stringify!($field), "={}"), self.$field);)+
                s
            }
        }
    }
}
metrics!(
    dynamic_draws,
    dynamic_binds,
    dynamic_input,
    present_gap_us,
    static_inside,
    empty_passes,
    end_scene_ns,
    present_call_ns,
    present_cpu_ns,
    present_cpu_n,
    gpu_issued,
    gpu_ready,
    gpu_frame_ns,
    gpu_entity_n,
    gpu_entity_ns,
    gpu_bad,
    gpu_unsupported,
    event_issued,
    event_n,
    event_pending,
    event_later,
    event_poll1,
    event_poll2,
    event_poll3,
    event_pending2,
    event_pending3,
    wet_frames,
    weather_vertices,
    event_bad,
    replay_quads,
    uv_calls,
    uv_hits,
    compact_foil,
    scratch_batches,
    mob_near_skips,
    up_vertices,
    up_fallbacks,
    static_all_draws,
    static_binds,
    reference_frames,
    mob_disabled_frames,
    loaded_frames,
    invisible,
    empty_invisible,
    bodies,
    body_vertices,
    invisible_body_vertices,
    items,
    items_invisible,
    item_vertices,
    maps,
    maps_invisible,
    map_vertices,
    hits,
    reused,
    uncached,
    uncached_vertices,
    paintings,
    painting_vertices,
    stands,
    stand_vertices,
    body_eligible,
    body_resident,
    body_uploaded,
    body_draws,
    body_vb_ns,
    item_eligible,
    item_resident,
    item_uploaded,
    item_draws,
    item_vb_ns,
    item_sent,
    item_direct,
    item_tested,
    item_skipped,
    item_filter_ns,
    item_fallbacks,
    frame_resolved_hits,
    frame_resolved_vertices,
    shelf_resolved_hits,
    shelf_resolved_vertices,
    shelf_items,
    shelf_vertices,
    shelf_uncached,
    shelf_uncached_vertices,
    shelf_eligible,
    shelf_resident,
    shelf_uploaded,
    shelf_draws,
    shelf_vb_ns,
    shelf_sent,
    shelf_direct,
    shelf_tested,
    shelf_skipped,
    shelf_filter_ns,
    shelf_fallbacks,
    shelf_joined,
    item_joined,
    shelf_compact,
    shelf_texture_breaks,
    shelf_origin_breaks,
    shelf_both_breaks,
    shelf_cross_page,
    shelf_packets,
    item_compact,
    item_texture_breaks,
    item_origin_breaks,
    item_both_breaks,
    item_cross_page,
    item_packets,
    compact_available,
    stale_pages,
    shared_origin_vertices,
    layout_fallbacks,
    shelf_deferred,
    shelf_restored,
    body_deferred,
    body_restored,
    item_deferred,
    item_restored,
    body_bounds_queries,
    item_bounds_queries,
    carts,
    cart_vertices,
    cart_shared_vertices,
    cart_shared_poses,
    flat_quads,
    flat_hits,
    stand_flat_hits,
    cart_flat_hits,
    live_block_flat_hits,
    live_block_vertices,
    static_sections,
    static_models,
    static_fallback_sections,
    static_ranges,
    static_draws,
    static_input,
    static_tested,
    static_skipped,
    static_sent,
    off_frames,
    block_wall_queries,
    block_wall_hidden,
    sync_frames,
    async_frames,
    async_worker_frames,
    async_same_position,
    shelf_wall_frames,
    shelf_wall_queries,
    shelf_wall_candidates,
    shelf_wall_hidden,
    shelf_wall_vertices,
    shelf_wall_probes,
    shelf_wall_refused,
    shelf_wall_exhausted,
    shelf_wall_lookups,
    shelf_view_hidden,
    shelf_view_vertices,
    swvp_frames,
    hwvp_frames,
    direct_frames,
    deferred_enabled_frames,
    shared_cart_frames,
    flat_face_frames,
    mob_wall_skipped,
    mob_wall_skipped_vertices,
    motion_disabled_frames,
    mob_loaded,
    mob_in_view,
    mob_outlines,
    mob_beams,
    mob_pre_hidden,
    mob_pending,
    mob_cpu_models,
    mob_cpu_vertices,
    mob_stock_hidden,
    mob_stock_vertices,
    mob_sent,
    mob_vertices,
    mob_wall_passes,
    mob_wall_queries,
    mob_wall_candidates,
    mob_wall_hidden,
    mob_wall_vertices,
    mob_wall_probes,
    mob_wall_lookups,
    mob_wall_exhausted,
    moving_wall_passes,
    moving_wall_queries,
    moving_wall_hidden,
    moving_wall_probes,
    moving_wall_lookups,
    moving_wall_exhausted,
    moving_bodies,
    moving_items,
    moving_carts,
    moving_stands,
    moving_blocks,
    moving_vertices,
    shelf_convert_ns,
    body_convert_ns,
    item_convert_ns,
    painting_convert_ns,
    stand_convert_ns,
    cart_convert_ns,
    live_block_convert_ns,
);

#[derive(Default)]
pub(super) struct Scene {
    pub(super) active: bool,
    pub(super) ranges: [Range<usize>; 7],
    pub(super) current: Work,
    sum: Work,
    frames: u64,
    last: f64,
    misses: HashMap<(&'static str, Arc<str>, &'static str), (u64, u64)>,
    overflow: u64,
}
impl Scene {
    pub(super) fn begin_frame(&mut self, active: bool) {
        self.active = active;
        if active {
            self.ranges = Default::default();
            self.current = Work::default();
        }
    }
    pub(super) fn miss(&mut self, item: &Arc<str>, reason: &'static str, vertices: usize) {
        self.current.uncached += 1;
        self.current.uncached_vertices += vertices as u64;
        self.note("frame", item, reason, vertices);
    }
    pub(super) fn shelf_miss(&mut self, item: &Arc<str>, reason: &'static str, vertices: usize) {
        self.current.shelf_uncached += 1;
        self.current.shelf_uncached_vertices += vertices as u64;
        self.note("shelf", item, reason, vertices);
    }
    fn note(
        &mut self,
        source: &'static str,
        item: &Arc<str>,
        reason: &'static str,
        vertices: usize,
    ) {
        let key = (source, item.clone(), reason);
        if self.misses.len() >= 128 && !self.misses.contains_key(&key) {
            self.overflow += 1;
            return;
        }
        let entry = self.misses.entry(key).or_default();
        entry.0 += 1;
        entry.1 += vertices as u64;
    }
    fn record(&mut self, stats: ItemBufferStats) {
        let w = &mut self.current;
        w.dynamic_draws = stats.dynamic_draws;
        w.dynamic_binds = stats.dynamic_binds;
        w.dynamic_input = stats.dynamic_input;
        w.present_gap_us = stats.present_gap_us;
        w.static_inside = stats.static_inside;
        w.empty_passes = stats.empty_passes;
        w.end_scene_ns = stats.end_scene_ns;
        w.present_call_ns = stats.present_call_ns;
        w.present_cpu_ns = stats.present_cpu_ns;
        w.present_cpu_n = stats.present_cpu_n;
        w.gpu_issued = stats.gpu_issued;
        w.gpu_ready = stats.gpu_ready;
        w.gpu_frame_ns = stats.gpu_frame_ns;
        w.gpu_entity_n = stats.gpu_entity_n;
        w.gpu_entity_ns = stats.gpu_entity_ns;
        w.gpu_bad = stats.gpu_bad;
        w.gpu_unsupported = stats.gpu_unsupported;
        w.event_issued = stats.event_issued;
        w.event_n = stats.event_n;
        w.event_pending = stats.event_pending;
        w.event_later = stats.event_later;
        w.event_poll1 = stats.event_poll1;
        w.event_poll2 = stats.event_poll2;
        w.event_poll3 = stats.event_poll3;
        w.event_pending2 = stats.event_pending2;
        w.event_pending3 = stats.event_pending3;
        w.event_bad = stats.event_bad;
        w.replay_quads = stats.replay_quads;
        w.uv_calls = stats.uv_calls;
        w.uv_hits = stats.uv_hits;
        w.compact_foil = stats.compact_foil;
        w.scratch_batches = stats.scratch_batches;
        w.up_vertices = stats.up_vertices;
        w.up_fallbacks = stats.up_fallbacks;
        w.static_all_draws = stats.static_all_draws;
        w.static_binds = stats.static_binds;
        [w.shelf_resident, w.body_resident, w.item_resident] = stats.resident;
        [w.shelf_eligible, w.body_eligible, w.item_eligible] = stats.eligible;
        [w.shelf_uploaded, w.body_uploaded, w.item_uploaded] = stats.uploaded;
        [w.shelf_draws, w.body_draws, w.item_draws] = stats.draws;
        [w.shelf_vb_ns, w.body_vb_ns, w.item_vb_ns] = stats.submit_ns;
        [w.shelf_sent, _, w.item_sent] = stats.sent;
        [w.shelf_direct, _, w.item_direct] = stats.direct;
        [w.shelf_tested, _, w.item_tested] = stats.tested;
        [w.shelf_skipped, _, w.item_skipped] = stats.skipped;
        [w.shelf_filter_ns, _, w.item_filter_ns] = stats.filter_ns;
        [w.shelf_fallbacks, _, w.item_fallbacks] = stats.fallbacks;
        [w.shelf_joined, _, w.item_joined] = stats.joined;
        [w.shelf_compact, _, w.item_compact] = stats.compact;
        [w.shelf_texture_breaks, _, w.item_texture_breaks] = stats.texture_breaks;
        [w.shelf_origin_breaks, _, w.item_origin_breaks] = stats.origin_breaks;
        [w.shelf_both_breaks, _, w.item_both_breaks] = stats.both_breaks;
        [w.shelf_cross_page, _, w.item_cross_page] = stats.cross_page;
        [w.shelf_packets, _, w.item_packets] = stats.packets;
        w.compact_available = stats.compact_available;
        w.stale_pages = stats.stale_pages;
        w.shared_origin_vertices = stats.shared_origin_vertices;
        w.layout_fallbacks = stats.layout_fallbacks;
        [w.shelf_deferred, w.body_deferred, w.item_deferred] = stats.deferred;
        [w.shelf_restored, w.body_restored, w.item_restored] = stats.restored;
        [
            w.shelf_convert_ns,
            w.body_convert_ns,
            w.item_convert_ns,
            w.painting_convert_ns,
            w.stand_convert_ns,
            w.cart_convert_ns,
            w.live_block_convert_ns,
        ] = stats.convert_ns;
        w.flat_quads = stats.flat_quads;
        w.flat_hits = stats.flat_hits;
        w.static_sections = stats.static_sections;
        w.static_models = stats.static_models;
        w.static_fallback_sections = stats.static_fallback_sections;
        w.static_ranges = stats.static_ranges;
        w.static_draws = stats.static_draws;
        w.static_input = stats.static_input;
        w.static_tested = stats.static_tested;
        w.static_skipped = stats.static_skipped;
        w.static_sent = stats.static_sent;
        [
            _,
            _,
            _,
            _,
            w.stand_flat_hits,
            w.cart_flat_hits,
            w.live_block_flat_hits,
        ] = stats.flat_by_source;
        self.sum.add(*w);
        self.frames += 1;
        self.active = false;
    }
    pub(super) fn flush(&mut self, perf: &mut ClientPerf, now: f64, end: bool) {
        if self.frames > 0 && (end || now - self.last >= 1.) {
            perf.mark(
                now,
                &format!("DX9 scene frames={}{}", self.frames, self.sum.report()),
            );
            self.last = now;
            self.frames = 0;
            self.sum = Work::default();
        }
        if end {
            // Registry ids only. Never include stack tags, player text or names.
            for ((source, item, reason), (n, v)) in self.misses.drain() {
                let id = if item.len() <= 192
                    && item
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.-:/".contains(&c))
                {
                    &*item
                } else {
                    "other"
                };
                perf.mark(
                    now,
                    &format!("DX9 {source}_miss item={id} reason={reason} count={n} vertices={v}"),
                );
            }
            if self.overflow > 0 {
                perf.mark(now, &format!("DX9 item_miss overflow={}", self.overflow));
            }
            self.overflow = 0;
        }
    }
}
impl Game<'_> {
    pub(super) fn record_dx9_scene(&mut self, t: f64) {
        let s = self.dx9_scene.get_mut();
        if s.active
            && self.profile.perf.capturing()
            && let Some(r) = self.renderer.as_ref().filter(|r| r.is_d3d9())
        {
            s.record(r.dx9_item_stats());
            let end = self.profile.perf.window_ends(t);
            s.flush(&mut self.profile.perf, t, end);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_preserves_zeroes_and_counts_drawn_content_separately() {
        let mut scene = Scene::default();
        scene.begin_frame(true);
        scene.current.invisible = 2;
        scene.current.empty_invisible = 1;
        scene.current.items_invisible = 1;
        scene.miss(&Arc::from("minecraft:clock"), "conditional", 36);
        scene.shelf_miss(&Arc::from("minecraft:clock"), "conditional", 48);
        assert_eq!(scene.misses.len(), 2);
        scene.record(ItemBufferStats {
            resident: [12, 0, 40],
            tested: [12, 0, 40],
            sent: [8, 0, 40],
            direct: [8, 0, 0],
            skipped: [4, 0, 0],
            fallbacks: [0, 0, 1],
            filter_ns: [5, 0, 9],
            joined: [2, 0, 4],
            compact: [8, 0, 0],
            texture_breaks: [7, 0, 5],
            origin_breaks: [1, 0, 3],
            both_breaks: [1, 0, 2],
            cross_page: [2, 0, 3],
            packets: [4, 0, 6],
            compact_available: 1,
            shared_origin_vertices: 40,
            stale_pages: 2,
            layout_fallbacks: 0,
            deferred: [36, 20, 28],
            restored: [8, 0, 12],
            convert_ns: [1, 2, 3, 4, 5, 6, 7],
            flat_quads: 54,
            flat_hits: 45,
            flat_by_source: [0, 0, 1, 2, 11, 14, 17],
            ..Default::default()
        });
        scene.begin_frame(true);
        scene.current.bodies = 1;
        scene.record(ItemBufferStats {
            resident: [0, 16, 0],
            ..Default::default()
        });
        let s = scene.sum;
        assert_eq!(
            (
                scene.frames,
                s.invisible,
                s.empty_invisible,
                s.items_invisible
            ),
            (2, 2, 1, 1)
        );
        assert_eq!(
            (
                s.invisible_body_vertices,
                s.bodies,
                s.body_resident,
                s.item_resident
            ),
            (0, 1, 16, 40)
        );
        assert_eq!((s.painting_convert_ns, s.stand_convert_ns), (4, 5));
        assert_eq!((s.uncached, s.uncached_vertices), (1, 36));
        assert_eq!((s.shelf_uncached, s.shelf_uncached_vertices), (1, 48));
        assert_eq!(s.shelf_resident, 12);
        assert_eq!(s.shelf_tested, s.shelf_sent + s.shelf_skipped);
        assert_eq!((s.shelf_direct, s.item_direct), (8, 0));
        assert_eq!((s.item_sent, s.item_skipped, s.item_fallbacks), (40, 0, 1));
        assert_eq!((s.shelf_filter_ns, s.item_filter_ns), (5, 9));
        assert_eq!((s.shelf_joined, s.item_joined), (2, 4));
        assert_eq!((s.shelf_compact, s.item_compact), (8, 0));
        assert_eq!((s.shelf_texture_breaks, s.item_texture_breaks), (7, 5));
        assert_eq!((s.shelf_origin_breaks, s.item_origin_breaks), (1, 3));
        assert_eq!((s.shelf_both_breaks, s.item_both_breaks), (1, 2));
        assert_eq!((s.shelf_cross_page, s.item_cross_page), (2, 3));
        assert_eq!((s.shelf_packets, s.item_packets), (4, 6));
        assert_eq!(
            (
                s.shared_origin_vertices,
                s.stale_pages,
                s.compact_available,
                s.layout_fallbacks
            ),
            (40, 2, 1, 0)
        );
        assert_eq!((s.shelf_deferred, s.shelf_restored), (36, 8));
        assert_eq!((s.flat_quads, s.flat_hits), (54, 45));
        assert_eq!(
            (s.stand_flat_hits, s.cart_flat_hits, s.live_block_flat_hits),
            (11, 14, 17)
        );
        assert_eq!((s.body_deferred, s.body_restored), (20, 0));
        assert_eq!((s.item_deferred, s.item_restored), (28, 12));
        assert_eq!((s.cart_convert_ns, s.live_block_convert_ns), (6, 7));
        assert!(s.report().contains(" invisible_body_vertices=0 "));
    }
}
