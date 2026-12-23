//! Manual DX9 mob A/B. No pose, camera or gameplay changes. An ordinary
//! capture never supplies a probe. The source stream remains authoritative
//! for outlines, culling, resident markers and F3 ownership.
use super::{Mat4, Range, Vec3, Vertex, dx, shelf_buffers::Segments};
use glam::Vec4;
use std::time::Instant;

#[derive(Clone, Copy, Default)]
pub struct MobSample {
    pub size: [u32; 2],
    pub input: usize,
    pub eligible: usize,
    pub unknown: usize,
    pub skipped: usize,
    pub projected: bool,
    pub input_px: u64,
    pub skipped_px: u64,
    pub probe_us: u64,
    pub filter_us: u64,
    pub dynamic_us: u64,
    pub dynamic_draws: u64,
    pub batch_vertices: usize,
    pub encode_us: u64,
    pub times: dx::FinishTimes,
    pub shown: bool,
}

pub(in crate::renderer::legacy) struct Probe {
    skip: bool,
    range: Range<usize>,
    gaps: Vec<Range<usize>>,
    pub(in crate::renderer::legacy) sample: MobSample,
}

impl Probe {
    pub(in crate::renderer::legacy) fn new(
        (skip, project, range): (bool, bool, Range<usize>),
    ) -> Self {
        Self {
            skip,
            range,
            gaps: Vec::new(),
            sample: MobSample {
                projected: project,
                ..Default::default()
            },
        }
    }

    pub(super) fn prepare(
        &mut self,
        input: &[Vertex],
        view_projection: Mat4,
        size: [u32; 2],
        supported: bool,
        mut transparent: impl FnMut([[f32; 2]; 4]) -> Option<bool>,
    ) {
        let s = &mut self.sample;
        s.size = size;
        let Some(vertices) = input
            .get(self.range.clone())
            .filter(|v| self.range.start.is_multiple_of(4) && v.len().is_multiple_of(4))
        else {
            s.projected = false;
            return;
        };
        let quads = vertices.as_chunks::<4>().0;
        s.input = quads.len();
        let offset = self.range.start / 4;
        let start = Instant::now();
        for (i, q) in quads.iter().enumerate() {
            // Only the regular untagged, shaded model state. Keep held items,
            // hurt, glint, beams, translucent passes and special shaders intact.
            if !q.iter().all(|v| v.layer == 0 && v.normal[3] == -127) {
                continue;
            }
            s.eligible += 1;
            if !supported {
                s.unknown += 1;
                continue;
            }
            if self.skip {
                match transparent(q.each_ref().map(|v| v.uv)) {
                    Some(true) => {
                        let at = i + offset;
                        if let Some(gap) = self.gaps.last_mut().filter(|g| g.end == at) {
                            gap.end += 1;
                        } else {
                            self.gaps.push(at..at + 1);
                        }
                        s.skipped += 1;
                    }
                    Some(false) => {}
                    None => s.unknown += 1,
                }
            }
        }
        s.filter_us = start.elapsed().as_micros() as u64;
        // Sample the original geometry on both arms. This diagnostic never
        // decides visibility. Bound its cost without bounding rendered mobs.
        s.projected &= quads.len() <= 2048;
        if s.projected {
            let start = Instant::now();
            let mut gaps = self.gaps.iter().peekable();
            let mut total = 0.0f64;
            let mut removed = 0.0f64;
            for (i, q) in quads.iter().enumerate() {
                let area = screen_fraction(
                    q.each_ref()
                        .map(|v| view_projection * Vec3::from_array(v.pos).extend(1.0)),
                );
                total += area;
                let at = i + offset;
                while gaps.peek().is_some_and(|g| g.end <= at) {
                    gaps.next();
                }
                if gaps.peek().is_some_and(|g| g.contains(&at)) {
                    removed += area;
                }
            }
            let pixels = f64::from(size[0]) * f64::from(size[1]);
            s.input_px = (pixels * total).round() as u64;
            s.skipped_px = (pixels * removed).round() as u64;
            s.probe_us = start.elapsed().as_micros() as u64;
        }
    }

    /// Bound replay and flat-face runs at a removed interval. The existing
    /// batch output can still join equal materials on either side. Ranges are
    /// absolute indices, so following packets never need rebasing.
    pub(super) fn retained(&self, segments: Segments) -> Segments {
        if self.gaps.is_empty() {
            return segments;
        }
        let mut result = Segments::new();
        let mut gaps = self.gaps.iter().peekable();
        for (part, range, packet) in segments {
            if packet.is_some() {
                result.push((part, range, packet));
                continue;
            }
            let mut start = range.start;
            while let Some(gap) = gaps.peek() {
                if gap.start >= range.end {
                    break;
                }
                if start < gap.start {
                    result.push((part, start..gap.start, None));
                }
                start = start.max(gap.end);
                if gap.end > range.end {
                    break;
                }
                gaps.next();
            }
            if start < range.end {
                result.push((part, start..range.end, None));
            }
        }
        result
    }
}

