//! This remains as a regression test.
//!
//! Originally, it would crash in MIRI due to a trivial big in GlobalAllocSource:
//! mismatched alignment values were passed to the deallocate function (too high alignment)
//! which was UB.
//!
//! It remains as another example of using GlobalAllocSource.

use std::alloc::{GlobalAlloc, Layout};

use allocator_api2::alloc::Allocator;
use talc::{TalcCell, source::GlobalAllocSource};

#[derive(Debug)]
struct MiriAlloc;

unsafe impl GlobalAlloc for MiriAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        std::alloc::alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        std::alloc::dealloc(ptr, layout);
    }
}

fn main() {
    let talc = TalcCell::new(GlobalAllocSource::new(MiriAlloc));

    // Trigger the first heap acquisition.
    let layout = Layout::from_size_align(64, 8).unwrap();
    let _allocation = talc.allocate(layout).expect("allocation failed");

    // Trigger GlobalAllocSource::drop.
    drop(talc);
}
