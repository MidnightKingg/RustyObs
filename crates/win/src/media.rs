//! Media Foundation, as far as the encoders and the webcams share it.

use std::sync::OnceLock;

use umbercast_core::project::Size;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::core::{GUID, PWSTR, Result};

use crate::com;

/// Starts Media Foundation, once.
pub fn start() -> Result<()> {
    static STARTED: OnceLock<Result<()>> = OnceLock::new();
    com();
    STARTED.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }).clone()
}

pub fn pair(high: u32, low: u32) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

pub fn unpair(both: u64) -> (u32, u32) {
    ((both >> 32) as u32, both as u32)
}

/// A list that Windows allocated: `fill` gets where to put it and its length.
pub fn listed(fill: impl FnOnce(*mut *mut Option<IMFActivate>, *mut u32) -> Result<()>) -> Result<Vec<IMFActivate>> {
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    fill(&mut list, &mut count)?;
    if list.is_null() {
        return Ok(Vec::new());
    }
    unsafe {
        let all = (0..count as usize).filter_map(|n| (*list.add(n)).take()).collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(all)
    }
}

/// A text among the attributes.
pub fn text(of: &IMFActivate, what: &GUID) -> Option<String> {
    let (mut text, mut long) = (PWSTR::null(), 0);
    unsafe {
        of.GetAllocatedString(what, &mut text, &mut long).ok()?;
        let out = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        out
    }
}

/// The bytes of a buffer.
pub fn with_bytes<T>(buffer: &IMFMediaBuffer, with: impl FnOnce(&mut [u8]) -> T) -> Result<T> {
    let (mut data, mut most, mut long) = (std::ptr::null_mut(), 0, 0);
    unsafe {
        buffer.Lock(&mut data, Some(&mut most), Some(&mut long))?;
        // A buffer to be filled has no length yet, and says so.
        let long = if long == 0 { most } else { long };
        let out = with(if data.is_null() { &mut [] } else { std::slice::from_raw_parts_mut(data, long as usize) });
        buffer.Unlock()?;
        Ok(out)
    }
}

/// How large a picture is with all that a decoder adds to it, and how much of that is picture.
pub fn sizes(kind: &IMFMediaType) -> Result<(Size, Size)> {
    unsafe {
        let whole = unpair(kind.GetUINT64(&MF_MT_FRAME_SIZE)?);
        // Decoders work in blocks of 16 pixels, and say how much of the last ones is picture: two offsets,
        // which are zero here, and the size.
        let mut part = [0; 16];
        let part = match kind.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut part, None) {
            Ok(()) => (u32::from_le_bytes([part[8], part[9], part[10], part[11]]).clamp(1, whole.0), u32::from_le_bytes([part[12], part[13], part[14], part[15]]).clamp(1, whole.1)),
            Err(_) => whole,
        };
        Ok((whole, part))
    }
}

/// The pixels of a picture of the kind `MFVideoFormat_RGB32`, blue first and the upper row first, and its size.
/// None if there are fewer than it says.
pub fn pixels(kind: &IMFMediaType, sample: &IMFSample) -> Result<Option<(Size, Vec<u8>)>> {
    let (whole, size) = sizes(kind)?;
    let row = size.0 as usize * 4;
    // Rows from the bottom up have a pitch below zero.
    let pitch = unsafe { kind.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.map_or(whole.0 as i32 * 4, |p| p as i32);
    let long = pitch.unsigned_abs() as usize;
    let pixels = with_bytes(&unsafe { sample.ConvertToContiguousBuffer()? }, |bytes| {
        if long < row || bytes.len() < long * whole.1 as usize {
            return None;
        }
        let rows = bytes.chunks_exact(long).take(whole.1 as usize).map(|r| &r[..row]);
        let high = size.1 as usize;
        Some(if pitch < 0 { rows.rev().take(high).flatten().copied().collect() } else { rows.take(high).flatten().copied().collect() })
    })?;
    Ok(pixels.map(|pixels| (size, pixels)))
}

/// One sample with `bytes` in it.
pub fn sample(bytes: &[u8], time: i64, long: i64) -> Result<IMFSample> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(bytes.len() as u32)?;
        with_bytes(&buffer, |to| to[..bytes.len()].copy_from_slice(bytes))?;
        buffer.SetCurrentLength(bytes.len() as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(time)?;
        sample.SetSampleDuration(long)?;
        Ok(sample)
    }
}

/// What the next output of a transform is; nothing if it needs more input first.
pub fn output(from: &IMFTransform) -> Result<Option<IMFSample>> {
    output_as(from, || unsafe { from.SetOutputType(0, &from.GetOutputAvailableType(0, 0)?, 0) })
}

/// The same. `choose` says what the output is to be, when the transform asks for it anew.
pub fn output_as(from: &IMFTransform, mut choose: impl FnMut() -> Result<()>) -> Result<Option<IMFSample>> {
    unsafe {
        loop {
            let info = from.GetOutputStreamInfo(0)?;
            let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;
            let mut out = MFT_OUTPUT_DATA_BUFFER::default();
            if !provides {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1))?)?;
                out.pSample = std::mem::ManuallyDrop::new(Some(sample));
            }
            let mut buffers = [out];
            let done = from.ProcessOutput(0, &mut buffers, &mut 0);
            let [out] = buffers;
            // Both are ours to let go of, whatever came of it.
            let sample = std::mem::ManuallyDrop::into_inner(out.pSample);
            drop(std::mem::ManuallyDrop::into_inner(out.pEvents));
            match done {
                Ok(()) => return Ok(sample),
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => choose()?,
                Err(e) => return Err(e),
            }
        }
    }
}
