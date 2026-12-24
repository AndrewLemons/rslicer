//! Live camera pictures, handed over in a way that a slow or hidden window cannot make memory grow.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::error::{Error, Result};

/// Largest picture accepted from a printer.
pub(crate) const MAX_FRAME: usize = 4 << 20;
/// Video pictures waiting for the reader: about a second, and bounded in bytes as well.
const MAX_QUEUED: usize = 30;
const MAX_QUEUED_BYTES: usize = 8 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraFrame {
    /// A complete JPEG file.
    Jpeg(Bytes),
    /// One picture of an H.264 stream in Annex B format. Key frames come with their parameter sets, so decoding can
    /// begin at any of them.
    H264 {
        data: Bytes,
        keyframe: bool,
        /// 90 kHz clock that wraps around.
        timestamp: u32,
    },
}

impl CameraFrame {
    fn is_complete(&self) -> bool {
        matches!(self, Self::Jpeg(_) | Self::H264 { keyframe: true, .. })
    }

    fn len(&self) -> usize {
        match self {
            Self::Jpeg(data) | Self::H264 { data, .. } => data.len(),
        }
    }
}

#[derive(Default)]
struct Queue {
    frames: VecDeque<CameraFrame>,
    bytes: usize,
    /// Pictures were dropped, so the following ones cannot be decoded until the next complete one.
    broken: bool,
    ended: Option<Error>,
}

#[derive(Clone, Default)]
pub(crate) struct FrameSink(Arc<(Mutex<Queue>, Notify)>);

impl FrameSink {
    pub fn push(&self, frame: CameraFrame) {
        let mut queue = crate::lock(&self.0.0);
        if frame.is_complete() {
            // Whatever the reader has not fetched yet is older and no longer needed.
            queue.frames.clear();
            (queue.bytes, queue.broken) = (0, false);
        } else if queue.broken
            || queue.frames.len() >= MAX_QUEUED
            || queue.bytes + frame.len() > MAX_QUEUED_BYTES
        {
            queue.broken = true;
            return;
        }
        queue.bytes += frame.len();
        queue.frames.push_back(frame);
        drop(queue);
        self.0.1.notify_one();
    }

    fn end(&self, error: Error) {
        crate::lock(&self.0.0).ended = Some(error);
        self.0.1.notify_one();
    }
}

/// Pictures of one camera. A reader that falls behind skips to the latest ones. Dropping it closes the connection.
pub struct CameraStream {
    sink: FrameSink,
    task: JoinHandle<()>,
}

impl CameraStream {
    pub(crate) fn spawn<F>(run: impl FnOnce(FrameSink) -> F) -> Self
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        let sink = FrameSink::default();
        let (work, end) = (run(sink.clone()), sink.clone());
        let task = tokio::spawn(async move {
            let outcome = work.await;
            end.end(outcome.err().unwrap_or_else(|| Error::Disconnected("the camera stream ended".into())));
        });
        Self { sink, task }
    }

    /// Waits for the next picture. After an error the stream is over; ask the printer for a new one.
    pub async fn next(&mut self) -> Result<CameraFrame> {
        loop {
            {
                let mut queue = crate::lock(&self.sink.0.0);
                if let Some(frame) = queue.frames.pop_front() {
                    queue.bytes -= frame.len();
                    return Ok(frame);
                }
                if let Some(error) = queue.ended.take() {
                    queue.ended = Some(Error::Disconnected("the camera stream ended".into()));
                    return Err(error);
                }
            }
            self.sink.0.1.notified().await;
        }
    }
}

impl Drop for CameraStream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(keyframe: bool, timestamp: u32) -> CameraFrame {
        CameraFrame::H264 { data: Bytes::from(vec![0; 100]), keyframe, timestamp }
    }

    #[tokio::test]
    async fn slow_readers_get_the_latest_picture() {
        let mut stream = CameraStream::spawn(|sink| async move {
            for index in 0..100 {
                sink.push(CameraFrame::Jpeg(Bytes::from(vec![index])));
            }
            Err(Error::Cancelled)
        });
        tokio::task::yield_now().await;
        assert_eq!(stream.next().await.unwrap(), CameraFrame::Jpeg(Bytes::from(vec![99])));
        assert!(matches!(stream.next().await, Err(Error::Cancelled)));
        assert!(matches!(stream.next().await, Err(Error::Disconnected(_))));
    }

    #[test]
    fn video_is_dropped_up_to_the_next_key_frame() {
        let sink = FrameSink::default();
        sink.push(video(true, 0));
        (1..100).for_each(|index| sink.push(video(false, index)));
        assert_eq!(crate::lock(&sink.0.0).frames.len(), MAX_QUEUED);
        crate::lock(&sink.0.0).frames.clear();
        sink.push(video(false, 100));
        assert!(crate::lock(&sink.0.0).frames.is_empty(), "not decodable without the dropped pictures");
        sink.push(video(true, 101));
        sink.push(video(false, 102));
        assert_eq!(crate::lock(&sink.0.0).frames.len(), 2);
    }
}
