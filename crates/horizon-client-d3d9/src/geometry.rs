//! Lossless CPU shadows and quad index batches, independent of COM/Windows.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    /// D3DCOLOR (ARGB).
    pub color: u32,
    pub uv: [f32; 2],
    pub light: [f32; 2],
}

/// Check each draw's quad alignment before allocating a shared transient range.
#[cfg(any(windows, test))]
pub(crate) fn staged_quad_count(slices: &[&[Vertex]], limit: usize) -> Option<usize> {
    let count = slices.iter().try_fold(0usize, |count, vertices| {
        if !vertices.len().is_multiple_of(4) {
            return None;
        }
        count.checked_add(vertices.len()).filter(|&n| n <= limit)
    })?;
    (count != 0).then_some(count)
}

/// A user-memory draw starts at vertex zero and consumes the same INDEX16
/// prefix as the shared IB. Its backing table already reflects the HAL caps.
#[cfg(any(windows, test))]
pub(crate) fn quad_index_prefix(indices: &[u16], vertices: usize) -> Option<&[u16]> {
    if !vertices.is_multiple_of(4) {
        return None;
    }
    indices.get(..(vertices / 4).checked_mul(6)?)
}

/// The shared quad IB starts at zero; its base must include the ring offset,
/// while software VP sees only the drawn subrange, not the whole staged stream.
#[cfg(any(windows, test))]
pub(crate) fn staged_quad_range(
    first: u32,
    count: u32,
    range: std::ops::Range<u32>,
) -> Option<(i32, u32)> {
    if count % 4 != 0
        || range.start > range.end
        || range.end > count
        || range.start % 4 != 0
        || range.end % 4 != 0
    {
        return None;
    }
    let end = first.checked_add(range.end)?;
    if end > i32::MAX as u32 {
        return None;
    }
    Some(((first + range.start) as i32, range.end - range.start))
}

pub struct MeshData {
    bytes: Vec<u8>,
    vertices: usize,
    compressed: bool,
    pending: bool,
    encoding: crate::VertexEncoding,
}
impl MeshData {
    /// Drawable immediately; only the optional lossless storage compression is deferred.
    pub fn pending(vertices: &crate::EncodedVertices) -> Self {
        Self {
            bytes: vertices.bytes().to_vec(),
            vertices: vertices.len(),
            compressed: false,
            pending: true,
            encoding: vertices.encoding(),
        }
    }
    pub fn compression_pending(&self) -> bool {
        self.pending
    }
    pub fn compress_pending(&self, scratch: &mut Vec<u8>) -> Option<Self> {
        self.pending
            .then(|| Self::encode(&self.bytes, self.vertices, self.encoding, scratch))
    }
    pub fn new(vertices: &[Vertex]) -> Self {
        Self::with_scratch(vertices, &mut Vec::new())
    }
    /// Reuse the encoder's temporary storage across a burst of section updates.
    pub fn with_scratch(vertices: &[Vertex], shuffled: &mut Vec<u8>) -> Self {
        let raw: &[u8] = bytemuck::cast_slice(vertices);
        Self::encode(raw, vertices.len(), crate::VertexEncoding::Full, shuffled)
    }
    pub fn from_encoded(vertices: &crate::EncodedVertices, scratch: &mut Vec<u8>) -> Self {
        Self::encode(
            vertices.bytes(),
            vertices.len(),
            vertices.encoding(),
            scratch,
        )
    }
    fn encode(
        raw: &[u8],
        count: usize,
        encoding: crate::VertexEncoding,
        shuffled: &mut Vec<u8>,
    ) -> Self {
        // Vertex deltas have repeated colours/light and short position/UV
        // changes. Byte planes let LZ4 see those runs without losing one bit
        // (including signed zero/NaN payloads). Small blocks bound decode scratch.
        if encoding == crate::VertexEncoding::Full {
            write_full_deltas(raw, shuffled);
        } else {
            shuffled.clear();
            shuffled.extend_from_slice(raw);
            let stride = encoding.stride();
            for i in (stride..shuffled.len()).rev() {
                shuffled[i] ^= shuffled[i - stride];
            }
            shuffle(shuffled, stride, false);
        }
        let compressed = lz4_flex::block::compress(shuffled);
        let use_compressed = compressed.len() < raw.len();
        Self {
            bytes: if use_compressed {
                compressed
            } else {
                raw.to_vec()
            },
            vertices: count,
            compressed: use_compressed,
            pending: false,
            encoding,
        }
    }
    pub fn len(&self) -> usize {
        self.vertices
    }
    pub fn is_empty(&self) -> bool {
        self.vertices == 0
    }
    pub fn bytes(&self) -> u64 {
        self.bytes.len() as u64
    }
    pub fn encoding(&self) -> crate::VertexEncoding {
        self.encoding
    }
    pub fn decode(&self, out: &mut Vec<Vertex>) -> Result<(), String> {
        out.resize(self.vertices, bytemuck::Zeroable::zeroed());
        let stride = self.encoding.stride();
        let dest = &mut bytemuck::cast_slice_mut::<_, u8>(out)[..self.vertices * stride];
        self.decode_bytes(dest, false)?;
        crate::terrain::expand_in_place(self.encoding, out);
        Ok(())
    }
    /// Restore the original GPU layout without expanding/re-encoding its vertices.
    pub(crate) fn decode_bytes(
        &self,
        dest: &mut [u8],
        material_compaction: bool,
    ) -> Result<(), String> {
        let stride = self.encoding.stride();
        if self.vertices.checked_mul(stride) != Some(dest.len()) {
            return Err("D3D9 mesh shadow destination length mismatch".into());
        }
        if self.compressed {
            let n =
                lz4_flex::block::decompress_into(&self.bytes, dest).map_err(|e| e.to_string())?;
            if n != dest.len() {
                return Err("D3D9 mesh shadow length mismatch".into());
            }
            if material_compaction && self.encoding == crate::VertexEncoding::Full {
                restore_full_deltas(dest);
            } else {
                shuffle(dest, stride, true);
                for i in stride..dest.len() {
                    dest[i] ^= dest[i - stride];
                }
            }
        } else {
            dest.copy_from_slice(&self.bytes);
        }
        Ok(())
    }
}

