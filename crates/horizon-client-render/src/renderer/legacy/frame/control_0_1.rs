//! DX9 0.1 control, from e976bb861b.
//! Keep the common boat depth fix in both arms. Compiled only for the single-executable regression benchmark.
use super::*;

fn batch(
    out: &mut Vec<Batch>,
    page: usize,
    state: DrawState,
    poly: &[dx::Vertex],
    as_triangles: bool,
) {
    if out
        .last()
        .is_none_or(|b| b.page != page || b.state != state || b.beam_v.is_some())
    {
        out.push(Batch {
            page,
            state,
            vertices: Vec::new(),
            beam_v: None,
        });
    }
    if let Some(b) = out.last_mut() {
        if as_triangles {
            atlas::triangles(poly, &mut b.vertices);
        } else {
            atlas::quads(poly, &mut b.vertices);
        }
    }
}

fn draw_pixels(
    device: &mut dx::Device,
    pixels: atlas::PixelView<'_>,
    lightmap: &dx::Texture,
    batches: &[Batch],
    triangles: bool,
) -> Result<()> {
    pixels.prepare(device)?;
    let mut textures = pixels.draw_textures();
    for b in batches {
        if let Some([origin, height]) = b.beam_v {
            drop(textures);
            let quad = b.vertices.as_slice().try_into()?;
            let mut strips = Vec::new();
            let mut bands = 0;
            beam_bands(quad, 1, |poly, band| {
                for vertex in poly.iter_mut() {
                    vertex.uv[1] = origin + (vertex.uv[1] - band) * height;
                }
                pixels
                    .reference_polygon(poly, |page, p| batch(&mut strips, page, b.state, p, false));
                bands += 1;
                if bands == 16 {
                    // Bound scratch space, keeping these strips in the original draw order.
                    draw_pixels(device, pixels, lightmap, &strips, false)?;
                    strips.clear();
                    bands = 0;
                }
                Ok(())
            })?;
            if !strips.is_empty() {
                draw_pixels(device, pixels, lightmap, &strips, false)?;
            }
            textures = pixels.draw_textures();
            continue;
        }
        let Some(texture) = textures.get(b.page) else {
            continue;
        };
        device.state(b.state, texture, Some(lightmap))?;
        if triangles {
            device.draw_triangles(&b.vertices)?;
        } else {
            device.draw_transient(&b.vertices)?;
        }
    }
    Ok(())
}

