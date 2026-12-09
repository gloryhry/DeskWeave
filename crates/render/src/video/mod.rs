//! Native video playback using the optional, runtime-loaded FFmpeg 8.1 LGPL libraries.
mod ffi;
mod player;
mod proxy;
pub use player::{CpuVideoFrame, SharedVideoFrame, VideoFrame, VideoPlayer, VideoPlayerStats};
pub use proxy::{ProxyProfile, build_low_power_proxy};
