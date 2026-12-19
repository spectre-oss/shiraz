// SPDX-License-Identifier: GPL-3.0-only
//! Minimal, safe-ergonomic JNI helpers over `jni-sys` for `NativeGpu`.

use jni_sys::{
    JNIEnv, jarray, jfloat, jfloatArray, jint, jintArray, jobject, jsize, jthrowable, jweak,
};
use std::ffi::CString;

#[inline]
unsafe fn vtable(env: *mut JNIEnv) -> *const jni_sys::JNINativeInterface_ {
    unsafe { *env }
}

pub unsafe fn fail(env: *mut JNIEnv, message: &str) {
    if env.is_null() {
        return;
    }
    unsafe {
        let vt = vtable(env);
        if let Some(check) = (*vt).ExceptionCheck
            && check(env) != 0
        {
            return;
        }
        let Some(find_class) = (*vt).FindClass else {
            return;
        };
        let Some(throw_new) = (*vt).ThrowNew else {
            return;
        };
        let cls = find_class(env, c"java/lang/IllegalStateException".as_ptr());
        if cls.is_null() {
            return;
        }
        let msg = CString::new(message.replace('\0', " ")).ok();
        let msg_ptr = msg.as_ref().map_or(c"GPU error".as_ptr(), |s| s.as_ptr());
        throw_new(env, cls, msg_ptr);
    }
}

pub unsafe fn array_len(env: *mut JNIEnv, arr: jarray) -> Result<usize, String> {
    if arr.is_null() {
        return Ok(0);
    }
    unsafe {
        let vt = vtable(env);
        let len = ((*vt).GetArrayLength.ok_or("Missing GetArrayLength")?)(env, arr);
        if len < 0 {
            return Err("Negative JNI array length".into());
        }
        Ok(len as usize)
    }
}

pub unsafe fn fixed_floats<const N: usize>(
    env: *mut JNIEnv,
    arr: jfloatArray,
) -> Result<[f32; N], String> {
    if arr.is_null() || unsafe { array_len(env, arr as jarray)? } != N {
        return Err("GPU float array size".into());
    }
    let mut out = [0.0f32; N];
    unsafe {
        let vt = vtable(env);
        ((*vt)
            .GetFloatArrayRegion
            .ok_or("Missing GetFloatArrayRegion")?)(
            env,
            arr,
            0,
            N as jsize,
            out.as_mut_ptr() as *mut jfloat,
        );
    }
    for &x in &out {
        if !x.is_finite() {
            return Err("Non-finite GPU coordinate".into());
        }
    }
    Ok(out)
}

pub unsafe fn fixed_ints<const N: usize>(
    env: *mut JNIEnv,
    arr: jintArray,
) -> Result<[i32; N], String> {
    if arr.is_null() || unsafe { array_len(env, arr as jarray)? } != N {
        return Err("GPU int array size".into());
    }
    let mut out = [0i32; N];
    unsafe {
        let vt = vtable(env);
        ((*vt).GetIntArrayRegion.ok_or("Missing GetIntArrayRegion")?)(
            env,
            arr,
            0,
            N as jsize,
            out.as_mut_ptr() as *mut jint,
        );
    }
    Ok(out)
}

pub unsafe fn floats(
    env: *mut JNIEnv,
    arr: jfloatArray,
    expected: Option<usize>,
) -> Result<Vec<f32>, String> {
    if arr.is_null() {
        if let Some(exp) = expected
            && exp > 0
        {
            return Err("Missing GPU float array".into());
        }
        return Ok(Vec::new());
    }
    let n = unsafe { array_len(env, arr as jarray)? };
    if n > 1_048_576 {
        return Err("GPU float array size".into());
    }
    if let Some(exp) = expected
        && n != exp
    {
        return Err("GPU float array size".into());
    }
    let mut out = vec![0.0f32; n];
    if n > 0 {
        unsafe {
            let vt = vtable(env);
            ((*vt)
                .GetFloatArrayRegion
                .ok_or("Missing GetFloatArrayRegion")?)(
                env,
                arr,
                0,
                n as jsize,
                out.as_mut_ptr() as *mut jfloat,
            );
        }
        for &x in &out {
            if !x.is_finite() {
                return Err("Non-finite GPU coordinate".into());
            }
        }
    }
    Ok(out)
}

