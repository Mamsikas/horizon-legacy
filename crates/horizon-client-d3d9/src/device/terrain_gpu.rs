//! Optional HWVP terrain trial only. These are elapsed command-stream
//! intervals, including starvation, not GPU busy time. Never force a flush.
use crate::SubmitPass;
use windows::{
    Win32::{
        Foundation::{S_FALSE, S_OK},
        Graphics::Direct3D9::*,
    },
    core::{Interface, Result},
};

const PERIOD: u64 = 31;
const TIMEOUT: u64 = 4 * PERIOD;

struct Queries {
    disjoint: IDirect3DQuery9,
    frequency: IDirect3DQuery9,
    // Frame start, Solid start/end, TS start/end, frame end before Present.
    stamps: [IDirect3DQuery9; 6],
}

impl Queries {
    fn new(device: &IDirect3DDevice9) -> Result<Self> {
        // SAFETY: creation and all subsequent use are on the device owner thread.
        let create = |kind| unsafe { device.CreateQuery(kind) };
        let stamp = || create(D3DQUERYTYPE_TIMESTAMP);
        Ok(Self {
            disjoint: create(D3DQUERYTYPE_TIMESTAMPDISJOINT)?,
            frequency: create(D3DQUERYTYPE_TIMESTAMPFREQ)?,
            stamps: [stamp()?, stamp()?, stamp()?, stamp()?, stamp()?, stamp()?],
        })
    }

    fn poll(&self) -> Result<Option<([u64; 6], u64)>> {
        let Some(validity) = read::<i32>(&self.disjoint)? else {
            return Ok(None);
        };
        let mut ticks = [0; 6];
        if validity != 0 {
            return Ok(Some((ticks, 0)));
        }
        let Some(frequency) = read::<u64>(&self.frequency)? else {
            return Ok(None);
        };
        for (tick, query) in ticks.iter_mut().zip(&self.stamps) {
            let Some(value) = read::<u64>(query)? else {
                return Ok(None);
            };
            *tick = value;
        }
        Ok(Some((ticks, frequency)))
    }
}

pub(super) fn read<T: Default>(query: &IDirect3DQuery9) -> Result<Option<T>> {
    let mut value = T::default();
    // SAFETY: only BOOL (disjoint/event) and UINT64 (timestamps/frequency). The
    // generated wrapper erases S_FALSE. Flags zero means poll, never FLUSH.
    let result = unsafe {
        (Interface::vtable(query).GetData)(
            Interface::as_raw(query),
            (&mut value as *mut T).cast(),
            size_of::<T>() as u32,
            0,
        )
    };
    match result {
        S_OK => Ok(Some(value)),
        S_FALSE => Ok(None),
        error => Err(error.into()),
    }
}

#[derive(Default)]
struct Totals {
    samples: u64,
    dropped: u64,
    ns: [u128; 3],
}

impl Totals {
    fn record(&mut self, ticks: [u64; 6], hz: u64) {
        if hz == 0 || !ticks.is_sorted() || ticks[0] == ticks[5] {
            self.dropped += 1;
            return;
        }
        for (sum, (lo, hi)) in self.ns.iter_mut().zip([(0, 5), (1, 2), (3, 4)]) {
            *sum += u128::from(ticks[hi] - ticks[lo]) * 1_000_000_000 / u128::from(hz);
        }
        self.samples += 1;
    }
}

pub(super) struct Probe {
    queries: Option<Queries>,
    failed: bool,
    totals: Totals,
    frame: u64,
    // Only one sample may be outstanding. Keep its bundle until ready,
    // even if the profiler window ends and the result must be discarded.
    pending: Option<u64>,
    discarded: bool,
    marks: usize,
}

impl Drop for Probe {
    fn drop(&mut self) {
        if self.marks != 0
            && let Some(q) = &self.queries
        {
            // SAFETY: a failed BeginScene or cancelled draw can bypass end().
            // Best effort only, never poll the failed frame.
            let _ = unsafe { q.disjoint.Issue(D3DISSUE_END) };
        }
    }
}

