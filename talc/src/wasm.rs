#![doc = include_str!("../README_WASM.md")]

use core::ptr::NonNull;

use crate::{base::binning::Binning, cell::TalcSyncCell, ptr_utils, source::Claim};

/// A binning configuration optimized for WebAssembly.
///
/// Why does WebAssembly get its own bin config?
/// - `wasm32` has instructions for 64-bit numbers, which requires
///     less instructions than using two `usize`s for the availability bitfield.
pub struct WasmBinning;
impl Binning for WasmBinning {
    #[cfg(not(target_arch = "wasm64"))]
    type AvailabilityBitField = u64;

    #[cfg(target_arch = "wasm64")]
    type AvailabilityBitField = [usize; 2];

    fn size_to_bin(size: usize) -> u32 {
        #[cfg(not(target_arch = "wasm64"))]
        {
            crate::base::binning::linear_extent_then_linearly_divided_exponential_binning::<2, 8>(
                size,
            )
        }

        #[cfg(target_arch = "wasm64")]
        {
            crate::base::binning::linear_extent_then_linearly_divided_exponential_binning::<4, 8>(
                size,
            )
        }
    }
}

/// Type alias for the return value of [`new_wasm_arena_allocator`].
pub type WasmArenaTalc = TalcSyncCell<Claim, WasmBinning>;

/// Yields a [`GlobalAlloc`](core::alloc::GlobalAlloc) implementation that
/// allocates out of a fixed-size region of memory.
///
/// See the [module docs](self) for more details.
///
/// # Panics
///
/// Panics if the target is not single-threaded WebAssembly.
/// This is required to avoid creating a `TalcSyncCell` on
/// a platform where it is unsafe.
///
/// # Safety
///
/// The safety invariants required by [`Claim::array`] must be upheld for `arena`.
///
/// In short, you're handing full control of the memory to the allocator;
/// do not mutate it until the allocator is dropped or the memory arena is manually truncated.
///
/// # Example
///
/// ```
/// #[cfg(all(not(target_feature = "atomics"), target_family = "wasm"))]
/// #[global_allocator]
/// static TALC: talc::wasm::WasmArenaTalc = {
///     use core::mem::MaybeUninit;
///     static mut MEMORY: [MaybeUninit<u8>; 0x8000000] = [MaybeUninit::uninit(); 0x8000000];
///     // SAFETY: the memory for MEMORY is never modified externally. It's the allocator's.
///     unsafe { talc::wasm::new_wasm_arena_allocator(&raw mut MEMORY) }
/// };
/// ```
pub const unsafe fn new_wasm_arena_allocator<T, const N: usize>(
    arena: *mut [T; N],
) -> WasmArenaTalc {
    TalcSyncCell::new_wasm(Claim::array(arena))
}

/// Type alias for the return value of [`new_wasm_dynamic_allocator`].
pub type WasmDynamicTalc = TalcSyncCell<WasmGrowAndExtend, WasmBinning>;

/// Yields a [`GlobalAlloc`](core::alloc::GlobalAlloc) implementation that
/// dynamically requests memory from the WebAssembly memory space as needed.
///
/// See the [module docs](self) for more details.
///
/// # Panics
///
/// Panics if the target is not single-threaded WebAssembly.
/// This is required to avoid creating a `TalcSyncCell` on
/// a platform where it is unsafe.
///
/// # Examples
///
/// ```
/// use talc::wasm::*;
///
/// #[cfg(all(not(target_feature = "atomics"), target_family = "wasm"))]
/// #[global_allocator]
/// static TALC: WasmDynamicTalc = new_wasm_dynamic_allocator();
/// ```
pub const fn new_wasm_dynamic_allocator() -> WasmDynamicTalc {
    TalcSyncCell::new_wasm(WasmGrowAndExtend::new())
}

/// This source requests memory from the WebAssembly memory subsystem as needed.
///
/// Unlike [`WasmGrowAndExtend`] it always creates new heaps; never extends the previous.
/// This increases fragmentation, decreasing memory efficiency somewhat,
/// but makes the compiled WebAssembly module smaller.
///
/// This is the 64KiB-page-size special case of [`page_size::WasmGrowAndClaim`];
/// use that directly if the WebAssembly memory being grown has a non-default page size.
///
/// # Heap management
///
/// Manual heap management (i.e. using [`Talc::claim`](crate::base::Talc::claim),
/// [`Talc::resize`](crate::base::Talc::resize), etc.) directly is not allowed, and will cause UB.
#[derive(Debug)]
pub struct WasmGrowAndClaim;

unsafe impl crate::source::Source for WasmGrowAndClaim {
    fn acquire<B: Binning>(
        talc: &mut crate::base::Talc<Self, B>,
        layout: core::alloc::Layout,
    ) -> Result<(), ()> {
        grow_and_claim::<Self, B, DEFAULT_PAGE_SIZE>(talc, layout)
    }
}