const SHADOW_BLOCK_VERTICES: usize = 16;

fn write_full_deltas(raw: &[u8], shuffled: &mut Vec<u8>) {
    const STRIDE: usize = size_of::<Vertex>();
    const BLOCK_BYTES: usize = STRIDE * SHADOW_BLOCK_VERTICES;
    debug_assert_eq!(raw.len() % STRIDE, 0);
    let mut previous = [0u8; STRIDE];
    shuffled.resize(raw.len(), 0);
    for (input, output) in raw
        .chunks(BLOCK_BYTES)
        .zip(shuffled.chunks_mut(BLOCK_BYTES))
    {
        let count = input.len() / STRIDE;
        // Emit the exact LZ4 input without materializing interleaved deltas.
        // The last original byte in each plane is carried into the next block.
        for (byte, (plane, previous)) in output
            .chunks_exact_mut(count)
            .zip(&mut previous)
            .enumerate()
        {
            for (vertex, delta) in input.chunks_exact(STRIDE).zip(plane) {
                let value = vertex[byte];
                *delta = value ^ *previous;
                *previous = value;
            }
        }
    }
}

fn restore_full_deltas(bytes: &mut [u8]) {
    const STRIDE: usize = size_of::<Vertex>();
    let mut previous = [0u8; STRIDE];
    let mut planes = [0u8; STRIDE * SHADOW_BLOCK_VERTICES];
    for chunk in bytes.chunks_mut(planes.len()) {
        planes[..chunk.len()].copy_from_slice(chunk);
        let count = chunk.len() / STRIDE;
        // Each byte plane is an XOR prefix. Carry the last restored byte
        // into the next block while writing each vertex's original layout.
        for (byte, previous) in previous.iter_mut().enumerate() {
            let start = byte * count;
            for (vertex, &delta) in chunk
                .chunks_exact_mut(STRIDE)
                .zip(&planes[start..start + count])
            {
                *previous ^= delta;
                vertex[byte] = *previous;
            }
        }
    }
}

fn shuffle(bytes: &mut [u8], stride: usize, inverse: bool) {
    match stride {
        20 => shuffle_fixed::<20>(bytes, inverse),
        28 => shuffle_fixed::<28>(bytes, inverse),
        32 => shuffle_fixed::<32>(bytes, inverse),
        _ => unreachable!(),
    }
}
fn shuffle_fixed<const STRIDE: usize>(bytes: &mut [u8], inverse: bool) {
    let mut scratch = [0u8; size_of::<Vertex>() * SHADOW_BLOCK_VERTICES];
    for chunk in bytes.chunks_mut(STRIDE * SHADOW_BLOCK_VERTICES) {
        scratch[..chunk.len()].copy_from_slice(chunk);
        let n = chunk.len() / STRIDE;
        for b in 0..STRIDE {
            for v in 0..n {
                if inverse {
                    chunk[v * STRIDE + b] = scratch[b * n + v];
                } else {
                    chunk[b * n + v] = scratch[v * STRIDE + b];
                }
            }
        }
    }
}

