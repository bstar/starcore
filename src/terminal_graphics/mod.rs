//! Optional graphical presentation in the current terminal.
//!
//! Application controllers own all commands and IO. This module owns the
//! transport, rendering process, terminal presentation and reusable scene.
#[cfg(unix)]
pub mod application;
pub mod assets;
mod canvas;
mod canvas_frontend;
#[cfg(feature = "media")]
mod canvas_video;
pub mod capabilities;
mod cell_video;
pub mod cells;
pub mod client;
pub mod clipboard;
#[cfg(target_os = "macos")]
mod core_text;
mod drop_bridge;
pub mod embedded_input;
mod font;
pub mod frontend_actions;
mod glyphs;
#[cfg(feature = "gpu-renderer")]
mod gpu;
mod input_queue;
pub mod live_canvas;
mod mouse;
mod native;
pub mod pixel_stream;
pub mod placement;
mod pointer;
pub mod protocol;
pub mod renderer;
pub mod terminal_cells;
pub mod terminal_theme;
pub mod text;
pub use crate::native_surface as surface;
#[cfg(unix)]
pub mod session;
#[cfg(unix)]
pub mod terminal_bridge;

pub use protocol::{Component, Input, Rect, Scene, Viewport};

pub mod exports;
pub mod media;
#[cfg(feature = "media")]
mod original;

#[cfg(feature = "audio-output")]
pub mod audio;

pub mod window;

pub mod video_presenter;

#[cfg(feature = "audio-output")]
mod audio_v2;
#[cfg(feature = "audio-output")]
mod pcm_cache;

pub mod drop_receive;
pub mod drop_target;
