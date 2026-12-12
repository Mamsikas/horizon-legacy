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
    shelf_resident,
    body_convert_ns,
    item_convert_ns,
    painting_convert_ns,
    stand_convert_ns,
);

#[derive(Default)]
pub(super) struct Scene {
    pub(super) active: bool,
    pub(super) ranges: [Range<usize>; 5],
    pub(super) current: Work,
    sum: Work,
    frames: u64,
    last: f64,
    misses: HashMap<(Arc<str>, &'static str), (u64, u64)>,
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
        let key = (item.clone(), reason);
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
        [w.shelf_resident, w.body_resident, w.item_resident] = stats.resident;
        [_, w.body_eligible, w.item_eligible] = stats.eligible;
        [_, w.body_uploaded, w.item_uploaded] = stats.uploaded;
        [_, w.body_draws, w.item_draws] = stats.draws;
        [_, w.body_vb_ns, w.item_vb_ns] = stats.submit_ns;
        [
            _,
            w.body_convert_ns,
            w.item_convert_ns,
            w.painting_convert_ns,
            w.stand_convert_ns,
        ] = stats.convert_ns;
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
            for ((item, reason), (n, v)) in self.misses.drain() {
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
                    &format!("DX9 frame_miss item={id} reason={reason} count={n} vertices={v}"),
                );
            }
            if self.overflow > 0 {
                perf.mark(now, &format!("DX9 frame_miss overflow={}", self.overflow));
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
        scene.record(ItemBufferStats {
            resident: [12, 0, 40],
            convert_ns: [1, 2, 3, 4, 5],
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
        assert!(s.report().contains(" invisible_body_vertices=0 "));
    }
}