pub(super) fn take(
    probe: &mut Option<Box<Probe>>,
    enable: bool,
    device: &IDirect3DDevice9,
) -> String {
    let (mode, t) = if let Some(p) = probe {
        if p.pending.is_some() && !p.discarded {
            p.totals.dropped += 1;
            p.discarded = true;
        }
        let mode = if p.failed {
            "failed"
        } else if p.queries.is_some() {
            "ready"
        } else {
            "unsupported"
        };
        (mode, std::mem::take(&mut p.totals))
    } else {
        ("off", Totals::default())
    };
    if !enable {
        *probe = None;
    } else if probe.is_none() {
        *probe = Some(Box::new(Probe {
            queries: Queries::new(device).ok(),
            failed: false,
            totals: Totals::default(),
            frame: 0,
            pending: None,
            discarded: false,
            marks: 0,
        }));
    }
    let [frame, solid, ts] = t.ns;
    format!(
        "gpu_mode={mode} gpu_samples={} gpu_ns={frame} gpu_solid_ns={solid} gpu_ts_ns={ts} gpu_dropped={}",
        t.samples, t.dropped,
    )
}

impl Probe {
    fn fail(&mut self) {
        if !self.discarded {
            self.totals.dropped += 1;
        }
        self.failed = true;
        self.marks = 0;
        self.pending = None;
        self.queries = None;
    }

    pub(super) fn begin(&mut self) {
        let Some(q) = &self.queries else { return };
        self.frame += 1;
        if let Some(start) = self.pending {
            let age = self.frame - start;
            if age < 3 {
                return;
            }
            match q.poll() {
                Ok(Some((ticks, hz))) => {
                    if !self.discarded {
                        self.totals.record(ticks, hz);
                    }
                    self.discarded = false;
                    self.pending = None;
                }
                Ok(None) if age < TIMEOUT => return,
                _ => return self.fail(),
            }
        }
        if self.frame.is_multiple_of(PERIOD) {
            // SAFETY: begin exactly one disjoint interval around the six stamps.
            unsafe {
                if q.disjoint.Issue(D3DISSUE_BEGIN).is_err() {
                    return self.fail();
                }
                if q.stamps[0].Issue(D3DISSUE_END).is_err() {
                    let _ = q.disjoint.Issue(D3DISSUE_END);
                    return self.fail();
                }
            }
            self.marks = 1;
        }
    }

    pub(super) fn pass(&mut self, pass: SubmitPass) {
        match (self.marks, pass) {
            (1, SubmitPass::Solid)
            | (2 | 4, SubmitPass::DynamicEntities)
            | (3, SubmitPass::Translucent) => {}
            _ => return,
        }
        let Some(q) = &self.queries else { return };
        // SAFETY: pass boundaries are on the device thread within a disjoint interval.
        unsafe {
            if q.stamps[self.marks].Issue(D3DISSUE_END).is_err() {
                let _ = q.disjoint.Issue(D3DISSUE_END);
                return self.fail();
            }
        }
        self.marks += 1;
    }

    pub(super) fn end(&mut self) {
        let marks = std::mem::take(&mut self.marks);
        if marks == 0 {
            return;
        }
        let Some(q) = &self.queries else { return };
        // SAFETY: always close an open interval, even on non-world frames.
        unsafe {
            let last = q.stamps[5].Issue(D3DISSUE_END);
            let freq = q.frequency.Issue(D3DISSUE_END);
            let end = q.disjoint.Issue(D3DISSUE_END);
            if last.is_err() || freq.is_err() || end.is_err() {
                return self.fail();
            }
        }
        if marks == 5 {
            self.pending = Some(self.frame);
        } else {
            // Never read a missing timestamp from an earlier use of this bundle.
            self.totals.dropped += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_intervals_use_their_own_clock_and_invalid_samples_do_not_enter_the_mean() {
        let mut t = Totals::default();
        let ticks = [11, 12, 15, 16, 17, 19];
        t.record(ticks, 1_000_000);
        t.record(ticks, 2_000_000);
        t.record(ticks, 0);
        t.record([0; 6], 1);
        t.record([11, 12, 17, 16, 17, 19], 1_000_000);
        assert_eq!((t.samples, t.dropped), (2, 3));
        assert_eq!(t.ns, [12_000, 4_500, 1_500]);
    }
}
