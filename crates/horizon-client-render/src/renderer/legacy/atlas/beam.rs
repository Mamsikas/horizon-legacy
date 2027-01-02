use super::*;

// Repeating sprites need private textures to keep sampling local. Allow
// two additional entries for precipitation alongside the four beam slots.
const MAX_SPRITES: usize = 6;
const MAX_SIDE: u32 = 256;
const FIRST_PAGE: usize = ENTITY_PAGE - MAX_SPRITES;

#[derive(Default)]
pub(super) struct Sprites {
    entries: Vec<Sprite>,
}

struct Sprite {
    rect: [u32; 4],
    texture: Option<dx::Texture>,
    dirty: bool,
}

impl Sprites {
    pub(super) fn uses_page(page: usize) -> bool {
        (FIRST_PAGE..ENTITY_PAGE).contains(&page)
    }

    pub(super) fn get(&self, page: usize) -> Option<&dx::Texture> {
        self.entries.get(page - FIRST_PAGE)?.texture.as_ref()
    }

    pub(super) fn bytes(&self) -> u64 {
        self.entries
            .iter()
            .filter_map(|sprite| sprite.texture.as_ref())
            .map(|texture| texture.bytes)
            .sum()
    }

    pub(super) fn dirty(&mut self, [x, y, w, h]: [u32; 4]) {
        for sprite in &mut self.entries {
            let [sx, sy, sw, sh] = sprite.rect;
            sprite.dirty |= x < sx + sw && sx < x + w && y < sy + sh && sy < y + h;
        }
    }

    pub(super) fn prepare(
        &mut self,
        image: &mut dx::TileImage,
        deferred: &mut Deferred,
        device: &mut dx::Device,
        rect: [f32; 4],
        both_axes: bool,
    ) -> Result<Option<(usize, u32)>> {
        let Some(rect) = texel_rect(rect, image.width, image.height, both_axes) else {
            return Ok(None);
        };
        let [x, y, w, h] = rect;
        if w == 0
            || h == 0
            || w.max(h) > MAX_SIDE.min(device.caps.max_texture)
            || x.checked_add(w).is_none_or(|end| end > image.width)
            || y.checked_add(h).is_none_or(|end| end > image.height)
        {
            return Ok(None);
        }
        let repeat = if both_axes {
            device.repeat_uv_limit(w, h)
        } else {
            device.repeat_v_limit(w, h)
        };
        let Some(limit) = repeat else {
            return Ok(None);
        };
        let index = match self.entries.iter().position(|entry| entry.rect == rect) {
            Some(index) => index,
            None if self.entries.len() < MAX_SPRITES => {
                let index = self.entries.len();
                self.entries.push(Sprite {
                    rect,
                    texture: None,
                    dirty: true,
                });
                index
            }
            None => return Ok(None),
        };
        let sprite = &mut self.entries[index];
        if sprite.dirty {
            deferred.read(image, rect)?;
            let result = (|| device.texture(w, h, 1, &image.copy_rect(rect)?))();
            match result {
                Ok(texture) => sprite.texture = Some(texture),
                Err(err) if dx::is_device_lost(err.as_ref()) => return Err(err),
                Err(err) => {
                    log::warn!(
                        "D3D9 repeat texture allocation failed ({err}); repeating atlas UVs"
                    );
                    sprite.texture = None;
                }
            }
            sprite.dirty = false;
        }
        Ok(sprite.texture.as_ref().map(|_| (FIRST_PAGE + index, limit)))
    }
}

// A packed weather sprite must cover whole texels before it can be
// repeated independently. Preserve the beam path's original rounding.
fn texel_rect(rect: [f32; 4], width: u32, height: u32, strict: bool) -> Option<[u32; 4]> {
    let size = [width, height, width, height];
    let mut out = [0; 4];
    for i in 0..4 {
        let p = rect[i] * size[i] as f32;
        if strict && (!p.is_finite() || p < 0.0 || (p - p.round()).abs() > 1.0 / 1024.0) {
            return None;
        }
        out[i] = p.round() as u32;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weather_uses_origin_and_span_and_rejects_fractional_sprites() {
        let r = [0.75, 0.25, 0.125, 0.0625];
        assert_eq!(texel_rect(r, 512, 1024, true), Some([384, 256, 64, 64]));
        assert_eq!(texel_rect(r, 511, 1024, true), None);
        assert_eq!(texel_rect(r, 511, 1024, false), Some([383, 256, 64, 64]));
        assert_eq!(texel_rect([f32::NAN; 4], 512, 1024, true), None);
    }
    #[test]
    fn neighbouring_patches_leave_an_isolated_weather_texture_clean() {
        let mut sprites = Sprites::default();
        sprites.entries.push(Sprite {
            rect: [20, 40, 64, 64],
            texture: None,
            dirty: false,
        });
        sprites.dirty([84, 40, 1, 1]);
        assert!(!sprites.entries[0].dirty);
        sprites.dirty([83, 103, 1, 1]);
        assert!(sprites.entries[0].dirty);
    }
}
