//! A page is append-only until its next DISCARD. A batch holds only a Weak
//! reference to that generation, so it cannot pin a DEFAULT resource at Reset.
use std::rc::Rc;

// One complete INDEX16 quad batch fits (65,536 vertices, 192 KiB).
// Split a 1 MiB budget to avoid expiring every active batch on one frame.
pub(crate) const PAGE_BYTES: usize = 256 << 10;
const COUNT: usize = 4;

pub(crate) struct Pages<T> {
    buffers: [Option<Rc<T>>; COUNT],
    active: usize,
    used: usize,
}

impl<T> Default for Pages<T> {
    fn default() -> Self {
        Self {
            buffers: Default::default(),
            active: 0,
            used: 0,
        }
    }
}

impl<T: Clone> Pages<T> {
    pub(crate) fn bytes(&self) -> u64 {
        (self.buffers.iter().flatten().count() * PAGE_BYTES) as u64
    }

    // The caller retires all pages after a failed upload. Never issue a
    // NOOVERWRITE lock after a failed page transition.
    pub(crate) fn reserve<E>(
        &mut self,
        len: usize,
        create: impl FnOnce() -> Result<T, E>,
    ) -> Result<(&Rc<T>, usize), E> {
        assert!((1..=PAGE_BYTES).contains(&len));
        let rotate = self.used + len > PAGE_BYTES;
        let slot = if rotate {
            (self.active + 1) % COUNT
        } else {
            self.active
        };
        let offset = if rotate { 0 } else { self.used };
        let buffer = &mut self.buffers[slot];
        if buffer.is_none() {
            *buffer = Some(Rc::new(create()?));
        }
        let buffer = buffer.as_mut().unwrap();
        if offset == 0 {
            // Disconnect all outstanding Weak handles *before* the driver
            // can rename the storage, even if its next Lock fails.
            Rc::make_mut(buffer);
        }
        self.active = slot;
        self.used = offset + len;
        Ok((buffer, offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_wrap_and_reset_never_revalidate_old_ranges() {
        let mut pages = Pages::default();
        let (p, at) = pages.reserve(12, || Ok::<_, ()>(0)).unwrap();
        assert_eq!(at, 0);
        let old = Rc::downgrade(p);
        let (p, at) = pages.reserve(PAGE_BYTES - 12, || Err(())).unwrap();
        assert_eq!(at, 12);
        assert!(old.ptr_eq(&Rc::downgrade(p)));
        assert!(pages.reserve(12, || Err(())).is_err());
        assert_eq!(pages.bytes(), PAGE_BYTES as u64);
        let mut others = Vec::new();
        for i in 1..COUNT {
            let (p, at) = pages.reserve(PAGE_BYTES, || Ok::<_, ()>(i)).unwrap();
            assert_eq!(at, 0);
            others.push(Rc::downgrade(p));
        }
        assert!(old.upgrade().is_some());
        let (p, at) = pages.reserve(12, || Err(())).unwrap();
        assert_eq!((**p, at), (0, 0));
        let current = Rc::downgrade(p);
        assert!(old.upgrade().is_none());
        assert!(others.iter().all(|p| p.upgrade().is_some()));
        assert_eq!(pages.bytes(), (COUNT * PAGE_BYTES) as u64);
        pages = Pages::default();
        assert_eq!(pages.bytes(), 0);
        assert!(current.upgrade().is_none());
        assert!(others.iter().all(|p| p.upgrade().is_none()));
    }
}