impl Renderer {
    pub(super) fn reference_entity_batches(
        &mut self,
        frame: &Frame,
        input: &[Vertex],
        fog: Option<dx::Fog>,
        phase: u8,
        compact: bool,
    ) -> Result<EntityBatches> {
        let pixels = self.hud.atlas.entity_or_main(compact);
        if phase == 0 {
            self.water_mask.clear();
        }
        let mut batches = Vec::new();
        let mut sprite_batches = Vec::new();
        let mut glints = Vec::new();
        let mut armor_glint = None;
        for quad in input.chunks_exact(4) {
            let overlay = quad[0].layer & 0xffff;
            if overlay == crate::gfx::WATER_MASK_OVERLAY {
                if phase == 0 {
                    self.water_mask.extend(quad.iter().map(vertex));
                }
                continue;
            }
            // OIT_ENTITY only selects the modern optional OIT path. Classic
            // entityTranslucent (including the player's skin) still writes Z.
            // Translucent items/fluid also precede translucent terrain and write
            // depth; only shadows/particles/energy are late, read-only overlays.
            let transparent = matches!(overlay, 14 | 15 | 34 | 45);
            if (phase == 0 && transparent) || (phase == 1 && !transparent) {
                continue;
            }
            let unlit = matches!(overlay, 2 | 4 | 6 | 9 | 10 | 11 | 12 | 37);
            let additive = matches!(overlay, 2 | 3 | 4 | 37 | 45);
            let state = DrawState {
                blend: if matches!(overlay, 11 | 12) {
                    Blend::Cracks
                } else if additive {
                    Blend::Additive
                } else {
                    Blend::Alpha
                },
                lightmap: !unlit,
                hurt_overlay: match overlay {
                    1 | 8 => Some(match frame.pvp.hurt_texel {
                        0 => u32::from_le_bytes(crate::overlay::HURT_TEXEL),
                        texel => texel,
                    }),
                    // Primed TNT and TNT minecarts select the last white texel.
                    5 => Some(u32::from_le_bytes([
                        255,
                        255,
                        255,
                        crate::overlay::white_alpha(15),
                    ])),
                    _ => None,
                },
                depth_test: phase != 3,
                depth_write: !transparent && !matches!(overlay, 2 | 3 | 4 | 11 | 12) && phase != 3,
                cull: quad[0].normal[3] == 1 || quad[0].normal[3] == crate::mesher::SHADED_CULL_W,
                alpha_test: true,
                alpha_ref: 25,
                fog,
                linear: self.linear,
                mipmaps: false,
                ..Default::default()
            };
            let mut vertices: [dx::Vertex; 4] = std::array::from_fn(|i| {
                let mut v = vertex(&quad[i]);
                let native_model = matches!(overlay, 42..=44);
                let normal = if native_model {
                    Vec3::new(
                        quad[i].glint_uv[0],
                        quad[i].glint_uv[1],
                        f32::from_le_bytes(quad[i].normal.map(|b| b as u8)),
                    )
                } else {
                    Vec3::new(
                        f32::from(quad[i].normal[0]),
                        f32::from(quad[i].normal[1]),
                        f32::from(quad[i].normal[2]),
                    ) / 127.0
                };
                if (native_model && normal != Vec3::ZERO)
                    || (!native_model && quad[i].normal[3] != 0 && quad[i].normal[3] != 1)
                {
                    let a = Vec3::new(0.2, 1.0, -0.7).normalize();
                    let b = Vec3::new(-0.2, if frame.nether_lighting { -1.0 } else { 1.0 }, 0.7)
                        .normalize();
                    let shade =
                        ((normal.dot(a).max(0.0) + normal.dot(b).max(0.0)) * 0.6 + 0.4).min(1.0);
                    for shift in [0, 8, 16] {
                        let channel = (v.color >> shift & 255) as f32 * shade;
                        v.color = v.color & !(255 << shift) | (channel as u32) << shift;
                    }
                }
                v
            });
            if matches!(overlay, 7 | 8 | 33 | 36) && frame.glint_alpha > 0.0 {
                let armor = overlay == 36;
                let transform = armor.then(|| {
                    *armor_glint.get_or_insert_with(|| dx::ArmorGlint::new(frame.glint_ticks))
                });
                let mut foil = vertices;
                for (v, source) in foil.iter_mut().zip(quad) {
                    v.light = transform.map_or(source.glint_uv, |t| t.uv(source.glint_uv));
                    v.color =
                        dx::glint_color(frame.glint_alpha, frame.pvp.glint, (v.color >> 24) as u8);
                }
                let state = DrawState {
                    glint: if armor { 2 } else { 1 },
                    blend: Blend::Additive,
                    lightmap: false,
                    hurt_overlay: None,
                    depth_write: false,
                    equal_depth: state.depth_test,
                    fog: state.fog.map(|f| dx::Fog {
                        color: [0.0, 0.0, 0.0, f.color[3]],
                        ..f
                    }),
                    ..state
                };
                self.hud
                    .atlas
                    .reference_polygon(&foil, |page, p| batch(&mut glints, page, state, p, false));
            }
            if overlay == 6 && quad[0].normal == crate::mesher::CULL_BACK {
                let (u0, u1) = uv_extent(&vertices, 0);
                let rect = [
                    u0,
                    (quad[0].light & 0xffff) as f32 / 65535.0,
                    u1,
                    (quad[0].light >> 16) as f32 / 65535.0,
                ];
                if let Some((page, limit)) = pixels.repeat_v_texture(&mut self.device, rect)? {
                    beam_bands(&vertices, limit as i32, |poly, band| {
                        for v in poly.iter_mut() {
                            v.uv = [(v.uv[0] - u0) / (u1 - u0), v.uv[1] - band];
                        }
                        batch(
                            &mut batches,
                            page,
                            DrawState {
                                wrap_v: true,
                                ..state
                            },
                            poly,
                            false,
                        );
                        Ok(())
                    })?;
                } else {
                    // A fallback quad is expanded in bounded pieces at submission time.
                    batches.push(Batch {
                        page: 0,
                        state,
                        vertices: vertices.to_vec(),
                        beam_v: Some([rect[1], rect[3]]),
                    });
                }
            } else if matches!(overlay, 41..=44) {
                let layer = if overlay == 41 {
                    quad[0].glint_uv[0] as u32
                } else {
                    quad[0].layer >> 16
                };
                self.sprites.quad(layer, &vertices, |page, p| {
                    batch(
                        &mut sprite_batches,
                        page,
                        DrawState {
                            mipmaps: self.mipmaps,
                            ..state
                        },
                        p,
                        false,
                    )
                })?;
            } else {
                if matches!(overlay, 9 | 10) {
                    let r = frame.end_portal_sprites[1];
                    for (i, v) in vertices.iter_mut().enumerate() {
                        let uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]][i];
                        v.uv = [r[0] + uv[0] * r[2], r[1] + uv[1] * r[3]];
                    }
                }
                if matches!(overlay, 11 | 12) {
                    let rect = frame.crumbling_sprite;
                    repeat_quad(&vertices, rect, |p| {
                        pixels.reference_polygon(p, |page, poly| {
                            batch(&mut batches, page, state, poly, false);
                        });
                    });
                } else {
                    pixels.reference_polygon(&vertices, |page, p| {
                        batch(&mut batches, page, state, p, false);
                    });
                }
            }
        }
        Ok(EntityBatches {
            pixels: batches,
            sprites: sprite_batches,
            glints,
        })
    }

    pub(super) fn reference_draw_entities(
        &mut self,
        frame: &Frame,
        input: &[Vertex],
        fog: Option<dx::Fog>,
        phase: u8,
    ) -> Result<()> {
        let dynamic = matches!(phase, 0 | 1);
        let mut dynamic_laps = dynamic.then(crate::spans::laps);
        let mut compact = self.entity_staging && dynamic && self.hud.atlas.entity_view().is_some();
        let mut batches = self.reference_entity_batches(frame, input, fog, phase, compact)?;
        if let Some(laps) = &mut dynamic_laps {
            laps.lap("d3d9_dynamic_entity_convert");
        }
        if compact {
            // Capacity misses already use main UVs. Only an upload failure
            // needs to remap the pass before any of its draws reach the device.
            if let Err(error) = self
                .hud
                .atlas
                .entity_or_main(true)
                .prepare_compact(&mut self.device)
            {
                if dx::is_device_lost(error.as_ref()) {
                    return Err(error);
                }
                log::warn!(
                    "D3D9 dynamic entity page unavailable ({error}); using the shared atlas"
                );
                self.hud.atlas.drop_entity_page();
                compact = false;
                batches = self.reference_entity_batches(frame, input, fog, phase, false)?;
            }
        }
        let EntityBatches {
            pixels: batches,
            sprites: sprite_batches,
            glints,
        } = batches;
        if dynamic && self.entity_staging {
            let page_breaks = if !compact && (self.entity_page_pending || self.diagnostics) {
                batches
                    .windows(2)
                    .filter(|pair| pair[0].state == pair[1].state && pair[0].page != pair[1].page)
                    .count()
            } else {
                0
            };
            if self.diagnostics {
                self.entity_ranges[0] += batches.len() as u64;
                self.entity_ranges[1] += sprite_batches.len() as u64;
                self.entity_ranges[2] += glints.len() as u64;
                self.entity_ranges[3] += page_breaks as u64;
                self.entity_ranges[4] += u64::from(
                    compact && batches.iter().any(|batch| batch.page == atlas::ENTITY_PAGE),
                );
            }
            if self.entity_page_pending && page_breaks >= ENTITY_PAGE_BREAKS {
                self.entity_page_pending = false;
                if self.texture_budget.saturating_sub(self.texture_bytes())
                    >= atlas::ENTITY_PAGE_BYTES
                {
                    match self.hud.atlas.enable_entity_page() {
                        Ok(()) => {
                            if self.diagnostics {
                                log::info!(
                                    "D3D9 dynamic entity page enabled after {page_breaks} adjacent page breaks"
                                );
                            }
                        }
                        Err(error) => {
                            log::warn!("D3D9 dynamic entity page metadata unavailable ({error})")
                        }
                    }
                } else if self.diagnostics {
                    log::info!("D3D9 dynamic entity page skipped for the current texture budget");
                }
            }
        }
        let staged = self.entity_staging
            && dynamic
            && self.reference_stage_batches(&batches, &sprite_batches, compact)?;
        if !staged {
            draw_pixels(
                &mut self.device,
                self.hud.atlas.entity_or_main(compact),
                &self.lightmap,
                &batches,
                false,
            )?;
            for b in sprite_batches {
                self.device
                    .state(b.state, &self.sprites.pages[b.page], Some(&self.lightmap))?;
                self.device.draw_transient(&b.vertices)?;
            }
        }
        #[cfg(feature = "legacy-d3d9-dev")]
        let stage_glint = dynamic
            && self.entity_staging
            && self
                .device
                .trial_enabled(dx::benchmark::Trial::GlintStaging);
        #[cfg(not(feature = "legacy-d3d9-dev"))]
        let stage_glint = false;
        self.reference_draw_glints(&glints, frame.pvp.glint, stage_glint)?;
        if let Some(laps) = &mut dynamic_laps {
            laps.lap("d3d9_dynamic_entity_submit");
        }
        Ok(())
    }

    fn reference_stage_batches(
        &mut self,
        batches: &[Batch],
        sprites: &[Batch],
        compact: bool,
    ) -> Result<bool> {
        if batches.is_empty() && sprites.is_empty() {
            return Ok(false);
        }
        if batches.iter().any(|b| b.beam_v.is_some()) {
            return Ok(false);
        }
        let pixels = self.hud.atlas.entity_or_main(compact);
        pixels.prepare(&mut self.device)?;
        let textures = pixels.draw_textures();
        let drawable = batches.iter().filter(|b| textures.get(b.page).is_some());
        let count = drawable
            .clone()
            .chain(sprites.iter())
            .try_fold(0usize, |n, b| n.checked_add(b.vertices.len()));
        let Some(count) = count.filter(|&n| n <= self.device.max_vertices()) else {
            self.entity_stage_stats[1] += 1;
            return Ok(false);
        };
        if count == 0 {
            return Ok(false);
        }
        let direct = self.device.direct_entity_slices();
        let upload = if direct {
            let slices = {
                #[cfg(feature = "legacy-d3d9-dev")]
                let _timer = self.device.time_entity_staging();
                let mut slices = smallvec::SmallVec::<[&[dx::Vertex]; 8]>::new();
                for b in drawable
                    .chain(sprites.iter())
                    .filter(|b| !b.vertices.is_empty())
                {
                    if !b.vertices.len().is_multiple_of(4) || slices.try_reserve(1).is_err() {
                        self.entity_stage_stats[1] += 1;
                        return Ok(false);
                    }
                    slices.push(b.vertices.as_slice());
                }
                slices
            };
            self.device.stage_quad_slices(&slices)
        } else {
            {
                #[cfg(feature = "legacy-d3d9-dev")]
                let _timer = self.device.time_entity_staging();
                self.entity_stage_vertices.clear();
                for b in drawable.chain(sprites.iter()) {
                    self.entity_stage_vertices.extend_from_slice(&b.vertices);
                }
            }
            self.device.stage_quads(&self.entity_stage_vertices)
        };
        let stream = match upload {
            Ok(stream) => stream,
            Err(error) if dx::is_device_lost(error.as_ref()) => return Err(error),
            Err(error) => {
                self.entity_stage_stats[1] += 1;
                if !self.entity_stage_warned {
                    log::warn!("D3D9 entity staging failed ({error}); keeping per-batch uploads");
                    self.entity_stage_warned = true;
                }
                return Ok(false);
            }
        };
        let mut first = 0;
        for b in batches {
            let Some(texture) = textures.get(b.page) else {
                continue;
            };
            self.device.state(b.state, texture, Some(&self.lightmap))?;
            let end = first + b.vertices.len() as u32;
            self.device.draw_staged_quads(&stream, first..end)?;
            first = end;
        }
        for b in sprites {
            self.device
                .state(b.state, &self.sprites.pages[b.page], Some(&self.lightmap))?;
            let end = first + b.vertices.len() as u32;
            self.device.draw_staged_quads(&stream, first..end)?;
            first = end;
        }
        debug_assert_eq!(first as usize, count);
        #[cfg(feature = "legacy-d3d9-dev")]
        self.device.profile_entity_staging(direct, count);
        self.entity_stage_stats[0] += 1;
        Ok(true)
    }
}