/// This source requests memory from the WebAssembly memory subsystem as needed.
///
/// Unlike [`WasmGrowAndExtend`] it attempts to extend the heap instead of establishing
/// new heaps. This reduced fragmentation, increasing memory efficiency somewhat,
/// but makes the compiled WebAssembly module a little bigger.
///
/// This is the 64KiB-page-size special case of [`page_size::WasmGrowAndExtend`];
/// use that directly if the WebAssembly memory being grown has a non-default page size.
///
/// # Heap management
///
/// Manual heap management (i.e. using [`Talc::claim`](crate::base::Talc::claim),
/// [`Talc::resize`](crate::base::Talc::resize), etc.) directly is not allowed, and will cause UB.
#[derive(Debug, Default)]
pub struct WasmGrowAndExtend {
    end: Option<NonNull<u8>>,
}

impl WasmGrowAndExtend {
    /// Create a [`WasmGrowAndExtend`] source.
    ///
    /// This is an source that requests more memory
    /// from the WebAssembly memory subsystem as needed,
    /// extending the arena to encompass the additional memory.
    pub const fn new() -> Self {
        Self { end: None }
    }
}

// SAFETY: does not invoke a Rust allocator or use allocated container types.
unsafe impl crate::source::Source for WasmGrowAndExtend {
    fn acquire<B: Binning>(
        talc: &mut crate::base::Talc<Self, B>,
        layout: core::alloc::Layout,
    ) -> Result<(), ()> {
        let end = talc.source.end.take();
        let new_end = grow_and_extend::<Self, B, DEFAULT_PAGE_SIZE>(end, talc, layout)?;
        talc.source.end = new_end;
        Ok(())
    }
}

/// Generic, custom-page-size versions of [`WasmGrowAndClaim`] and [`WasmGrowAndExtend`].
///
/// These are intended to add explicit support for the
/// [custom-page-sizes proposal](https://github.com/WebAssembly/custom-page-sizes).
pub mod page_size {
    use super::Binning;
    use core::ptr::NonNull;

    /// This source requests memory from the WebAssembly memory subsystem as needed.
    ///
    /// Unlike [`WasmGrowAndExtend`] it always creates new heaps; never extends the previous.
    /// This increases fragmentation, decreasing memory efficiency somewhat,
    /// but makes the compiled WebAssembly module smaller.
    ///
    /// # Page size
    ///
    /// `PAGE_SIZE` must match the page size of the WebAssembly memory this source grows,
    /// i.e. the unit `memory.grow`/`memory.size` operate in.
    ///
    /// `PAGE_SIZE` must be a power of two.
    ///
    /// # Heap management
    ///
    /// Manual heap management (i.e. using [`Talc::claim`](crate::base::Talc::claim),
    /// [`Talc::resize`](crate::base::Talc::resize), etc.) directly is not allowed, and will cause UB.
    #[derive(Debug)]
    pub struct WasmGrowAndClaim<const PAGE_SIZE: usize>;

    impl<const PAGE_SIZE: usize> WasmGrowAndClaim<PAGE_SIZE> {
        const PAGE_SIZE_IS_POWER_OF_TWO: () = assert!(PAGE_SIZE.is_power_of_two());
    }

    unsafe impl<const PAGE_SIZE: usize> crate::source::Source for WasmGrowAndClaim<PAGE_SIZE> {
        fn acquire<B: Binning>(
            talc: &mut crate::base::Talc<Self, B>,
            layout: core::alloc::Layout,
        ) -> Result<(), ()> {
            let () = Self::PAGE_SIZE_IS_POWER_OF_TWO;

            super::grow_and_claim::<Self, B, PAGE_SIZE>(talc, layout)
        }
    }

    /// This source requests memory from the WebAssembly memory subsystem as needed.
    ///
    /// Unlike [`WasmGrowAndClaim`] it attempts to extend the heap instead of establishing
    /// new heaps. This reduced fragmentation, increasing memory efficiency somewhat,
    /// but makes the compiled WebAssembly module a little bigger.
    ///
    /// # Page size
    ///
    /// `PAGE_SIZE` must match the page size of the WebAssembly memory this source grows,
    /// i.e. the unit `memory.grow`/`memory.size` operate in.
    ///
    /// `PAGE_SIZE` must be a power of two.
    ///
    /// # Heap management
    ///
    /// Manual heap management (i.e. using [`Talc::claim`](crate::base::Talc::claim),
    /// [`Talc::resize`](crate::base::Talc::resize), etc.) directly is not allowed, and will cause UB.
    #[derive(Debug, Default)]
    pub struct WasmGrowAndExtend<const PAGE_SIZE: usize> {
        end: Option<NonNull<u8>>,
    }

