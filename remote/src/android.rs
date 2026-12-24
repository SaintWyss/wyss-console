//! What the Android app calls (`dev.wyss.console.Link`). Each call blocks its own worker thread and
//! answers with JSON. There are two links, each with its key, alive between `start` and `stop`: 0 is
//! the app's, 1 only waits for news.
use crate::{client::Client, decode_code, hex, unhex};
use iroh::{Endpoint, EndpointId, SecretKey, endpoint::presets};
use jni::{JNIEnv, objects::{JClass, JObject, JString}, sys::{jboolean, jint, jstring}};
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Once, PoisonError};
use tokio::runtime::Runtime;

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| Runtime::new().expect("runtime"));
static CLIENTS: [Mutex<Option<Arc<Client>>>; 2] = [Mutex::new(None), Mutex::new(None)];

fn error(code: &str) -> Value {
    json!({"err": {"code": code}})
}

fn slot(link: jint) -> MutexGuard<'static, Option<Arc<Client>>> {
    CLIENTS[usize::from(link == 1)].lock().unwrap_or_else(PoisonError::into_inner)
}

fn client(link: jint) -> Option<Arc<Client>> {
    slot(link).clone()
}

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

fn reply(env: &JNIEnv, value: impl ToString) -> jstring {
    env.new_string(value.to_string()).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_wyss_console_Link_newKey(env: JNIEnv, _: JClass) -> jstring {
    reply(&env, hex(&SecretKey::generate().to_bytes()))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_wyss_console_Link_publicId(mut env: JNIEnv, _: JClass, key: JString) -> jstring {
    let id = unhex(&text(&mut env, &key)).map(|key| SecretKey::from_bytes(&key).public().to_string());
    reply(&env, id.unwrap_or_default())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_wyss_console_Link_start(mut env: JNIEnv, _: JClass, link: jint, context: JObject, key: JString) -> jboolean {
    static CONTEXT: Once = Once::new();
    let (Ok(vm), Ok(context)) = (env.get_java_vm(), env.new_global_ref(&context)) else { return 0 };
    CONTEXT.call_once(|| {
        // Both stay valid until the process ends: the reference is leaked on purpose.
        unsafe { iroh::dns::install_android_jni_context(vm.get_java_vm_pointer().cast(), context.as_obj().as_raw().cast()) };
        std::mem::forget(context);
    });
    let Some(key) = unhex(&text(&mut env, &key)) else { return 0 };
    let mut slot = slot(link);
    if slot.is_none() {
        let bound = RUNTIME.block_on(Endpoint::builder(presets::N0).secret_key(SecretKey::from_bytes(&key)).bind());
        *slot = bound.ok().map(|endpoint| Arc::new(Client::new(endpoint)));
    }
    slot.is_some().into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_wyss_console_Link_stop(_: JNIEnv, _: JClass, link: jint) {
    let client = slot(link).take();
    if let Some(client) = client {
        RUNTIME.block_on(client.close());
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_wyss_console_Link_pair(mut env: JNIEnv, _: JClass, code: JString, name: JString) -> jstring {
    let (code, name) = (text(&mut env, &code), text(&mut env, &name));
    let answer = match (decode_code(&code), client(0)) {
        (None, _) => error("bad_code"),
        (_, None) => error("locked"),
        (Some((id, secret)), Some(client)) => RUNTIME.block_on(client.pair(id, &secret, &name)),
    };
    reply(&env, answer)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_wyss_console_Link_call(mut env: JNIEnv, _: JClass, link: jint, id: JString, op: JString, params: JString) -> jstring {
    let (id, op, params) = (text(&mut env, &id), text(&mut env, &op), text(&mut env, &params));
    let answer = match (id.parse::<EndpointId>(), serde_json::from_str(&params), client(link)) {
        (Ok(id), Ok(params), Some(client)) => RUNTIME.block_on(client.call(id, &op, params)),
        (_, _, None) => error("locked"),
        _ => error("bad_request"),
    };
    reply(&env, answer)
}
