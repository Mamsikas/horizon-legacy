//! Read-only explanation of the ee5 INDEX16 planner on the actual converted
//! section. Run only during the first entity-benchmark warm-up.
use super::{IndexBatch, Vertex};

#[derive(Debug)]
pub struct Audit {
    pub source: usize,
    pub positions: usize,
    pub position_uv: usize,
    pub position_uv_color: usize,
    pub full: usize,
    pub section_full: usize,
    pub upload_bytes: usize,
    pub retained_bytes: usize,
    pub decision: &'static str,
}

fn distinct(keys: &[[u32; 8]], fields: usize) -> usize {
    usize::from(!keys.is_empty())
        + keys
            .windows(2)
            .filter(|w| w[0][..fields] != w[1][..fields])
            .count()
}

pub fn inspect<'a>(
    ranges: impl Iterator<Item = &'a [Vertex]>,
    upload_room: usize,
    storage_room: usize,
) -> Result<Audit, &'static str> {
    let mut keys = Vec::<[u32; 8]>::new();
    let mut plan = IndexBatch::default();
    let mut totals = [0; 4];
    for range in ranges {
        if range.is_empty() {
            return Err("empty_range");
        }
        if !range.len().is_multiple_of(4) {
            return Err("incomplete_quad");
        }
        if range.len() > 65536 - keys.len() {
            return Err("index16_limit");
        }
        let start = keys.len();
        keys.try_reserve(range.len())
            .map_err(|_| "audit_allocation_failed")?;
        for v in range {
            let [x, y, z] = v.pos.map(f32::to_bits);
            let [u, t] = v.uv.map(f32::to_bits);
            let [light_u, light_v] = v.light.map(f32::to_bits);
            keys.push([x, y, z, u, t, v.color, light_u, light_v]);
        }
        let group = &mut keys[start..];
        group.sort_unstable();
        for (total, fields) in totals.iter_mut().zip([3, 5, 6, 8]) {
            *total += distinct(group, fields);
        }
        // Match the ee5 capacity growth used by its storage budget check.
        // Only lengths matter. These indices are never submitted to DX9.
        let n = range.len() / 4 * 6;
        plan.indices
            .try_reserve(n)
            .map_err(|_| "audit_allocation_failed")?;
        plan.windows
            .try_reserve(1)
            .map_err(|_| "audit_allocation_failed")?;
        plan.indices.resize(plan.indices.len() + n, 0);
        plan.finish_group();
    }
    if keys.is_empty() {
        return Err("empty_section");
    }
    keys.sort_unstable();
    let [positions, position_uv, position_uv_color, full] = totals;
    let vb = full * size_of::<Vertex>();
    let upload_bytes = vb + std::mem::size_of_val(plan.indices());
    let retained_bytes = vb + plan.bytes();
    let decision = if full == keys.len() {
        "no_duplicates_in_range"
    } else {
        match (upload_bytes > upload_room, retained_bytes > storage_room) {
            (false, false) => "eligible",
            (true, false) => "upload_limit",
            (false, true) => "storage_limit",
            (true, true) => "upload_and_storage_limits",
        }
    };
    Ok(Audit {
        source: keys.len(),
        positions,
        position_uv,
        position_uv_color,
        full,
        section_full: distinct(&keys, 8),
        upload_bytes,
        retained_bytes,
        decision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::Zeroable;
    #[test]
    fn identifies_seams_color_light_material_boundaries_and_limits() {
        let a = Vertex::zeroed();
        let uv = Vertex { uv: [-0., 0.], ..a };
        let c = Vertex { color: 1, ..uv };
        let d = Vertex {
            light: [0., 1.],
            ..c
        };
        let unique = [a, uv, c, d];
        let ranges = [unique.as_slice(), unique.as_slice()];
        let report = inspect(ranges.into_iter(), 1024, 1024).unwrap();
        assert_eq!(report.decision, "no_duplicates_in_range");
        assert_eq!(
            [
                report.source,
                report.positions,
                report.position_uv,
                report.position_uv_color,
                report.full,
                report.section_full
            ],
            [8, 2, 4, 6, 8, 4]
        );
        let shared = [a, a, c, d];
        let run =
            |upload, storage| inspect([shared.as_slice()].into_iter(), upload, storage).unwrap();
        let good = run(1024, 1024);
        assert_eq!(good.decision, "eligible");
        assert_eq!((good.full, good.upload_bytes), (3, 108));
        assert_eq!(
            run(good.upload_bytes, good.retained_bytes).decision,
            "eligible"
        );
        assert_eq!(run(0, 1024).decision, "upload_limit");
        assert_eq!(run(1024, 0).decision, "storage_limit");
        assert_eq!(run(0, 0).decision, "upload_and_storage_limits");
        assert_eq!(
            inspect([&shared[..0]].into_iter(), 0, 0).unwrap_err(),
            "empty_range"
        );
        assert_eq!(
            inspect([&shared[..3]].into_iter(), 0, 0).unwrap_err(),
            "incomplete_quad"
        );
    }
}
