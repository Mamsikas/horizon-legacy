//! Walk 19. A synchronous rebuild can change visibility or block entities
//! while leaving the region-local vertex payload completely unchanged.
use super::*;

// Source order is logical even when compaction placed slices in different
// material buckets. Reject gaps, overlaps and missing or truncated pages.
fn complete(
    slices: &[GpuSlice],
    count: usize,
    mut capacity: impl FnMut(u64) -> Option<u32>,
) -> bool {
    let mut end = 0;
    for part in slices {
        if part.source.start != end || part.source.is_empty() {
            return false;
        }
        let Some(available) = capacity(part.arena).and_then(|n| n.checked_sub(part.first)) else {
            return false;
        };
        if part.source.end - end > available {
            return false;
        }
        end = part.source.end;
    }
    end != 0 && end as usize == count
}

impl Renderer {
    pub(super) fn reuse_vertices(&mut self, key: SectionKey, next: &dx::EncodedVertices) -> bool {
        if next.is_empty()
            || self.seen_resets != self.device.resets
            || self.device.lost()
            || (self.occlusion.reach().is_some() && !self.occlusion.contains(key))
        {
            return false;
        }
        let (Some(old), Some(s)) = (self.sections.get(&key), &mut self.chunks.frame) else {
            return false;
        };
        if old.gpu.is_empty() {
            return false;
        }

        let cycles = dx::thread_cycles();
        let start = Instant::now();
        let bytes = next.bytes().len() as u64;
        let shadow = &old.vertices;
        s.vb_check_n += 1;
        s.vb_check_bytes += bytes;
        let matched = if shadow.is_compressed() {
            s.vb_check_compressed_n += 1;
            s.vb_check_compressed_bytes += bytes;
            false
        } else if shadow.encoding() != next.encoding() {
            s.vb_check_layout_n += 1;
            false
        } else if !shadow.matches_upload(next) {
            s.vb_check_size_n += u64::from(shadow.len() != next.len());
            self.chunks.changed_meshes += 1;
            // Sample one in sixteen mismatches. The estimate never permits
            // partial reuse and its time is included in the comparison.
            if self.chunks.changed_meshes.is_multiple_of(16) {
                let probe = Instant::now();
                s.vb_probe_n += 1;
                s.vb_probe_bytes += bytes;
                s.vb_probe_equal_edges_bytes += shadow.matching_edge_bytes(next) as u64;
                s.vb_probe_ns += probe.elapsed().as_nanos() as u64;
            }
            false
        } else {
            complete(&old.gpu, next.len(), |id| {
                let arena = self.arenas.get(&id)?;
                (arena.region == region_key(key)
                    && arena.mesh.encoding() == next.encoding()
                    && arena.mesh.resident())
                .then_some(arena.mesh.vertices)
            })
        };
        s.vb_check_ns += start.elapsed().as_nanos() as u64;
        if let (Some(before), Some(after)) = (cycles, dx::thread_cycles()) {
            s.vb_check_cycles += after.saturating_sub(before);
        }
        if matched {
            s.vb_match_n += 1;
            s.vb_match_bytes += bytes;
        }
        matched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_requires_complete_logical_coverage_on_live_pages() {
        let slice = |arena, first, source| GpuSlice {
            arena,
            first,
            source,
        };
        let capacity = |id| (id != 3).then_some(16);
        let mut parts = [slice(1, 12, 0..4), slice(2, 8, 4..12), slice(1, 0, 12..16)];
        assert!(complete(&parts, 16, capacity));
        assert!(!complete(&parts[..2], 16, capacity));
        assert!(!complete(&[], 0, capacity));
        parts[1].arena = 3;
        assert!(!complete(&parts, 16, capacity));
        parts[1] = slice(2, 0, 8..12);
        assert!(!complete(&parts, 16, capacity));
        parts[1] = slice(2, 0, 0..12);
        assert!(!complete(&parts, 16, capacity));
        parts[1] = slice(2, 12, 4..12);
        assert!(!complete(&parts, 16, capacity));
    }
}
