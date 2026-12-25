// SPDX-License-Identifier: GPL-3.0-only
//! Bionic's pthread cleanup records live on the guest stack. Keep the
//! callback arguments separately so thread exit never walks expired frames.

use super::{__cxa_thread_atexit_impl, Entry, Pointer, entry, guest_call};
use std::cell::RefCell;

struct Handler {
    record: u64,
    function: u64,
    argument: u64,
}

impl Handler {
    unsafe fn run(self) {
        if self.function != 0 {
            // SAFETY: Bionic stores void (*)(void*) handlers.
            unsafe {
                guest_call(self.function, &[self.argument], false);
            }
        }
    }
}

#[derive(Default)]
struct Cleanups {
    installed: bool,
    stack: Vec<Handler>,
}

thread_local! {
    static CLEANUPS:RefCell<Cleanups> = RefCell::default();
}

unsafe extern "C" fn thread_exit(_: Pointer) {
    // Drop the borrow before the callback, which may itself push a handler.
    while let Some(handler) = CLEANUPS.with_borrow_mut(|c| c.stack.pop()) {
        unsafe {
            handler.run();
        }
    }
}

unsafe extern "C" fn push(_: Pointer, state: *mut u64) {
    // SAFETY: __pthread_cleanup_push(record, function, argument).
    let [record, function, argument] = unsafe { state.cast::<[u64; 3]>().read() };
    if record == 0 {
        return;
    }
    CLEANUPS.with_borrow_mut(|c| {
        if !c.installed {
            // Registered after Rust initialized CLEANUPS. glibc runs this
            // handler first, before dropping the thread-local stack.
            if unsafe {
                __cxa_thread_atexit_impl(thread_exit, std::ptr::null_mut(), thread_exit as Pointer)
            } != 0
            {
                eprintln!("Digitalis pthread cleanup registration failed");
                std::process::abort();
            }
            c.installed = true;
        }
        let prev = c.stack.last().map_or(0, |h| h.record);
        // SAFETY: The pinned Bionic LP64 __pthread_cleanup_t is exactly
        // three pointers. The caller supplies writable stack storage.
        unsafe { (record as *mut [u64; 3]).write_unaligned([prev, function, argument]) };
        c.stack.push(Handler {
            record,
            function,
            argument,
        });
    });
}

unsafe extern "C" fn pop(_: Pointer, state: *mut u64) {
    // SAFETY: __pthread_cleanup_pop(record, execute).
    let [record, execute] = unsafe { state.cast::<[u64; 2]>().read() };
    let handler = CLEANUPS.with_borrow_mut(|c| c.stack.pop_if(|h| h.record == record));
    if execute as i32 != 0
        && let Some(h) = handler
    {
        unsafe {
            h.run();
        }
    }
}

pub(super) fn register(entries: &mut Vec<Entry>) {
    entries.extend([
        entry(c"__pthread_cleanup_push", push),
        entry(c"__pthread_cleanup_pop", pop),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_records_preserve_order() {
        let mut a = [0u64; 3];
        let mut b = [0u64; 3];
        let first = a.as_mut_ptr() as u64;
        let second = b.as_mut_ptr() as u64;
        unsafe {
            push(std::ptr::null_mut(), [first, 0, 9].as_mut_ptr());
            push(std::ptr::null_mut(), [second, 0, 10].as_mut_ptr());
            assert_eq!(a, [0, 0, 9]);
            assert_eq!(b, [first, 0, 10]);
            pop(std::ptr::null_mut(), [second, 0].as_mut_ptr());
            pop(std::ptr::null_mut(), [first, 0].as_mut_ptr());
        }
        assert!(CLEANUPS.with_borrow(|c| c.stack.is_empty()));
    }
}