    impl<const PAGE_SIZE: usize> WasmGrowAndExtend<PAGE_SIZE> {
        const PAGE_SIZE_IS_POWER_OF_TWO: () = assert!(PAGE_SIZE.is_power_of_two());

        /// Create a [`WasmGrowAndExtend`] source.
        ///
        /// This is an source that requests more memory
        /// from the WebAssembly memory subsystem as needed,
        /// extending the arena to encompass the additional memory.
        pub const fn new() -> Self {
            let () = Self::PAGE_SIZE_IS_POWER_OF_TWO;
            Self { end: None }
        }
    }

    // SAFETY: does not invoke a Rust allocator or use allocated container types.
    unsafe impl<const PAGE_SIZE: usize> crate::source::Source for WasmGrowAndExtend<PAGE_SIZE> {
        fn acquire<B: Binning>(
            talc: &mut crate::base::Talc<Self, B>,
            layout: core::alloc::Layout,
        ) -> Result<(), ()> {
            let end = talc.source.end.take();
            let new_end = super::grow_and_extend::<Self, B, PAGE_SIZE>(end, talc, layout)?;
            talc.source.end = new_end;
            Ok(())
        }
    }
}

/// Growth strategy: just try to grow enough to avoid OOM again on this allocation.
/// Performance testing shows that it works well even in random actions.
fn grow_and_claim<S: crate::source::Source, B: Binning, const PAGE_SIZE: usize>(
    talc: &mut crate::base::Talc<S, B>,
    layout: core::alloc::Layout,
) -> Result<(), ()> {
    let delta_pages = delta_pages_for::<PAGE_SIZE>(layout);

    let prev_memory_end = match memory_grow::<0>(delta_pages) {
        usize::MAX => return Err(()),
        prev => prev,
    };

    let grown_base = (prev_memory_end * PAGE_SIZE) as *mut u8;
    let grown_size = delta_pages * PAGE_SIZE;

    // This should always succeed. If it doesn't though, return Err(())
    match unsafe { talc.claim(grown_base, grown_size) } {
        Some(_) => Ok(()),
        None => Err(()),
    }
}

/// Growth strategy: just try to grow enough to avoid OOM again on this allocation.
///
/// `end` is taken by value (rather than `&mut`) specifically so this can be shared between
/// the plain and custom-page-size `WasmGrowAndExtend`s: it'd otherwise conflict with the `talc`
/// borrow, since in both cases `end` lives behind `talc.source`. The caller is expected to
/// `take()` it out of `talc.source.end` beforehand and store the result back afterward.
fn grow_and_extend<S: crate::source::Source, B: Binning, const PAGE_SIZE: usize>(
    mut end: Option<NonNull<u8>>,
    talc: &mut crate::base::Talc<S, B>,
    layout: core::alloc::Layout,
) -> Result<Option<NonNull<u8>>, ()> {
    let delta_pages = delta_pages_for::<PAGE_SIZE>(layout);

    let prev_memory_end = match memory_grow::<0>(delta_pages) {
        usize::MAX => return Err(()),
        prev => prev,
    };

    let new_base = (prev_memory_end * PAGE_SIZE) as *mut u8;
    let new_bytes = delta_pages * PAGE_SIZE;
    let new_end = ptr_utils::saturating_ptr_add(new_base, new_bytes);

    // try to get base & end, which will fail if prev_heap is empty
    // otherwise the allocator has been initialized previously
    if let Some(old_end) = end.take() {
        if old_end.as_ptr() == new_base {
            let new_end = unsafe { talc.extend(old_end, new_end) };
            return Ok(Some(new_end));
        }
    }

    Ok(unsafe { talc.claim(new_base, new_bytes) })
}

/// Default WASM page size is 64KiB
const DEFAULT_PAGE_SIZE: usize = 1024 * 64;

/// Pages a claimed/extended heap needs to fit `layout`, accounting for the
/// chunk's required size, claim overhead, and alignment padding. Undersizing
/// this makes `allocate` acquire heaps that can never fit the allocation,
/// looping until the wasm memory limit.
fn delta_pages_for<const PAGE_SIZE: usize>(layout: core::alloc::Layout) -> usize {
    let mut required =
        crate::base::chunk::required_chunk_size(layout.size()) + crate::base::CHUNK_UNIT;
    if layout.align() > crate::base::CHUNK_UNIT {
        required += layout.align();
    }
    (required + (PAGE_SIZE - 1)) / PAGE_SIZE
}

#[cfg(target_arch = "wasm32")]
use core::arch::wasm32::memory_grow;
#[cfg(target_arch = "wasm64")]
use core::arch::wasm64::memory_grow;
#[cfg(not(any(target_arch = "wasm32", target_arch = "wasm64")))]
fn memory_grow<const M: usize>(_pages: usize) -> usize {
    panic!("not running on wasm32 or wasm64")
}
