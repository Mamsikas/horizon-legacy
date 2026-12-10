//! Short, byte-identical stretches of the dynamic entity stream can reuse their
//! converted vertices. The enclosing live face still selects today's draw state.
use super::*;

const FACES: usize = 8;

pub(super) struct Block {
    input: [[Vertex; 4]; FACES],
    output: [dx::Vertex; 4 * FACES],
    nether: bool,
    tile: FaceTile,
}

#[derive(Default)]
pub(super) struct Blocks {
    pub(super) slots: Vec<Option<Block>>,
    revision: u64,
    frame: usize,
}

impl FaceCache {
    pub(in crate::renderer::legacy) fn prepare_blocks(
        &mut self,
        history_len: usize,
        revision: u64,
    ) {
        if self.blocks.revision != revision {
            self.blocks.slots.clear();
            self.blocks.revision = revision;
        }
        self.blocks.frame = self.blocks.frame.wrapping_add(1);
        let slots = &mut self.blocks.slots;
        let needed = history_len.min(MAX_HISTORY) / FACES;
        if needed > slots.len() && slots.try_reserve_exact(needed - slots.len()).is_ok() {
            slots.resize_with(needed, || None);
        }
    }

    pub(in crate::renderer::legacy) fn release_blocks(&mut self) {
        self.blocks = Blocks::default();
    }

    pub(in crate::renderer::legacy) fn append_blocks(
        &mut self,
        start: usize,
        tail: &[[Vertex; 4]],
        lead: &Vertex,
        nether: bool,
        pixels: atlas::PixelView<'_>,
        batch: &mut Batch,
        stats: &mut HistoryStats,
    ) -> usize {
        let mut total = 0;
        while total < tail.len() {
            let ordinal = start + total;
            let index = ordinal / FACES;
            let rest = &tail[total..];
            if index >= self.blocks.slots.len() {
                total += self.append_history(ordinal, rest, lead, nether, pixels, batch, stats);
                break;
            }
            // The prefix up to the next boundary and any short suffix use
            // ordinary history. A mismatch ends the run at that exact face.
            let n = (FACES - ordinal % FACES).min(rest.len());
            let chunk = &rest[..n];
            if n == FACES
                && let Some(saved) = &self.blocks.slots[index]
            {
                stats.block_probes += 1;
                if saved.nether == nether
                    && saved.tile.page == batch.page
                    && chunk[0][0].layer as u16 == lead.layer as u16
                    && chunk[0][0].normal[3] == lead.normal[3]
                    && bytemuck::cast_slice::<_, u8>(chunk) == bytemuck::bytes_of(&saved.input)
                    && pixels.touch_face_tile(saved.tile)
                {
                    batch.vertices.extend_from_slice(&saved.output);
                    stats.block_faces += FACES as u64;
                    total += FACES;
                    continue;
                }
            }

            let offset = batch.vertices.len();
            let count = self.append_history(ordinal, chunk, lead, nether, pixels, batch, stats);
            total += count;
            if count != n {
                break;
            }
            // Refresh a moving block at most once per eight base passes. A new
            // slot can be populated immediately. All other poses use live data.
            if n == FACES
                && (self.blocks.slots[index].is_none() || self.blocks.frame % 8 == index % 8)
            {
                let entries = &self.history[ordinal..ordinal + n];
                let tile = entries[0].as_ref().unwrap().tile;
                if entries
                    .iter()
                    .all(|entry| entry.as_ref().is_some_and(|face| face.tile == tile))
                {
                    self.blocks.slots[index] = Some(Block {
                        input: chunk.try_into().unwrap(),
                        output: batch.vertices[offset..].try_into().unwrap(),
                        nether,
                        tile,
                    });
                    stats.block_stores += 1;
                }
            }
        }
        stats.finish_run(total);
        total
    }
}