#[derive(Default)]
pub struct IndexBatch {
    indices: Vec<u16>,
    end: u32,
    start: u32,
    windows: Vec<IndexWindow>,
    window_at: usize,
    window_start: u32,
    window_end: u32,
}
#[derive(Clone)]
#[cfg_attr(not(windows), allow(dead_code))] // Native draws consume the recorded bounds.
pub(crate) struct IndexWindow {
    pub first: u32,
    pub count: u32,
    pub start: u32,
    pub end: u32,
}
#[derive(Clone, Copy, Default)]
pub struct IndexSavings {
    pub draws: u32,
    pub extra_vertices: u32,
}
impl IndexBatch {
    pub fn clear(&mut self) {
        self.indices.clear();
        self.end = 0;
        self.start = 0;
        self.windows.clear();
        self.window_at = 0;
        self.window_start = 0;
        self.window_end = 0;
    }
    pub fn append(&mut self, first: u32, count: u32) -> Result<(), String> {
        let end = first
            .checked_add(count)
            .ok_or("D3D9 index range overflow")?;
        if first % 4 != 0 || count % 4 != 0 || end > 65536 {
            return Err("D3D9 invalid quad index range".into());
        }
        if count > 0 {
            self.start = if self.indices.is_empty() {
                first
            } else {
                self.start.min(first)
            };
        }
        if count == 0 {
            return Ok(());
        }
        self.window_start = if self.indices.len() == self.window_at {
            first
        } else {
            self.window_start.min(first)
        };
        self.window_end = self.window_end.max(end);
        for base in (first..end).step_by(4) {
            let b = base as u16;
            self.indices
                .extend_from_slice(&[b, b + 1, b + 2, b, b + 2, b + 3]);
        }
        self.end = self.end.max(end);
        Ok(())
    }
    /// Build a separate tight vertex window for each static entity material
    /// range. Compare every FVF bit, including signed zero and both UV sets.
    /// Called only when constructing a section, never when drawing a frame.
    pub fn shared_entity_vertices<'a>(
        ranges: impl Iterator<Item = &'a [Vertex]>,
    ) -> Option<(Vec<Vertex>, Self)> {
        use std::collections::HashMap;
        let mut seen = HashMap::<[u32; 8], u16>::new();
        let mut vertices = Vec::new();
        let mut batch = Self::default();
        let mut source = 0usize;
        for range in ranges {
            source = source.checked_add(range.len())?;
            if range.is_empty() || !range.len().is_multiple_of(4) || source > 65536 {
                return None;
            }
            seen.clear();
            seen.try_reserve(range.len()).ok()?;
            vertices.try_reserve(range.len()).ok()?;
            batch.indices.try_reserve(range.len() / 4 * 6).ok()?;
            batch.windows.try_reserve(1).ok()?;
            batch.window_start = vertices.len() as u32;
            for quad in range.as_chunks::<4>().0 {
                let [a, b, c, d] = quad.each_ref().map(|v| {
                    *seen.entry(bytemuck::cast(*v)).or_insert_with(|| {
                        let index = vertices.len() as u16;
                        vertices.push(*v);
                        index
                    })
                });
                batch.indices.extend_from_slice(&[a, b, c, a, c, d]);
            }
            batch.window_end = vertices.len() as u32;
            batch.finish_group()?;
        }
        batch.end = vertices.len() as u32;
        (vertices.len() < source).then_some((vertices, batch))
    }
    /// Build ordered windows from canonical solid ranges. Each joined window
    /// can expose at most 1/16 more vertices to software VP than it references.
    pub fn dense_solid(
        &mut self,
        ranges: &[(u32, u32)],
        max_primitives: u32,
        byte_limit: u64,
    ) -> Result<Option<IndexSavings>, String> {
        const MAX_GAP: u32 = 32;
        const MAX_MERGED_WIDTH: u32 = 2048;
        // Allow for binding this IB and restoring the shared quad indices.
        const MIN_SAVED_DRAWS: usize = 3;
        self.clear();
        if ranges.len() <= MIN_SAVED_DRAWS {
            return Ok(None);
        }
        let mut offset = 0;
        let mut extra_vertices = 0;
        for &(first, count) in ranges {
            let Some(end) = first.checked_add(count).filter(|&end| end <= 65536) else {
                return Ok(None);
            };
            if count == 0 || count % 4 != 0 || first % 4 != 0 || count / 2 > max_primitives {
                return Ok(None);
            }
            let index_count = count / 2 * 3;
            let index_start = offset;
            offset += index_count;
            if let Some(window) = self.windows.last_mut() {
                let Some(gap) = first.checked_sub(window.end) else {
                    return Ok(None);
                };
                let selected = (window.count / 3) * 2 + count;
                let width = end - window.start;
                if gap <= MAX_GAP
                    && width <= MAX_MERGED_WIDTH
                    && width - selected <= selected / 16
                    && selected / 2 <= max_primitives
                {
                    window.count += index_count;
                    window.end = end;
                    extra_vertices += gap;
                    continue;
                }
            }
            self.windows.push(IndexWindow {
                first: index_start,
                count: index_count,
                start: first,
                end,
            });
        }
        let draws = ranges.len() - self.windows.len();
        let bytes = u64::from(offset) * 2 + (self.windows.len() * size_of::<IndexWindow>()) as u64;
        if draws < MIN_SAVED_DRAWS || bytes > byte_limit {
            return Ok(None);
        }
        for &(first, count) in ranges {
            self.append(first, count)?;
        }
        self.window_at = self.indices.len();
        self.window_start = 0;
        self.window_end = 0;
        Ok(Some(IndexSavings {
            draws: draws as u32,
            extra_vertices,
        }))
    }
    pub fn indices(&self) -> &[u16] {
        &self.indices
    }
    /// Close one ordered draw range without allocating another index buffer.
    /// Quad order inside a range is retained, including back-to-front sorting.
    pub fn finish_group(&mut self) -> Option<u32> {
        let count = self.indices.len() - self.window_at;
        if count == 0 {
            return None;
        }
        let id = self.windows.len() as u32;
        self.windows.push(IndexWindow {
            first: self.window_at as u32,
            count: count as u32,
            start: self.window_start,
            end: self.window_end,
        });
        self.window_at = self.indices.len();
        self.window_start = 0;
        self.window_end = 0;
        Some(id)
    }
    #[cfg(any(windows, test))]
    pub(crate) fn windows(&self) -> &[IndexWindow] {
        &self.windows
    }
    #[cfg(any(windows, test))]
    pub(crate) fn groups_complete(&self) -> bool {
        self.windows.is_empty() || self.window_at == self.indices.len()
    }
    pub fn start_vertex(&self) -> u32 {
        self.start
    }
    pub fn end_vertex(&self) -> u32 {
        self.end
    }
    pub fn bytes(&self) -> usize {
        self.indices.capacity() * 2 + self.windows.capacity() * size_of::<IndexWindow>()
    }
}

