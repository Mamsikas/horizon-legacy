//! Exact reuse of small alpha HUD and depth/scissor inventory ranges. Depth
//! clears stay outside the cache. Pictures/glint/invert retain the normal path;
//! newly present atlas tiles invalidate mappings, pixel-only patches do not.
use super::*;
const CHUNK: usize = 192; // complete triangles
const SLOTS: usize = 128;
const BUDGET: usize = 2 << 20;

#[derive(Clone, Copy)]
pub(super) struct GuiRun<'a> {
    pub source: &'a [crate::hud::HudVertex],
    pub pixels: &'a Pixels,
    pub state: DrawState,
    pub picture: Option<u64>,
    pub cache: bool,
    pub glint_color: u32,
}
#[derive(Default)]
struct Entry {
    source: Vec<crate::hud::HudVertex>,
    state: Option<DrawState>,
    glint_color: u32,
    revision: u64,
    vertices: Vec<dx::Vertex>,
    commands: Vec<GuiCommand>,
    animations: Vec<(usize, usize)>,
    skipped: u64,
}
impl Entry {
    fn bytes(&self) -> usize {
        self.source.capacity() * size_of::<crate::hud::HudVertex>()
            + self.vertices.capacity() * size_of::<dx::Vertex>()
            + self.commands.capacity() * size_of::<GuiCommand>()
            + self.animations.capacity() * size_of::<(usize, usize)>()
    }
}
#[derive(Default)]
pub(in super::super) struct GuiCache {
    entries: Vec<Entry>,
    at: usize,
    retained: usize,
    pub hits: usize,
    pub misses: usize,
    pub skipped: u64,
    skip: bool,
    page: bool,
}
impl GuiCache {
    pub fn invalidate(&mut self) {
        // Keep the backing buffers, but never replay commands or animation
        // dependencies that refer to an old physical page.
        for entry in &mut self.entries {
            entry.state = None;
        }
    }
    pub fn begin(&mut self, skip: bool, page: bool) {
        if (self.skip, self.page) != (skip, page) {
            self.invalidate();
            self.skip = skip;
            self.page = page;
        }
        self.at = 0;
        self.hits = 0;
        self.misses = 0;
        self.skipped = 0;
    }
    pub fn finish(&mut self) {
        self.retained -= self.entries[self.at..]
            .iter()
            .map(Entry::bytes)
            .sum::<usize>();
        self.entries.truncate(self.at);
    }
    pub fn bytes(&self) -> usize {
        self.retained + self.entries.capacity() * size_of::<Entry>()
    }
    pub(super) fn append(
        &mut self,
        run: GuiRun<'_>,
        batches: &mut GuiBatches,
        vertices: &mut Vec<dx::Vertex>,
        commands: &mut Vec<GuiCommand>,
    ) {
        if !run.cache {
            self.skipped += build(
                &run,
                batches,
                vertices,
                commands,
                &mut Vec::new(),
                self.skip,
            );
            return;
        }
        for source in run.source.chunks(CHUNK) {
            let slice = GuiRun { source, ..run };
            if self.at >= SLOTS {
                self.skipped += build(
                    &slice,
                    batches,
                    vertices,
                    commands,
                    &mut Vec::new(),
                    self.skip,
                );
                continue;
            }
            if self.at == self.entries.len() {
                self.entries.push(Entry::default());
            }
            let entry = &mut self.entries[self.at];
            self.at += 1;
            let same = entry.state == Some(run.state)
                && entry.glint_color == run.glint_color
                && entry.revision == run.pixels.revision()
                && bytemuck::cast_slice::<_, u8>(&entry.source)
                    == bytemuck::cast_slice::<_, u8>(source);
            if same {
                self.hits += 1;
                run.pixels.replay_gui(&entry.animations);
            } else {
                self.misses += 1;
                self.retained -= entry.bytes();
                entry.vertices.clear();
                entry.commands.clear();
                entry.animations.clear();
                entry.skipped = build(
                    &slice,
                    batches,
                    &mut entry.vertices,
                    &mut entry.commands,
                    &mut entry.animations,
                    self.skip,
                );
                entry.source.clear();
                entry.source.extend_from_slice(source);
                entry.state = Some(run.state);
                entry.glint_color = run.glint_color;
                entry.revision = run.pixels.revision();
                self.retained += entry.bytes();
            }
            self.skipped += entry.skipped;
            let offset = vertices.len() as u32;
            vertices.extend_from_slice(&entry.vertices);
            for command in &entry.commands {
                match command {
                    GuiCommand::Draw {
                        page,
                        state,
                        picture,
                        range,
                    } => {
                        let range = range.start + offset..range.end + offset;
                        // Chunk boundaries are CPU cache boundaries, not draw barriers.
                        if let Some(GuiCommand::Draw {
                            page: p,
                            state: s,
                            picture: i,
                            range: r,
                        }) = commands.last_mut()
                            && p == page
                            && s == state
                            && i == picture
                            && r.end == range.start
                        {
                            r.end = range.end;
                        } else {
                            commands.push(GuiCommand::Draw {
                                page: *page,
                                state: *state,
                                picture: *picture,
                                range,
                            });
                        }
                    }
                    barrier => commands.push(barrier.clone()),
                }
            }
            // Retain only bounded prepared data; the current frame still draws everything.
            if self.retained > BUDGET {
                self.retained -= entry.bytes();
                *entry = Entry::default();
            }
        }
    }
}
fn build(
    run: &GuiRun<'_>,
    batches: &mut GuiBatches,
    vertices: &mut Vec<dx::Vertex>,
    commands: &mut Vec<GuiCommand>,
    animations: &mut Vec<(usize, usize)>,
    skip: bool,
) -> u64 {
    batches.begin(run.state);
    let mut previous_kind = 0;
    let mut skipped = 0;
    for tri in run.source.chunks_exact(3) {
        let kind = if tri[0].uv[0] < 2.0 {
            0
        } else if tri[0].uv[0] < 4.0 {
            1
        } else {
            2
        };
        if kind != 0 && run.glint_color & 0x00ff_ffff == 0 {
            continue;
        }
        let offset = if kind == 2 {
            4.0
        } else if kind == 1 {
            2.0
        } else {
            0.0
        };
        if kind != previous_kind {
            // A shared atlas page does not make base colour and foil compatible.
            // Preserve their painter order and state across a mixed run.
            batches.flush();
            batches.begin(DrawState {
                glint: kind,
                equal_depth: kind != 0 && run.state.depth_test,
                ..run.state
            });
            previous_kind = kind;
        }
        // Item icons encode a clipped triangle as [a,b,c,c]. Quad expansion
        // leaves [a,c,c] with no coverage. Compare the full vertex exactly.
        if skip && bytemuck::bytes_of(&tri[1]) == bytemuck::bytes_of(&tri[2]) {
            skipped += 1;
            continue;
        }
        let input: [dx::Vertex; 3] = std::array::from_fn(|i| {
            let v = &tri[i];
            dx::Vertex {
                pos: [v.pos[0], v.pos[1], v.depth],
                uv: [v.uv[0] - offset, v.uv[1]],
                color: if kind == 0 {
                    dx::rgba_to_argb(v.color)
                } else {
                    run.glint_color & 0x00ff_ffff | v.color & 0xff00_0000
                },
                light: if kind == 0 { [0.0; 2] } else { v.glint_uv },
            }
        });
        run.pixels
            .gui_polygon(&input, animations, |page, p| batches.push(page, p));
    }
    batches.finish(vertices, commands, run.picture);
    skipped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_triangle_skips_survive_hits_and_invalidate_on_layout_change() {
        let pixels = Pixels::single_slot_fixture();
        let mut cache = GuiCache::default();
        let state = DrawState::default();
        let mut batches = GuiBatches::new(state);
        let corner = |pos| crate::hud::HudVertex {
            pos,
            uv: [0.125, 0.5],
            color: u32::MAX,
            depth: 0.5,
            glint_uv: [0.; 2],
            text: 0,
        };
        let [a, b, c] = [[0., 0.], [4., 0.], [4., 4.]].map(corner);
        let mut source = [a, b, c, a, c, c];
        let mut draw = |cache: &mut GuiCache, skip, page, input: &[crate::hud::HudVertex]| {
            cache.begin(skip, page);
            let mut vertices = Vec::new();
            cache.append(
                GuiRun {
                    source: input,
                    pixels: &pixels,
                    state,
                    picture: None,
                    cache: true,
                    glint_color: 0,
                },
                &mut batches,
                &mut vertices,
                &mut Vec::new(),
            );
            cache.finish();
            (vertices.len(), cache.skipped, cache.hits)
        };
        assert_eq!(draw(&mut cache, false, false, &source), (6, 0, 0));
        assert_eq!(draw(&mut cache, true, false, &source), (3, 1, 0));
        assert_eq!(draw(&mut cache, true, false, &source), (3, 1, 1));
        assert_eq!(draw(&mut cache, true, true, &source), (3, 1, 0));
        cache.invalidate();
        assert_eq!(draw(&mut cache, true, true, &source), (3, 1, 0));
        source[5].glint_uv[0] = -0.0;
        assert_eq!(draw(&mut cache, true, true, &source), (6, 0, 0));
    }
}
