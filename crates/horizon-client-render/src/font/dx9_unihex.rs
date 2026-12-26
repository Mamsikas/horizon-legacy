//! Prepare only the default font's first active Unihex fallback on the DX9
//! resource loader. Retain original-width rows instead of a 32-bit bitmap
//! and a hash bucket per character. Rasterization stays demand-driven.
use super::*;

const MIB: usize = 1 << 20;
const MAX_TABLE: usize = 8 * MIB;
const MAX_TEXT: usize = 16 * MIB;
type Page = [u32; 256];

pub(super) struct Table {
    // Zero means absent. The remaining offsets point to [width in bytes,
    // left, right] and 16 big-endian rows in the current font's buffer.
    pages: Vec<Option<Box<Page>>>,
    data: Vec<u8>,
    glyphs: usize,
    build_us: u64,
}

impl Table {
    fn prepare(source: &ResourceSource, def: &serde_json::Value) -> Option<Self> {
        let started = std::time::Instant::now();
        let file = def["hex_file"].as_str()?;
        let path = resource_path(file, "", "").replace("//", "/");
        let zip = Zip::from_bytes(source.read_limited(&path, MAX_TABLE as u64).ok()?).ok()?;
        let mut table = Self {
            pages: vec![None; (char::MAX as usize >> 8) + 1],
            data: vec![0],
            glyphs: 0,
            build_us: 0,
        };
        let mut remaining = MAX_TEXT;
        // Keep archive order and the last valid definition of duplicate keys.
        for (i, name) in zip.names().filter(|n| n.ends_with(".hex")).enumerate() {
            if i >= 64 {
                return None;
            }
            let text = zip.read_limited(name, remaining as u64).ok()?;
            remaining -= text.len();
            // Each pair of hex digits becomes a byte. The header fits in
            // half the codepoint, colon and newline (last newline optional).
            table.data.try_reserve_exact(text.len() / 2 + 1).ok()?;
            visit_hex(&text, |code, glyph, width| table.insert(code, glyph, width));
            if table.bytes() > MAX_TABLE {
                return None;
            }
        }
        if table.glyphs == 0 {
            return None;
        }
        let mut budget = char::MAX as usize + 1;
        for (range, left, right) in hex_overrides(def) {
            let bounds = [u8::try_from(left).ok()?, u8::try_from(right).ok()?];
            for code in range {
                budget = budget.checked_sub(1)?;
                if let Some(at) = table.offset(code) {
                    table.data[at + 1..at + 3].copy_from_slice(&bounds);
                }
            }
        }
        table.build_us = started.elapsed().as_micros() as u64;
        Some(table)
    }

    fn insert(&mut self, code: u32, glyph: HexGlyph, width: usize) {
        // No lookup from a Rust char can reach an out-of-range record.
        let Some(page) = self.pages.get_mut((code >> 8) as usize) else {
            return;
        };
        let slot = &mut page.get_or_insert_with(|| Box::new([0; 256]))[(code & 255) as usize];
        self.glyphs += usize::from(*slot == 0);
        *slot = self.data.len() as u32;
        self.data
            .extend_from_slice(&[width as u8, glyph.left as u8, glyph.right as u8]);
        for row in glyph.rows {
            self.data.extend_from_slice(&row.to_be_bytes()[..width]);
        }
    }

    fn offset(&self, code: u32) -> Option<usize> {
        let page = self.pages.get((code >> 8) as usize)?.as_ref()?;
        let at = page[(code & 255) as usize] as usize;
        (at != 0).then_some(at)
    }

    pub(super) fn get(&self, c: char) -> Option<HexGlyph> {
        let _walk = crate::renderer::DX9_WALK_ACTIVE
            .get()
            .then(|| crate::spans::guard("dx9_walk_hex_lookup"));
        let at = self.offset(u32::from(c))?;
        let width = self.data[at] as usize;
        let mut rows = [0; 16];
        for (row, src) in rows.iter_mut().zip(self.data[at + 3..].chunks_exact(width)) {
            let mut bytes = [0; 4];
            bytes[..width].copy_from_slice(src);
            *row = u32::from_be_bytes(bytes);
        }
        Some(HexGlyph {
            rows,
            left: self.data[at + 1].into(),
            right: self.data[at + 2].into(),
        })
    }

    fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.data.capacity()
            + self.pages.capacity() * size_of::<Option<Box<Page>>>()
            + self.pages.iter().flatten().count() * size_of::<Page>()
    }
}

