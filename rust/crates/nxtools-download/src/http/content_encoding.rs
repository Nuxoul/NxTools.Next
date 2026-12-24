use std::io;

use brotli::{BrotliDecompressStream, BrotliResult, BrotliState};
use flate2::{Decompress, FlushDecompress, Status};
use reqwest::header::{CONTENT_ENCODING, HeaderMap};

use super::HttpDownloadError;

pub(super) const DECODE_SCRATCH_BYTES: usize = 64 * 1024;
const MAX_ENCODING_LAYERS: usize = 4;
const DEFLATE_PROBE_LIMIT: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResponseContentEncoding {
    Gzip,
    Deflate,
    Brotli,
    Zstd,
}

impl ResponseContentEncoding {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Gzip => "gzip",
            Self::Deflate => "deflate",
            Self::Brotli => "br",
            Self::Zstd => "zstd",
        }
    }
}

pub(super) fn parse_encoding_chain(
    headers: &HeaderMap,
) -> Result<Vec<ResponseContentEncoding>, HttpDownloadError> {
    let mut chain = Vec::new();
    for value in headers.get_all(CONTENT_ENCODING) {
        let raw = value
            .to_str()
            .map(str::to_owned)
            .or_else(|_| std::str::from_utf8(value.as_bytes()).map(str::to_owned))
            .map_err(|_| HttpDownloadError::UnsupportedContentEncoding("non-utf8".to_owned()))?;
        for token in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let lower = token.to_ascii_lowercase();
            let parsed = match lower.as_str() {
                "identity" => continue,
                "gzip" | "x-gzip" => ResponseContentEncoding::Gzip,
                "deflate" => ResponseContentEncoding::Deflate,
                "br" => ResponseContentEncoding::Brotli,
                "zstd" => ResponseContentEncoding::Zstd,
                _ => {
                    return Err(HttpDownloadError::UnsupportedContentEncoding(
                        token.to_owned(),
                    ));
                }
            };
            chain.push(parsed);
            if chain.len() > MAX_ENCODING_LAYERS {
                return Err(HttpDownloadError::UnsupportedContentEncoding(raw));
            }
        }
    }
    Ok(chain)
}

