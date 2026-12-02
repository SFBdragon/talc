//! Exercises `TalcLock`'s big-copy lock release-and-reacquire path (anything
//! larger than the internal threshold drops the lock around the `memcpy` and
//! reacquires it afterwards), to confirm data survives the round trip.

use allocator_api2::alloc::{Allocator, Layout};
use spinning_top::RawSpinlock;
use talc::{TalcLock, source::Claim};

#[test]
fn grow_past_the_release_and_reacquire_threshold_preserves_data() {
    const ARENA_SIZE: usize = 1 << 20;
    static mut ARENA: [u8; ARENA_SIZE] = [0; ARENA_SIZE];

    // SAFETY: `ARENA` is only used by this `Claim`/`TalcLock`.
    let talc = TalcLock::<RawSpinlock, _>::new(unsafe { Claim::array(&raw mut ARENA) });

    let small_layout = Layout::from_size_align(64, 8).unwrap();
    let allocation = talc.allocate(small_layout).unwrap().cast::<u8>();

    // SAFETY: `allocation` is valid for `small_layout.size()` bytes.
    unsafe {
        allocation.as_ptr().write_bytes(0xAB, small_layout.size());
    }

    // Comfortably past the macro's internal 0x4000-byte release/reacquire threshold.
    let big_layout = Layout::from_size_align(0x8000, 8).unwrap();

    // SAFETY: `allocation` was allocated with `small_layout` via this allocator,
    // and `big_layout` is a larger size with the same alignment.
    let grown = unsafe { talc.grow(allocation, small_layout, big_layout) }.unwrap().cast::<u8>();

    // SAFETY: `grown` is valid for `small_layout.size()` bytes.
    let preserved = unsafe { core::slice::from_raw_parts(grown.as_ptr(), small_layout.size()) };

    assert!(
        preserved.iter().all(|&b| b == 0xAB),
        "data should survive the release-and-reacquire-around-the-copy path"
    );

    // SAFETY: `grown` was allocated with `big_layout` via this allocator.
    unsafe { talc.deallocate(grown, big_layout) };
}

/// A minimal custom `Talc` wrapper (not `TalcCell`/`TalcLock`) built directly
/// on `impl_alloc_traits_for_talc_wrapper!` with a custom
/// `release_and_reacquire_threshold`, to confirm the field is accepted and
/// that the resulting `GlobalAlloc`/`Allocator` impls still work correctly
/// for a type the macro has never seen before.
struct CustomThresholdTalc<S: talc::source::Source, B: talc::base::binning::Binning> {
    mutex: lock_api::Mutex<RawSpinlock, talc::base::Talc<S, B>>,
}

talc::impl_alloc_traits_for_talc_wrapper!(
    impl [S: talc::source::Source, B: talc::base::binning::Binning] CustomThresholdTalc<S, B> {
        acquire: |this| this.mutex.lock(),
        release_and_reacquire: |guard| drop(guard), |this| this.mutex.lock(),
        release_and_reacquire_threshold: 256
    }
);

// Directly exercises the macro's default-vs-custom dispatch (the actual
// mechanism `release_and_reacquire_threshold` relies on), independent of any
// particular allocator's in-place-growth behavior.
const _: () = assert!(talc::__talc_release_and_reacquire_threshold!(256) == 256);
const _: () = assert!(
    talc::__talc_release_and_reacquire_threshold!()
        == talc::wrapper::DEFAULT_RELEASE_AND_REACQUIRE_THRESHOLD
);

#[test]
fn custom_threshold_wrapper_still_grows_and_preserves_data() {
    use talc::source::Claim;

    const ARENA_SIZE: usize = 1 << 16;
    static mut ARENA: [u8; ARENA_SIZE] = [0; ARENA_SIZE];

    let talc: CustomThresholdTalc<_, talc::DefaultBinning> = CustomThresholdTalc {
        // SAFETY: `ARENA` is only used by this `Claim`/wrapper.
        mutex: lock_api::Mutex::new(talc::base::Talc::new(unsafe { Claim::array(&raw mut ARENA) })),
    };

    let small_layout = Layout::from_size_align(64, 8).unwrap();
    let allocation = talc.allocate(small_layout).unwrap().cast::<u8>();

    // SAFETY: `allocation` is valid for `small_layout.size()` bytes.
    unsafe {
        allocation.as_ptr().write_bytes(0xCD, small_layout.size());
    }

    // Past both the custom (256) and default (0x4000) thresholds.
    let big_layout = Layout::from_size_align(0x8000, 8).unwrap();

    // SAFETY: `allocation` was allocated with `small_layout` via this allocator,
    // and `big_layout` is a larger size with the same alignment.
    let grown = unsafe { talc.grow(allocation, small_layout, big_layout) }.unwrap().cast::<u8>();

    // SAFETY: `grown` is valid for `small_layout.size()` bytes.
    let preserved = unsafe { core::slice::from_raw_parts(grown.as_ptr(), small_layout.size()) };

    assert!(preserved.iter().all(|&b| b == 0xCD), "data should survive the grow");

    // SAFETY: `grown` was allocated with `big_layout` via this allocator.
    unsafe { talc.deallocate(grown, big_layout) };
}
