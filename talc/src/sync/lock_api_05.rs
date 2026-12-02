//! [`TalcLock`] built on `lock_api` 0.5 instead of the crate's default
//! `lock_api` 0.4 dependency, for mutex crates (e.g. `spinning_top` 0.4) that
//! only implement the 0.5 `RawMutex` trait.
//!
//! See [`TalcLock`](crate::sync::TalcLock) for the lock_api-0.4-based version
//! and its documentation, which this type otherwise mirrors exactly.

use crate::{base::Talc, base::binning::Binning, source::Source};

pub use lock_api_05 as lock_api;

/// Wraps a mutex-locked [`Talc`], using `lock_api` 0.5's [`RawMutex`](lock_api_05::RawMutex).
///
/// See [`TalcLock`](crate::sync::TalcLock) (the `lock_api` 0.4 version) for full documentation.
#[derive(Debug)]
pub struct TalcLock<R: lock_api_05::RawMutex, S: Source, B: Binning> {
    mutex: lock_api_05::Mutex<R, Talc<S, B>>,
}

impl<R: lock_api_05::RawMutex, S: Source, B: Binning> TalcLock<R, S, B> {
    /// Create a new [`TalcLock`].
    pub const fn new(source: S) -> Self {
        Self { mutex: lock_api_05::Mutex::new(Talc::new(source)) }
    }

    /// Lock the mutex and access the inner [`Talc`].
    #[track_caller]
    pub fn lock(&self) -> lock_api_05::MutexGuard<'_, R, Talc<S, B>> {
        self.mutex.lock()
    }

    /// Try to lock the mutex and access the inner [`Talc`].
    pub fn try_lock(&self) -> Option<lock_api_05::MutexGuard<'_, R, Talc<S, B>>> {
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
    impl [R: lock_api_05::RawMutex, S: Source, B: Binning] TalcLock<R, S, B> {
        acquire: |this| this.lock(),
        release_and_reacquire: |guard| drop(guard), |this| this.lock()
    }
);