pub unsafe fn ints(
    env: *mut JNIEnv,
    arr: jintArray,
    expected: Option<usize>,
) -> Result<Vec<i32>, String> {
    if arr.is_null() {
        if let Some(exp) = expected
            && exp > 0
        {
            return Err("Missing GPU int array".into());
        }
        return Ok(Vec::new());
    }
    let n = unsafe { array_len(env, arr as jarray)? };
    if n > 32 * 1024 * 1024 {
        return Err("GPU int array size".into());
    }
    if let Some(exp) = expected
        && n != exp
    {
        return Err("GPU int array size".into());
    }
    let mut out = vec![0i32; n];
    if n > 0 {
        unsafe {
            let vt = vtable(env);
            ((*vt).GetIntArrayRegion.ok_or("Missing GetIntArrayRegion")?)(
                env,
                arr,
                0,
                n as jsize,
                out.as_mut_ptr() as *mut jint,
            );
        }
    }
    Ok(out)
}

pub unsafe fn set_int_array_region(env: *mut JNIEnv, arr: jintArray, data: &[i32]) {
    if env.is_null() || arr.is_null() || data.is_empty() {
        return;
    }
    unsafe {
        let vt = vtable(env);
        if let Some(f) = (*vt).SetIntArrayRegion {
            f(
                env,
                arr,
                0,
                data.len() as jsize,
                data.as_ptr() as *const jint,
            );
        }
    }
}

pub unsafe fn new_float_array(env: *mut JNIEnv, data: &[f32]) -> jfloatArray {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        let vt = vtable(env);
        let Some(new_arr) = (*vt).NewFloatArray else {
            return std::ptr::null_mut();
        };
        let arr = new_arr(env, data.len() as jsize);
        if !arr.is_null()
            && !data.is_empty()
            && let Some(set_reg) = (*vt).SetFloatArrayRegion
        {
            set_reg(
                env,
                arr,
                0,
                data.len() as jsize,
                data.as_ptr() as *const jfloat,
            );
        }
        arr
    }
}

pub unsafe fn new_int_array(env: *mut JNIEnv, data: &[i32]) -> jintArray {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        let vt = vtable(env);
        let Some(new_arr) = (*vt).NewIntArray else {
            return std::ptr::null_mut();
        };
        let arr = new_arr(env, data.len() as jsize);
        if !arr.is_null()
            && !data.is_empty()
            && let Some(set_reg) = (*vt).SetIntArrayRegion
        {
            set_reg(
                env,
                arr,
                0,
                data.len() as jsize,
                data.as_ptr() as *const jint,
            );
        }
        arr
    }
}

pub unsafe fn new_weak_global_ref(env: *mut JNIEnv, obj: jobject) -> jweak {
    if env.is_null() || obj.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        let vt = vtable(env);
        (*vt)
            .NewWeakGlobalRef
            .map(|f| f(env, obj))
            .unwrap_or(std::ptr::null_mut())
    }
}

pub unsafe fn delete_weak_global_ref(env: *mut JNIEnv, weak: jweak) {
    if env.is_null() || weak.is_null() {
        return;
    }
    unsafe {
        let vt = vtable(env);
        if let Some(f) = (*vt).DeleteWeakGlobalRef {
            f(env, weak);
        }
    }
}

pub unsafe fn new_local_ref(env: *mut JNIEnv, obj: jobject) -> jobject {
    if env.is_null() || obj.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        let vt = vtable(env);
        (*vt)
            .NewLocalRef
            .map(|f| f(env, obj))
            .unwrap_or(std::ptr::null_mut())
    }
}

pub unsafe fn delete_local_ref(env: *mut JNIEnv, obj: jobject) {
    if env.is_null() || obj.is_null() {
        return;
    }
    unsafe {
        let vt = vtable(env);
        if let Some(f) = (*vt).DeleteLocalRef {
            f(env, obj);
        }
    }
}

pub unsafe fn exception_occurred(env: *mut JNIEnv) -> jthrowable {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    unsafe {
        let vt = vtable(env);
        (*vt)
            .ExceptionOccurred
            .map(|f| f(env))
            .unwrap_or(std::ptr::null_mut())
    }
}

pub unsafe fn exception_clear(env: *mut JNIEnv) {
    if env.is_null() {
        return;
    }
    unsafe {
        let vt = vtable(env);
        if let Some(f) = (*vt).ExceptionClear {
            f(env);
        }
    }
}

pub unsafe fn throw_obj(env: *mut JNIEnv, exc: jthrowable) {
    if env.is_null() || exc.is_null() {
        return;
    }
    unsafe {
        let vt = vtable(env);
        if let Some(f) = (*vt).Throw {
            f(env, exc);
        }
    }
}
