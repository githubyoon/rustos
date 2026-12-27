//! Kernel heap: a fixed BSS array managed by `linked_list_allocator`.
//!
//! Lives in our own image's `.bss` (zeroed by the UEFI PE/COFF loader and
//! identity-mapped by firmware).

use linked_list_allocator::LockedHeap;

pub const HEAP_SIZE: usize = 2 * 1024 * 1024;

#[repr(align(4096))]
struct Heap([u8; HEAP_SIZE]);

static mut HEAP: Heap = Heap([0; HEAP_SIZE]);

#[global_allocator]
static ALLOCATOR: LockedHeap = LockedHeap::empty();

/// Must be called before any heap allocation.
pub fn init() {
    unsafe {
        let start = core::ptr::addr_of_mut!(HEAP.0) as *mut u8;
        ALLOCATOR.lock().init(start, HEAP_SIZE);
    }
}
