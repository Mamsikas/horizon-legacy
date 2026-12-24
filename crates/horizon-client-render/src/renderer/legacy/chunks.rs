//! Walk experiment. The policy travels with the submitted job. Both arms
//! share the same queue limits, frustum, geometry and device upload path.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

const LIMIT: usize = 24 << 20;
// Leave 4 MiB for bursts. At long view distances, old sections may stay
// resident long after the last use of their uncompressed vertices.
const HIGH_WATER: usize = 20 << 20;

pub(super) struct Run {
    pub budget: Option<Arc<dx::ShadowBudget>>,
    pub send_us: AtomicU64,
}

pub(super) struct Trial {
    budget: Arc<dx::ShadowBudget>,
    // Only live, retained revisions. No independent ownership of mesh payloads.
    pub retained: BTreeMap<u64, SectionKey>,
    pub run: Option<Arc<Run>>,
    pub frame: Option<Sample>,
}

impl Default for Trial {
    fn default() -> Self {
        Self {
            budget: Arc::new(dx::ShadowBudget::new(LIMIT)),
            retained: BTreeMap::new(),
            run: None,
            frame: None,
        }
    }
}

impl Trial {
    pub fn oldest_under_pressure(&self) -> Option<(u64, SectionKey)> {
        if self.run.as_ref()?.budget.as_ref()?.used() <= HIGH_WATER {
            return None;
        }
        self.retained
            .first_key_value()
            .map(|(&rev, &key)| (rev, key))
    }
}

// Keep the serialized order and the profile's field names in one place.
macro_rules! sample {
    ($($key:ident),+ $(,)?) => {
        #[derive(Default)]
        pub(super) struct Sample { $(pub $key: u64),+ }
        impl Sample {
            fn fields() -> String { [$(stringify!($key)),+].join(",") }
            fn values(self) -> [u64; 42] { [$(self.$key),+] }
        }
    };
}

sample!(
    shown,
    encode_us,
    encode_cycles,
    present_us,
    upload_us,
    staged,
    queue_us,
    convert_us,
    shadow_us,
    install_us,
    install_max_us,
    sync,
    sync_us,
    sync_shadow_us,
    converted_bytes,
    retained_bytes,
    compact_bytes,
    prefetch_bytes,
    decode_us,
    decode_raw_bytes,
    demand_bytes,
    demand_us,
    arrival_bytes,
    vb_us,
    mesh_cpu_bytes,
    gpu_bytes,
    budget_used,
    pending,
    stale,
    send_us,
    pruned,
    reach,
    draws,
    solid_us,
    deferred_us,
    resets,
    decoded_mesh_bytes,
    retained_sections,
    fallback_sections,
    fallback_bytes,
    pressure_us,
    pressure_bytes,
);

pub(super) fn us(d: Duration) -> u64 {
    d.as_micros() as u64
}

pub(super) enum UploadKind {
    Arrival,
    Demand,
    Compact,
    Prefetch,
}

impl Renderer {
    pub fn chunks_baseline_ready(&self) -> bool {
        // A queued B job may reserve storage even after the recording ends.
        Arc::strong_count(&self.chunks.budget) == 1 && self.chunks.budget.used() == 0
    }

    pub fn set_chunks(&mut self, arm: Option<bool>) {
        self.chunks.frame = arm.map(|_| Sample::default());
        self.chunks.run = arm.map(|retain| {
            Arc::new(Run {
                budget: retain.then(|| Arc::clone(&self.chunks.budget)),
                send_us: AtomicU64::new(0),
            })
        });
    }

    pub fn chunk_info(&self) -> String {
        let policy = match &self.chunks.run {
            Some(run) if run.budget.is_some() => "retain",
            Some(_) => "baseline",
            None => "off",
        };
        format!(
            "dx9_build={} main=fa9104b3791bbc68563db4f9dfa0ac49c2d98864 software_vp={} gpu_vendor={:#06x} gpu_device={:#06x} size={}x{} color_bits={} sides={} world_scale={} exclusive={} worker={} mesh_budget={} shadow_policy={policy} shadow_limit={LIMIT} shadow_high={HIGH_WATER} shadow_used={} dx_fields={}",
            option_env!("HORIZON_D3D9_BUILD_SHA").unwrap_or("unknown"),
            self.device.caps.software_vertices,
            self.device.caps.vendor,
            self.device.caps.device,
            self.config.width,
            self.config.height,
            self.device.caps.color_bits,
            self.sides,
            self.world_scale,
            self.device.exclusive_active(),
            self.compactor.is_some(),
            self.mesh_budget,
            self.chunks.budget.used(),
            Sample::fields()
        )
    }

    pub fn take_chunk_sample(&mut self) -> [u64; 42] {
        let (Some(run), Some(frame)) = (&self.chunks.run, &mut self.chunks.frame) else {
            return [0; 42];
        };
        let mut out = std::mem::take(frame);
        out.mesh_cpu_bytes = self.mesh_bytes;
        out.gpu_bytes = self.gpu_mesh_bytes;
        out.decoded_mesh_bytes = self.decoded_mesh_bytes;
        out.budget_used = self.chunks.budget.used() as u64;
        out.pending = self.pending_sections.len() as u64;
        out.reach = u64::from(self.occlusion.reach().is_some());
        out.resets = self.device.resets;
        out.send_us = run.send_us.swap(0, Ordering::Relaxed);
        out.values()
    }

    pub(super) fn upload_terrain_page(
        &mut self,
        vertices: &dx::EncodedVertices,
        source: UploadKind,
    ) -> Result<dx::Mesh> {
        let Some(frame) = &mut self.chunks.frame else {
            return self.device.mesh_encoded(vertices);
        };
        let start = Instant::now();
        let result = self.device.mesh_encoded(vertices);
        frame.vb_us += us(start.elapsed());
        if result.is_ok() {
            let bytes = vertices.bytes().len() as u64;
            match source {
                UploadKind::Arrival => frame.arrival_bytes += bytes,
                UploadKind::Compact => frame.compact_bytes += bytes,
                UploadKind::Prefetch => frame.prefetch_bytes += bytes,
                UploadKind::Demand => frame.demand_bytes += bytes,
            }
        }
        result
    }
}
