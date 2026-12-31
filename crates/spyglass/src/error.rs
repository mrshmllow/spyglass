use std::{path::PathBuf, sync::Arc};

use backend_kdl::{schema::CursorConfig, types::ConfigError};
use miette::Diagnostic;
use thiserror::Error;
use x11rb::reexports::x11rb_protocol;

use crate::image_thread::{ImageLoaderMsg, LoadImageResult};

#[derive(Error, Diagnostic, Debug)]
pub enum SpyglassError {
    #[error("attempting to load hermes state")]
    #[diagnostic()]
    HermesError(#[from] hermes::error::HermesError),

    #[error(transparent)]
    #[diagnostic()]
    CalloopError(#[from] calloop::error::Error),

    #[error("errors loading config")]
    #[diagnostic(transparent)]
    ConfigPluginError(#[from] ConfigError),

    #[error(transparent)]
    #[diagnostic()]
    HostWaylandConnectError(#[from] wayland_client::ConnectError),

    #[error(transparent)]
    #[diagnostic()]
    HostWaylandGlobalError(#[from] wayland_client::globals::GlobalError),

    #[error(transparent)]
    #[diagnostic()]
    HostWaylandInitError(#[from] smithay::reexports::wayland_server::backend::InitError),

    /// a host compositor global could not be bound
    #[error("host compositor: {name} (need v{min_version}+): {source}")]
    #[diagnostic()]
    HostBindError {
        name: &'static str,
        min_version: u32,
        #[source]
        source: wayland_client::globals::BindError,
    },

    /// the wayland listening socket could not be bound
    #[error("failed to create a listening socket")]
    #[diagnostic()]
    SocketBindError(#[from] smithay::reexports::wayland_server::BindError),

    /// an event source could not be registered with the event loop
    #[error("failed to register event source")]
    #[diagnostic()]
    SourceRegistrationError(#[source] calloop::Error),

    #[error(transparent)]
    #[diagnostic()]
    IoError(#[from] std::io::Error),

    #[error("failed to load image {path:?}")]
    #[diagnostic()]
    ImageError {
        #[source]
        error: image::error::ImageError,
        path: PathBuf,
    },

    #[error("failed to read cursor file {}", path.display())]
    #[diagnostic()]
    ImageReadError {
        #[source]
        error: std::io::Error,
        path: Arc<PathBuf>,
    },

    /// guest dmabuf feedback could not be built
    #[error("failed to build dmabuf feedback")]
    #[diagnostic()]
    DmabufFeedbackError(#[source] std::io::Error),

    /// no command was passed to wrap
    #[error("wrap did not have enough arguments")]
    #[diagnostic()]
    MissingCommand,

    #[error(transparent)]
    #[diagnostic()]
    KeyboardError(#[from] smithay::input::keyboard::Error),

    #[error(transparent)]
    #[diagnostic()]
    WaylandEglError(#[from] wayland_egl::Error),

    #[error(transparent)]
    #[diagnostic()]
    EglError(#[from] smithay::backend::egl::Error),

    /// raw EGL error, e.g. from [`smithay::backend::egl::EGLSurface::new`]
    #[error(transparent)]
    #[diagnostic()]
    EglRawError(#[from] smithay::backend::egl::EGLError),

    #[error(transparent)]
    #[diagnostic()]
    EglSwapBuffersError(#[from] smithay::backend::egl::SwapBuffersError),

    #[error(transparent)]
    #[diagnostic()]
    GlesError(#[from] smithay::backend::renderer::gles::GlesError),

    #[error(transparent)]
    #[diagnostic()]
    EGuiPainterError(#[from] egui_glow::PainterError),

    #[error(transparent)]
    #[diagnostic()]
    SmithayEglMakeCurrentError(#[from] smithay::backend::egl::MakeCurrentError),

    #[error("failed to parse {string:?}: {error:?}")]
    #[diagnostic()]
    BindingParseError { string: String, error: String },

    #[error("invalid cursor `{field}` ({value:?}): {reason}")]
    #[diagnostic()]
    InvalidCursorConfig {
        field: &'static str,
        value: String,
        reason: String,
    },

    #[error("could not find load suitable cursor icon with theme {config:?} for icon {}", .icon_path.display())]
    #[diagnostic()]
    NoCursorIconError {
        config: CursorConfig,
        icon_path: Arc<PathBuf>,
    },

    #[error("could not parse xcusor theme with theme {config:?}")]
    #[diagnostic()]
    FailXcursorParseError {
        config: CursorConfig,
        #[source]
        err: std::io::Error,
    },

    #[error("{0:?} had unsupported format")]
    #[diagnostic()]
    UnsupportedImageFormatError(PathBuf),

    #[error("failed to load cursor rgba pixels into an image")]
    #[diagnostic()]
    CursorRgbaImageLoadError,

    #[error(transparent)]
    #[diagnostic()]
    ImageBufferError(#[from] fast_image_resize::ImageBufferError),

    #[error(transparent)]
    #[diagnostic()]
    ImagePixelTypeError(#[from] fast_image_resize::ImageError),

    #[error(transparent)]
    #[diagnostic()]
    ImageResizeError(#[from] fast_image_resize::ResizeError),

    #[error(transparent)]
    #[diagnostic()]
    ImageLoadRequestError(#[from] std::sync::mpsc::SendError<ImageLoaderMsg>),

    #[error(transparent)]
    #[diagnostic()]
    ImageLoadResultError(#[from] std::sync::mpsc::SendError<LoadImageResult>),

    #[error("failed to run xwayland-satellite (with {path:?} config override)")]
    #[diagnostic()]
    XWaylandSatelliteError {
        source: XWaylandError,
        path: Option<PathBuf>,
    },

    #[error(transparent)]
    #[diagnostic()]
    X11rbConnectionError(#[from] x11rb::errors::ConnectionError),

    #[error(transparent)]
    #[diagnostic()]
    X11rbReplyError(#[from] x11rb::errors::ReplyError),

    #[error(transparent)]
    #[diagnostic()]
    X11rbProtocolConnectError(#[from] x11rb_protocol::errors::ConnectError),

    #[error(transparent)]
    #[diagnostic()]
    NotifyError(#[from] notify::Error),

    #[error("could not connect to the x11 server after {tries} retries")]
    #[diagnostic()]
    X11BridgeConnectError {
        tries: u32,
        #[related]
        errors: Vec<Self>,
    },

    #[error("The cursor override path {} was not Cursor data", .0.display())]
    #[diagnostic()]
    NonCursorIco(Arc<PathBuf>),
}

#[derive(Error, Diagnostic, Debug)]
pub enum XWaylandError {
    #[error(transparent)]
    #[diagnostic()]
    IoError(#[from] std::io::Error),

    #[error("no free X11 display found after 50 attempts")]
    #[diagnostic()]
    X11NoDisplayError,
}

// calloop's `insert_source` returns an `InsertError<S>` for any source `S`, which we can convert
// into into `calloop::Error`.
impl<S> From<calloop::InsertError<S>> for SpyglassError {
    fn from(error: calloop::InsertError<S>) -> Self {
        Self::SourceRegistrationError(error.error)
    }
}
