//! One in-process timer owned by the Android diagnostic service.
use jni::{JNIEnv, objects::JObject, sys::jlong};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI64, Ordering},
};
use std::time::Duration;
use tokio::runtime::{Builder, Runtime};

struct Probe {
    runtime: Runtime,
    ticks: Arc<AtomicI64>,
}

#[derive(Default)]
struct Slot(Option<Probe>);

impl Slot {
    fn start(&mut self) -> std::io::Result<()> {
        if self.0.is_some() {
            return Ok(());
        }
        let runtime = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()?;
        let ticks = Arc::new(AtomicI64::new(0));
        let counter = Arc::clone(&ticks);
        runtime.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                counter.fetch_add(1, Ordering::Relaxed);
            }
        });
        self.0 = Some(Probe { runtime, ticks });
        Ok(())
    }

    fn ticks(&self) -> i64 {
        self.0
            .as_ref()
            .map_or(-1, |p| p.ticks.load(Ordering::Relaxed))
    }

    fn stop(&mut self) {
        if let Some(probe) = self.0.take() {
            probe.runtime.shutdown_background();
        }
    }
}

static SLOT: Mutex<Slot> = Mutex::new(Slot(None));

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_startTimer(
    _: JNIEnv,
    _: JObject,
) -> jni::sys::jboolean {
    SLOT.lock()
        .is_ok_and(|mut slot| slot.start().is_ok())
        .into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_timerTicks(
    _: JNIEnv,
    _: JObject,
) -> jlong {
    SLOT.lock().map_or(-1, |slot| slot.ticks())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_stopTimer(_: JNIEnv, _: JObject) {
    if let Ok(mut slot) = SLOT.lock() {
        slot.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_is_idempotent_and_stop_releases_the_slot() {
        let mut slot = Slot::default();
        assert_eq!(slot.ticks(), -1);
        slot.start().unwrap();
        let original = Arc::clone(&slot.0.as_ref().unwrap().ticks);
        slot.start().unwrap();
        assert!(Arc::ptr_eq(&original, &slot.0.as_ref().unwrap().ticks));
        slot.stop();
        slot.stop();
        assert_eq!(slot.ticks(), -1);
        slot.start().unwrap();
        assert!(!Arc::ptr_eq(&original, &slot.0.as_ref().unwrap().ticks));
        slot.stop();
    }
}
