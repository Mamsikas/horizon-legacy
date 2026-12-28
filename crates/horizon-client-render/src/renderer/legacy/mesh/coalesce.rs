//! Coalesce GPU writes, never world edits. Only the CPU shadow installed by
//! apply_converted owns the latest geometry. No timer queue or pinned buffers.
use super::*;

// Experimental guard of one section around the view and five game ticks
// of quiet before the idle worker may prefetch a distant replacement.
pub(in super::super) const GUARD_BLOCKS: f32 = 16.0;
pub(in super::super) const QUIET: Duration = Duration::from_millis(250);

pub(in super::super) struct UploadView {
    pub camera: DVec3,
    pub frustum: Frustum,
}

impl UploadView {
    fn outside(&self, key: SectionKey, min_y: i32, bounds: Option<Bounds>) -> bool {
        let origin = (DVec3::new(
            f64::from(key.0) * 16.,
            f64::from(key.1) * 16. + f64::from(min_y),
            f64::from(key.2) * 16.,
        ) - self.camera)
            .as_vec3();
        let full = Vec3::splat(16.);
        let [lo, hi] = bounds.unwrap_or([Vec3::ZERO, full]);
        if !origin.is_finite() || !lo.is_finite() || !hi.is_finite() || !lo.cmple(hi).all() {
            return false;
        }
        let guard = Vec3::splat(GUARD_BLOCKS);
        !self.frustum.intersects(
            origin + lo.min(Vec3::ZERO) - guard,
            origin + hi.max(full) + guard,
        )
    }
}

impl Renderer {
    // The previous view is just a prediction. prepare_sections always serves
    // the actual visible set before either pass, even after a sudden turn.
    pub(super) fn defer_offscreen(
        &mut self,
        key: SectionKey,
        gpu: &dx::EncodedVertices,
        bounds: Option<Bounds>,
    ) -> bool {
        let Some(view) = &self.chunks.upload_view else {
            return false;
        };
        if self.chunks.frame.is_none() {
            return false;
        }
        let start = Instant::now();
        let skip = self.compactor.is_some()
            && self.occlusion.reach().is_some()
            && gpu.len() <= self.device.max_vertices()
            && self.can_upload(key, gpu, 0)
            && view.outside(key, self.layout.min_y(), bounds);
        let sample = self.chunks.frame.as_mut().unwrap();
        sample.vb_defer_test_ns += start.elapsed().as_nanos() as u64;
        if skip {
            self.sections.get_mut(&key).unwrap().history = chunks::GpuHistory::Deferred(start);
            sample.vb_deferred_n += 1;
            sample.vb_deferred_bytes += gpu.bytes().len() as u64;
            self.chunks.latency.finish(&FxHashSet::default(), sample);
        }
        skip
    }

    pub(super) fn record_superseded(&mut self, old: &Section) {
        if matches!(old.history, chunks::GpuHistory::Deferred(_))
            && let Some(s) = &mut self.chunks.frame
        {
            s.vb_superseded_n += 1;
            s.vb_superseded_bytes +=
                old.vertices.len() as u64 * old.vertices.encoding().stride() as u64;
        }
    }

    // Only the existing idle prefetch scanner observes this grace period.
    // A new revision implicitly cancels its predecessor's grace period.
    pub(super) fn prefetch_ready(
        &self,
        key: SectionKey,
        history: chunks::GpuHistory,
        now: Option<Instant>,
    ) -> bool {
        let (chunks::GpuHistory::Deferred(since), Some(now), Some(view)) =
            (history, now, &self.chunks.upload_view)
        else {
            return true;
        };
        now.duration_since(since) >= QUIET || !view.outside(key, self.layout.min_y(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defer_only_beyond_padded_bounds_relative_to_the_camera() {
        let v = UploadView {
            camera: DVec3::new(-16., 0., 32.),
            frustum: Frustum::boxed(Vec3::ZERO, Vec3::splat(16.)),
        };
        assert!(!v.outside((-1, 4, 2), -64, None));
        assert!(!v.outside((-3, 4, 2), -64, None));
        assert!(v.outside((-4, 4, 2), -64, None));
        assert!(v.outside((-1, 7, 2), -64, None));
        assert!(!v.outside((-4, 4, 2), -64, Some([Vec3::ZERO, Vec3::splat(32.)])));
        assert!(!v.outside((-4, 4, 2), -64, Some([Vec3::NAN; 2])));
        assert!(!v.outside((-4, 4, 2), -64, Some([Vec3::ONE, Vec3::ZERO])));
    }
}
