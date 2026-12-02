//! [`TalcLock`] facilitates using [`Talc`] as a Rust
//! global allocator, or other usage across multiple threads.
//!
//! See [`TalcLock`].

use crate::{base::Talc, base::binning::Binning, source::Source};

// #[doc(hidden)]
// #[cfg(all(feature = "os", target_family = "unix"))]
// pub mod unix;

// #[doc(hidden)]
// #[cfg(all(feature = "os", target_family = "windows"))]
// pub mod win;

#[cfg(feature = "lock_api_05")]
pub mod lock_api_05;

/// Wraps a mutex-locked [`Talc`].
///
/// # Example
/// ```rust
/// # use talc::source::Manual;
/// use spinning_top::RawSpinlock;
///
/// let talc = talc::TalcLock::<RawSpinlock, _>::new(Manual);
/// ```
#[derive(Debug)]
pub struct TalcLock<R: lock_api::RawMutex, S: Source, B: Binning> {
    mutex: lock_api::Mutex<R, Talc<S, B>>,
}

impl<R: lock_api::RawMutex, S: Source, B: Binning> TalcLock<R, S, B> {
    /// Create a new [`TalcLock`].
    pub const fn new(source: S) -> Self {
        Self { mutex: lock_api::Mutex::new(Talc::new(source)) }
    }

    /// Lock the mutex and access the inner [`Talc`].
    #[track_caller]
    pub fn lock(&self) -> lock_api::MutexGuard<'_, R, Talc<S, B>> {
        self.mutex.lock()
    }

    /// Try to lock the mutex and access the inner [`Talc`].
    pub fn try_lock(&self) -> Option<lock_api::MutexGuard<'_, R, Talc<S, B>>> {
        self.mutex.try_lock()
    }

    /// Returns a mutable reference to the inner [`Talc`].
    ///
    /// This avoids locking, as having a mutable reference statically
    /// guarantees that `self` is not locked.
    pub fn get_mut(&mut self) -> &mut Talc<S, B> {
        self.mutex.get_mut()
    }

    /// Retrieve the inner [`Talc`].
    pub fn into_inner(self) -> Talc<S, B> {
        self.mutex.into_inner()
    }
}


crate::impl_alloc_traits_for_talc_wrapper!(
    impl [R: lock_api::RawMutex, S: Source, B: Binning] TalcLock<R, S, B> {
        acquire: |this| this.lock(),
        release_and_reacquire: |guard| drop(guard), |this| this.lock()
    }
);
