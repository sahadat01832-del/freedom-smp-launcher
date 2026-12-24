//! Zero-dependency JNI C ABI helpers matching Android NDK 27.3 `jni.h` vtable slots.
//! Verified slot indices (Android NDK 27.3 `jni.h`):
//! 167 = NewStringUTF, 169 = GetStringUTFChars, 170 = ReleaseStringUTFChars,
//! 171 = GetArrayLength, 202 = GetShortArrayRegion, 210 = SetShortArrayRegion.

use std::ffi::{c_char, c_void, CStr, CString};

pub type JNIEnv = *mut *const *const c_void;
pub type JClass = *mut c_void;
pub type JString = *mut c_void;
pub type JShortArray = *mut c_void;
pub type JSize = i32;
pub type JLong = i64;
pub type JInt = i32;
pub type JFloat = f32;
pub type JBoolean = u8;

type FnNewStringUTF = unsafe extern "C" fn(JNIEnv, *const c_char) -> JString;
type FnGetStringUTFChars = unsafe extern "C" fn(JNIEnv, JString, *mut JBoolean) -> *const c_char;
type FnReleaseStringUTFChars = unsafe extern "C" fn(JNIEnv, JString, *const c_char);
type FnGetArrayLength = unsafe extern "C" fn(JNIEnv, JShortArray) -> JSize;
type FnGetShortArrayRegion = unsafe extern "C" fn(JNIEnv, JShortArray, JSize, JSize, *mut i16);
type FnSetShortArrayRegion = unsafe extern "C" fn(JNIEnv, JShortArray, JSize, JSize, *const i16);

#[inline]
unsafe fn vtable_fn(env: JNIEnv, slot: usize) -> *const c_void {
    let table = *env;
    *table.add(slot)
}

pub unsafe fn jstring_to_string(env: JNIEnv, s: JString) -> String {
    if env.is_null() || s.is_null() {
        return String::new();
    }
    let get_fn: FnGetStringUTFChars = std::mem::transmute(vtable_fn(env, 169));
    let rel_fn: FnReleaseStringUTFChars = std::mem::transmute(vtable_fn(env, 170));
    let mut is_copy: JBoolean = 0;
    let ptr = get_fn(env, s, &mut is_copy);
    if ptr.is_null() {
        return String::new();
    }
    let out = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    rel_fn(env, s, ptr);
    out
}

pub unsafe fn string_to_jstring(env: JNIEnv, s: &str) -> JString {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    let new_fn: FnNewStringUTF = std::mem::transmute(vtable_fn(env, 167));
    let clean = s.replace('\0', "");
    match CString::new(clean) {
        Ok(cs) => new_fn(env, cs.as_ptr()),
        Err(_) => std::ptr::null_mut(),
    }
}

pub unsafe fn read_short_array(env: JNIEnv, arr: JShortArray, dst: &mut Vec<i16>) {
    dst.clear();
    if env.is_null() || arr.is_null() {
        return;
    }
    let len_fn: FnGetArrayLength = std::mem::transmute(vtable_fn(env, 171));
    let get_fn: FnGetShortArrayRegion = std::mem::transmute(vtable_fn(env, 202));
    let len = len_fn(env, arr);
    if len <= 0 {
        return;
    }
    dst.resize(len as usize, 0);
    get_fn(env, arr, 0, len, dst.as_mut_ptr());
}

pub unsafe fn write_short_array(env: JNIEnv, arr: JShortArray, src: &[i16]) {
    if env.is_null() || arr.is_null() || src.is_empty() {
        return;
    }
    let len_fn: FnGetArrayLength = std::mem::transmute(vtable_fn(env, 171));
    let set_fn: FnSetShortArrayRegion = std::mem::transmute(vtable_fn(env, 210));
    let len = (len_fn(env, arr) as usize).min(src.len());
    if len > 0 {
        set_fn(env, arr, 0, len as JSize, src.as_ptr());
    }
}
