// SPDX-License-Identifier: GPL-3.0-only
//! ARM64 libjnigraphics proxy for Shiraz's Digitalis backend.
//! The NDK image decoders live in libandroid, the bitmap methods in
//! libjnigraphics. The guest sees both APIs in a single Android library.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

mod abi;
use abi::{Argument, Env, Rect, Return, Writer, write_chunk};
use shiraz_digitalis::{Entry, Library, Pointer as Ptr, register};

type WriteChunk = unsafe extern "C" fn(Ptr, Ptr, usize) -> bool;
type Compress = unsafe extern "C" fn(Ptr, i32, Ptr, i32, i32, Ptr, Option<WriteChunk>) -> i32;

unsafe extern "C" fn compress(target: Ptr, state: *mut u64) {
    // SAFETY: See the InitProxyLibrary contract. AndroidBitmap_compress in
    // include/shiraz/android_bitmap.h accepts seven integer-class parameters.
    let f = unsafe { std::mem::transmute::<Ptr, Compress>(target) };
    let [info, space, pixels, format, quality, context, address] =
        unsafe { state.cast::<[u64; 7]>().read() };
    let mut writer = Writer { address, context };
    let callback = (address != 0).then_some(write_chunk as WriteChunk);
    // SAFETY: The callback is synchronous and the writer outlives the call.
    let status = unsafe {
        f(
            info as Ptr,
            space as i32,
            pixels as Ptr,
            format as i32,
            quality as i32,
            std::ptr::from_mut(&mut writer).cast(),
            callback,
        )
    };
    unsafe {
        state.write(status as u64);
    }
}

// The type list below is also the marshalling specification. All parameters
// here fit in x0..x7. ARect is the sole aggregate and occupies two registers.
macro_rules! bind {
    ($lib:ident, $name:literal, ($($arg:ty),*) -> $out:ty) => {{
        unsafe extern "C" fn marshal(target: Ptr, state: *mut u64) {
            type Host = unsafe extern "C" fn($($arg),*) -> $out;
            // SAFETY: Each binding uses its host header's ABI and receives
            // the symbol from the corresponding host library below.
            let function = unsafe { std::mem::transmute::<Ptr, Host>(target) };
            #[allow(unused_mut, unused_variables)]
            let mut args = unsafe { state.cast::<[u64;8]>().read() }.into_iter();
            let result = unsafe { function($(<$arg as Argument>::read(&mut args)),*) };
            // Do not retain guest register references across calls into JNI.
            unsafe { state.cast::<[u64;2]>().write(result.encode()); }
        }
        Entry { name: $name.as_ptr(), marshal, target: $lib.symbol($name) }
    }};
}

