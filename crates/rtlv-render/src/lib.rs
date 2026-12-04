//! rtlv-render: wgpu renderer for the flat, animated, semantic-zoom canvas (doc 05, ADR-0007).
pub mod camera;
pub mod demo;
pub mod frame;
pub mod labels;
pub mod lod;
pub mod marker;
pub mod morph;
pub mod scene;
pub mod stack;
pub mod text;
pub mod theme;

pub use camera::{Camera, FRAME_MAX_ZOOM, FRAME_PAD, SceneLink, Transition};
pub use frame::FrameOptions;
pub use lod::Lod;
pub use scene::{Id, Scene};
pub use theme::{Theme, ThemeTransition};
pub mod renderer;
pub use renderer::{FrameStats, Renderer};
pub use stack::{Navigator, SceneProvider, compose_child};
