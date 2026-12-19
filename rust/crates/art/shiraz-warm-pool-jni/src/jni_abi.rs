// SPDX-License-Identifier: GPL-3.0-only
//! Minimal C-ABI `JNIEnv` function table definition matching standard `jni.h`.
//!
//! Slot indices verified against OpenJDK 21 `/usr/lib/jvm/java-21-openjdk/include/jni.h`:
//! - `FindClass` = 6
//! - `ThrowNew` = 14
//! - `ExceptionClear` = 17
//! - `DeleteLocalRef` = 23
//! - `GetFieldID` = 94
//! - `GetIntField` = 100
//! - `GetStaticFieldID` = 144
//! - `GetStaticObjectField` = 145
//! - `NewStringUTF` = 167
//! - `NewObjectArray` = 172
//! - `SetObjectArrayElement` = 174
//! - `ExceptionCheck` = 228

use std::ffi::{CStr, CString, c_char, c_void};

pub type JInt = i32;
pub type JSize = i32;
pub type JBoolean = u8;
pub type JObject = *mut c_void;
pub type JClass = *mut c_void;
pub type JString = *mut c_void;
pub type JObjectArray = *mut c_void;
pub type JFieldID = *mut c_void;

pub const JNI_FALSE: JBoolean = 0;
pub const JNI_TRUE: JBoolean = 1;

pub type FindClassFn = unsafe extern "C" fn(*mut JniEnvRaw, *const c_char) -> JClass;
pub type ThrowNewFn = unsafe extern "C" fn(*mut JniEnvRaw, JClass, *const c_char) -> JInt;
pub type ExceptionClearFn = unsafe extern "C" fn(*mut JniEnvRaw);
pub type DeleteLocalRefFn = unsafe extern "C" fn(*mut JniEnvRaw, JObject);
pub type GetFieldIdFn =
    unsafe extern "C" fn(*mut JniEnvRaw, JClass, *const c_char, *const c_char) -> JFieldID;
pub type GetIntFieldFn = unsafe extern "C" fn(*mut JniEnvRaw, JObject, JFieldID) -> JInt;
pub type GetStaticFieldIdFn =
    unsafe extern "C" fn(*mut JniEnvRaw, JClass, *const c_char, *const c_char) -> JFieldID;
pub type GetStaticObjectFieldFn = unsafe extern "C" fn(*mut JniEnvRaw, JClass, JFieldID) -> JObject;
pub type NewStringUtfFn = unsafe extern "C" fn(*mut JniEnvRaw, *const c_char) -> JString;
pub type NewObjectArrayFn =
    unsafe extern "C" fn(*mut JniEnvRaw, JSize, JClass, JObject) -> JObjectArray;
pub type SetObjectArrayElementFn =
    unsafe extern "C" fn(*mut JniEnvRaw, JObjectArray, JSize, JObject);
pub type ExceptionCheckFn = unsafe extern "C" fn(*mut JniEnvRaw) -> JBoolean;

#[repr(C)]
pub struct JniNativeInterface {
    pub _pad0: [*const c_void; 6],
    pub find_class: Option<FindClassFn>, // 6
    pub _pad1: [*const c_void; 7],
    pub throw_new: Option<ThrowNewFn>, // 14
    pub _pad2: [*const c_void; 2],
    pub exception_clear: Option<ExceptionClearFn>, // 17
    pub _pad3: [*const c_void; 5],
    pub delete_local_ref: Option<DeleteLocalRefFn>, // 23
    pub _pad4: [*const c_void; 70],
    pub get_field_id: Option<GetFieldIdFn>, // 94
    pub _pad5: [*const c_void; 5],
    pub get_int_field: Option<GetIntFieldFn>, // 100
    pub _pad6: [*const c_void; 43],
    pub get_static_field_id: Option<GetStaticFieldIdFn>, // 144
    pub get_static_object_field: Option<GetStaticObjectFieldFn>, // 145
    pub _pad7: [*const c_void; 21],
    pub new_string_utf: Option<NewStringUtfFn>, // 167
    pub _pad8: [*const c_void; 4],
    pub new_object_array: Option<NewObjectArrayFn>, // 172
    pub _pad9: [*const c_void; 1],
    pub set_object_array_element: Option<SetObjectArrayElementFn>, // 174
    pub _pad10: [*const c_void; 53],
    pub exception_check: Option<ExceptionCheckFn>, // 228
}

