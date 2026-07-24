//! Codec framing and PCM timeline primitives for the browser audio engine.
//!
//! The browser still owns `AudioDecoder` and `AudioWorklet`; this module owns
//! the format-specific byte handling and the logical sample timeline. Keeping
//! this code independent of the DOM makes the framing rules testable on the
//! native host as well as in wasm.

use std::collections::VecDeque;

use js_sys::{Array, Float32Array, Object, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Codec {
    Flac,
    Mp3,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameInfo {
    pub offset: usize,
    pub len: usize,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
}

#[derive(Clone, Debug, Default)]
struct FramedOutput {
    frames: Vec<Vec<u8>>,
    description: Option<Vec<u8>>,
    sample_rate: Option<u32>,
    channels: Option<u8>,
    eof: bool,
}

/// Incrementally identifies complete FLAC frames or MP3 MPEG frames.
#[wasm_bindgen]
pub struct AudioFramer {
    codec: Codec,
    bytes: Vec<u8>,
    description: Option<Vec<u8>>,
    metadata_done: bool,
    eof: bool,
    sample_rate: Option<u32>,
    channels: Option<u8>,
}

#[wasm_bindgen]
impl AudioFramer {
    #[wasm_bindgen(constructor)]
    pub fn new(codec: &str) -> Result<AudioFramer, JsValue> {
        let codec = match codec.to_ascii_lowercase().as_str() {
            "flac" => Codec::Flac,
            "mp3" => Codec::Mp3,
            other => return Err(JsValue::from_str(&format!("unsupported codec: {other}"))),
        };
        Ok(Self {
            codec,
            bytes: Vec::new(),
            description: None,
            metadata_done: codec == Codec::Mp3,
            eof: false,
            sample_rate: None,
            channels: None,
        })
    }

    /// Feed bytes and return an object containing any complete frames.
    ///
    /// The returned object has `frames`, `description`, `sampleRate`, and
    /// `channels` fields. `description` is emitted once for FLAC after all
    /// metadata blocks have arrived.
    pub fn push(&mut self, bytes: &[u8]) -> Result<JsValue, JsValue> {
        if self.eof {
            return Err(JsValue::from_str("audio framer already ended"));
        }
        self.bytes.extend_from_slice(bytes);
        let output = self.drain(false);
        self.to_js(output)
    }

    /// Mark the input complete and return the final frame, if one is buffered.
    pub fn finish(&mut self) -> Result<JsValue, JsValue> {
        if self.eof {
            return self.to_js(FramedOutput {
                eof: true,
                ..Default::default()
            });
        }
        self.eof = true;
        let output = self.drain(true);
        self.to_js(output)
    }

    pub fn description(&self) -> Option<Uint8Array> {
        self.description
            .as_ref()
            .map(|value| Uint8Array::from(value.as_slice()))
    }

    pub fn sample_rate(&self) -> Option<u32> {
        self.sample_rate
    }

    pub fn channels(&self) -> Option<u8> {
        self.channels
    }
}

/// Resample one planar channel with linear interpolation. The browser adapter
/// calls this before transferring PCM to the worklet so every track shares the
/// AudioContext clock.
#[wasm_bindgen(js_name = resampleChannel)]
pub fn resample_channel(samples: &[f32], input_rate: u32, output_rate: u32) -> Float32Array {
    if input_rate == 0 || output_rate == 0 || input_rate == output_rate || samples.len() < 2 {
        return Float32Array::from(samples);
    }
    let output_len =
        ((samples.len() as u64 * output_rate as u64) / input_rate as u64).max(1) as usize;
    let ratio = input_rate as f64 / output_rate as f64;
    let mut output = vec![0.0f32; output_len];
    for (index, sample) in output.iter_mut().enumerate() {
        let position = index as f64 * ratio;
        let left = (position.floor() as usize).min(samples.len() - 1);
        let right = (left + 1).min(samples.len() - 1);
        let fraction = (position - left as f64) as f32;
        *sample = samples[left] * (1.0 - fraction) + samples[right] * fraction;
    }
    Float32Array::from(output.as_slice())
}

impl AudioFramer {
    fn drain(&mut self, eof: bool) -> FramedOutput {
        match self.codec {
            Codec::Flac => self.drain_flac(eof),
            Codec::Mp3 => self.drain_mp3(eof),
        }
    }

    fn drain_flac(&mut self, eof: bool) -> FramedOutput {
        let mut output = FramedOutput::default();

        if !self.metadata_done {
            if self.bytes.len() < 4 || &self.bytes[..4] != b"fLaC" {
                if self.bytes.len() >= 4 {
                    self.eof = true;
                }
                return output;
            }

            let mut cursor = 4usize;
            let mut complete = false;
            while cursor + 4 <= self.bytes.len() {
                let header = self.bytes[cursor];
                let last = header & 0x80 != 0;
                let block_type = header & 0x7f;
                let len = ((self.bytes[cursor + 1] as usize) << 16)
                    | ((self.bytes[cursor + 2] as usize) << 8)
                    | self.bytes[cursor + 3] as usize;
                let end = cursor.saturating_add(4).saturating_add(len);
                if end > self.bytes.len() {
                    return output;
                }
                if block_type == 0 && len >= 34 {
                    let data = &self.bytes[cursor + 4..end];
                    let rate = ((data[10] as u32) << 12)
                        | ((data[11] as u32) << 4)
                        | ((data[12] as u32) >> 4);
                    let channels = (((data[12] & 0x0e) >> 1) + 1) as u8;
                    self.sample_rate = Some(rate);
                    self.channels = Some(channels);
                }
                cursor = end;
                if last {
                    complete = true;
                    break;
                }
            }

            if !complete {
                return output;
            }
            self.description = Some(self.bytes[..cursor].to_vec());
            output.description = self.description.clone();
            self.bytes.drain(..cursor);
            self.metadata_done = true;
        }

        // FLAC does not carry a frame length. A valid sync code is the safe
        // incremental boundary available without decoding the frame. Keep a
        // small tail so a split sync marker is never lost, and emit the final
        // buffered frame at EOF.
        loop {
            let Some(start) = find_flac_sync(&self.bytes, 0) else {
                if self.bytes.len() > 2 {
                    let keep = self.bytes.split_off(self.bytes.len() - 2);
                    self.bytes = keep;
                }
                break;
            };
            if start > 0 {
                self.bytes.drain(..start);
            }
            let Some(next) = find_flac_sync(&self.bytes, 2) else {
                break;
            };
            output.frames.push(self.bytes.drain(..next).collect());
        }
        if eof && !self.bytes.is_empty() {
            output.frames.push(std::mem::take(&mut self.bytes));
        }
        output.sample_rate = self.sample_rate;
        output.channels = self.channels;
        output.eof = eof;
        output
    }

    fn drain_mp3(&mut self, eof: bool) -> FramedOutput {
        let mut output = FramedOutput::default();
        loop {
            let Some(start) = find_mp3_sync(&self.bytes, 0) else {
                if self.bytes.len() > 3 {
                    let keep = self.bytes.split_off(self.bytes.len() - 3);
                    self.bytes = keep;
                }
                break;
            };
            if start > 0 {
                self.bytes.drain(..start);
            }
            let Some(header) = parse_mp3_header(&self.bytes[..]) else {
                self.bytes.drain(..1);
                continue;
            };
            if self.bytes.len() < header.frame_len {
                break;
            }
            self.sample_rate.get_or_insert(header.sample_rate);
            self.channels.get_or_insert(header.channels);
            output
                .frames
                .push(self.bytes.drain(..header.frame_len).collect());
        }
        if eof && !self.bytes.is_empty() {
            // Do not manufacture a partial frame. A trailing ID3 tag or
            // corrupt bytes are discarded rather than passed to WebCodecs.
            self.bytes.clear();
        }
        output.sample_rate = self.sample_rate;
        output.channels = self.channels;
        output.eof = eof;
        output
    }

    fn to_js(&self, output: FramedOutput) -> Result<JsValue, JsValue> {
        let object = Object::new();
        let frames = Array::new();
        for frame in output.frames {
            frames.push(&Uint8Array::from(frame.as_slice()));
        }
        Reflect::set(&object, &JsValue::from_str("frames"), &frames)?;
        if let Some(description) = output.description {
            Reflect::set(
                &object,
                &JsValue::from_str("description"),
                &Uint8Array::from(description.as_slice()),
            )?;
        }
        if let Some(rate) = output.sample_rate {
            Reflect::set(
                &object,
                &JsValue::from_str("sampleRate"),
                &JsValue::from_f64(rate as f64),
            )?;
        }
        if let Some(channels) = output.channels {
            Reflect::set(
                &object,
                &JsValue::from_str("channels"),
                &JsValue::from_f64(channels as f64),
            )?;
        }
        Reflect::set(
            &object,
            &JsValue::from_str("eof"),
            &JsValue::from_bool(output.eof),
        )?;
        Ok(object.into())
    }
}

#[derive(Clone, Copy, Debug)]
struct Mp3Header {
    frame_len: usize,
    sample_rate: u32,
    channels: u8,
}

fn find_flac_sync(bytes: &[u8], from: usize) -> Option<usize> {
    (from..bytes.len().saturating_sub(1)).find(|&i| bytes[i] == 0xff && bytes[i + 1] & 0xfc == 0xf8)
}

fn find_mp3_sync(bytes: &[u8], from: usize) -> Option<usize> {
    (from..bytes.len().saturating_sub(1)).find(|&i| bytes[i] == 0xff && bytes[i + 1] & 0xe0 == 0xe0)
}

fn parse_mp3_header(bytes: &[u8]) -> Option<Mp3Header> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] & 0xe0 != 0xe0 {
        return None;
    }
    let version = (bytes[1] >> 3) & 0x03;
    let layer = (bytes[1] >> 1) & 0x03;
    if version == 1 || layer != 1 {
        return None;
    }
    let bitrate_index = (bytes[2] >> 4) & 0x0f;
    let rate_index = (bytes[2] >> 2) & 0x03;
    if bitrate_index == 0 || bitrate_index == 15 || rate_index == 3 {
        return None;
    }
    let version_rates = match version {
        3 => [44_100, 48_000, 32_000],
        2 => [22_050, 24_000, 16_000],
        0 => [11_025, 12_000, 8_000],
        _ => return None,
    };
    let sample_rate = version_rates[rate_index as usize];
    let bitrate = match version {
        3 => {
            [
                0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ][bitrate_index as usize]
                * 1000
        }
        _ => {
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160][bitrate_index as usize]
                * 1000
        }
    };
    let padding = ((bytes[2] >> 1) & 1) as usize;
    let frame_len = if version == 3 {
        (144 * bitrate / sample_rate as usize) + padding
    } else {
        (72 * bitrate / sample_rate as usize) + padding
    };
    if frame_len < 4 {
        return None;
    }
    let channels = if bytes[3] >> 6 == 3 { 1 } else { 2 };
    Some(Mp3Header {
        frame_len,
        sample_rate,
        channels,
    })
}

