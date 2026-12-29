//! Exact source checks for recent synchronous edits. Never hold a GPU handle,
//! a worker permit or a recycler buffer. First-time arrivals do not populate this.
use super::*;
use smallvec::SmallVec;

pub(in super::super) const INPUT_LIMIT: usize = 2 << 20;
pub(in super::super) const INPUT_SLOTS: usize = 4;

struct Entry {
    key: SectionKey,
    revision: u64,
    bounds: Option<Bounds>,
    solid_bytes: usize,
    data: Vec<u8>,
}

fn source(mesh: &SectionMesh) -> (&[u8], &[u8]) {
    // TerrainVertex is Pod. Include every position bit, layer, UV, light
    // and color, and compare the two passes separately even at equal size.
    (
        bytemuck::cast_slice(&mesh.solid),
        bytemuck::cast_slice(&mesh.translucent),
    )
}

#[derive(Default)]
pub(in super::super) struct RecentInputs {
    // Least recently used first. Linear search is bounded by INPUT_SLOTS.
    entries: SmallVec<[Entry; INPUT_SLOTS]>,
}

impl RecentInputs {
    pub(in super::super) fn bytes(&self) -> usize {
        self.entries.iter().map(|e| e.data.capacity()).sum()
    }

    pub(in super::super) fn forget(&mut self, columns: &FxHashSet<(i32, i32)>) {
        if !columns.is_empty() {
            self.entries
                .retain(|e| !columns.contains(&(e.key.0, e.key.2)));
        }
    }

    fn matches(
        &mut self,
        key: SectionKey,
        revision: u64,
        mesh: &SectionMesh,
        sample: &mut chunks::Sample,
    ) -> bool {
        let Some(i) = self
            .entries
            .iter()
            .position(|e| e.key == key && e.revision == revision)
        else {
            return false;
        };
        sample.input_hot_n += 1;
        let e = &self.entries[i];
        let (solid, alpha) = source(mesh);
        if e.bounds != mesh.bounds
            || e.solid_bytes != solid.len()
            || e.data.len() != solid.len() + alpha.len()
        {
            return false;
        }
        sample.input_compare_n += 1;
        if e.data.split_at(e.solid_bytes) != (solid, alpha) {
            return false;
        }
        self.entries[i..].rotate_left(1);
        true
    }

    fn remember(
        &mut self,
        key: SectionKey,
        revision: u64,
        mesh: &SectionMesh,
        sample: &mut chunks::Sample,
    ) {
        let (solid, alpha) = source(mesh);
        let bytes = solid.len() + alpha.len();
        let mut slot = self
            .entries
            .iter()
            .position(|e| e.key == key)
            .map(|i| self.entries.remove(i));
        if bytes > INPUT_LIMIT {
            sample.input_bypass_n += 1;
            return;
        }
        // Recycle the old allocation for updates and evictions. Drop older
        // snapshots before growing. The charge includes spare capacity.
        while self.entries.len() == INPUT_SLOTS || self.bytes() + bytes > INPUT_LIMIT {
            let old = self.entries.remove(0);
            if slot.is_none() {
                slot = Some(old);
            }
            sample.input_evict_n += 1;
        }
        let free = INPUT_LIMIT - self.bytes();
        let mut data = slot.map(|e| e.data).unwrap_or_default();
        if data.capacity() > free || data.capacity() < bytes {
            data = Vec::new();
        }
        data.clear();
        if data.try_reserve_exact(bytes).is_err() || data.capacity() > free {
            sample.input_bypass_n += 1;
            return;
        }
        data.extend_from_slice(solid);
        data.extend_from_slice(alpha);
        self.entries.push(Entry {
            key,
            revision,
            bounds: mesh.bounds,
            solid_bytes: solid.len(),
            data,
        });
        sample.input_saved_bytes += bytes as u64;
        sample.input_peak_bytes = sample.input_peak_bytes.max(self.bytes() as u64);
    }
}