impl Default for JniNativeInterface {
    fn default() -> Self {
        Self {
            _pad0: [std::ptr::null(); 6],
            find_class: None,
            _pad1: [std::ptr::null(); 7],
            throw_new: None,
            _pad2: [std::ptr::null(); 2],
            exception_clear: None,
            _pad3: [std::ptr::null(); 5],
            delete_local_ref: None,
            _pad4: [std::ptr::null(); 70],
            get_field_id: None,
            _pad5: [std::ptr::null(); 5],
            get_int_field: None,
            _pad6: [std::ptr::null(); 43],
            get_static_field_id: None,
            get_static_object_field: None,
            _pad7: [std::ptr::null(); 21],
            new_string_utf: None,
            _pad8: [std::ptr::null(); 4],
            new_object_array: None,
            _pad9: [std::ptr::null(); 1],
            set_object_array_element: None,
            _pad10: [std::ptr::null(); 53],
            exception_check: None,
        }
    }
}

#[repr(C)]
pub struct JniEnvRaw {
    pub functions: *const JniNativeInterface,
}

#[derive(Clone, Copy)]
pub struct JniEnv {
    raw: *mut JniEnvRaw,
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl JniEnv {
    /// # Safety
    /// `raw` must be null or a valid JNI `JNIEnv*` pointer for the duration of this call.
    pub unsafe fn from_raw(raw: *mut JniEnvRaw) -> Option<Self> {
        if raw.is_null() {
            return None;
        }
        let fns = unsafe { (*raw).functions };
        if fns.is_null() {
            return None;
        }
        Some(Self { raw })
    }

    #[inline]
    fn table(&self) -> Option<&JniNativeInterface> {
        unsafe { (*self.raw).functions.as_ref() }
    }

    pub fn exception_check(&self) -> bool {
        let Some(f) = self.table().and_then(|t| t.exception_check) else {
            return false;
        };
        unsafe { f(self.raw) != JNI_FALSE }
    }

    pub fn exception_clear(&self) {
        if let Some(f) = self.table().and_then(|t| t.exception_clear) {
            unsafe { f(self.raw) };
        }
    }

    pub fn find_class(&self, name: &CStr) -> JClass {
        let Some(f) = self.table().and_then(|t| t.find_class) else {
            return std::ptr::null_mut();
        };
        unsafe { f(self.raw, name.as_ptr()) }
    }

    pub fn throw_new(&self, cls: JClass, msg: &CStr) -> JInt {
        let Some(f) = self.table().and_then(|t| t.throw_new) else {
            return -1;
        };
        unsafe { f(self.raw, cls, msg.as_ptr()) }
    }

    pub fn delete_local_ref(&self, obj: JObject) {
        if let Some(f) = self.table().and_then(|t| t.delete_local_ref) {
            unsafe { f(self.raw, obj) };
        }
    }

    pub fn get_field_id(&self, cls: JClass, name: &CStr, sig: &CStr) -> JFieldID {
        let Some(f) = self.table().and_then(|t| t.get_field_id) else {
            return std::ptr::null_mut();
        };
        unsafe { f(self.raw, cls, name.as_ptr(), sig.as_ptr()) }
    }

    pub fn get_int_field(&self, obj: JObject, field: JFieldID) -> JInt {
        let Some(f) = self.table().and_then(|t| t.get_int_field) else {
            return -1;
        };
        unsafe { f(self.raw, obj, field) }
    }

    pub fn get_static_field_id(&self, cls: JClass, name: &CStr, sig: &CStr) -> JFieldID {
        let Some(f) = self.table().and_then(|t| t.get_static_field_id) else {
            return std::ptr::null_mut();
        };
        unsafe { f(self.raw, cls, name.as_ptr(), sig.as_ptr()) }
    }

    pub fn get_static_object_field(&self, cls: JClass, field: JFieldID) -> JObject {
        let Some(f) = self.table().and_then(|t| t.get_static_object_field) else {
            return std::ptr::null_mut();
        };
        unsafe { f(self.raw, cls, field) }
    }

    pub fn new_string_utf(&self, s: &CStr) -> JString {
        let Some(f) = self.table().and_then(|t| t.new_string_utf) else {
            return std::ptr::null_mut();
        };
        unsafe { f(self.raw, s.as_ptr()) }
    }

    pub fn new_object_array(&self, len: JSize, cls: JClass, init: JObject) -> JObjectArray {
        let Some(f) = self.table().and_then(|t| t.new_object_array) else {
            return std::ptr::null_mut();
        };
        unsafe { f(self.raw, len, cls, init) }
    }

    pub fn set_object_array_element(&self, arr: JObjectArray, idx: JSize, val: JObject) {
        if let Some(f) = self.table().and_then(|t| t.set_object_array_element) {
            unsafe { f(self.raw, arr, idx, val) };
        }
    }

    pub fn throw_io(&self, message: &str) {
        if self.exception_check() {
            return;
        }
        let cls = self.find_class(c"java/io/IOException");
        if cls.is_null() {
            return;
        }
        let msg = CString::new(message).unwrap_or_else(|_| c"WarmPool error".to_owned());
        self.throw_new(cls, &msg);
        self.delete_local_ref(cls);
    }
}
