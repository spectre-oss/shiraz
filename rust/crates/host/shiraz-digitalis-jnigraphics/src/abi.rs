// SPDX-License-Identifier: GPL-3.0-only
//! AAPCS64 argument and return types used by the NDK graphics libraries.

use shiraz_digitalis::{Pointer, guest_call, host_env};

#[repr(transparent)]
pub(super) struct Env(Pointer);

#[repr(C)]
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub(super) type Args = std::array::IntoIter<u64, 8>;
pub(super) trait Argument {
    fn read(args: &mut Args) -> Self;
}

macro_rules! scalar {
    ($t:ty) => {
        impl Argument for $t {
            fn read(args: &mut Args) -> Self {
                args.next().expect("AAPCS64 argument") as Self
            }
        }
        impl Return for $t {
            fn encode(self) -> [u64; 2] {
                [self as u64, 0]
            }
        }
    };
}

pub(super) trait Return {
    fn encode(self) -> [u64; 2];
}

scalar!(Pointer);
scalar!(i32);
scalar!(i64);
scalar!(usize);

impl Argument for bool {
    fn read(args: &mut Args) -> Self {
        i32::read(args) & 1 != 0
    }
}

impl Argument for Env {
    fn read(args: &mut Args) -> Self {
        // SAFETY: AndroidBitmap JNI entry points receive a translated JNIEnv
        // for the active thread. Digitalis owns its host-side mapping.
        Self(unsafe { host_env(args.next().expect("JNIEnv argument")) })
    }
}

impl Argument for Rect {
    fn read(args: &mut Args) -> Self {
        let a = args.next().expect("left and top");
        let b = args.next().expect("right and bottom");
        Self {
            left: a as i32,
            top: (a >> 32) as i32,
            right: b as i32,
            bottom: (b >> 32) as i32,
        }
    }
}

impl Return for Rect {
    fn encode(self) -> [u64; 2] {
        let pair = |lo: i32, hi: i32| u64::from(lo as u32) | (u64::from(hi as u32) << 32);
        [pair(self.left, self.top), pair(self.right, self.bottom)]
    }
}

impl Return for bool {
    fn encode(self) -> [u64; 2] {
        [u64::from(self), 0]
    }
}

impl Return for () {
    fn encode(self) -> [u64; 2] {
        [0, 0]
    }
}

/// Synchronous AndroidBitmap_compress callback. The guest function address
/// is meaningful only to the translator and must never be called as host code.
pub(super) struct Writer {
    pub address: u64,
    pub context: u64,
}

pub(super) unsafe extern "C" fn write_chunk(opaque: Pointer, bytes: Pointer, size: usize) -> bool {
    // SAFETY: compress holds the Writer on the stack for this synchronous call.
    let writer = unsafe { &*opaque.cast::<Writer>() };
    // SAFETY: Signature is bool (*)(void*, const void*, size_t).
    unsafe {
        guest_call(
            writer.address,
            &[writer.context, bytes as u64, size as u64],
            true,
        ) & 1
            != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_rect_uses_two_registers() {
        let words = [0x10_ffff_ffff, 0xffff_fffe_0000_0004, 0, 0, 0, 0, 0, 0];
        let r = Rect::read(&mut words.into_iter());
        assert_eq!(
            r,
            Rect {
                left: -1,
                top: 16,
                right: 4,
                bottom: -2
            }
        );
        assert_eq!(r.encode(), words[..2]);
    }
}
