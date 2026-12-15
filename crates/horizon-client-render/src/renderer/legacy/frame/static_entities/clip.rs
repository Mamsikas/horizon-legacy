//! SWVP section draws can include an entire row of containers because
//! one model is in view. Bound the final, post-atlas quads in buffer order.
use super::{Frustum, Vec3, dx};

const GROUP: u32 = 24;
const SPLIT: u32 = 144;
type Bounds = [Vec3; 2];

pub(super) fn build(vertices: &[dx::Vertex], budget: usize) -> Box<[Bounds]> {
    let n = vertices.len().div_ceil(GROUP as usize);
    let mut groups = Vec::new();
    if n > budget / size_of::<Bounds>() || groups.try_reserve_exact(n).is_err() {
        return Box::default();
    }
    for chunk in vertices.chunks(GROUP as usize) {
        let mut lo = Vec3::MAX;
        let mut hi = Vec3::MIN;
        for v in chunk {
            let p = Vec3::from(v.pos);
            if !p.is_finite() || p.abs().max_element() > 128. {
                return Box::default();
            }
            lo = lo.min(p);
            hi = hi.max(p);
        }
        groups.push([lo, hi]);
    }
    groups.into_boxed_slice()
}

/// Tight bound of the submitted section, computed once per mesh revision.
/// A single containment test can accept hundreds of groups in a warehouse.
pub(super) fn envelope(groups: &[Bounds]) -> Option<Bounds> {
    if groups.len() < 8 {
        return None;
    }
    groups
        .iter()
        .copied()
        .reduce(|[lo, hi], [a, b]| [lo.min(a), hi.max(b)])
}

pub(super) fn fully_inside(bounds: Option<Bounds>, frustum: &Frustum, origin: Vec3) -> bool {
    bounds.is_some_and(|[lo, hi]| frustum.contains(origin + lo, origin + hi))
}

/// A group crossing a material boundary bounds both pieces. Clip only the
/// part belonging to this draw. Trim ends freely and bridge short holes.
pub(super) fn visit<E>(
    groups: &[Bounds],
    frustum: &Frustum,
    origin: Vec3,
    first: u32,
    count: u32,
    mut draw: impl FnMut(u32, u32) -> Result<(), E>,
) -> Result<(), E> {
    let end = first + count;
    if groups.len() < end.div_ceil(GROUP) as usize
        || !origin.is_finite()
        || origin.abs().max_element() > 512.
    {
        return draw(first, count);
    }
    let pad = Vec3::splat(1. / 32.);
    let min = origin - pad;
    let max = origin + pad;
    let mut start = None;
    let mut through = first;
    for i in first / GROUP..end.div_ceil(GROUP) {
        let [lo, hi] = groups[i as usize];
        if !frustum.intersects(min + lo, max + hi) {
            continue;
        }
        let at = first.max(i * GROUP);
        if let Some(from) = start
            && at - through >= SPLIT
        {
            draw(from, through - from)?;
            start = None;
        }
        start.get_or_insert(at);
        through = end.min((i + 1) * GROUP);
    }
    if let Some(from) = start {
        draw(from, through - from)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(groups: &[Bounds], shift: Vec3, first: u32, len: u32) -> Vec<(u32, u32)> {
        let mut runs = Vec::new();
        visit(
            groups,
            &Frustum::boxed(-Vec3::ONE, Vec3::ONE),
            shift,
            first,
            len,
            |at, count| {
                runs.push((at, count));
                Ok::<_, ()>(())
            },
        )
        .unwrap();
        runs
    }

    #[test]
    fn whole_section_rechecks_current_eye_and_covers_the_last_group() {
        let view = Frustum::boxed(-Vec3::ONE, Vec3::ONE);
        let mut groups = [[-Vec3::splat(0.5), Vec3::splat(0.5)]; 32];
        let within = envelope(&groups);
        assert!(fully_inside(within, &view, Vec3::ZERO));
        assert!(!fully_inside(within, &view, Vec3::X));
        assert!(!fully_inside(within, &view, Vec3::NAN));
        assert!(!fully_inside(envelope(&[]), &view, Vec3::ZERO));
        groups[31] = [Vec3::X * 3., Vec3::X * 4.];
        assert!(!fully_inside(envelope(&groups), &view, Vec3::ZERO));
        assert_eq!(runs(&groups, Vec3::ZERO, 0, 768), [(0, 744)]);
    }

    #[test]
    fn trim_preserves_material_boundaries_and_short_gaps() {
        let inside = [Vec3::ZERO; 2];
        let outside = [Vec3::X * 4.; 2];
        let mut groups = [outside; 12];
        for i in [1, 3, 10] {
            groups[i] = inside;
        }
        assert_eq!(runs(&groups, Vec3::ZERO, 0, 288), [(24, 72), (240, 24)]);
        assert_eq!(runs(&groups, Vec3::ZERO, 28, 220), [(28, 68), (240, 8)]);
        assert_eq!(runs(&groups, Vec3::ZERO, 0, 20), []);
        assert_eq!(runs(&groups, -Vec3::X * 4., 0, 20), [(0, 20)]);
        assert_eq!(runs(&groups, Vec3::X * 1.01, 28, 4), [(28, 4)]);
        assert_eq!(runs(&groups, Vec3::NAN, 28, 220), [(28, 220)]);
        assert_eq!(runs(&[], Vec3::ZERO, 28, 220), [(28, 220)]);
    }

    #[test]
    fn partial_group_includes_last_corner_and_bad_input_keeps_full_draw() {
        let mut v = vec![
            dx::Vertex {
                pos: [8.; 3],
                color: 0,
                light: [0.; 2],
                uv: [0.; 2]
            };
            28
        ];
        v[27].pos = [0.; 3];
        let groups = build(&v, 4096);
        assert_eq!(runs(&groups, Vec3::ZERO, 0, 28), [(24, 4)]);
        assert!(build(&v, 0).is_empty());
        v[27].pos[0] = f32::NAN;
        assert!(build(&v, 4096).is_empty());
    }
}
