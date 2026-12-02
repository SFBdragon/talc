//! [`impl_alloc_traits_for_talc_wrapper!`] generates [`GlobalAlloc`](core::alloc::GlobalAlloc)
//! and [`Allocator`](allocator_api2::alloc::Allocator) implementations for a type that
//! wraps [`Talc`](crate::base::Talc), given an expression for acquiring access to it.
//!
//! This is what [`TalcCell`](crate::cell::TalcCell) and
//! [`TalcLock`](crate::sync::TalcLock) are built on, and may make implementing
//! custom wrappers with their own semantics more easily done.

/// Implements [`GlobalAlloc`](core::alloc::GlobalAlloc) and
/// [`Allocator`](allocator_api2::alloc::Allocator) for a type that wraps
/// [`Talc`](crate::base::Talc).
///
/// `acquire` is an expression that takes the implementor and returns a value
/// that `DerefMut`s to `Talc<S, B>`. It may be evaluated more than once per call.
///
/// For reallocations/grows/shrinks whose copy is larger than
/// `release_and_reacquire_threshold` bytes (defaults to
/// [`DEFAULT_RELEASE_AND_REACQUIRE_THRESHOLD`] if omitted), if
/// `release_and_reacquire` is given, the guard obtained via `acquire` is
/// dropped via `release` before the copy and a fresh one obtained via
/// `reacquire` afterwards. This avoids holding a lock across a large
/// `memcpy`. If `release_and_reacquire` is omitted, the original guard is
/// always held across the whole call. This only matters where the lock
/// is contended.
///
/// # Example
///
/// This implements [`GlobalAlloc`](core::alloc::GlobalAlloc) and
/// [`Allocator`](allocator_api2::alloc::Allocator) for a custom
/// [`TalcLock`](crate::sync::TalcLock) implementation, using `lock_api`.
///
/// ```ignore
/// talc::impl_alloc_traits_for_talc_wrapper!(
///     impl [R: lock_api::RawMutex, S: Source, B: Binning] MyTalcLock<R, S, B> {
///         acquire: |this| this.lock(),
///         release_and_reacquire: |guard| drop(guard), |this| this.lock(),
///         release_and_reacquire_threshold: 0x8000
///     }
/// );
/// ```
#[macro_export]
macro_rules! impl_alloc_traits_for_talc_wrapper {
    (
        impl [$($gen:tt)*] $ty:ty
        $(where [$($where_clause:tt)*])?
        {
            acquire: |$self1:ident| $acquire:expr
            $(, release_and_reacquire: |$guard:ident| $release:expr, |$self2:ident| $reacquire:expr)?
            $(, release_and_reacquire_threshold: $threshold:expr)?
        }
    ) => {
        #[deny(unsafe_op_in_unsafe_fn)]
        unsafe impl<$($gen)*> ::core::alloc::GlobalAlloc for $ty
        $(where $($where_clause)*)?
        {
            #[inline]
            #[track_caller]
            unsafe fn alloc(&self, layout: ::core::alloc::Layout) -> *mut u8 {
                let $self1 = self;
                let mut __talc = $acquire;

                // SAFETY: the caller of `GlobalAlloc::alloc` guarantees `layout` has nonzero size.
                unsafe { __talc.allocate(layout) }.map_or(::core::ptr::null_mut(), |nn| nn.as_ptr())
            }

            #[inline]
            #[track_caller]
            unsafe fn dealloc(&self, ptr: *mut u8, layout: ::core::alloc::Layout) {
                let $self1 = self;
                let mut __talc = $acquire;

                // SAFETY: the caller of `GlobalAlloc::dealloc` guarantees `ptr`/`layout`
                // describe a live allocation previously made by this allocator.
                unsafe { __talc.deallocate(ptr, layout) };
            }

            #[inline]
            #[track_caller]
            unsafe fn alloc_zeroed(&self, layout: ::core::alloc::Layout) -> *mut u8 {
                let size = layout.size();

                // SAFETY: the safety contract for `alloc` must be upheld by the caller.
                let ptr = unsafe { self.alloc(layout) };

                if !ptr.is_null() {
                    // SAFETY: as allocation succeeded, the region from `ptr`
                    // of size `size` is guaranteed to be valid for writes.
                    unsafe { ::core::ptr::write_bytes(ptr, 0, size) };
                }

                ptr
            }

            #[cfg(not(any(feature = "disable-grow-in-place", feature = "disable-realloc-in-place")))]
            #[track_caller]
            unsafe fn realloc(&self, ptr: *mut u8, old_layout: ::core::alloc::Layout, new_size: usize) -> *mut u8 {
                let $self1 = self;
                let mut __talc = $acquire;

                // SAFETY: guaranteed by caller that `ptr` was previously allocated by
                // this allocator given the layout `old_layout`.
                if unsafe { __talc.try_realloc_in_place(ptr, old_layout, new_size) } {
                    return ptr;
                }

                // grow in-place failed, reallocate manually

                // SAFETY: guaranteed by caller that `new_size` is a valid layout size
                let __new_layout = unsafe {
                    ::core::alloc::Layout::from_size_align_unchecked(new_size, old_layout.align())
                };

                // SAFETY: guaranteed by caller that `new_size` is nonzero
                let __allocation = match unsafe { __talc.allocate(__new_layout) } {
                    Some(ptr) => ptr.as_ptr(),
                    None => return ::core::ptr::null_mut(),
                };

                // Shrink always succeeds, only growing the allocation might fail,
                // so `old_layout.size() < new_size` here, and thus we just copy
                // all the old allocation bytes.

                if old_layout.size() > $crate::__talc_release_and_reacquire_threshold!($($threshold)?) {
                    $( let $guard = __talc; $release; )?

                    // SAFETY: `__allocation` is a fresh, separate allocation, valid for
                    // writes of `old_layout.size()` bytes, and cannot overlap `ptr`.
                    unsafe { __allocation.copy_from_nonoverlapping(ptr, old_layout.size()) };

                    $( __talc = { let $self2 = self; $reacquire }; )?
                } else {
                    // SAFETY: see above.
                    unsafe { __allocation.copy_from_nonoverlapping(ptr, old_layout.size()) };
                }

                // SAFETY: guaranteed by caller that `ptr`/`old_layout` describe a
                // live allocation previously made by this allocator.
                unsafe { __talc.deallocate(ptr, old_layout) };

                __allocation
            }

            #[cfg(all(feature = "disable-grow-in-place", not(feature = "disable-realloc-in-place")))]
            #[track_caller]
            unsafe fn realloc(&self, ptr: *mut u8, old_layout: ::core::alloc::Layout, new_size: usize) -> *mut u8 {
                let $self1 = self;
                let mut __talc = $acquire;

                if new_size <= old_layout.size() {
                    // SAFETY: guaranteed by caller that `ptr` was previously allocated by
                    // this allocator given the layout `old_layout`.
                    unsafe { __talc.shrink(ptr, old_layout, new_size) };
                    return ptr;
                }

                // grow in-place failed, reallocate manually

                // SAFETY: guaranteed by caller that `new_size` is a valid layout size
                let __new_layout = unsafe {
                    ::core::alloc::Layout::from_size_align_unchecked(new_size, old_layout.align())
                };

                // SAFETY: guaranteed by caller that `new_size` is nonzero
                let ::core::option::Option::Some(__allocation) = (unsafe { __talc.allocate(__new_layout) }) else {
                    return ::core::ptr::null_mut();
                };

                // Shrink always succeeds, only growing the allocation might fail,
                // so `old_layout.size() < new_size` here, and thus we just copy
                // all the old allocation bytes.
                if old_layout.size() > $crate::__talc_release_and_reacquire_threshold!($($threshold)?) {
                    $( let $guard = __talc; $release; )?

                    // SAFETY: `__allocation` is a fresh, separate allocation, valid for
                    // writes of `old_layout.size()` bytes, and cannot overlap `ptr`.
                    unsafe { __allocation.as_ptr().copy_from_nonoverlapping(ptr, old_layout.size()) };

                    $( __talc = { let $self2 = self; $reacquire }; )?
                } else {
                    // SAFETY: see above.
                    unsafe { __allocation.as_ptr().copy_from_nonoverlapping(ptr, old_layout.size()) };
                }

                // SAFETY: guaranteed by caller that `ptr`/`old_layout` describe a
                // live allocation previously made by this allocator.
                unsafe { __talc.deallocate(ptr, old_layout) };

                __allocation.as_ptr()
            }

            #[cfg(feature = "disable-realloc-in-place")]
            unsafe fn realloc(&self, ptr: *mut u8, layout: ::core::alloc::Layout, new_size: usize) -> *mut u8 {
                // SAFETY: the caller must ensure that the `new_size` does not overflow.
                // `layout.align()` comes from a `Layout` and is thus guaranteed to be valid.
                let __new_layout =
                    unsafe { ::core::alloc::Layout::from_size_align_unchecked(new_size, layout.align()) };
                // SAFETY: the caller must ensure that `new_layout` is greater than zero.
                let __new_ptr = unsafe { self.alloc(__new_layout) };
                if !__new_ptr.is_null() {
                    // SAFETY: the previously allocated block cannot overlap the newly allocated block.
                    // The safety contract for `dealloc` must be upheld by the caller.
                    unsafe {
                        ::core::ptr::copy_nonoverlapping(
                            ptr,
                            __new_ptr,
                            ::core::cmp::min(layout.size(), new_size),
                        );
                        self.dealloc(ptr, layout);
                    }
                }
                __new_ptr
            }
        }

        #[deny(unsafe_op_in_unsafe_fn)]
        unsafe impl<$($gen)*> ::allocator_api2::alloc::Allocator for $ty
        $(where $($where_clause)*)?
        {
            #[inline]
            fn allocate(
                &self,
                layout: ::allocator_api2::alloc::Layout,
            ) -> ::core::result::Result<::core::ptr::NonNull<[u8]>, ::allocator_api2::alloc::AllocError> {
                if layout.size() == 0 {
                    // SAFETY: `layout.align()` is nonzero.
                    let dangling =
                        unsafe { ::core::ptr::NonNull::new_unchecked(layout.align() as *mut u8) };
                    return ::core::result::Result::Ok($crate::wrapper::__nonnull_slice_from_raw_parts(
                        dangling, 0,
                    ));
                }

                let $self1 = self;
                let mut __talc = $acquire;
                // SAFETY: ensured the size is not zero above.
                unsafe { __talc.allocate(layout) }
                    .map(|nn| $crate::wrapper::__nonnull_slice_from_raw_parts(nn, layout.size()))
                    .ok_or(::allocator_api2::alloc::AllocError)
            }

            #[inline]
            unsafe fn deallocate(&self, ptr: ::core::ptr::NonNull<u8>, layout: ::allocator_api2::alloc::Layout) {
                if layout.size() != 0 {
                    let $self1 = self;
                    let mut __talc = $acquire;
                    // SAFETY: the caller of `Allocator::deallocate` guarantees `ptr`/`layout`
                    // describe a live allocation previously made by this allocator.
                    unsafe { __talc.deallocate(ptr.as_ptr(), layout) };
                }
            }

            #[inline]
            fn allocate_zeroed(
                &self,
                layout: ::allocator_api2::alloc::Layout,
            ) -> ::core::result::Result<::core::ptr::NonNull<[u8]>, ::allocator_api2::alloc::AllocError> {
                let ptr = ::allocator_api2::alloc::Allocator::allocate(self, layout)?;
                // SAFETY: `allocate` returns a valid memory block
                unsafe { ptr.cast::<u8>().as_ptr().write_bytes(0, ptr.len()) }
                ::core::result::Result::Ok(ptr)
            }

            #[cfg(not(any(feature = "disable-grow-in-place", feature = "disable-realloc-in-place")))]
            unsafe fn grow(
                &self,
                ptr: ::core::ptr::NonNull<u8>,
                old_layout: ::allocator_api2::alloc::Layout,
                new_layout: ::allocator_api2::alloc::Layout,
            ) -> ::core::result::Result<::core::ptr::NonNull<[u8]>, ::allocator_api2::alloc::AllocError> {
                debug_assert!(new_layout.size() >= old_layout.size());

                if old_layout.size() == 0 {
                    return ::allocator_api2::alloc::Allocator::allocate(self, new_layout);
                } else if $crate::wrapper::__is_aligned_to(ptr.as_ptr(), new_layout.align()) {
                    // alignment is fine, try to allocate in-place
                    let $self1 = self;
                    let mut __talc = $acquire;
                    // SAFETY: caller guarantees `ptr`/`old_layout` describe a live allocation
                    // previously made by this allocator, and alignment was just checked above.
                    if unsafe { __talc.try_grow_in_place(ptr.as_ptr(), old_layout, new_layout.size()) } {
                        return ::core::result::Result::Ok($crate::wrapper::__nonnull_slice_from_raw_parts(
                            ptr,
                            new_layout.size(),
                        ));
                    }
                }

                // can't grow in place, reallocate manually

                let $self1 = self;
                let mut __talc = $acquire;
                // SAFETY: `new_layout` is a valid, nonzero-size `Layout` (required by `Allocator::grow`).
                let __allocation =
                    unsafe { __talc.allocate(new_layout) }.ok_or(::allocator_api2::alloc::AllocError)?;

                if old_layout.size() > $crate::__talc_release_and_reacquire_threshold!($($threshold)?) {
                    $( let $guard = __talc; $release; )?
                    // SAFETY: `__allocation` is a fresh, separate allocation, valid for
                    // writes of `old_layout.size()` bytes, and cannot overlap `ptr`
                    // (the old allocation hasn't been deallocated yet).
                    unsafe { __allocation.as_ptr().copy_from_nonoverlapping(ptr.as_ptr(), old_layout.size()) };
                    $( __talc = { let $self2 = self; $reacquire }; )?
                } else {
                    // SAFETY: see above.
                    unsafe { __allocation.as_ptr().copy_from_nonoverlapping(ptr.as_ptr(), old_layout.size()) };
                }

                // SAFETY: caller guarantees `ptr`/`old_layout` describe a live allocation
                // previously made by this allocator.
                unsafe { __talc.deallocate(ptr.as_ptr(), old_layout) };

                ::core::result::Result::Ok($crate::wrapper::__nonnull_slice_from_raw_parts(
                    __allocation,
                    new_layout.size(),
                ))
            }

            #[cfg(any(feature = "disable-grow-in-place", feature = "disable-realloc-in-place"))]
            #[inline]
            unsafe fn grow(
                &self,
                ptr: ::core::ptr::NonNull<u8>,
                old_layout: ::allocator_api2::alloc::Layout,
                new_layout: ::allocator_api2::alloc::Layout,
            ) -> ::core::result::Result<::core::ptr::NonNull<[u8]>, ::allocator_api2::alloc::AllocError> {
                debug_assert!(new_layout.size() >= old_layout.size());

                let new_ptr = ::allocator_api2::alloc::Allocator::allocate(self, new_layout)?;

                // SAFETY: because `new_layout.size()` must be greater than or equal to
                // `old_layout.size()`, both the old and new memory allocation are valid for reads and
                // writes for `old_layout.size()` bytes. Also, because the old allocation wasn't yet
                // deallocated, it cannot overlap `new_ptr`. Thus, the call to `copy_nonoverlapping` is
                // safe. The safety contract for `dealloc` must be upheld by the caller.
                unsafe {
                    ::core::ptr::copy_nonoverlapping(
                        ptr.as_ptr(),
                        new_ptr.as_ptr().cast(),
                        old_layout.size(),
                    );
                    ::allocator_api2::alloc::Allocator::deallocate(self, ptr, old_layout);
                }

                ::core::result::Result::Ok(new_ptr)
            }

            #[inline]
            unsafe fn grow_zeroed(
                &self,
                ptr: ::core::ptr::NonNull<u8>,
                old_layout: ::allocator_api2::alloc::Layout,
                new_layout: ::allocator_api2::alloc::Layout,
            ) -> ::core::result::Result<::core::ptr::NonNull<[u8]>, ::allocator_api2::alloc::AllocError> {
                // SAFETY: the safety contract for `grow` must be upheld by the caller.
                let res = unsafe { ::allocator_api2::alloc::Allocator::grow(self, ptr, old_layout, new_layout) };

                if let ::core::result::Result::Ok(allocation) = res {
                    // SAFETY: `grow` guarantees the new allocation is valid for
                    // `new_layout.size()` bytes, of which the first `old_layout.size()`
                    // are the (already initialized) copied-over old contents.
                    unsafe {
                        allocation
                            .as_ptr()
                            .cast::<u8>()
                            .add(old_layout.size())
                            .write_bytes(0, new_layout.size() - old_layout.size());
                    }
                }

                res
            }

            #[cfg(not(feature = "disable-realloc-in-place"))]
            unsafe fn shrink(
                &self,
                ptr: ::core::ptr::NonNull<u8>,
                old_layout: ::allocator_api2::alloc::Layout,
                new_layout: ::allocator_api2::alloc::Layout,
            ) -> ::core::result::Result<::core::ptr::NonNull<[u8]>, ::allocator_api2::alloc::AllocError> {
                debug_assert!(new_layout.size() <= old_layout.size());

                let $self1 = self;
                let mut __talc = $acquire;

                if new_layout.size() == 0 {
                    if old_layout.size() > 0 {
                        // SAFETY: caller guarantees `ptr`/`old_layout` describe a live
                        // allocation previously made by this allocator.
                        unsafe { __talc.deallocate(ptr.as_ptr(), old_layout) };
                    }

                    // SAFETY: `new_layout.align()` is nonzero.
                    let dangling = unsafe {
                        ::core::ptr::NonNull::new_unchecked(new_layout.align() as *mut u8)
                    };

                    return ::core::result::Result::Ok($crate::wrapper::__nonnull_slice_from_raw_parts(
                        dangling, 0,
                    ));
                }

                if !$crate::wrapper::__is_aligned_to(ptr.as_ptr(), new_layout.align()) {
                    // SAFETY: `new_layout.size()` was just checked to be nonzero above.
                    let __allocation =
                        unsafe { __talc.allocate(new_layout) }.ok_or(::allocator_api2::alloc::AllocError)?;
                    // SAFETY: `__allocation` is a fresh, separate allocation, valid for
                    // writes of `new_layout.size()` (<= `old_layout.size()`) bytes, and
                    // cannot overlap `ptr` (the old allocation hasn't been deallocated yet).
                    unsafe { __allocation.as_ptr().copy_from_nonoverlapping(ptr.as_ptr(), new_layout.size()) };
                    // SAFETY: caller guarantees `ptr`/`old_layout` describe a live
                    // allocation previously made by this allocator.
                    unsafe { __talc.deallocate(ptr.as_ptr(), old_layout) };

                    return ::core::result::Result::Ok($crate::wrapper::__nonnull_slice_from_raw_parts(
                        __allocation,
                        new_layout.size(),
                    ));
                }

                // SAFETY: caller guarantees `ptr`/`old_layout` describe a live allocation
                // previously made by this allocator, and alignment was just checked above.
                unsafe { __talc.shrink(ptr.as_ptr(), old_layout, new_layout.size()) };

                ::core::result::Result::Ok($crate::wrapper::__nonnull_slice_from_raw_parts(
                    ptr,
                    new_layout.size(),
                ))
            }

            #[cfg(feature = "disable-realloc-in-place")]
            unsafe fn shrink(
                &self,
                ptr: ::core::ptr::NonNull<u8>,
                old_layout: ::allocator_api2::alloc::Layout,
                new_layout: ::allocator_api2::alloc::Layout,
            ) -> ::core::result::Result<::core::ptr::NonNull<[u8]>, ::allocator_api2::alloc::AllocError> {
                debug_assert!(new_layout.size() <= old_layout.size());

                let new_ptr = ::allocator_api2::alloc::Allocator::allocate(self, new_layout)?;

                // SAFETY: because `new_layout.size()` must be lower than or equal to
                // `old_layout.size()`, both the old and new memory allocation are valid for reads and
                // writes for `new_layout.size()` bytes. Also, because the old allocation wasn't yet
                // deallocated, it cannot overlap `new_ptr`. Thus, the call to `copy_nonoverlapping` is
                // safe. The safety contract for `dealloc` must be upheld by the caller.
                unsafe {
                    ::core::ptr::copy_nonoverlapping(
                        ptr.as_ptr(),
                        new_ptr.as_ptr().cast(),
                        new_layout.size(),
                    );
                    ::allocator_api2::alloc::Allocator::deallocate(self, ptr, old_layout);
                }

                ::core::result::Result::Ok(new_ptr)
            }
        }
    };
}

