use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, SystemTime},
};

use calloop::LoopHandle;
use fast_image_resize::MulDiv;
use image::{
    AnimationDecoder, RgbaImage,
    codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder},
};
use notify::Watcher;
use tracing::{error, info, instrument, trace};

use crate::{
    compositor::{app::App, colour::premultiply_alpha},
    error::SpyglassError,
};

const MINIMUM_FRAME_SPEED: Duration = Duration::from_millis(20);

pub enum LoadImagesRequest {
    SetImages(HashSet<PathBuf>),
}

#[derive(Debug)]
pub enum LoadImageResult {
    /// the worker currently has `pending` images queued for decoding
    Progress {
        pending: usize,
    },
    Frame {
        path: PathBuf,
        generation: u64,
        buffer: Arc<RgbaImage>,
        delay: Duration,
    },
    EndOfStream {
        path: PathBuf,
        generation: u64,
    },
    /// loading failed; the presenter keeps whatever frames it already has
    Failed {
        path: PathBuf,
        generation: u64,
    },
}

pub enum ImageLoaderMsg {
    Cmd(LoadImagesRequest),
    Fs(notify::Result<notify::Event>),
}

struct CachedImage {
    /// counter for how many times this image has been updated
    generation: u64,
    decoded_mtime: Option<SystemTime>,
}

pub struct ImageLoader {
    rx: mpsc::Receiver<ImageLoaderMsg>,
    tx: calloop::channel::Sender<LoadImageResult>,
    mul_div: MulDiv,
    cache: HashMap<PathBuf, CachedImage>,

    pending: usize,
    dirty: HashMap<PathBuf, Option<SystemTime>>,
}

impl ImageLoader {
    pub fn create_loader_thread(
        loop_handle: &LoopHandle<App>,
        config_directory: &Path,
    ) -> Result<Sender<ImageLoaderMsg>, SpyglassError> {
        let (to_worker, rx) = mpsc::channel::<ImageLoaderMsg>();
        let (tx, from_worker) = calloop::channel::channel::<LoadImageResult>();

        let mut state = Self {
            rx,
            tx,
            mul_div: MulDiv::default(),
            cache: HashMap::new(),
            pending: 0,
            dirty: HashMap::new(),
        };

        thread::Builder::new()
            .name("image-decode".into())
            .spawn(move || state.worker())?;

        loop_handle.insert_source(from_worker, |event, (), state| {
            if let calloop::channel::Event::Msg(msg) = event {
                if let Err(err) = state.host.presenter.handle_image_load_event(&msg) {
                    error!(?err, ?msg, "error loading image from event");
                }

                state.host.dirty = true;
                if let Err(err) = state.redraw() {
                    error!(?err, "failed to redraw after image load event");
                }
                let _ = state.host.connection.flush();
            }
        })?;

        let fs_tx = to_worker.clone();
        let mut watcher = notify::recommended_watcher(move |ev| {
            let _ = fs_tx.send(ImageLoaderMsg::Fs(ev));
        })?;

        watcher.watch(config_directory, notify::RecursiveMode::Recursive)?;

        // very dirty but this thread lives for the entire app so i think it's ok to leak it.
        // if that ever changed we should keep the watcher in the app state
        Box::leak(Box::new(watcher));

        Ok(to_worker)
    }

    fn worker(&mut self) {
        while let Ok(event) = self.rx.recv() {
            match event {
                ImageLoaderMsg::Cmd(request) => {
                    if let Err(err) = self.image_load_request(request) {
                        error!(?err, "image load request failed");
                    }
                }
                ImageLoaderMsg::Fs(Result::Err(err)) => {
                    error!(?err, "notify failed");
                }
                ImageLoaderMsg::Fs(Result::Ok(event)) => {
                    // ignore non mutating event
                    if event.kind.is_access() {
                        continue;
                    }

                    info!(?event, "fs event");

                    let paths = event.paths.iter().collect::<HashSet<_>>();
                    let cached_paths = self.cache.keys().collect::<HashSet<_>>();

                    let relevant_paths = paths
                        .intersection(&cached_paths)
                        .map(|path| (**path).clone())
                        .collect::<HashSet<PathBuf>>();

                    for path in &relevant_paths {
                        if let Err(err) = self.mark_dirty(path) {
                            error!(?err, ?path, "failed to queue image load");
                        }
                    }

                    if let Err(err) = self.set_images() {
                        error!(?err, ?event, "image load after notify event failed");
                    }
                }
            }
        }
    }

    fn image_load_request(&mut self, request: LoadImagesRequest) -> Result<(), SpyglassError> {
        match request {
            LoadImagesRequest::SetImages(req) => {
                // mark brand new paths as dirty
                for path in &req {
                    if self.cache.contains_key(path) {
                        continue;
                    }

                    trace!(?path, "marking dirty");

                    self.mark_dirty(path)?;
                }

                self.set_images()
            }
        }
    }