/// A small bounded logical PCM queue used by the adapter contract and tests.
#[derive(Clone, Debug, Default)]
pub struct PcmQueue {
    chunks: VecDeque<Vec<f32>>,
    frames: usize,
}

impl PcmQueue {
    pub fn push(&mut self, samples: Vec<f32>) {
        self.frames += samples.len();
        self.chunks.push_back(samples);
    }

    pub fn pop_into(&mut self, output: &mut [f32]) -> usize {
        let mut written = 0;
        while written < output.len() {
            let Some(chunk) = self.chunks.front_mut() else {
                break;
            };
            let amount = (output.len() - written).min(chunk.len());
            output[written..written + amount].copy_from_slice(&chunk[..amount]);
            chunk.drain(..amount);
            written += amount;
            self.frames -= amount;
            if chunk.is_empty() {
                self.chunks.pop_front();
            }
        }
        written
    }

    pub fn buffered_frames(&self) -> usize {
        self.frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flac_streaminfo(rate: u32, channels: u8) -> Vec<u8> {
        let mut data = vec![0u8; 34];
        data[10] = (rate >> 12) as u8;
        data[11] = (rate >> 4) as u8;
        data[12] = ((rate & 0xf) << 4) as u8 | ((channels - 1) << 1);
        let mut result = b"fLaC".to_vec();
        result.extend([0x80, 0, 0, 34]);
        result.extend(data);
        result
    }

    #[test]
    fn flac_metadata_and_frames_are_incremental() {
        let mut framer = AudioFramer::new("flac").unwrap();
        let mut stream = flac_streaminfo(44_100, 2);
        stream.extend([0xff, 0xf8, 1, 2, 3]);
        stream.extend([0xff, 0xf8, 4, 5]);
        let split = stream.len() - 4;
        let first = framer.drain_after_bytes(&stream[..split], false);
        assert!(first.frames.is_empty());
        let second = framer.drain_after_bytes(&stream[split..], true);
        assert_eq!(second.frames.len(), 2);
        assert_eq!(framer.sample_rate, Some(44_100));
        assert_eq!(framer.channels, Some(2));
    }

    #[test]
    fn mp3_frames_wait_for_complete_frame() {
        let mut framer = AudioFramer::new("mp3").unwrap();
        let header = [0xff, 0xfb, 0x90, 0x64]; // MPEG1 Layer III, 128 kbps, 44.1kHz
        let frame_len = parse_mp3_header(&header).unwrap().frame_len;
        let mut frame = header.to_vec();
        frame.resize(frame_len, 0);
        let first = framer.drain_after_bytes(&frame[..100], false);
        assert!(first.frames.is_empty());
        let second = framer.drain_after_bytes(&frame[100..], false);
        assert_eq!(second.frames.len(), 1);
    }

    #[test]
    fn pcm_queue_preserves_order() {
        let mut queue = PcmQueue::default();
        queue.push(vec![1.0, 2.0]);
        queue.push(vec![3.0, 4.0]);
        let mut output = [0.0; 3];
        assert_eq!(queue.pop_into(&mut output), 3);
        assert_eq!(output, [1.0, 2.0, 3.0]);
        assert_eq!(queue.buffered_frames(), 1);
    }

    impl AudioFramer {
        fn drain_after_bytes(&mut self, bytes: &[u8], eof: bool) -> FramedOutput {
            self.bytes.extend_from_slice(bytes);
            self.drain(eof)
        }
    }
}
