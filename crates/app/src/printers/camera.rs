//! Live pictures of one printer at a time.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use egui::ColorImage;
use rslicer_device::{CameraFrame, Error, Printer};
use tokio::runtime::Handle;
use tokio::task::AbortHandle;

/// Without anybody looking for this long, the connection is closed.
const PATIENCE: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(5);
/// Pictures are not shown larger than this, in pixels.
const WIDTH: u32 = 1280;

/// What there is to see.
#[derive(Clone, Default)]
pub struct Sight {
    pub picture: Option<Picture>,
    /// Why nothing new comes.
    pub problem: Option<Arc<Error>>,
    /// The camera sends video that cannot be shown.
    pub is_video: bool,
}

#[derive(Clone)]
pub struct Picture {
    pub image: Arc<ColorImage>,
    pub taken: Instant,
    /// Tells pictures apart.
    pub number: u64,
}

#[derive(Default)]
pub(super) struct Camera(Option<Watch>);

struct Watch {
    printer: String,
    sight: Arc<Mutex<Sight>>,
    looked: Instant,
    task: AbortHandle,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Camera {
    pub fn look(
        &mut self,
        id: &str,
        runtime: &Handle,
        printer: Arc<dyn Printer>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Sight {
        if self.0.as_ref().is_none_or(|watch| watch.printer != id) {
            let sight = Arc::new(Mutex::default());
            let task = runtime.spawn(run(printer, sight.clone(), wake)).abort_handle();
            self.0 = Some(Watch { printer: id.into(), sight, looked: Instant::now(), task });
        }
        let Some(watch) = &mut self.0 else { return Sight::default() };
        watch.looked = Instant::now();
        lock(&watch.sight).clone()
    }

    pub fn is_open(&self) -> bool {
        self.0.is_some()
    }

    /// Closes the connection once nobody looks any more.
    pub fn rest(&mut self) {
        self.0.take_if(|watch| watch.looked.elapsed() > PATIENCE);
    }
}

fn lock(sight: &Mutex<Sight>) -> std::sync::MutexGuard<'_, Sight> {
    sight.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn run(printer: Arc<dyn Printer>, sight: Arc<Mutex<Sight>>, wake: Arc<dyn Fn() + Send + Sync>) {
    let mut number = 0;
    loop {
        let error = match printer.camera().await {
            Err(error) => error,
            Ok(mut stream) => loop {
                match stream.next().await {
                    Err(error) => break error,
                    Ok(CameraFrame::H264 { .. }) => {
                        lock(&sight).is_video = true;
                        wake();
                        return;
                    }
                    Ok(CameraFrame::Jpeg(data)) => {
                        let image = tokio::task::spawn_blocking(move || decode(&data)).await;
                        let Some(image) = image.ok().flatten() else { continue };
                        number += 1;
                        let picture = Picture { image: image.into(), taken: Instant::now(), number };
                        *lock(&sight) = Sight { picture: Some(picture), ..Sight::default() };
                        wake();
                    }
                }
            },
        };
        let is_final = !error.is_transient();
        lock(&sight).problem = Some(error.into());
        wake();
        if is_final {
            return;
        }
        tokio::time::sleep(RETRY).await;
    }
}

fn decode(data: &[u8]) -> Option<ColorImage> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Jpeg);
    // The size comes from a device and must not decide how much memory is used.
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(4096), Some(4096));
    limits.max_alloc = Some(128 << 20);
    reader.limits(limits);
    let image = reader.decode().inspect_err(|error| tracing::debug!(%error, "a damaged picture")).ok()?;
    let image = if image.width() > WIDTH { image.thumbnail(WIDTH, WIDTH) } else { image };
    let image = image.into_rgb8();
    Some(ColorImage::from_rgb([image.width() as usize, image.height() as usize], &image))
}
