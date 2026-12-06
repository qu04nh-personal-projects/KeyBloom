//! Trạng thái bật/tắt hiệu ứng Type Garden và hiệu ứng sóng nhiễu loạn (turbulence wave) quanh chữ trong thanh tìm kiếm.

use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(true);
static WAVE_ENABLED: AtomicBool = AtomicBool::new(true);

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::SeqCst);
}

pub fn is_wave_enabled() -> bool {
    WAVE_ENABLED.load(Ordering::SeqCst)
}

pub fn set_wave_enabled(on: bool) {
    WAVE_ENABLED.store(on, Ordering::SeqCst);
}
