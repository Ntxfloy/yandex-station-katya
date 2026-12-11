//! JNI: `com.katya.eq.core.EqCore.nativeCall(method: String, argJson: String): String?`.
//! Без `unwrap`: любая ошибка возвращается JSON-конвертом `{"ok":false,...}`.

use crate::api;
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Once;

static INIT: Once = Once::new();

fn init_runtime() {
    INIT.call_once(|| {
        #[cfg(target_os = "android")]
        {
            android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("KatyaEqCore"));
        }
        std::panic::set_hook(Box::new(|info| log::error!("Rust panic: {info}")));
    });
}

fn read(env: &mut JNIEnv, s: &JString) -> String {
    if s.is_null() {
        return String::new();
    }
    env.get_string(s).map(|j| j.into()).unwrap_or_default()
}

#[no_mangle]
pub extern "system" fn Java_com_katya_eq_core_EqCore_nativeCall<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, method: JString<'l>, arg: JString<'l>) -> jstring {
    init_runtime();
    let m = read(&mut env, &method);
    let a = read(&mut env, &arg);
    let out = catch_unwind(AssertUnwindSafe(|| api::call(&m, &a))).unwrap_or_else(|_| r#"{"ok":false,"error":"internal error"}"#.to_string());
    match env.new_string(out) {
        Ok(s) => s.into_raw(),
        Err(e) => {
            log::error!("new_string: {e}");
            std::ptr::null_mut()
        }
    }
}
