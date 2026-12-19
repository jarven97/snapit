//! macOS global allocator wrapper that routes large allocations through `mmap`/`munmap`
//! so freed screenshot/frame buffers return physical pages to the kernel immediately
//! instead of lingering in `xzone_malloc`'s `Malloc Large (empty)` cache.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::{c_int, c_void};
use std::ptr;

const LARGE_THRESHOLD: usize = 2 * 1024 * 1024;
const MIN_PAGE_SIZE: usize = 4096;
const PROT_READ_WRITE: c_int = 0x01 | 0x02;
const MAP_PRIVATE_ANON: c_int = 0x0002 | 0x1000;
const MAP_FAILED_ADDR: usize = usize::MAX;

unsafe extern "C" {
    fn mmap(
        addr: *mut c_void,
        len: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
}

pub struct LargeMmapAlloc;

#[inline]
fn use_mmap(layout: Layout) -> bool {
    layout.size() >= LARGE_THRESHOLD && layout.align() <= MIN_PAGE_SIZE
}

#[inline]
unsafe fn mmap_alloc(size: usize) -> *mut u8 {
    let ptr = unsafe {
        mmap(
            ptr::null_mut(),
            size,
            PROT_READ_WRITE,
            MAP_PRIVATE_ANON,
            -1,
            0,
        )
    };
    if ptr as usize == MAP_FAILED_ADDR {
        ptr::null_mut()
    } else {
        ptr.cast::<u8>()
    }
}

unsafe impl GlobalAlloc for LargeMmapAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if use_mmap(layout) {
            unsafe { mmap_alloc(layout.size()) }
        } else {
            unsafe { System.alloc(layout) }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if use_mmap(layout) {
            // Anonymous private mmap pages on macOS are zero-filled by the kernel.
            unsafe { mmap_alloc(layout.size()) }
        } else {
            unsafe { System.alloc_zeroed(layout) }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if use_mmap(layout) {
            let _ = unsafe { munmap(ptr.cast::<c_void>(), layout.size()) };
        } else {
            unsafe { System.dealloc(ptr, layout) };
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, old_layout: Layout, new_size: usize) -> *mut u8 {
        if new_size == 0 {
            unsafe { self.dealloc(ptr, old_layout) };
            return ptr::null_mut();
        }
        let Ok(new_layout) = Layout::from_size_align(new_size, old_layout.align()) else {
            return ptr::null_mut();
        };
        if !use_mmap(old_layout) && !use_mmap(new_layout) {
            return unsafe { System.realloc(ptr, old_layout, new_size) };
        }
        let new_ptr = unsafe { self.alloc(new_layout) };
        if !new_ptr.is_null() {
            let copy_len = old_layout.size().min(new_size);
            unsafe {
                ptr::copy_nonoverlapping(ptr, new_ptr, copy_len);
                self.dealloc(ptr, old_layout);
            }
        }
        new_ptr
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUSAGE_INFO_V4: c_int = 4;

    unsafe extern "C" {
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
    }

    fn current_phys_footprint() -> u64 {
        let mut buf = [0u8; 512];
        let rc = unsafe {
            proc_pid_rusage(
                std::process::id() as c_int,
                RUSAGE_INFO_V4,
                buf.as_mut_ptr().cast::<c_void>(),
            )
        };
        assert_eq!(rc, 0, "proc_pid_rusage failed with {rc}");
        u64::from_le_bytes(buf[72..80].try_into().unwrap())
    }

    #[test]
    fn small_and_large_alloc_zeroed_and_realloc_across_threshold() {
        let alloc = LargeMmapAlloc;

        // Small alloc/dealloc via System.
        let small_layout = Layout::from_size_align(1024, 8).unwrap();
        let small = unsafe { alloc.alloc_zeroed(small_layout) };
        assert!(!small.is_null());
        unsafe {
            assert_eq!(*small, 0);
            ptr::write_bytes(small, 0x5A, 1024);
            alloc.dealloc(small, small_layout);
        }

        // Large zeroed alloc via mmap.
        let large_size = 3 * 1024 * 1024;
        let large_layout = Layout::from_size_align(large_size, 16).unwrap();
        let large = unsafe { alloc.alloc_zeroed(large_layout) };
        assert!(!large.is_null());
        unsafe {
            assert_eq!(*large, 0);
            assert_eq!(*large.add(large_size - 1), 0);
            *large = 0xAB;
            *large.add(large_size - 1) = 0xCD;
            assert_eq!(*large, 0xAB);
            assert_eq!(*large.add(large_size - 1), 0xCD);
            alloc.dealloc(large, large_layout);
        }

        // Realloc small -> large -> larger -> small, preserving prefix bytes.
        let p = unsafe { alloc.alloc(small_layout) };
        assert!(!p.is_null());
        unsafe {
            ptr::write_bytes(p, 0x3C, 1024);
        }

        let grown = unsafe { alloc.realloc(p, small_layout, large_size) };
        assert!(!grown.is_null());
        let grown_layout = Layout::from_size_align(large_size, 8).unwrap();
        unsafe {
            assert!(ptr::read(grown) == 0x3C && ptr::read(grown.add(1023)) == 0x3C);
        }

        let bigger_size = 5 * 1024 * 1024;
        let bigger = unsafe { alloc.realloc(grown, grown_layout, bigger_size) };
        assert!(!bigger.is_null());
        let bigger_layout = Layout::from_size_align(bigger_size, 8).unwrap();
        unsafe {
            assert!(ptr::read(bigger) == 0x3C && ptr::read(bigger.add(1023)) == 0x3C);
        }

        let shrunk_size = 2048;
        let shrunk = unsafe { alloc.realloc(bigger, bigger_layout, shrunk_size) };
        assert!(!shrunk.is_null());
        let shrunk_layout = Layout::from_size_align(shrunk_size, 8).unwrap();
        unsafe {
            assert!(ptr::read(shrunk) == 0x3C && ptr::read(shrunk.add(1023)) == 0x3C);
            alloc.dealloc(shrunk, shrunk_layout);
        }
    }

    #[test]
    fn large_mmap_dealloc_reclaims_physical_footprint() {
        let baseline = current_phys_footprint();
        let chunk_bytes = 16 * 1024 * 1024;
        let mut buffers = Vec::with_capacity(4);
        for i in 0..4 {
            let buf = vec![(i + 1) as u8; chunk_bytes];
            buffers.push(std::hint::black_box(buf));
        }
        let peak_held = current_phys_footprint();
        assert!(
            peak_held >= baseline + 48 * 1024 * 1024,
            "expected footprint to grow by >=48 MiB while held: baseline={baseline}, peak={peak_held}"
        );

        drop(std::hint::black_box(buffers));
        let after_drop = current_phys_footprint();
        assert!(
            peak_held - after_drop >= 48 * 1024 * 1024,
            "expected >=48 MiB immediate footprint drop on munmap: peak={peak_held}, after_drop={after_drop}"
        );
    }
}
