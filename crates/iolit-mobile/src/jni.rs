//! Calls from `io.github.iolitapp.iolit.Engine`.
use crate::{engine::Config, probe, tun::Running};
use jni::{
    JNIEnv,
    objects::{JClass, JString},
    sys::{jint, jstring},
};
use std::{
    os::fd::{FromRawFd, OwnedFd},
    sync::{Arc, Mutex},
};

static RUNNING: Mutex<Option<Arc<Running>>> = Mutex::new(None);

fn running() -> Option<Arc<Running>> {
    RUNNING.lock().ok()?.clone()
}

fn text(env: &JNIEnv, value: &str) -> jstring {
    env.new_string(value)
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// Takes the descriptor over. Returns an empty string or the reason.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_iolitapp_iolit_Engine_start(
    mut env: JNIEnv,
    _: JClass,
    fd: jint,
    config: JString,
) -> jstring {
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let config: String = env.get_string(&config).map(Into::into).unwrap_or_default();
    let result = serde_json::from_str::<Config>(&config)
        .map_err(|e| e.to_string())
        .and_then(|config| Running::start(fd, config).map_err(|e| e.to_string()));
    let message = match result {
        Ok(new) => {
            if let Ok(mut slot) = RUNNING.lock() {
                *slot = Some(Arc::new(new));
            }
            String::new()
        }
        Err(e) => e,
    };
    text(&env, &message)
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_iolitapp_iolit_Engine_stop(_: JNIEnv, _: JClass) {
    let old = RUNNING.lock().ok().and_then(|mut slot| slot.take());
    drop(old);
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_iolitapp_iolit_Engine_status(env: JNIEnv, _: JClass) -> jstring {
    let status = running().and_then(|r| serde_json::to_string(&r.engine.status()).ok());
    text(&env, &status.unwrap_or_default())
}

/// Blocks for up to 40 seconds: never on the main thread.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_iolitapp_iolit_Engine_check(env: JNIEnv, _: JClass) -> jstring {
    let results = running().and_then(|r| {
        let engine = r.engine.clone();
        r.wait(async move { probe::run(&engine).await })
    });
    text(
        &env,
        &results
            .and_then(|r| serde_json::to_string(&r).ok())
            .unwrap_or_default(),
    )
}

/// The phone is in another network; `dns`: its name servers, by commas.
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_iolitapp_iolit_Engine_network(
    mut env: JNIEnv,
    _: JClass,
    dns: JString,
) {
    let dns: String = env.get_string(&dns).map(Into::into).unwrap_or_default();
    if let Some(running) = running() {
        running
            .engine
            .network_changed(dns.split(',').filter_map(|a| a.parse().ok()).collect());
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_io_github_iolitapp_iolit_Engine_next(
    mut env: JNIEnv,
    _: JClass,
    service: JString,
) -> jstring {
    let service: String = env.get_string(&service).map(Into::into).unwrap_or_default();
    let id = running().and_then(|r| r.engine.next_strategy(&service));
    text(&env, id.unwrap_or_default())
}