/// Append until full; DISCARD only starts a new allocation, never every draw.
#[derive(Default)]
pub struct Ring {
    cursor: usize,
}
impl Ring {
    pub fn reserve(&mut self, length: usize, capacity: usize) -> Option<(usize, bool)> {
        if length > capacity {
            return None;
        }
        let discard = self.cursor == 0 || length > capacity.saturating_sub(self.cursor);
        let offset = if discard { 0 } else { self.cursor };
        self.cursor = offset + length;
        Some((offset, discard))
    }
    pub fn reset(&mut self) {
        self.cursor = 0;
    }
}

/// Preserve a complete interval: mixing the start of disabled atmospheric fog
/// with the end of distance fog incorrectly fills the whole scene with haze.
pub fn fog_interval(environment: (f32, f32), distance: (f32, f32)) -> (f32, f32) {
    if environment.1 < distance.1 || (environment.1 == distance.1 && environment.0 < distance.0) {
        environment
    } else {
        distance
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn indexed_entity_ranges_replay_the_exact_triangle_stream() {
        use bytemuck::Zeroable;
        let v = Vertex::zeroed();
        let pos = Vertex {
            pos: [-0.0, 0.0, 0.0],
            ..v
        };
        let uv = Vertex {
            uv: [1.0, 0.0],
            ..v
        };
        let light = Vertex {
            light: [0.0, 1.0],
            ..v
        };
        let color = Vertex { color: 123, ..v };
        let nan = Vertex {
            pos: [f32::from_bits(0x7fc0_1234), 0.0, 0.0],
            ..v
        };
        let one = [v, pos, uv, light, v, nan, color, nan];
        let two = [uv, uv, v, v];
        let ranges = [one.as_slice(), two.as_slice()];
        let (vertices, plan) = IndexBatch::shared_entity_vertices(ranges.into_iter()).unwrap();
        assert_eq!(vertices.len(), 8);
        assert_eq!((plan.start_vertex(), plan.end_vertex()), (0, 8));
        assert!(plan.groups_complete());
        let windows = plan.windows();
        assert_eq!((windows[0].start, windows[0].end), (0, 6));
        assert_eq!((windows[1].start, windows[1].end), (6, 8));
        for (range, win) in ranges.into_iter().zip(windows) {
            let original = range
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|q| [q[0], q[1], q[2], q[0], q[2], q[3]])
                .map(bytemuck::cast::<_, [u32; 8]>)
                .collect::<Vec<_>>();
            let replay = plan.indices()[win.first as usize..(win.first + win.count) as usize]
                .iter()
                .map(|&i| bytemuck::cast::<_, [u32; 8]>(vertices[i as usize]))
                .collect::<Vec<_>>();
            assert_eq!(original, replay);
        }
        assert!(IndexBatch::shared_entity_vertices([&one[..4], &one[..4]].into_iter()).is_none());
        assert!(IndexBatch::shared_entity_vertices([&one[..3]].into_iter()).is_none());
    }

    #[test]
    fn indexed_entity_ranges_fit_the_16_bit_address_space() {
        use bytemuck::Zeroable;
        let mut vertices = vec![Vertex::zeroed(); 65536];
        for (i, v) in vertices.iter_mut().enumerate() {
            v.color = i as u32;
        }
        vertices[65535] = vertices[0];
        let (unique, plan) =
            IndexBatch::shared_entity_vertices([vertices.as_slice()].into_iter()).unwrap();
        assert_eq!(unique.len(), 65535);
        assert_eq!(plan.indices().iter().max(), Some(&65534));
        vertices.extend_from_within(..4);
        assert!(IndexBatch::shared_entity_vertices([vertices.as_slice()].into_iter()).is_none());
    }

    #[test]
    fn user_quads_restart_at_zero_and_require_a_complete_index_prefix() {
        let indices = [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
        assert_eq!(quad_index_prefix(&indices, 8), Some(indices.as_slice()));
        assert_eq!(quad_index_prefix(&indices, 4), Some(&indices[..6]));
        assert_eq!(quad_index_prefix(&indices, 0), Some(&indices[..0]));
        assert_eq!(quad_index_prefix(&indices, 6), None);
        assert_eq!(quad_index_prefix(&indices, 12), None);
        assert_eq!(quad_index_prefix(&indices, usize::MAX - 3), None);
    }

    #[test]
    fn staged_quad_slices_require_complete_draws_within_the_ring_limit() {
        use bytemuck::Zeroable;
        let vertices = [Vertex::zeroed(); 12];
        let ordered = [&vertices[..4], &vertices[4..]];
        let count = staged_quad_count(&ordered, 12).unwrap() as u32;
        assert_eq!(staged_quad_range(5, count, 0..4), Some((5, 4)));
        assert_eq!(staged_quad_range(5, count, 4..12), Some((9, 8)));
        assert_eq!(staged_quad_count(&ordered, 8), None);
        // The total is quad-aligned, but the two draw ranges are not.
        assert_eq!(
            staged_quad_count(&[&vertices[..5], &vertices[5..]], 12),
            None
        );
        assert_eq!(staged_quad_count(&[&vertices[..0]], 12), None);
    }

    #[test]
    fn staged_quads_keep_tight_bounds_at_a_non_quad_aligned_ring_offset() {
        // A preceding triangle/line upload can leave a non-quad-aligned base.
        assert_eq!(super::staged_quad_range(5, 20, 4..12), Some((9, 8)));
        assert_eq!(super::staged_quad_range(5, 20, 20..20), Some((25, 0)));
        assert_eq!(super::staged_quad_range(5, 20, 4..24), None);
        assert_eq!(super::staged_quad_range(5, 20, 3..12), None);
        assert_eq!(
            super::staged_quad_range(5, 20, std::ops::Range { start: 12, end: 4 }),
            None
        );
        assert_eq!(super::staged_quad_range(u32::MAX, 4, 0..4), None);
    }
    use super::*;
    #[test]
    fn ordered_groups_preserve_quad_order_and_tight_per_draw_vertex_bounds() {
        let mut batch = IndexBatch::default();
        batch.append(20, 4).unwrap();
        batch.append(8, 4).unwrap();
        assert_eq!(batch.finish_group(), Some(0));
        batch.append(100, 4).unwrap();
        assert!(!batch.groups_complete());
        assert_eq!(batch.finish_group(), Some(1));
        assert!(batch.groups_complete());
        assert_eq!(
            batch.indices(),
            &[
                20, 21, 22, 20, 22, 23, 8, 9, 10, 8, 10, 11, 100, 101, 102, 100, 102, 103
            ]
        );
        assert_eq!(
            batch
                .windows()
                .iter()
                .map(|w| (w.first, w.count, w.start, w.end))
                .collect::<Vec<_>>(),
            [(0, 12, 8, 24), (12, 6, 100, 104)]
        );
        batch.clear();
        batch.append(4, 4).unwrap();
        assert_eq!(batch.finish_group(), Some(0));
        let w = &batch.windows()[0];
        assert_eq!((w.first, w.count, w.start, w.end), (0, 6, 4, 8));
    }
    #[test]
    fn dense_solid_windows_preserve_indices_and_leave_wide_or_sparse_ranges_tight() {
        let ranges = [
            (0, 64),
            (68, 64),
            (136, 64),
            (204, 64),
            (512, 1024),
            (1540, 1024), // Width would exceed 2048.
            (2656, 4),
            (2664, 4), // A four-vertex gap is too sparse for these quads.
            (3000, 512),
            (3548, 512), // A gap larger than 32 breaks the window.
        ];
        let mut baseline = IndexBatch::default();
        for (first, count) in ranges {
            baseline.append(first, count).unwrap();
        }
        let mut dense = IndexBatch::default();
        let savings = dense.dense_solid(&ranges, 32768, 1 << 20).unwrap().unwrap();
        assert!(dense.groups_complete());
        assert_eq!(dense.indices(), baseline.indices());
        assert_eq!((savings.draws, savings.extra_vertices), (3, 12));
        let windows = dense.windows();
        assert_eq!(windows.len(), ranges.len() - 3);
        assert_eq!(
            (windows[0].start, windows[0].end, windows[0].count),
            (0, 268, 384)
        );
        for (window, &(first, count)) in windows[1..].iter().zip(&ranges[4..]) {
            assert_eq!(
                (window.start, window.end, window.count),
                (first, first + count, count / 2 * 3)
            );
        }
        for pair in windows.windows(2) {
            assert_eq!(pair[0].first + pair[0].count, pair[1].first);
        }
    }
    #[test]
    fn dense_solid_declines_when_bounds_caps_or_budget_prevent_savings() {
        let ranges = [(0, 64), (68, 64), (136, 64), (204, 64)];
        let bytes = 256 * 3 + size_of::<IndexWindow>() as u64;
        let mut dense = IndexBatch::default();
        assert!(
            dense
                .dense_solid(&ranges, 128, bytes - 1)
                .unwrap()
                .is_none()
        );
        assert!(dense.dense_solid(&ranges, 127, bytes).unwrap().is_none());
        assert!(
            dense
                .dense_solid(&ranges[..3], 128, bytes)
                .unwrap()
                .is_none()
        );
        let mut overlap = ranges;
        overlap[1].0 = 60;
        assert!(dense.dense_solid(&overlap, 128, bytes).unwrap().is_none());
        assert!(dense.indices().is_empty());
        assert!(dense.dense_solid(&ranges, 128, bytes).unwrap().is_some());
    }
    #[test]
    fn shadows_preserve_every_vertex_bit_and_reuse_decode_storage() {
        let vertices: Vec<_> = (0..4096)
            .map(|i| Vertex {
                pos: [(i % 16) as f32, (i / 16 % 16) as f32, 0.0],
                color: 0xff204080,
                uv: [0.125, 0.25],
                light: [0.03125, 0.96875],
            })
            .collect();
        let mut encoder = Vec::new();
        let data = MeshData::with_scratch(&vertices, &mut encoder);
        assert!(data.bytes() < vertices.len() as u64 * 8);
        let mut decoded = Vec::new();
        data.decode(&mut decoded).unwrap();
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&decoded),
            bytemuck::cast_slice::<_, u8>(&vertices)
        );
        let capacity = decoded.capacity();
        data.decode(&mut decoded).unwrap();
        assert_eq!(decoded.capacity(), capacity);
        let bits = Vertex {
            pos: [f32::from_bits(0x7fc01234), -0.0, f32::INFINITY],
            color: 123,
            uv: [-1.5, 2.0],
            light: [0.0, 1.0],
        };
        let encoder_capacity = encoder.capacity();
        MeshData::with_scratch(&[bits], &mut encoder)
            .decode(&mut decoded)
            .unwrap();
        assert_eq!(encoder.capacity(), encoder_capacity);
        assert_eq!(bytemuck::bytes_of(&decoded[0]), bytemuck::bytes_of(&bits));
        for length in [15, 16, 17, 31, 33] {
            let partial = vec![bits; length];
            MeshData::with_scratch(&partial, &mut encoder)
                .decode(&mut decoded)
                .unwrap();
            assert_eq!(
                bytemuck::cast_slice::<_, u8>(&decoded),
                bytemuck::cast_slice::<_, u8>(&partial)
            );
        }
        MeshData::new(&[]).decode(&mut decoded).unwrap();
        assert!(decoded.is_empty());
    }
    #[test]
    fn full_shadow_encoder_preserves_lz4_input_across_blocks_and_scratch_reuse() {
        const STRIDE: usize = size_of::<Vertex>();
        let mut scratch = Vec::new();
        let mut bits = 0x49ab_8731u32;
        for vertices in [64, 12, 16, 20, 4111, 1, 0, 32] {
            let raw: Vec<_> = (0..vertices * STRIDE)
                .map(|_| {
                    bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (bits >> 24) as u8
                })
                .collect();
            let mut reference = raw.clone();
            for i in (STRIDE..reference.len()).rev() {
                reference[i] ^= reference[i - STRIDE];
            }
            shuffle(&mut reference, STRIDE, false);
            write_full_deltas(&raw, &mut scratch);
            assert_eq!(scratch, reference);
            restore_full_deltas(&mut scratch);
            assert_eq!(scratch, raw);
        }
    }
    #[test]
    fn material_compaction_preserves_shadow_bytes_across_block_boundaries() {
        use crate::{EncodedVertices, VertexEncoding};

        for len in [12, 16, 20, 60, 64, 68, 4100] {
            let vertices: Vec<_> = (0..len)
                .map(|i| Vertex {
                    pos: [(i % 16) as f32, -0.0, f32::from_bits(0x7fc0_0000 | i)],
                    color: 0xff12_3456 ^ i,
                    uv: [0.25, 0.75],
                    light: [0.125, 0.875],
                })
                .collect();
            let source = EncodedVertices::new(&vertices, false);
            let compressed = MeshData::from_encoded(&source, &mut Vec::new());
            assert!(compressed.compressed);
            let mut combined = EncodedVertices::empty(VertexEncoding::Full);
            for shadow in [compressed, MeshData::pending(&source)] {
                combined
                    .append_mesh_for_material_compaction(&shadow)
                    .unwrap();
            }
            let (decoded, raw) = combined.bytes().split_at(source.bytes().len());
            assert_eq!(decoded, source.bytes());
            assert_eq!(raw, source.bytes());
        }
    }
    #[test]
    fn disjoint_visible_quad_ranges_batch_without_drawing_hidden_faces() {
        let mut b = IndexBatch::default();
        b.append(8, 4).unwrap();
        b.append(20, 8).unwrap();
        assert_eq!(
            b.indices(),
            [
                8, 9, 10, 8, 10, 11, 20, 21, 22, 20, 22, 23, 24, 25, 26, 24, 26, 27
            ]
        );
        assert_eq!(b.end_vertex(), 28);
        assert_eq!(b.start_vertex(), 8);
        assert!(b.append(65532, 8).is_err());
        assert!(b.append(2, 4).is_err());
        b.clear();
        assert!(b.indices().is_empty());
        assert_eq!(b.end_vertex(), 0);
    }
    #[test]
    fn stream_ring_appends_and_only_discards_at_wrap() {
        let mut r = Ring::default();
        assert_eq!(r.reserve(4, 16), Some((0, true)));
        assert_eq!(r.reserve(8, 16), Some((4, false)));
        assert_eq!(r.reserve(4, 16), Some((12, false)));
        assert_eq!(r.reserve(4, 16), Some((0, true)));
        assert_eq!(r.reserve(17, 16), None);
        assert_eq!(r.reserve(4, 16), Some((4, false)));
        r.reset();
        assert_eq!(r.reserve(8, 16), Some((0, true)));
    }
    #[test]
    fn distant_atmosphere_does_not_move_near_distance_fog_to_the_camera() {
        assert_eq!(fog_interval((-8.0, 1e9), (230.0, 256.0)), (230.0, 256.0));
        assert_eq!(fog_interval((-8.0, 96.0), (230.0, 256.0)), (-8.0, 96.0));
        assert_eq!(fog_interval((30.0, 180.0), (230.0, 256.0)), (30.0, 180.0));
        assert_eq!(fog_interval((64.0, 256.0), (230.0, 256.0)), (64.0, 256.0));
    }
}

