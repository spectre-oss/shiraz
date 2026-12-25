// SPDX-License-Identifier: GPL-3.0-only
//! ABI for the pinned Linux x86_64 Digitalis ARM64 proxy loader.
//!
//! ThreadState starts with CPUState, which starts with x[31]. Only integer
//! arguments and integer or indirect results are supported. Never hold a reference
//! into guest state while running host JNI or a reentrant guest callback.

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::ffi::{CStr, c_char, c_void};
use std::sync::OnceLock;

pub type Pointer = *mut c_void;
pub type Marshal = unsafe extern "C" fn(Pointer, *mut u64);

#[repr(C)]
pub struct Entry {
    pub name: *const c_char,
    pub marshal: Marshal,
    pub target: Pointer,
}

type Build = unsafe extern "C" fn(Pointer, *const c_char, usize, *const Entry, usize, Pointer);
type JniEnv = unsafe extern "C" fn(u64) -> Pointer;
type RunGuestCall = unsafe extern "C" fn(u64, *mut Call);
struct Bridge {
    build: Build,
    env: JniEnv,
    call: RunGuestCall,
}

// ProxyLibraryBuilder stores pointers to the table and libraries for the
// lifetime of the translated process, so none of these handles can be closed.
pub struct Library(Pointer);

fn unavailable(what: &CStr) -> ! {
    eprintln!("Shiraz Digitalis proxy requires {}", what.to_string_lossy());
    std::process::abort()
}

impl Library {
    /// Open a process-lifetime host library.
    ///
    /// # Safety
    /// The caller must trust the library and any initialization functions.
    /// Use RTLD_NOLOAD for libraries that must already be resident.
    pub unsafe fn open(name: &CStr, flags: i32) -> Self {
        // SAFETY: The caller guarantees a trusted library and CStr is NUL-terminated.
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | flags) };
        if handle.is_null() {
            unavailable(name);
        }
        Self(handle)
    }

    pub fn symbol(&self, name: &'static CStr) -> Pointer {
        // SAFETY: The library stays loaded. Resolved signatures are checked
        // against the pinned headers at each call site.
        let target = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        if target.is_null() {
            unavailable(name);
        }
        target
    }
}

fn bridge() -> &'static Bridge {
    static BRIDGE: OnceLock<Bridge> = OnceLock::new();
    BRIDGE.get_or_init(|| {
        // Use the active bridge, never load a second translator. These are
        // the Itanium ABI names in the Digitalis revision in LICENSES/.
        let lib = unsafe { Library::open(c"libberberis_arm64.so", libc::RTLD_NOLOAD) };
        // SAFETY: Signature of ProxyLibraryBuilder::Build (including this),
        // ToHostJNIEnv(GuestType<JNIEnv*>) and RunGuestCall on this target.
        unsafe {
            Bridge {
                build: std::mem::transmute::<Pointer, Build>(lib.symbol(
                    c"_ZN8berberis19ProxyLibraryBuilder5BuildEPKcmPKNS_15KnownTrampolineEmPKNS_13KnownVariableE",
                )),
                env: std::mem::transmute::<Pointer, JniEnv>(
                    lib.symbol(c"_ZN8berberis12ToHostJNIEnvENS_9GuestTypeIP7_JNIEnvvEE"),
                ),
                call: std::mem::transmute::<Pointer, RunGuestCall>(
                    lib.symbol(c"_ZN8berberis12RunGuestCallEmPNS_19GuestArgumentBufferE"),
                ),
            }
        }
    })
}

/// Publish a symbol table that remains valid until process shutdown.
///
/// # Safety
/// The builder must be the one passed to InitProxyLibrary and each entry
/// must marshal its corresponding host function with the correct signature.
pub unsafe fn register(builder: Pointer, library: &'static CStr, entries: Vec<Entry>) {
    let table = entries.leak();
    // SAFETY: InitProxyLibrary is called by the bridge with its live builder.
    // The table and every function pointer outlive the builder.
    unsafe {
        (bridge().build)(
            builder,
            library.as_ptr(),
            table.len(),
            table.as_ptr(),
            0,
            std::ptr::null_mut(),
        );
    }
}

#[repr(C)]
#[derive(Default)]
struct Call {
    argc: i32,
    result_count: i32,
    simd_argc: i32,
    simd_result_count: i32,
    stack_bytes: i32,
    args: [u64; 8],
    simd: [u128; 8],
    stack: [u64; 1],
}

/// Map a guest JNI environment on the calling thread.
///
/// # Safety
/// The address must be the current thread's active guest JNIEnv.
pub unsafe fn host_env(address: u64) -> Pointer {
    unsafe { (bridge().env)(address) }
}

/// Invoke an ARM64 callback with integer-class parameters.
///
/// # Safety
/// The address must name a live ARM64 function with at most eight
/// integer-class parameters. The result must be void or one general register.
pub unsafe fn guest_call(address: u64, args: &[u64], returns_value: bool) -> u64 {
    let mut call = Call {
        argc: args.len() as i32,
        result_count: i32::from(returns_value),
        ..Call::default()
    };
    call.args[..args.len()].copy_from_slice(args);
    unsafe {
        (bridge().call)(address, &mut call);
    }
    call.args[0]
}

/// Register the supported Digitalis override table before loading the primary
/// symbols. The bridge owns a chain containing the previous thunk for each.
///
/// # Safety
/// Call only during the loader's serialized initialization. Entries must
/// conform to the specified library's guest ABI.
pub unsafe fn overrides(library: &'static CStr, entries: Vec<Entry>) {
    type Register = unsafe extern "C" fn(*const c_char, *const Entry, usize);
    let lib = unsafe { Library::open(c"libberberis_arm64.so", libc::RTLD_NOLOAD) };
    let address = lib.symbol(
        c"_ZN8berberis19ProxyLibraryBuilder32RegisterExtraTrampolineOverridesEPKcPKNS_15KnownTrampolineEm",
    );
    let register = unsafe { std::mem::transmute::<Pointer, Register>(address) };
    let table = entries.leak();
    unsafe { register(library.as_ptr(), table.as_ptr(), table.len()) };
}

#[repr(C)]
struct Chain {
    marshal: Marshal,
    target: Pointer,
}

/// Host target for a registered Digitalis override that needs to adapt
/// callbacks before invoking its primary thunk.
///
/// # Safety
/// The argument must be a live ChainedTrampoline passed to an override.
/// The target may be invoked only with its original host ABI.
pub unsafe fn primary_target(chain: Pointer) -> Pointer {
    unsafe { (*chain.cast::<Chain>()).target }
}

/// Delegate to a primary trampoline from an override.
///
/// # Safety
/// The two arguments must be the unmodified parameters of an override.
pub unsafe fn primary(chain: Pointer, state: *mut u64) {
    let chain = unsafe { &*chain.cast::<Chain>() };
    unsafe { (chain.marshal)(chain.target, state) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guest_callback_layout() {
        assert_eq!(std::mem::offset_of!(Call, args), 24);
        assert_eq!(std::mem::offset_of!(Call, simd), 96);
        assert_eq!(std::mem::offset_of!(Call, stack), 224);
        assert_eq!(std::mem::size_of::<Entry>(), 24);
    }
}
