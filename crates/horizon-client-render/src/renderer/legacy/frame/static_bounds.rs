//! Trim only the two ends of a cached material range. The middle stays a single
//! draw even when its visible quads are interleaved with off-screen geometry.
use super::*;
use mesh::Bounds;

const GROUP_VERTICES: usize = 128;

pub(super) fn groups(vertices: usize) -> usize {
    vertices.div_ceil(GROUP_VERTICES)
}

pub(super) fn collect(batches: &[Batch], room: usize) -> Box<[Bounds]> {
    let count: usize = batches.iter().map(|b| groups(b.vertices.len())).sum();
    let mut boxes = Vec::new();
    if count > room / size_of::<Bounds>() || boxes.try_reserve_exact(count).is_err() {
        return Box::default();
    }
    for batch in batches {
        boxes.extend(
            batch
                .vertices
                .chunks(GROUP_VERTICES)
                .map(|group| mesh::convert::position_bounds(group, Vec3::ZERO)),
        );
    }
    boxes.into_boxed_slice()
}

pub(super) fn trim(
    range: Range<u32>,
    groups: &[Bounds],
    frustum: &Frustum,
    origin: Vec3,
    tested: &mut u64,
) -> Range<u32> {
    if groups.is_empty() {
        return range;
    }
    let clipper = solid_cache::Clipper::new(frustum, origin);
    let window = solid_cache::cluster_window_by(
        groups,
        range.end - range.start,
        GROUP_VERTICES as u32,
        |bounds| {
            *tested += 1;
            !clipper.outside(bounds)
        },
    );
    range.start + window.start..range.start + window.end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_keeps_visible_middle_gaps_and_partial_quad_groups() {
        let frustum = Frustum::boxed(Vec3::splat(-1.), Vec3::ONE);
        let offset = Vec3::new(-8., 0., 0.);
        let boxes = |xs: &[f32]| xs.iter().map(|&x| [Vec3::X * x; 2]).collect::<Vec<_>>();
        let range = 12..536;
        let test = |xs: &[f32]| trim(range.clone(), &boxes(xs), &frustum, offset, &mut 0);
        assert_eq!(test(&[0., 8., 0., 8., 16.]), 140..524);
        assert_eq!(test(&[0., 0., 0., 0., 8.]), 524..536);
        assert_eq!(test(&[0., 0., 0., 0., 0.]), 12..12);
        assert_eq!(test(&[]), range);
        assert_eq!(test(&[f32::NAN, 0., 0., 0., 9.01]), range);
    }
}