impl Font {
    pub fn dx9_prepare_unihex(&self, uniform: bool, japanese: bool) {
        let mut cache = self.cache.borrow_mut();
        let Some((_, set)) = cache.sets.iter_mut().find(|(id, _)| id == DEFAULT) else {
            return;
        };
        for provider in &mut set.providers {
            match provider {
                Provider::Unihex(filter, def, glyphs) if filter.passes(uniform, japanese) => {
                    // Replace the provider only after complete success. Oversize
                    // packs and failed reads retain the ordinary lazy loader.
                    if glyphs.is_none()
                        && let Some(table) = Table::prepare(&self.source, def)
                    {
                        *provider = Provider::Dx9Unihex(*filter, Box::new(table));
                    }
                    return;
                }
                Provider::Dx9Unihex(..) => return,
                _ => {}
            }
        }
    }

    pub fn dx9_walk_font(&self) -> (usize, usize, u64) {
        let cache = self.cache.borrow();
        for (_, set) in &cache.sets {
            for provider in &set.providers {
                if let Provider::Dx9Unihex(_, table) = provider {
                    return (table.glyphs, table.bytes(), table.build_us);
                }
            }
        }
        (0, 0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_assets::resource_source::Resource;
    use std::io::{Cursor, Write};

    fn source(entries: &[(&str, String)]) -> ResourceSource {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in entries {
            archive
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(text.as_bytes()).unwrap();
        }
        let bytes = archive.finish().unwrap().into_inner();
        ResourceSource::indexed(
            [("assets/test/font.zip".to_owned(), Resource::bytes(bytes))].into(),
        )
    }

    #[test]
    fn exact_rows_and_bounds_match_the_lazy_reader() {
        let input = source(&[
            (
                "z.hex",
                format!("0041:{}\r\n0042:{}\n", "30".repeat(16), "zz".repeat(16)),
            ),
            ("ignored.txt", format!("0044:{}", "ff".repeat(16))),
            (
                "a.hex",
                format!(
                    "0041:{}\n0042:{}\n0043:{}\n4e00:{}\n10001:{}\n10ffff:{}\nffffff:{}",
                    "10".repeat(16),
                    "1111".repeat(16),
                    "00".repeat(16),
                    "abcd1f".repeat(16),
                    "12345678".repeat(16),
                    "00000000".repeat(16),
                    "11".repeat(16)
                ),
            ),
        ]);
        let def = serde_json::json!({"hex_file":"test:font.zip","size_overrides":[
            {"from":"A","to":"B","left":3,"right":9},
            {"from":"B","to":"C","left":0,"right":15}
        ]});
        let expected = load_hex(&input, &def);
        let table = Table::prepare(&input, &def).unwrap();
        assert_eq!(table.glyphs, 6);
        for (code, glyph) in expected {
            let Some(c) = char::from_u32(code) else {
                continue;
            };
            let actual = table.get(c).unwrap();
            assert_eq!(actual.rows, glyph.rows);
            assert_eq!((actual.left, actual.right), (glyph.left, glyph.right));
        }
        assert_eq!(table.get('A').unwrap().rows[0], 0x30000000);
        assert_eq!(table.get('B').unwrap().right, 15);
        assert_eq!(table.get(char::MAX).unwrap().right, 32);
        assert!(table.get('D').is_none());
        assert!(table.get('中').is_none());
    }

    #[test]
    fn unsupported_bounds_or_incomplete_archive_leave_the_lazy_path_available() {
        let def = serde_json::json!({"hex_file":"test:font.zip"});
        let entries: Vec<_> = (0..65)
            .map(|n| (format!("{n}.hex"), format!("0041:{}", "10".repeat(16))))
            .collect();
        let input = source(
            &entries
                .iter()
                .map(|(k, v)| (k.as_str(), v.clone()))
                .collect::<Vec<_>>(),
        );
        assert!(Table::prepare(&input, &def).is_none());
        assert!(load_hex(&input, &def).contains_key(&65));
        let input = source(&[("a.hex", format!("0041:{}", "10".repeat(16)))]);
        let def = serde_json::json!({"hex_file":"test:font.zip","size_overrides":[
            {"from":"A","to":"A","left":1000}
        ]});
        assert!(Table::prepare(&input, &def).is_none());
        assert_eq!(load_hex(&input, &def)[&65].left, 1000);
    }
}
