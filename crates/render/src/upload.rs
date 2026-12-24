//! Buffers that may fail: a model that the graphics memory has no room for must not take the program down.

use std::pin::pin;
use std::task::{Context, Poll, Waker};

/// Why something is not on the GPU.
#[derive(Clone, PartialEq, Eq, Debug, thiserror::Error)]
#[error("the graphics card did not take {bytes} bytes: {reason}")]
pub struct UploadError {
    pub bytes: u64,
    pub reason: String,
}

/// A buffer with `data` in it. wgpu panics when a buffer cannot be had, and so does its own `create_buffer_init`.
pub(crate) fn filled(device: &wgpu::Device, label: &str, data: &[u8]) -> Result<wgpu::Buffer, UploadError> {
    let bytes = (data.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
    let scopes = [wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::OutOfMemory, wgpu::ErrorFilter::Internal]
        .map(|filter| device.push_error_scope(filter));
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::INDEX,
        mapped_at_creation: bytes > 0,
    });
    let mut problem = None;
    if bytes > 0 {
        // Fails if the buffer could not be made, for which the scopes know the reason.
        match buffer.get_mapped_range_mut(..) {
            Ok(mut mapped) => mapped.slice(..data.len()).copy_from_slice(data),
            Err(error) => problem = Some(error.to_string()),
        }
        if problem.is_none() {
            buffer.unmap();
        }
    }
    for scope in scopes.into_iter().rev() {
        // Outside of browsers the answer is there at once.
        if let Poll::Ready(Some(error)) = pin!(scope.pop()).poll(&mut Context::from_waker(Waker::noop())) {
            problem = Some(error.to_string());
        }
    }
    problem.map_or(Ok(buffer), |reason| Err(UploadError { bytes, reason }))
}