/// Digitalis calls this once when the ARM64 linker maps libjnigraphics.so.
///
/// # Safety
/// The caller must pass a live ProxyLibraryBuilder from the pinned Digitalis
/// build and supply the ARM64 ThreadState to each registered trampoline.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn InitProxyLibrary(builder: Ptr) {
    // SAFETY: The isolated translator loader resolves these host libraries
    // from the trusted Shiraz runtime. Guest libraries use a separate path.
    let android = unsafe { Library::open(c"libandroid.so", libc::RTLD_NOLOAD) };
    let graphics = unsafe { Library::open(c"libjnigraphics.so", libc::RTLD_LOCAL) };
    // include/shiraz/ndk/imagedecoder.h and include/shiraz/android_bitmap.h
    let entries = vec![
        bind!(android, c"AImageDecoderFrameInfo_create", () -> Ptr),
        bind!(android, c"AImageDecoderFrameInfo_delete", (Ptr) -> ()),
        bind!(android, c"AImageDecoderFrameInfo_getBlendOp", (Ptr) -> i32),
        bind!(android, c"AImageDecoderFrameInfo_getDisposeOp", (Ptr) -> i32),
        bind!(android, c"AImageDecoderFrameInfo_getDuration", (Ptr) -> i64),
        bind!(android, c"AImageDecoderFrameInfo_getFrameRect", (Ptr) -> Rect),
        bind!(android, c"AImageDecoderFrameInfo_hasAlphaWithinBounds", (Ptr) -> bool),
        bind!(android, c"AImageDecoderHeaderInfo_getAlphaFlags", (Ptr) -> i32),
        bind!(android, c"AImageDecoderHeaderInfo_getAndroidBitmapFormat", (Ptr) -> i32),
        bind!(android, c"AImageDecoderHeaderInfo_getDataSpace", (Ptr) -> i32),
        bind!(android, c"AImageDecoderHeaderInfo_getHeight", (Ptr) -> i32),
        bind!(android, c"AImageDecoderHeaderInfo_getMimeType", (Ptr) -> Ptr),
        bind!(android, c"AImageDecoderHeaderInfo_getWidth", (Ptr) -> i32),
        bind!(android, c"AImageDecoder_advanceFrame", (Ptr) -> i32),
        bind!(android, c"AImageDecoder_computeSampledSize", (Ptr, i32, Ptr, Ptr) -> i32),
        bind!(android, c"AImageDecoder_createFromAAsset", (Ptr, Ptr) -> i32),
        bind!(android, c"AImageDecoder_createFromBuffer", (Ptr, usize, Ptr) -> i32),
        bind!(android, c"AImageDecoder_createFromFd", (i32, Ptr) -> i32),
        bind!(android, c"AImageDecoder_decodeImage", (Ptr, Ptr, usize, usize) -> i32),
        bind!(android, c"AImageDecoder_delete", (Ptr) -> ()),
        bind!(android, c"AImageDecoder_getFrameInfo", (Ptr, Ptr) -> i32),
        bind!(android, c"AImageDecoder_getHeaderInfo", (Ptr) -> Ptr),
        bind!(android, c"AImageDecoder_getMinimumStride", (Ptr) -> usize),
        bind!(android, c"AImageDecoder_getRepeatCount", (Ptr) -> i32),
        bind!(android, c"AImageDecoder_isAnimated", (Ptr) -> bool),
        bind!(android, c"AImageDecoder_resultToString", (i32) -> Ptr),
        bind!(android, c"AImageDecoder_rewind", (Ptr) -> i32),
        bind!(android, c"AImageDecoder_setAndroidBitmapFormat", (Ptr, i32) -> i32),
        bind!(android, c"AImageDecoder_setCrop", (Ptr, Rect) -> i32),
        bind!(android, c"AImageDecoder_setDataSpace", (Ptr, i32) -> i32),
        bind!(android, c"AImageDecoder_setInternallyHandleDisposePrevious", (Ptr, bool) -> ()),
        bind!(android, c"AImageDecoder_setTargetSize", (Ptr, i32, i32) -> i32),
        bind!(android, c"AImageDecoder_setUnpremultipliedRequired", (Ptr, bool) -> i32),
        Entry {
            name: c"AndroidBitmap_compress".as_ptr(),
            marshal: compress,
            target: graphics.symbol(c"AndroidBitmap_compress"),
        },
        bind!(graphics, c"AndroidBitmap_getDataSpace", (Env, Ptr) -> i32),
        bind!(graphics, c"AndroidBitmap_getHardwareBuffer", (Env, Ptr, Ptr) -> i32),
        bind!(graphics, c"AndroidBitmap_getInfo", (Env, Ptr, Ptr) -> i32),
        bind!(graphics, c"AndroidBitmap_lockPixels", (Env, Ptr, Ptr) -> i32),
        bind!(graphics, c"AndroidBitmap_unlockPixels", (Env, Ptr) -> i32),
    ];
    // SAFETY: The translator owns builder and will keep the proxy loaded.
    unsafe {
        register(builder, c"libjnigraphics.so", entries);
    }
}
