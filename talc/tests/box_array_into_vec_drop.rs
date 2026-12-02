//! Regression test for a Stacked Borrows bug.
//!
//! `Talc::deallocate`/`try_grow_in_place`/`shrink` derive the
//! address of Talc's allocation metadata/boundary tag via pointer arithmetic
//! from the caller-supplied allocation pointer. That pointer's provenance
//! isn't guaranteed to extend beyond the Layout.
//! For example: converting `Box<[T; N]>` into `Vec<T>` moves the box
//! through `ManuallyDrop::new`, which narrows the resulting pointer's
//! Stacked Borrows provenance to `size_of::<[T; N]>()` bytes.
//!
//! The solution is to expose the pointer's provenance in `claim`/`extend`
//! and `reexpose` it in `deallocate`/`try_grow_in_place`/`shrink` as Talc
//! is in no way designed to keep track of the metadata locations separately.
//! This avoided MIRI crashing out over stacked borrows violations.
//!
//! Run under `cargo +nightly miri test -p talc --test box_array_into_vec_drop`.

use spinning_top::RawSpinlock;
use talc::{TalcLock, source::GlobalAllocSource};

#[global_allocator]
static TALC: TalcLock<RawSpinlock, GlobalAllocSource<std::alloc::System>> =
    TalcLock::new(GlobalAllocSource::new(std::alloc::System));

#[test]
fn box_array_into_vec_drop_does_not_trigger_stacked_borrows_ub() {
    // Repeated so the same (or nearby) bytes get reused across several
    // narrow-retag/deallocate cycles.
    for _ in 0..8 {
        let boxed: Box<[u8; 7]> = Box::new([1, 2, 3, 4, 5, 6, 7]);
        let boxed_slice: Box<[u8]> = boxed;
        let vec: Vec<u8> = boxed_slice.into_vec();
        assert_eq!(vec, [1, 2, 3, 4, 5, 6, 7]);
        drop(vec);
    }
}
