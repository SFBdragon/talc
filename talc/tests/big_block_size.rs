//! Regression test for <https://github.com/SFBdragon/talc/issues/59>.
//!
//! `with_block_size` previously accepted any power-of-two `block_size`,
//! including ones greater than `isize::MAX`. This led to possible UB
//! scenarios, and this was addressed by using safe arithmetic, layout
//! contruction, and an explicit block size check.

use allocator_api2::alloc::Allocator as _;
use std::alloc::{Layout, System};
use talc::source::{AllocatorSource, GlobalAllocSource};

#[test]
#[should_panic(expected = "block_size may not be bigger than isize::MAX / 2")]
fn global_alloc_source_block_size_over_isize_max_panics() {
    let too_big_block_size = isize::MAX as usize + 1;
    let _ = GlobalAllocSource::with_block_size(System, too_big_block_size);
}

#[test]
#[should_panic(expected = "block_size may not be bigger than isize::MAX / 2")]
fn allocator_source_block_size_over_isize_max_panics() {
    let too_big_block_size = isize::MAX as usize + 1;
    let _ = AllocatorSource::with_block_size(System, too_big_block_size);
}

#[test]
fn global_alloc_source_allocation_still_works_with_valid_block_size() {
    let source = GlobalAllocSource::with_block_size(System, 1 << 16);
    let talc = talc::TalcCell::new(source);
    let layout = Layout::from_size_align(64, 8).unwrap();
    assert!(talc.allocate(layout).is_ok());
}