    /// Queues `path` for decoding unless its content has not changed.
    ///
    /// Reports the new progress count.
    fn mark_dirty(&mut self, path: &Path) -> Result<(), SpyglassError> {
        let mtime = fs::metadata(path).ok().and_then(|m| m.modified().ok());

        // this change was a no-op
        if self
            .cache
            .get(path)
            .is_some_and(|x| x.decoded_mtime.is_some() && x.decoded_mtime == mtime)
        {
            return Ok(());
        }

        // already queued: refresh the mtime that will be recorded for the decode, but
        // never count the path twice
        if self.dirty.insert(path.to_path_buf(), mtime).is_some() {
            return Ok(());
        }

        self.pending += 1;
        self.tx.send(LoadImageResult::Progress {
            pending: self.pending,
        })?;

        Ok(())
    }

    /// Decodes every queued path, counting the queue down as it drains.
    fn set_images(&mut self) -> Result<(), SpyglassError> {
        let queued = std::mem::take(&mut self.dirty);

        for (path, decoded_mtime) in queued {
            let generation = self
                .cache
                .get(&path)
                .map_or_default(|cached| cached.generation + 1);

            let result = self.load_image(&path, generation);

            if let Err(err) = result {
                error!(?err, "failed to load image");
                self.tx.send(LoadImageResult::Failed {
                    path: path.clone(),
                    generation,
                })?;
            }

            // mark the attempt even on failure, so we only try loading this image again after the
            // path is marked dirty again.
            self.cache.insert(
                path,
                CachedImage {
                    generation,
                    decoded_mtime,
                },
            );

            self.pending -= 1;
            self.tx.send(LoadImageResult::Progress {
                pending: self.pending,
            })?;
        }

        Ok(())
    }

    fn load_image(&self, path: &Path, generation: u64) -> Result<(), SpyglassError> {
        let reader = image::ImageReader::open(path)?.with_guessed_format()?;

        let format = reader
            .format()
            .ok_or_else(|| SpyglassError::UnsupportedImageFormatError(path.to_path_buf()))?;

        match format {
            image::ImageFormat::WebP => {
                let decoder = reader.into_inner();
                let dec = WebPDecoder::new(decoder).map_err(|error| SpyglassError::ImageError {
                    error,
                    path: path.into(),
                })?;

                if dec.has_animation() {
                    self.collect_many(dec.into_frames(), generation, path)
                } else {
                    self.import_still_image(
                        image::DynamicImage::from_decoder(dec)
                            .map_err(|error| SpyglassError::ImageError {
                                error,
                                path: path.into(),
                            })?
                            .into_rgba8(),
                        generation,
                        path,
                    )
                }
            }
            image::ImageFormat::Png => {
                let decoder = reader.into_inner();
                let dec = PngDecoder::new(decoder).map_err(|error| SpyglassError::ImageError {
                    error,
                    path: path.into(),
                })?;

                if dec.is_apng().map_err(|error| SpyglassError::ImageError {
                    error,
                    path: path.into(),
                })? {
                    self.collect_many(
                        dec.apng()
                            .map_err(|error| SpyglassError::ImageError {
                                error,
                                path: path.into(),
                            })?
                            .into_frames(),
                        generation,
                        path,
                    )
                } else {
                    self.import_still_image(
                        image::DynamicImage::from_decoder(dec)
                            .map_err(|error| SpyglassError::ImageError {
                                error,
                                path: path.into(),
                            })?
                            .into_rgba8(),
                        generation,
                        path,
                    )
                }
            }
            image::ImageFormat::Gif => {
                let decoder = reader.into_inner();

                self.collect_many(
                    GifDecoder::new(decoder)
                        .map_err(|error| SpyglassError::ImageError {
                            error,
                            path: path.into(),
                        })?
                        .into_frames(),
                    generation,
                    path,
                )
            }
            _ => self.import_still_image(
                reader
                    .decode()
                    .map_err(|error| SpyglassError::ImageError {
                        error,
                        path: path.into(),
                    })?
                    .into_rgba8(),
                generation,
                path,
            ),
        }
    }

    /// Premultiplies and sends many frames.
    #[instrument(skip(self, frames))]
    fn collect_many(
        &self,
        frames: image::Frames,
        generation: u64,
        path: &Path,
    ) -> Result<(), SpyglassError> {
        for f in frames {
            let frame = f.map_err(|error| SpyglassError::ImageError {
                error,
                path: path.to_path_buf(),
            })?;

            // protect against extremely small durations
            let delay: Duration = MINIMUM_FRAME_SPEED.max(frame.delay().into());

            let mut buffer = frame.into_buffer();

            premultiply_alpha(&self.mul_div, &mut buffer)?;

            let buffer = Arc::new(buffer);

            self.tx.send(LoadImageResult::Frame {
                path: path.to_path_buf(),
                generation,
                buffer,
                delay,
            })?;
        }

        self.tx.send(LoadImageResult::EndOfStream {
            generation,
            path: path.to_path_buf(),
        })?;

        Ok(())
    }

    /// Premultiplies and sends a single frame.
    fn import_still_image(
        &self,
        mut buffer: RgbaImage,
        generation: u64,
        path: &Path,
    ) -> Result<(), SpyglassError> {
        premultiply_alpha(&self.mul_div, &mut buffer)?;

        let buffer = Arc::new(buffer);

        self.tx.send(LoadImageResult::Frame {
            path: path.to_path_buf(),
            generation,
            buffer,
            delay: Duration::from_secs(1),
        })?;

        self.tx.send(LoadImageResult::EndOfStream {
            generation,
            path: path.to_path_buf(),
        })?;

        Ok(())
    }
}