/// The default `release_and_reacquire_threshold` used by
/// [`impl_alloc_traits_for_talc_wrapper!`] when none is specified.
///
/// Large enough that releasing/reacquiring the lock around a reallocation's copy
/// is worth it on contention, small enough to not bother otherwise.
///
/// This was tuned for a Zen 3 Ryzen 5 system with ~3000MHz DRAM and spinlocks.
/// It's definitely not universal for other locking schemes, contention likelihoods,
/// or memcpy speeds, but that's not something knowable of the runtime machine in advance.
pub const DEFAULT_RELEASE_AND_REACQUIRE_THRESHOLD: usize = 0x4000;

/// Resolves the optional `release_and_reacquire_threshold` argument of
/// [`impl_alloc_traits_for_talc_wrapper!`] to either the given expression,
/// or [`DEFAULT_RELEASE_AND_REACQUIRE_THRESHOLD`] if none was given.
#[doc(hidden)]
#[macro_export]
macro_rules! __talc_release_and_reacquire_threshold {
    () => {
        $crate::wrapper::DEFAULT_RELEASE_AND_REACQUIRE_THRESHOLD
    };
    ($threshold:expr) => {
        $threshold
    };
}

#[doc(hidden)]
#[inline]
pub fn __is_aligned_to(ptr: *mut u8, align: usize) -> bool {
    (ptr as usize).trailing_zeros() >= align.trailing_zeros()
}

#[doc(hidden)]
#[inline]
pub fn __nonnull_slice_from_raw_parts(
    nn: ::core::ptr::NonNull<u8>,
    len: usize,
) -> ::core::ptr::NonNull<[u8]> {
    // SAFETY: if `nn` is non-null, then the resulting slice is non-null
    unsafe {
        ::core::ptr::NonNull::new_unchecked(::core::ptr::slice_from_raw_parts_mut(nn.as_ptr(), len))
    }
}