pub(super) fn format_encoding_chain(chain: &[ResponseContentEncoding]) -> String {
    if chain.is_empty() {
        "identity".to_owned()
    } else {
        chain
            .iter()
            .map(|enc| enc.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }
}

enum CodecDecoder {
    Gzip {
        decomp: Decompress,
        any_input: bool,
        stream_ended: bool,
    },
    Deflate {
        decomp: Decompress,
        tried_raw_fallback: bool,
        init_buf: Vec<u8>,
        replay_buf: Vec<u8>,
        replay_offset: usize,
        any_input: bool,
        stream_ended: bool,
    },
    Brotli {
        state: Box<
            BrotliState<
                brotli::reader::StandardAlloc,
                brotli::reader::StandardAlloc,
                brotli::reader::StandardAlloc,
            >,
        >,
        any_input: bool,
        stream_ended: bool,
    },
    Zstd {
        dctx: zstd_safe::DCtx<'static>,
        any_input: bool,
        frame_ended: bool,
    },
}

impl CodecDecoder {
    fn new(encoding: ResponseContentEncoding) -> Result<Self, HttpDownloadError> {
        Ok(match encoding {
            ResponseContentEncoding::Gzip => Self::Gzip {
                decomp: Decompress::new_gzip(15),
                any_input: false,
                stream_ended: false,
            },
            ResponseContentEncoding::Deflate => Self::Deflate {
                decomp: Decompress::new(true),
                tried_raw_fallback: false,
                init_buf: Vec::new(),
                replay_buf: Vec::new(),
                replay_offset: 0,
                any_input: false,
                stream_ended: false,
            },
            ResponseContentEncoding::Brotli => Self::Brotli {
                state: Box::new(BrotliState::new(
                    brotli::reader::StandardAlloc::default(),
                    brotli::reader::StandardAlloc::default(),
                    brotli::reader::StandardAlloc::default(),
                )),
                any_input: false,
                stream_ended: false,
            },
            ResponseContentEncoding::Zstd => Self::Zstd {
                dctx: zstd_safe::DCtx::try_create().ok_or_else(|| {
                    HttpDownloadError::Io(io::Error::new(
                        io::ErrorKind::OutOfMemory,
                        "failed to allocate zstd decompression context",
                    ))
                })?,
                any_input: false,
                frame_ended: false,
            },
        })
    }

    fn decode_step(
        &mut self,
        input: &[u8],
        input_offset: &mut usize,
        scratch: &mut [u8],
    ) -> Result<(usize, bool), HttpDownloadError> {
        match self {
            Self::Gzip {
                decomp,
                any_input,
                stream_ended,
            } => {
                let rem = &input[*input_offset..];
                if rem.is_empty() {
                    return Ok((0, false));
                }
                *any_input = true;
                if *stream_ended {
                    // Support concatenated gzip members cleanly.
                    *decomp = Decompress::new_gzip(15);
                    *stream_ended = false;
                }
                let in_before = decomp.total_in();
                let out_before = decomp.total_out();
                let status = decomp
                    .decompress(rem, scratch, FlushDecompress::None)
                    .map_err(|_| HttpDownloadError::ContentDecodingFailed("gzip".to_owned()))?;
                let consumed = (decomp.total_in() - in_before) as usize;
                let produced = (decomp.total_out() - out_before) as usize;
                *input_offset += consumed;
                match status {
                    Status::StreamEnd => {
                        *stream_ended = true;
                        let has_more = *input_offset < input.len() || produced == scratch.len();
                        Ok((produced, has_more))
                    }
                    Status::Ok | Status::BufError => {
                        if consumed == 0 && produced == 0 {
                            return Err(HttpDownloadError::ContentDecodingFailed(
                                "gzip".to_owned(),
                            ));
                        }
                        let has_more = *input_offset < input.len() || produced == scratch.len();
                        Ok((produced, has_more))
                    }
                }
            }
            Self::Deflate {
                decomp,
                tried_raw_fallback,
                init_buf,
                replay_buf,
                replay_offset,
                any_input,
                stream_ended,
            } => {
                if *replay_offset < replay_buf.len() {
                    let rem = &replay_buf[*replay_offset..];
                    let in_before = decomp.total_in();
                    let out_before = decomp.total_out();
                    let status = decomp
                        .decompress(rem, scratch, FlushDecompress::None)
                        .map_err(|_| {
                            HttpDownloadError::ContentDecodingFailed("deflate".to_owned())
                        })?;
                    let consumed = (decomp.total_in() - in_before) as usize;
                    let produced = (decomp.total_out() - out_before) as usize;
                    *replay_offset += consumed;
                    if *replay_offset >= replay_buf.len() {
                        replay_buf.clear();
                        *replay_offset = 0;
                    }
                    if matches!(status, Status::StreamEnd) {
                        *stream_ended = true;
                    } else if consumed == 0 && produced == 0 {
                        return Err(HttpDownloadError::ContentDecodingFailed(
                            "deflate".to_owned(),
                        ));
                    }
                    let has_more = *replay_offset < replay_buf.len()
                        || *input_offset < input.len()
                        || produced == scratch.len();
                    return Ok((produced, has_more));
                }

                let rem = &input[*input_offset..];
                if rem.is_empty() {
                    return Ok((0, false));
                }
                *any_input = true;

                let can_probe_raw = !*tried_raw_fallback && decomp.total_out() == 0;
                let probe_chunk = if can_probe_raw {
                    let room = DEFLATE_PROBE_LIMIT.saturating_sub(init_buf.len());
                    if room > 0 {
                        let take = rem.len().min(room);
                        &rem[..take]
                    } else {
                        rem
                    }
                } else {
                    rem
                };

                let in_before = decomp.total_in();
                let out_before = decomp.total_out();
                match decomp.decompress(probe_chunk, scratch, FlushDecompress::None) {
                    Ok(status) => {
                        let consumed = (decomp.total_in() - in_before) as usize;
                        let produced = (decomp.total_out() - out_before) as usize;
                        *input_offset += consumed;
                        if can_probe_raw && decomp.total_out() == 0 {
                            if init_buf.len() + consumed <= DEFLATE_PROBE_LIMIT {
                                init_buf.extend_from_slice(&probe_chunk[..consumed]);
                            } else {
                                init_buf.clear();
                            }
                        } else {
                            init_buf.clear();
                        }
                        match status {
                            Status::StreamEnd => *stream_ended = true,
                            Status::Ok | Status::BufError => {
                                if consumed == 0 && produced == 0 {
                                    return Err(HttpDownloadError::ContentDecodingFailed(
                                        "deflate".to_owned(),
                                    ));
                                }
                            }
                        }
                        let has_more = *input_offset < input.len() || produced == scratch.len();
                        Ok((produced, has_more))
                    }
                    Err(_) if can_probe_raw => {
                        *tried_raw_fallback = true;
                        *decomp = Decompress::new(false);
                        *stream_ended = false;
                        init_buf.extend_from_slice(probe_chunk);
                        *input_offset += probe_chunk.len();
                        *replay_buf = std::mem::take(init_buf);
                        *replay_offset = 0;
                        Ok((0, true))
                    }
                    Err(_) => Err(HttpDownloadError::ContentDecodingFailed(
                        "deflate".to_owned(),
                    )),
                }
            }
            Self::Brotli {
                state,
                any_input,
                stream_ended,
            } => {
                if *input_offset < input.len() {
                    *any_input = true;
                }
                let mut available_in = input.len() - *input_offset;
                let mut available_out = scratch.len();
                let mut output_offset = 0usize;
                let mut total_out = 0usize;
                let result = BrotliDecompressStream(
                    &mut available_in,
                    input_offset,
                    input,
                    &mut available_out,
                    &mut output_offset,
                    scratch,
                    &mut total_out,
                    state.as_mut(),
                );
                match result {
                    BrotliResult::ResultSuccess => {
                        *stream_ended = true;
                        Ok((output_offset, false))
                    }
                    BrotliResult::NeedsMoreOutput => Ok((output_offset, true)),
                    BrotliResult::NeedsMoreInput => {
                        Ok((output_offset, *input_offset < input.len()))
                    }
                    BrotliResult::ResultFailure => {
                        Err(HttpDownloadError::ContentDecodingFailed("br".to_owned()))
                    }
                }
            }
            Self::Zstd {
                dctx,
                any_input,
                frame_ended,
            } => {
                let rem = &input[*input_offset..];
                if rem.is_empty() {
                    return Ok((0, false));
                }
                *any_input = true;
                let mut in_buf = zstd_safe::InBuffer::around(rem);
                let mut out_buf = zstd_safe::OutBuffer::around(scratch);
                let hint = dctx
                    .decompress_stream(&mut out_buf, &mut in_buf)
                    .map_err(|_| HttpDownloadError::ContentDecodingFailed("zstd".to_owned()))?;
                let consumed = in_buf.pos();
                let produced = out_buf.pos();
                *input_offset += consumed;
                *frame_ended = hint == 0;
                if consumed == 0 && produced == 0 {
                    return Err(HttpDownloadError::ContentDecodingFailed("zstd".to_owned()));
                }
                let has_more = *input_offset < input.len() || produced == scratch.len();
                Ok((produced, has_more))
            }
        }
    }

    fn finish_step(&mut self, scratch: &mut [u8]) -> Result<(usize, bool), HttpDownloadError> {
        match self {
            Self::Gzip {
                decomp,
                any_input,
                stream_ended,
            } => {
                if !*any_input {
                    return Err(HttpDownloadError::ShortBody);
                }
                if *stream_ended {
                    return Ok((0, true));
                }
                let out_before = decomp.total_out();
                let status = decomp
                    .decompress(&[], scratch, FlushDecompress::Finish)
                    .map_err(|_| HttpDownloadError::ContentDecodingFailed("gzip".to_owned()))?;
                let produced = (decomp.total_out() - out_before) as usize;
                match status {
                    Status::StreamEnd => {
                        *stream_ended = true;
                        Ok((produced, produced == 0))
                    }
                    Status::Ok | Status::BufError => {
                        if produced > 0 {
                            Ok((produced, false))
                        } else {
                            Err(HttpDownloadError::ShortBody)
                        }
                    }
                }
            }
            Self::Deflate {
                decomp,
                tried_raw_fallback,
                init_buf,
                replay_buf,
                replay_offset,
                any_input,
                stream_ended,
            } => {
                if !*any_input {
                    return Err(HttpDownloadError::ShortBody);
                }
                if *replay_offset < replay_buf.len() {
                    let rem = &replay_buf[*replay_offset..];
                    let in_before = decomp.total_in();
                    let out_before = decomp.total_out();
                    let status = decomp
                        .decompress(rem, scratch, FlushDecompress::None)
                        .map_err(|_| {
                            HttpDownloadError::ContentDecodingFailed("deflate".to_owned())
                        })?;
                    let consumed = (decomp.total_in() - in_before) as usize;
                    let produced = (decomp.total_out() - out_before) as usize;
                    *replay_offset += consumed;
                    if *replay_offset >= replay_buf.len() {
                        replay_buf.clear();
                        *replay_offset = 0;
                    }
                    if matches!(status, Status::StreamEnd) {
                        *stream_ended = true;
                    } else if consumed == 0 && produced == 0 {
                        return Err(HttpDownloadError::ContentDecodingFailed(
                            "deflate".to_owned(),
                        ));
                    }
                    if produced > 0 {
                        return Ok((produced, false));
                    }
                    return self.finish_step(scratch);
                }
                if *stream_ended {
                    return Ok((0, true));
                }
                let out_before = decomp.total_out();
                match decomp.decompress(&[], scratch, FlushDecompress::Finish) {
                    Ok(Status::StreamEnd) => {
                        *stream_ended = true;
                        let produced = (decomp.total_out() - out_before) as usize;
                        Ok((produced, produced == 0))
                    }
                    Ok(Status::Ok) | Ok(Status::BufError) => {
                        let produced = (decomp.total_out() - out_before) as usize;
                        if produced > 0 {
                            Ok((produced, false))
                        } else if !*tried_raw_fallback
                            && decomp.total_out() == 0
                            && !init_buf.is_empty()
                        {
                            *tried_raw_fallback = true;
                            *decomp = Decompress::new(false);
                            *replay_buf = std::mem::take(init_buf);
                            *replay_offset = 0;
                            self.finish_step(scratch)
                        } else {
                            Err(HttpDownloadError::ShortBody)
                        }
                    }
                    Err(_)
                        if !*tried_raw_fallback
                            && decomp.total_out() == 0
                            && !init_buf.is_empty() =>
                    {
                        *tried_raw_fallback = true;
                        *decomp = Decompress::new(false);
                        *replay_buf = std::mem::take(init_buf);
                        *replay_offset = 0;
                        self.finish_step(scratch)
                    }
                    Err(_) => Err(HttpDownloadError::ShortBody),
                }
            }
            Self::Brotli {
                state,
                any_input,
                stream_ended,
            } => {
                if !*any_input {
                    return Err(HttpDownloadError::ShortBody);
                }
                if *stream_ended {
                    return Ok((0, true));
                }
                let mut available_in = 0usize;
                let mut input_offset = 0usize;
                let mut available_out = scratch.len();
                let mut output_offset = 0usize;
                let mut total_out = 0usize;
                let result = BrotliDecompressStream(
                    &mut available_in,
                    &mut input_offset,
                    &[],
                    &mut available_out,
                    &mut output_offset,
                    scratch,
                    &mut total_out,
                    state.as_mut(),
                );
                match result {
                    BrotliResult::ResultSuccess => {
                        *stream_ended = true;
                        Ok((output_offset, output_offset == 0))
                    }
                    BrotliResult::NeedsMoreOutput => Ok((output_offset, false)),
                    BrotliResult::NeedsMoreInput => Err(HttpDownloadError::ShortBody),
                    BrotliResult::ResultFailure => {
                        Err(HttpDownloadError::ContentDecodingFailed("br".to_owned()))
                    }
                }
            }
            Self::Zstd {
                dctx,
                any_input,
                frame_ended,
            } => {
                if !*any_input {
                    return Err(HttpDownloadError::ShortBody);
                }
                if *frame_ended {
                    return Ok((0, true));
                }
                let mut in_buf = zstd_safe::InBuffer::around(&[]);
                let mut out_buf = zstd_safe::OutBuffer::around(scratch);
                let hint = dctx
                    .decompress_stream(&mut out_buf, &mut in_buf)
                    .map_err(|_| HttpDownloadError::ContentDecodingFailed("zstd".to_owned()))?;
                let produced = out_buf.pos();
                *frame_ended = hint == 0;
                if produced > 0 {
                    Ok((produced, false))
                } else if *frame_ended {
                    Ok((0, true))
                } else {
                    Err(HttpDownloadError::ShortBody)
                }
            }
        }
    }
}

struct LayerState {
    decoder: CodecDecoder,
    /// Non-empty only for intermediate layers when multiple Content-Encodings are stacked.
    out_buf: Vec<u8>,
    out_offset: usize,
    out_len: usize,
    needs_drain: bool,
    finished: bool,
}

impl LayerState {
    fn new(encoding: ResponseContentEncoding, is_last: bool) -> Result<Self, HttpDownloadError> {
        Ok(Self {
            decoder: CodecDecoder::new(encoding)?,
            out_buf: if is_last {
                Vec::new()
            } else {
                vec![0_u8; DECODE_SCRATCH_BYTES]
            },
            out_offset: 0,
            out_len: 0,
            needs_drain: false,
            finished: false,
        })
    }
}

/// Bounded-output incremental streaming decoder for HTTP `Content-Encoding`.
pub(super) struct BodyDecoder {
    layers: Vec<LayerState>,
    input_offset: usize,
}

impl BodyDecoder {
    pub(super) fn new(chain: &[ResponseContentEncoding]) -> Result<Self, HttpDownloadError> {
        let mut layers = Vec::with_capacity(chain.len());
        // Decode in reverse order of application (RFC 9110 §8.4).
        for (idx, encoding) in chain.iter().rev().enumerate() {
            let is_last = idx + 1 == chain.len();
            layers.push(LayerState::new(*encoding, is_last)?);
        }
        Ok(Self {
            layers,
            input_offset: 0,
        })
    }

    pub(super) fn reset_chunk(&mut self) {
        self.input_offset = 0;
    }

    /// Produces up to `scratch.len()` (`64 KiB`) decoded bytes per call.
    /// Returns `(produced_bytes, has_more_work_for_this_chunk)`.
    pub(super) fn decode_step(
        &mut self,
        input: &[u8],
        scratch: &mut [u8],
    ) -> Result<(usize, bool), HttpDownloadError> {
        if self.layers.is_empty() {
            let rem = &input[self.input_offset..];
            let count = rem.len().min(scratch.len());
            scratch[..count].copy_from_slice(&rem[..count]);
            self.input_offset += count;
            return Ok((count, self.input_offset < input.len()));
        }
        if self.layers.len() == 1 {
            return self.layers[0]
                .decoder
                .decode_step(input, &mut self.input_offset, scratch);
        }
        self.step_pipeline(Some(input), scratch)
    }

    /// Flushes and validates EOF trailer for all encoding layers.
    /// Returns `(produced_bytes, all_done)`.
    pub(super) fn finish_step(
        &mut self,
        scratch: &mut [u8],
    ) -> Result<(usize, bool), HttpDownloadError> {
        if self.layers.is_empty() {
            return Ok((0, true));
        }
        if self.layers.len() == 1 {
            return self.layers[0].decoder.finish_step(scratch);
        }
        let (produced, has_more) = self.step_pipeline(None, scratch)?;
        Ok((produced, !has_more && produced == 0))
    }

    fn step_pipeline(
        &mut self,
        input: Option<&[u8]>,
        final_scratch: &mut [u8],
    ) -> Result<(usize, bool), HttpDownloadError> {
        let last = self.layers.len() - 1;
        loop {
            if self.layers[last].needs_drain {
                let mut empty_off = 0usize;
                let (produced, more) =
                    self.layers[last]
                        .decoder
                        .decode_step(&[], &mut empty_off, final_scratch)?;
                self.layers[last].needs_drain = more && produced == final_scratch.len();
                if produced > 0 {
                    return Ok((produced, true));
                }
            }

            // Try driving the deepest layer that has buffered input from its upstream layer.
            if self.layers[last - 1].out_offset < self.layers[last - 1].out_len {
                let (left, right) = self.layers.split_at_mut(last);
                let prev = &mut left[last - 1];
                let (produced, more) = right[0].decoder.decode_step(
                    &prev.out_buf[..prev.out_len],
                    &mut prev.out_offset,
                    final_scratch,
                )?;
                right[0].needs_drain = more && prev.out_offset >= prev.out_len;
                if prev.out_offset >= prev.out_len {
                    prev.out_offset = 0;
                    prev.out_len = 0;
                }
                if produced > 0 {
                    return Ok((produced, true));
                }
                continue;
            }

            let mut progressed = false;
            for idx in (1..last).rev() {
                if self.layers[idx].out_len == 0
                    && (self.layers[idx].needs_drain
                        || self.layers[idx - 1].out_offset < self.layers[idx - 1].out_len)
                {
                    let (left, right) = self.layers.split_at_mut(idx);
                    let prev = &mut left[idx - 1];
                    let curr = &mut right[0];
                    let (produced, more) = if curr.needs_drain {
                        let mut empty_off = 0usize;
                        let res =
                            curr.decoder
                                .decode_step(&[], &mut empty_off, &mut curr.out_buf)?;
                        curr.needs_drain = res.1 && res.0 == curr.out_buf.len();
                        res
                    } else {
                        let res = curr.decoder.decode_step(
                            &prev.out_buf[..prev.out_len],
                            &mut prev.out_offset,
                            &mut curr.out_buf,
                        )?;
                        curr.needs_drain = res.1 && prev.out_offset >= prev.out_len;
                        if prev.out_offset >= prev.out_len {
                            prev.out_offset = 0;
                            prev.out_len = 0;
                        }
                        res
                    };
                    let _ = more;
                    curr.out_offset = 0;
                    curr.out_len = produced;
                    progressed = true;
                    break;
                }
            }
            if progressed {
                continue;
            }

            if let Some(chunk) = input {
                if self.layers[0].out_len == 0
                    && (self.layers[0].needs_drain || self.input_offset < chunk.len())
                {
                    let layer0 = &mut self.layers[0];
                    let (produced, more) = if layer0.needs_drain {
                        let mut empty_off = 0usize;
                        let res =
                            layer0
                                .decoder
                                .decode_step(&[], &mut empty_off, &mut layer0.out_buf)?;
                        layer0.needs_drain = res.1 && res.0 == layer0.out_buf.len();
                        res
                    } else {
                        let res = layer0.decoder.decode_step(
                            chunk,
                            &mut self.input_offset,
                            &mut layer0.out_buf,
                        )?;
                        layer0.needs_drain = res.1 && self.input_offset >= chunk.len();
                        res
                    };
                    let _ = more;
                    layer0.out_offset = 0;
                    layer0.out_len = produced;
                    if produced > 0 || self.input_offset < chunk.len() || layer0.needs_drain {
                        continue;
                    }
                }
                let pending_any = self.layers[..last]
                    .iter()
                    .any(|layer| layer.out_offset < layer.out_len || layer.needs_drain)
                    || self.layers[last].needs_drain;
                return Ok((0, self.input_offset < chunk.len() || pending_any));
            } else {
                // EOF finishing pass: finish upstream layers in order.
                let mut any_finishing_output = false;
                for idx in 0..last {
                    if !self.layers[idx].finished && self.layers[idx].out_len == 0 {
                        let layer = &mut self.layers[idx];
                        let (produced, done) = layer.decoder.finish_step(&mut layer.out_buf)?;
                        layer.out_offset = 0;
                        layer.out_len = produced;
                        layer.finished = done;
                        any_finishing_output = true;
                        break;
                    }
                }
                if any_finishing_output {
                    continue;
                }
                if !self.layers[last].finished {
                    let (produced, done) = self.layers[last].decoder.finish_step(final_scratch)?;
                    self.layers[last].finished = done;
                    return Ok((produced, !done || produced > 0));
                }
                return Ok((0, false));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
    use reqwest::header::HeaderValue;
    use std::io::Write;

    fn decode_all(
        chain: &[ResponseContentEncoding],
        wire: &[u8],
        chunk_size: usize,
    ) -> Result<Vec<u8>, HttpDownloadError> {
        let mut decoder = BodyDecoder::new(chain)?;
        let mut scratch = vec![0_u8; DECODE_SCRATCH_BYTES];
        let mut out = Vec::new();
        for piece in wire.chunks(chunk_size.max(1)) {
            decoder.reset_chunk();
            loop {
                let (n, more) = decoder.decode_step(piece, &mut scratch)?;
                out.extend_from_slice(&scratch[..n]);
                if !more {
                    break;
                }
            }
        }
        loop {
            let (n, done) = decoder.finish_step(&mut scratch)?;
            out.extend_from_slice(&scratch[..n]);
            if done {
                break;
            }
        }
        Ok(out)
    }

    #[test]
    fn parses_content_encoding_tokens_and_rejects_unknown() {
        let mut headers = HeaderMap::new();
        assert_eq!(
            parse_encoding_chain(&headers).expect("parse encoding chain"),
            vec![]
        );
        headers.insert(CONTENT_ENCODING, HeaderValue::from_static(" GZIP "));
        assert_eq!(
            parse_encoding_chain(&headers).expect("parse encoding chain"),
            vec![ResponseContentEncoding::Gzip]
        );
        headers.insert(CONTENT_ENCODING, HeaderValue::from_static("identity, br"));
        assert_eq!(
            parse_encoding_chain(&headers).expect("parse encoding chain"),
            vec![ResponseContentEncoding::Brotli]
        );
        headers.insert(CONTENT_ENCODING, HeaderValue::from_static("xz"));
        assert!(matches!(
            parse_encoding_chain(&headers),
            Err(HttpDownloadError::UnsupportedContentEncoding(_))
        ));
    }

    #[test]
    fn decodes_gzip_zlib_deflate_raw_deflate_brotli_and_zstd_across_chunk_boundaries() {
        let payload: Vec<u8> = (0..(150 * 1024))
            .map(|i| ((i * 29 + 3) % 251) as u8)
            .collect();

        // gzip
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&payload).expect("write compressed fixture");
        let gz_bytes = gz.finish().expect("finish compressed fixture");
        assert_eq!(
            decode_all(&[ResponseContentEncoding::Gzip], &gz_bytes, 777)
                .expect("decode compressed fixture"),
            payload
        );

        // zlib-wrapped deflate
        let mut zl = ZlibEncoder::new(Vec::new(), Compression::default());
        zl.write_all(&payload).expect("write compressed fixture");
        let zl_bytes = zl.finish().expect("finish compressed fixture");
        assert_eq!(
            decode_all(&[ResponseContentEncoding::Deflate], &zl_bytes, 1)
                .expect("decode compressed fixture"),
            payload
        );

        // raw deflate
        let mut df = DeflateEncoder::new(Vec::new(), Compression::default());
        df.write_all(&payload).expect("write compressed fixture");
        let df_bytes = df.finish().expect("finish compressed fixture");
        assert_eq!(
            decode_all(&[ResponseContentEncoding::Deflate], &df_bytes, 1)
                .expect("decode compressed fixture"),
            payload
        );

        // brotli
        let mut br_bytes = Vec::new();
        {
            let mut br = brotli::CompressorWriter::new(&mut br_bytes, 4096, 4, 22);
            br.write_all(&payload).expect("write compressed fixture");
        }
        assert_eq!(
            decode_all(&[ResponseContentEncoding::Brotli], &br_bytes, 513)
                .expect("decode compressed fixture"),
            payload
        );

        // zstd
        let zstd_bytes = encode_zstd_for_test(&payload);
        assert_eq!(
            decode_all(&[ResponseContentEncoding::Zstd], &zstd_bytes, 333)
                .expect("decode compressed fixture"),
            payload
        );
    }

    #[test]
    fn truncated_compressed_streams_return_short_body() {
        let payload = b"hello compressed world repeated enough times to make a multi-byte frame!";
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(payload).expect("write compressed fixture");
        let gz_bytes = gz.finish().expect("finish compressed fixture");
        assert!(matches!(
            decode_all(
                &[ResponseContentEncoding::Gzip],
                &gz_bytes[..gz_bytes.len() - 4],
                16
            ),
            Err(HttpDownloadError::ShortBody)
        ));

        let mut br_bytes = Vec::new();
        {
            let mut br = brotli::CompressorWriter::new(&mut br_bytes, 4096, 4, 22);
            br.write_all(payload).expect("write compressed fixture");
        }
        assert!(matches!(
            decode_all(
                &[ResponseContentEncoding::Brotli],
                &br_bytes[..br_bytes.len() - 2],
                8
            ),
            Err(HttpDownloadError::ShortBody)
        ));

        let zstd_bytes = encode_zstd_for_test(payload);
        assert!(matches!(
            decode_all(
                &[ResponseContentEncoding::Zstd],
                &zstd_bytes[..zstd_bytes.len() - 2],
                8
            ),
            Err(HttpDownloadError::ShortBody)
        ));
    }

    fn encode_zstd_for_test(input: &[u8]) -> Vec<u8> {
        let mut cctx = zstd_safe::CCtx::create();
        let bound = zstd_safe::compress_bound(input.len());
        let mut out = vec![0_u8; bound];
        let written = cctx
            .compress(&mut out, input, 3)
            .expect("compress zstd fixture");
        out.truncate(written);
        out
    }
}
