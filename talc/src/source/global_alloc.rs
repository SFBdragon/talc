use core::{
    alloc::{GlobalAlloc, Layout},
    fmt::Debug,
    mem::{align_of, size_of},
    ptr::{NonNull, addr_of_mut},
};

use crate::{
    base::binning::Binning,
    base::{CHUNK_UNIT, Talc},
    node::Node,
    ptr_utils,
};

use super::Source;

/// Source memory from a backing allocator on-demand.
///
/// This will also release memory back to the allocator when memory blocks are freed up.
///
/// # Heap management
///
/// This [`Source`] places metadata around heaps to manage them.
///
/// Therefore manual heap management (i.e. using [`Talc::claim`], [`Talc::resize`], etc.)
/// directly is not allowed, and will cause UB.
///
/// # Example
///
/// ```
/// # extern crate talc;
/// use allocator_api2::alloc::{Allocator, System, Layout};
///
/// let talc = talc::TalcCell::new(unsafe { talc::source::GlobalAllocSource::new(System) });
/// let allocation = talc.allocate(Layout::new::<[usize; 500]>());
/// ```
#[derive(Debug)]
pub struct GlobalAllocSource<G: GlobalAlloc> {
    block_size: usize,
    allocator: G,
    allocation_chain: Option<NonNull<Option<NonNull<Node>>>>,
}

// SAFETY: GlobalAllocSource has ownership semantics over the `allocation_chain` pointee.
unsafe impl<G: GlobalAlloc + Send> Send for GlobalAllocSource<G> {}

/// 1 MiB, chosen pretty arbitrarily.
const DEFAULT_BLOCK_SIZE: usize = 1 << 20;

impl<G: GlobalAlloc> GlobalAllocSource<G> {
    /// Create a new [`GlobalAllocSource`] with the given allocator.
    ///
    /// A default minimum block size per allocation is used.
    /// This is subject to change. If you need a specific value,
    /// use [`GlobalAllocSource::with_block_size`] instead.
    pub const fn new(allocator: G) -> Self {
        Self { block_size: DEFAULT_BLOCK_SIZE, allocator, allocation_chain: None }
    }

    /// Create a new [`GlobalAllocSource`] with the given allocator and power-of-two block size.
    ///
    /// # Panics
    ///
    /// Panics if `block_size` is not a power of two. This might be relaxed in the future.
    ///
    /// Panics if `block_size` is greater than `isize::MAX / 2`.
    pub const fn with_block_size(allocator: G, block_size: usize) -> Self {
        assert!(block_size.is_power_of_two(), "block_size must be a power of two");
        assert!(
            block_size <= isize::MAX as usize,
            "block_size may not be bigger than isize::MAX / 2"
        );

        Self { block_size, allocator, allocation_chain: None }
    }
}

unsafe impl<G: GlobalAlloc + Debug> Source for GlobalAllocSource<G> {
    fn acquire<B: Binning>(talc: &mut Talc<Self, B>, layout: Layout) -> Result<(), ()> {
        // Account for the size and potential overhead from alignment.
        // Allocating extra space isn't a big deal; more space for future
        // allocations to make use of.
        let mut required_size = layout.size() + layout.align();

        // Extra space for Talc's internal heap alignment on either side.
        // I believe this is 1 byte more than absolutely necessary.
        // (TODO document the memory layout well and confirm this.)
        required_size += CHUNK_UNIT + CHUNK_UNIT;
        // Extra space for the footer.
        required_size += size_of::<Footer>();

        if !talc.is_metadata_established() {
            //
            required_size += crate::min_first_heap_layout::<B>().size();
            // Ensure there's additional space to establish the in-heap chain pointer too.
            required_size += size_of::<Option<NonNull<Node>>>();
        }

        // Avoid wrapping to zero. Shouldn't practically ever happen, so the branch is very predictable.
        let required_blocks = required_size.checked_add(talc.source.block_size - 1).ok_or(())?
            & !(talc.source.block_size - 1);

        debug_assert!(CHUNK_UNIT > align_of::<Footer>());
        let layout = Layout::from_size_align(required_blocks, BLOCK_ALIGN).map_err(|_| ())?;
        let allocation = unsafe { talc.source.allocator.alloc(layout) };

        if allocation.is_null() {
            return Err(());
        }

        let mut base_offset = 0;

        let meta = if let Some(meta) = talc.source.allocation_chain {
            meta.as_ptr()
        } else {
            let meta = ptr_utils::align_up_by(allocation, align_of::<Option<NonNull<Node>>>())
                .cast::<Option<NonNull<Node>>>();

            unsafe {
                *meta = None;
            }

            base_offset = size_of::<Option<NonNull<Node>>>() + meta as usize - allocation as usize;

            let allocation_chain = NonNull::new(meta);
            debug_assert!(allocation_chain.is_some());
            talc.source.allocation_chain = allocation_chain;

            meta
        };

        let heap_end = unsafe {
            talc.claim(
                allocation.wrapping_add(base_offset),
                required_blocks - base_offset - size_of::<Footer>(),
            )
            .unwrap_unchecked()
        };

        unsafe {
            let footer = heap_end.as_ptr().cast::<Footer>();
            Node::link_at(addr_of_mut!((*footer).node), Node { next: *meta, next_of_prev: meta });
            (*footer).base = allocation;
            (*footer).size = required_blocks;
        }

        Ok(())
    }

    const TRACK_HEAP_END: bool = true;

    unsafe fn resize(
        &mut self,
        chunk_base: *mut u8,
        heap_end: *mut u8,
        is_heap_base: bool,
    ) -> *mut u8 {
        if is_heap_base {
            let footer = heap_end.cast::<Footer>();
            Node::unlink((*footer).node);

            let layout = Layout::from_size_align_unchecked((*footer).size, BLOCK_ALIGN);
            self.allocator.dealloc((*footer).base, layout);

            chunk_base
        } else {
            heap_end
        }
    }
}

impl<G: GlobalAlloc> Drop for GlobalAllocSource<G> {
    fn drop(&mut self) {
        if let Some(chain) = self.allocation_chain {
            unsafe {
                for node_ptr in Node::iter_mut(chain.as_ptr().read()) {
                    let footer = node_ptr.cast::<Footer>().as_ptr();
                    let layout = Layout::from_size_align_unchecked((*footer).size, BLOCK_ALIGN);
                    self.allocator.dealloc((*footer).base, layout);
                }
            }
        }
    }
}

#[repr(C)] // ensure the node ptr is the same as the footer ptr
struct Footer {
    node: Node,
    base: *mut u8,
    size: usize,
}

const BLOCK_ALIGN: usize = 1;
