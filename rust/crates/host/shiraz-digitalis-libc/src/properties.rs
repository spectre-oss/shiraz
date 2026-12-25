// SPDX-License-Identifier: GPL-3.0-only
//! Bionic's SDK property must agree with ART for both the string and
//! prop_info APIs. Preserve the underlying proxy's remaining properties.

use super::{Entry, Pointer, entry};
use shiraz_digitalis::{guest_call, primary, primary_target};
use shiraz_types::android::SdkLevel;
use std::ffi::CStr;
use std::sync::OnceLock;

const SDK: &CStr = c"ro.build.version.sdk";

// Short-value property layout shared by Bionic and the Shiraz libc proxy.
#[repr(C)]
struct Property {
    serial: u32,
    value: [u8; 92],
    name: [u8; 128],
}

fn sdk_property() -> &'static Property {
    static PROPERTY: OnceLock<Property> = OnceLock::new();
    PROPERTY.get_or_init(|| {
        let level = SdkLevel::from_environment().to_string();
        let mut prop = Property {
            serial: (level.len() as u32) << 24,
            value: [0; 92],
            name: [0; 128],
        };
        prop.value[..level.len()].copy_from_slice(level.as_bytes());
        prop.name[..SDK.to_bytes().len()].copy_from_slice(SDK.to_bytes());
        prop
    })
}

unsafe fn is_sdk(name: u64) -> bool {
    name != 0 && unsafe { CStr::from_ptr(name as *const _) } == SDK
}

unsafe extern "C" fn get(chain: Pointer, state: *mut u64) {
    // SAFETY: __system_property_get takes a C string and PROP_VALUE_MAX
    // bytes of output. Other keys keep the original Digitalis behavior.
    let [name, out] = unsafe { state.cast::<[u64; 2]>().read() };
    if out == 0 || !unsafe { is_sdk(name) } {
        return unsafe { primary(chain, state) };
    }
    let prop = sdk_property();
    let len = (prop.serial >> 24) as usize;
    unsafe {
        std::ptr::copy_nonoverlapping(prop.value.as_ptr(), out as *mut u8, len + 1);
        state.write(len as u64);
    }
}

unsafe extern "C" fn find(chain: Pointer, state: *mut u64) {
    // SAFETY: x0 contains a NUL-terminated property name.
    if unsafe { is_sdk(state.read()) } {
        unsafe { state.write(std::ptr::from_ref(sdk_property()) as u64) };
    } else {
        unsafe { primary(chain, state) };
    }
}

unsafe extern "C" fn nth(chain: Pointer, state: *mut u64) {
    unsafe { primary(chain, state) };
    // SAFETY: The primary returns a process-lifetime Property or nullptr.
    let prop = unsafe { state.read() } as *const Property;
    unsafe { state.write(selected(prop) as u64) };
}

unsafe fn selected(prop: *const Property) -> *const Property {
    if !prop.is_null() && unsafe { is_sdk((*prop).name.as_ptr() as u64) } {
        sdk_property()
    } else {
        prop
    }
}

type Callback = unsafe extern "C" fn(*const Property, Pointer);
type Foreach = unsafe extern "C" fn(Callback, Pointer) -> i32;

unsafe extern "C" fn visit(prop: *const Property, data: Pointer) {
    // SAFETY: The host enumerator invokes visit synchronously with a
    // process-lifetime Property and the pair supplied below. Copy both
    // arguments before the reentrant call to the original ARM64 visitor.
    let [function, cookie] = unsafe { data.cast::<[u64; 2]>().read() };
    unsafe {
        guest_call(function, &[selected(prop) as u64, cookie], false);
    }
}

unsafe extern "C" fn foreach(chain: Pointer, state: *mut u64) {
    // SAFETY: Signature of PropertyForeach in the pinned Digitalis adapter.
    // Forward exactly the same property identities as find and find_nth.
    let mut args = unsafe { state.cast::<[u64; 2]>().read() };
    if args[0] == 0 {
        unsafe { state.write((-1i32) as u64) };
        return;
    }
    let enumerate = unsafe { std::mem::transmute::<Pointer, Foreach>(primary_target(chain)) };
    let status = unsafe { enumerate(visit, args.as_mut_ptr().cast()) };
    unsafe { state.write(status as u64) };
}

pub(super) fn register(entries: &mut Vec<Entry>) {
    entries.extend([
        entry(c"__system_property_get", get),
        entry(c"__system_property_find", find),
        entry(c"__system_property_find_nth", nth),
        entry(c"__system_property_foreach", foreach),
    ]);
}