// Clip a convex model face against the actual camera frustum, including when
// it crosses the near plane. Areas include overlap, before depth/alpha tests.
// This is a workload estimate, not a count of hardware pixel shader invocations.
fn screen_fraction(q: [Vec4; 4]) -> f64 {
    let mut p = [Vec4::ZERO; 16];
    let mut tmp = p;
    p[..4].copy_from_slice(&q);
    let mut count = 4;
    for plane in [
        Vec4::Z,
        Vec4::W - Vec4::Z,
        Vec4::W + Vec4::X,
        Vec4::W - Vec4::X,
        Vec4::W + Vec4::Y,
        Vec4::W - Vec4::Y,
    ] {
        let mut prev = p[count - 1];
        let mut d = prev.dot(plane);
        let mut n = 0;
        for &v in &p[..count] {
            let next = v.dot(plane);
            if (next >= 0.) != (d >= 0.) {
                tmp[n] = prev.lerp(v, d / (d - next));
                n += 1;
            }
            if next >= 0. {
                tmp[n] = v;
                n += 1;
            }
            prev = v;
            d = next;
        }
        if n < 3 || n > 10 {
            return 0.;
        }
        std::mem::swap(&mut p, &mut tmp);
        count = n;
    }
    let mut prev = p[count - 1];
    let mut twice_area = 0.0;
    for &v in &p[..count] {
        if !(v.w > 0.) {
            return 0.;
        }
        twice_area += (prev.x * v.y - prev.y * v.x) / (prev.w * v.w);
        prev = v;
    }
    if twice_area.is_finite() {
        f64::from(twice_area.abs().min(8.0)) / 8.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampled_area_is_clipped_and_double_sided() {
        let mut q =
            [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|[x, y]| Vec4::new(x, y, 0.5, 1.));
        assert_eq!(screen_fraction(q), 1.);
        assert_eq!(screen_fraction(q.map(|v| v + Vec4::X)), 0.5);
        assert_eq!(screen_fraction(q.map(|v| v + Vec4::Y * 3.)), 0.);
        q.reverse();
        assert_eq!(screen_fraction(q), 1.);
        assert_eq!(screen_fraction(q.map(|v| v + Vec4::Z * v.x.max(0.))), 0.5);
        assert_eq!(screen_fraction(q.map(|v| -v)), 0.);
    }

    #[test]
    fn only_b_filters_proven_ordinary_faces_inside_the_mob_range() {
        let ordinary = Vertex {
            pos: [0.; 3],
            uv: [0.; 2],
            layer: 0,
            color: u32::MAX,
            light: 0,
            normal: [0, 0, 127, -127],
            glint_uv: [0.; 2],
        };
        let mut vertices = [ordinary; 24];
        vertices[8].layer = 1; // Hurt overlay.
        vertices[15].normal[3] = 0;
        for (skip, supported) in [(false, true), (true, false), (true, true)] {
            let mut probe = Probe::new((skip, false, 4..20));
            let mut calls = 0;
            probe.prepare(&vertices, Mat4::IDENTITY, [100, 100], supported, |_| {
                calls += 1;
                (calls == 1).then_some(true)
            });
            let enabled = skip && supported;
            assert_eq!(calls, if enabled { 2 } else { 0 });
            assert_eq!(probe.sample.input, 4);
            assert_eq!(probe.sample.eligible, 2);
            assert_eq!(probe.sample.skipped, usize::from(enabled));
            if enabled {
                assert_eq!(probe.sample.unknown, 1);
                assert_eq!(probe.gaps.len(), 1);
                assert_eq!(probe.gaps[0], 1..2);
            } else {
                assert!(probe.gaps.is_empty());
            }
        }
    }

    #[test]
    fn retained_order_survives_split_sources_and_packets() {
        let mut b = Probe::new((true, false, 0..48));
        b.gaps = vec![1..3, 5..8, 10..11];
        let segments: Segments = [
            (0, 0..2, None),
            (0, 2..4, None),
            (1, 4..5, Some(3)),
            (2, 5..6, None),
            (2, 6..12, None),
        ]
        .into_iter()
        .collect();
        let expected = [
            (0, 0..1, None),
            (0, 3..4, None),
            (1, 4..5, Some(3)),
            (2, 8..10, None),
            (2, 11..12, None),
        ];
        assert_eq!(&b.retained(segments)[..], &expected);
    }
}
