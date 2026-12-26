//! Blocking event queries for isolated diagnostic frames only. Flushes
//! perturb queue depth, so exclude these frames from throughput comparisons.
use super::{Device, Inner};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{BOOL, S_FALSE, S_OK},
        Graphics::Direct3D9::{
            D3DGETDATA_FLUSH, D3DISSUE_END, D3DQUERYTYPE_EVENT, IDirect3DQuery9,
        },
    },
    core::Interface,
};

/// One frame-local query with one shared deadline across all waits.
/// The query drops before its owner and stays on the device thread.
pub struct MobFence {
    query: IDirect3DQuery9,
    owner: Rc<Inner>,
    deadline: Option<Instant>,
}

/// A timeout can be retried with a new query on another diagnostic frame.
/// An API failure or reset must stop the diagnostic.
#[derive(Debug)]
pub struct WaitFailure {
    pub elapsed_us: u64,
    pub timed_out: bool,
}

impl Device {
    pub fn mob_fence(&self) -> Option<MobFence> {
        if self.lost || self.inner.reset_prepared.get() {
            return None;
        }
        // A queued close-up can already hold three 50 ms frames before
        // the empty marker and isolated entity draw. Bound all three waits.
        let deadline = Instant::now() + Duration::from_millis(240);
        // SAFETY: optional HAL event query on the device owner thread.
        let query = unsafe { self.inner.device.CreateQuery(D3DQUERYTYPE_EVENT) }.ok()?;
        Some(MobFence {
            query,
            owner: self.inner.clone(),
            deadline: Some(deadline),
        })
    }
}

impl MobFence {
    /// Wall time to issue and observe completion of the preceding commands.
    /// Includes driver, flush and scheduling costs. Only a completed query
    /// can be issued again. A stalled native call itself cannot be preempted.
    pub fn wait_us(&mut self) -> Result<u64, WaitFailure> {
        let start = Instant::now();
        let failure = |timed_out| WaitFailure {
            elapsed_us: start.elapsed().as_micros() as u64,
            timed_out,
        };
        let deadline = self.deadline.take().ok_or_else(|| failure(false))?;
        if self.owner.reset_prepared.get() {
            return Err(failure(false));
        }
        if start >= deadline {
            return Err(failure(true));
        }
        // SAFETY: an event query uses END alone. The previous issue, if any,
        // has completed successfully before the deadline was restored.
        unsafe { self.query.Issue(D3DISSUE_END) }.map_err(|_| failure(false))?;
        while Instant::now() < deadline {
            let mut done = BOOL(0);
            // SAFETY: the event result is one writable BOOL. Use the raw
            // HRESULT because the generated wrapper treats S_FALSE as success.
            let status = unsafe {
                (Interface::vtable(&self.query).GetData)(
                    Interface::as_raw(&self.query),
                    (&mut done as *mut BOOL).cast(),
                    size_of::<BOOL>() as u32,
                    D3DGETDATA_FLUSH,
                )
            };
            match status {
                S_OK if done.as_bool() => {
                    let end = Instant::now();
                    if end >= deadline {
                        return Err(failure(true));
                    }
                    self.deadline = Some(deadline);
                    return Ok((end - start).as_micros() as u64);
                }
                S_FALSE => std::thread::yield_now(),
                _ => return Err(failure(false)),
            }
        }
        Err(failure(true))
    }
}
