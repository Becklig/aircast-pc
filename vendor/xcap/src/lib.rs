mod error;
mod hdr_image;
mod monitor;
mod video_recorder;
mod window;

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
static IMAGE_CAPTURE_CURSORS: AtomicBool = AtomicBool::new(false);

/// Demande aux captures d'image Wayland (ext-image-copy-capture) de composer
/// le curseur de la souris dans les images capturées.
pub fn set_image_capture_cursors(enabled: bool) {
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    IMAGE_CAPTURE_CURSORS.store(enabled, Ordering::Relaxed);
    #[cfg(not(all(target_os = "linux", not(target_env = "ohos"))))]
    let _ = enabled;
}

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
pub(crate) fn image_capture_cursors() -> bool {
    IMAGE_CAPTURE_CURSORS.load(Ordering::Relaxed)
}

#[cfg(target_os = "macos")]
#[path = "macos/mod.rs"]
mod platform;

#[cfg(target_os = "windows")]
#[path = "windows/mod.rs"]
mod platform;

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
#[path = "linux/mod.rs"]
mod platform;

#[cfg(target_os = "android")]
#[path = "android/mod.rs"]
mod platform;

#[cfg(target_env = "ohos")]
#[path = "ohos/mod.rs"]
mod platform;

pub use image;

pub use error::{XCapError, XCapResult};
pub use hdr_image::{HdrCapture, HdrImage};
pub use monitor::Monitor;
pub use window::Window;

pub use video_recorder::CaptureRegion;
pub use video_recorder::DynamicRange;
pub use video_recorder::Frame;
pub use video_recorder::FrameBufferPool;
pub use video_recorder::FrameReceiver;
pub use video_recorder::OutputSize;
pub use video_recorder::VideoRecorder;
pub use video_recorder::VideoRecorderOptions;