/// Reordering is safe only for disjoint screen bounds; overlapping pages are
/// separated by a painter-order barrier. Same-page primitives retain their order.
#[derive(Default)]
pub struct PaintWindow {
    bounds: Vec<(usize, [f32; 4])>,
}
impl PaintWindow {
    pub fn bytes(&self) -> usize {
        self.bounds.capacity() * size_of::<(usize, [f32; 4])>()
    }
    pub fn clear(&mut self) {
        self.bounds.clear();
    }
    pub fn barrier(&mut self, page: usize, rect: [f32; 4]) -> bool {
        let flush = self.bounds.len() >= 128
            || self.bounds.iter().any(|(p, r)| {
                *p != page && r[0] < rect[2] && rect[0] < r[2] && r[1] < rect[3] && rect[1] < r[3]
            });
        if flush {
            self.bounds.clear();
        }
        if let Some((last_page, last)) = self.bounds.last_mut()
            && *last_page == page
        {
            last[0] = last[0].min(rect[0]);
            last[1] = last[1].min(rect[1]);
            last[2] = last[2].max(rect[2]);
            last[3] = last[3].max(rect[3]);
        } else {
            self.bounds.push((page, rect));
        }
        flush
    }
}

#[cfg(test)]
mod paint_tests {
    use super::*;
    #[test]
    fn independent_glyphs_group_but_overlapping_alpha_keeps_painter_order() {
        let mut window = PaintWindow::default();
        for x in 0..64 {
            assert!(!window.barrier(x % 4, [x as f32 * 2.0, 0.0, x as f32 * 2.0 + 1.0, 1.0]));
        }
        assert!(window.barrier(1, [0.0, 0.0, 1.0, 1.0]));
        assert!(!window.barrier(1, [0.0, 0.0, 1.0, 1.0]));
        assert!(window.barrier(2, [0.0, 0.0, 1.0, 1.0]));
        window.clear();
        for x in 0..10_000 {
            assert!(!window.barrier(1, [x as f32, 0.0, x as f32 + 1.0, 1.0]));
        }
        assert_eq!(window.bounds.len(), 1);
        assert!(window.barrier(2, [1.0, 0.0, 2.0, 1.0]));
    }
    #[test]
    fn reordered_alpha_rectangles_match_the_original_image() {
        let mut seed = 12345u32;
        let mut rects = Vec::new();
        for _ in 0..1000 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let x = seed % 24;
            let y = seed >> 8 & 23;
            let w = (seed >> 16 & 7) + 1;
            rects.push(((seed >> 24) as usize % 4, [x, y, x + w, (y + 3).min(32)]));
        }
        let mut reordered = Vec::new();
        let mut open = Vec::<(usize, Vec<usize>)>::new();
        let mut window = PaintWindow::default();
        let flush = |open: &mut Vec<(usize, Vec<usize>)>, out: &mut Vec<usize>| {
            for (_, indices) in open.drain(..) {
                out.extend(indices);
            }
        };
        for (i, &(page, rect)) in rects.iter().enumerate() {
            if window.barrier(page, rect.map(|v| v as f32)) {
                flush(&mut open, &mut reordered);
            }
            if let Some((_, group)) = open.iter_mut().find(|(p, _)| *p == page) {
                group.push(i);
            } else {
                open.push((page, vec![i]));
            }
        }
        flush(&mut open, &mut reordered);
        let render = |order: Vec<usize>| {
            let mut pixels = vec![[0.0f32; 3]; 32 * 32];
            for i in order {
                let (page, [x0, y0, x1, y1]) = rects[i];
                let color = [page as f32 / 3.0, (i % 7) as f32 / 7.0, 0.25];
                for y in y0..y1 {
                    for x in x0..x1 {
                        for c in 0..3 {
                            let p = &mut pixels[(y * 32 + x) as usize][c];
                            *p = *p * 0.6 + color[c] * 0.4;
                        }
                    }
                }
            }
            pixels
        };
        assert_eq!(render((0..rects.len()).collect()), render(reordered));
    }
}
