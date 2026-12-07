pub mod wayland;
pub mod x11;

pub trait Clipboard: Send + Sync {
    fn read(&self) -> Result<String, String>;
    fn write(&self, content: &str) -> Result<(), String>;
}

pub fn detect_backend() -> Result<Box<dyn Clipboard>, String> {
    if std::env::var("WAYLAND_DISPLAY").is_ok() {
        tracing::info!("🖥️  Wayland detected");
        Ok(Box::new(wayland::WaylandClipboard))
    } else if std::env::var("DISPLAY").is_ok() {
        tracing::info!("🖥️  X11 detected");
        Ok(Box::new(x11::X11Clipboard))
    } else {
        Err("No display server found (neither WAYLAND_DISPLAY nor DISPLAY set)".to_string())
    }
}