impl Renderer {
    pub(super) fn unchanged_input(&mut self, key: SectionKey, mesh: &SectionMesh) -> bool {
        let Some(sample) = &mut self.chunks.frame else {
            return false;
        };
        let bytes =
            ((mesh.solid.len() + mesh.translucent.len()) * size_of::<TerrainVertex>()) as u64;
        sample.input_n += 1;
        sample.input_bytes += bytes;
        if !self.chunks.check_inputs {
            return false;
        }
        let started = Instant::now();
        let same = self.sections.get(&key).is_some_and(|section| {
            section.sides == mesh.sides
                && section.blocks == mesh.block_entities
                && self
                    .chunks
                    .inputs
                    .matches(key, section.revision, mesh, sample)
        });
        if same {
            // Keep geometry identity for compaction, retained shadows and TS.
            // Refresh the block-entity snapshot and portal graph even on hits.
            self.revision = self.revision.wrapping_add(1);
            let section = self.sections.get_mut(&key).unwrap();
            section.block_entity_revision = self.revision;
            self.occlusion.set(key, mesh.visibility);
            sample.input_hit_n += 1;
            sample.input_hit_bytes += bytes;
            sample.input_hit_resident_n += u64::from(!section.gpu.is_empty());
            sample.sync += 1;
            sample.sync_existing_n += 1;
            self.chunks.latency.sync_update(key, sample);
            let _ = self.chunks.latency.delivered(key, sample, false);
        }
        sample.input_check_ns += started.elapsed().as_nanos() as u64;
        same
    }

    pub(super) fn remember_input(&mut self, key: SectionKey, mesh: &SectionMesh) {
        let Some(sample) = &mut self.chunks.frame else {
            return;
        };
        let started = Instant::now();
        self.chunks
            .inputs
            .remember(key, self.sections[&key].revision, mesh, sample);
        sample.input_save_ns += started.elapsed().as_nanos() as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(n: usize) -> SectionMesh {
        let vertex = TerrainVertex::new([0., 0., 1.], [0., 1.], 3, 0xff00ff00, 12);
        SectionMesh {
            solid: vec![vertex; n],
            translucent: vec![vertex; 4],
            ..Default::default()
        }
    }

    #[test]
    fn exact_source_includes_the_split_and_revision() {
        let mut cache = RecentInputs::default();
        let mut sample = chunks::Sample::default();
        let key = (-3, 5, 6);
        let mut mesh = input(12);
        cache.remember(key, 8, &mesh, &mut sample);
        assert!(cache.matches(key, 8, &mesh, &mut sample));
        assert!(!cache.matches(key, 9, &mesh, &mut sample));
        assert!(!cache.matches((1, 5, 6), 8, &mesh, &mut sample));
        mesh.solid[1].light ^= 1;
        assert!(!cache.matches(key, 8, &mesh, &mut sample));
        mesh.solid[1].light ^= 1;
        mesh.translucent[3].pos[0] = -0.;
        assert!(!cache.matches(key, 8, &mesh, &mut sample));
        mesh.translucent[3].pos[0] = 0.;
        mesh.bounds = Some([Vec3::ZERO, Vec3::ONE]);
        assert!(!cache.matches(key, 8, &mesh, &mut sample));
        mesh.bounds = None;
        mesh.translucent.extend(mesh.solid.drain(8..));
        assert!(!cache.matches(key, 8, &mesh, &mut sample));
        cache.remember(key, 9, &mesh, &mut sample);
        assert_eq!(cache.entries.len(), 1);
        assert!(cache.matches(key, 9, &mesh, &mut sample));
        cache.forget(&[(-3, 6)].into_iter().collect());
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn limits_charge_capacity_and_evict_cold_edits() {
        let mut cache = RecentInputs::default();
        let mut sample = chunks::Sample::default();
        let mesh = input(12);
        for i in 0..INPUT_SLOTS {
            cache.remember((0, i as i32, 0), 0, &mesh, &mut sample);
        }
        assert!(cache.matches((0, 0, 0), 0, &mesh, &mut sample));
        cache.remember((1, 0, 0), 0, &mesh, &mut sample);
        assert!(!cache.matches((0, 1, 0), 0, &mesh, &mut sample));
        assert!(cache.matches((0, 0, 0), 0, &mesh, &mut sample));
        let large = input(INPUT_LIMIT / size_of::<TerrainVertex>() / 2);
        for i in 0..5 {
            cache.remember((i, 0, 0), 1, &large, &mut sample);
            assert!(cache.bytes() <= INPUT_LIMIT);
            assert!(cache.matches((i, 0, 0), 1, &large, &mut sample));
        }
        assert_eq!(cache.entries.len(), 1);
        let oversized = input(INPUT_LIMIT / size_of::<TerrainVertex>() + 1);
        cache.remember((4, 0, 0), 2, &oversized, &mut sample);
        assert_eq!(sample.input_bypass_n, 1);
        assert!(cache.entries.is_empty());
    }
}
