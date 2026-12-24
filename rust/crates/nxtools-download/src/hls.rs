use thiserror::Error;
use url::Url;

use crate::{DownloadProbe, HlsAudioTrackProbe, HlsProbe, HlsVariantProbe};

pub(crate) const MAX_HLS_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_HLS_VARIANTS: usize = 32;
pub const MAX_HLS_AUDIO_TRACKS: usize = 64;
pub const MAX_HLS_VARIANT_URL_BYTES: usize = 8 * 1024;
pub const MAX_HLS_ATTRIBUTE_BYTES: usize = 512;
pub const MAX_HLS_PROBE_SERIALIZED_BYTES: usize = 512 * 1024;
pub(crate) const MAX_HLS_MEDIA_SEGMENTS: usize = 10_000;
pub(crate) const MAX_HLS_MEDIA_URL_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const MAX_HLS_MAP_BYTE_RANGE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HlsMediaPlaylist {
    pub final_url: String,
    pub media_sequence: u64,
    pub segments: Vec<HlsMediaSegment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HlsByteRange {
    pub length: u64,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HlsMapSegment {
    pub url: String,
    pub map_slot: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_range: Option<HlsByteRange>,
    #[serde(default, skip_serializing_if = "HlsSegmentEncryption::is_none")]
    pub encryption: HlsSegmentEncryption,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HlsMediaSegment {
    pub index: u32,
    pub sequence: u64,
    pub url: String,
    pub duration_millis: u64,
    pub encryption: HlsSegmentEncryption,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<HlsMapSegment>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum HlsSegmentEncryption {
    #[default]
    None,
    Aes128 {
        key_url: String,
        key_slot: u32,
        explicit_iv: Option<[u8; 16]>,
    },
}

impl HlsSegmentEncryption {
    pub(crate) fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}

pub(crate) fn validate_hls_probe_size(probe: &DownloadProbe) -> Result<(), HlsProbeError> {
    let encoded = serde_json::to_vec(probe).map_err(|_| HlsProbeError::MetadataTooLarge)?;
    if encoded.len() > MAX_HLS_PROBE_SERIALIZED_BYTES {
        return Err(HlsProbeError::MetadataTooLarge);
    }
    Ok(())
}

pub(crate) fn parse_hls_probe(playlist_url: &Url, bytes: &[u8]) -> Result<HlsProbe, HlsProbeError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| HlsProbeError::InvalidManifest("manifest is not UTF-8"))?;
    let text = text.trim_start_matches('\u{feff}');
    if text
        .lines()
        .next()
        .is_none_or(|line| line.trim() != "#EXTM3U")
    {
        return Err(HlsProbeError::InvalidManifest("missing EXTM3U header"));
    }

    let lines = text.lines().map(str::trim).collect::<Vec<_>>();
    let mut variants = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut has_media_segment = false;
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if let Some(attributes) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            if variants.len() >= MAX_HLS_VARIANTS {
                return Err(HlsProbeError::TooManyVariants);
            }
            let uri = following_variant_uri(&lines, index)?;
            let attributes = parse_attributes(attributes)?;
            let bandwidth = parse_u64(attribute(&attributes, "BANDWIDTH")).ok_or(
                HlsProbeError::InvalidManifest("variant bandwidth is missing"),
            )?;
            let average_bandwidth = parse_u64(attribute(&attributes, "AVERAGE-BANDWIDTH"));
            let resolution = attribute(&attributes, "RESOLUTION").and_then(parse_resolution);
            let frame_rate_milli = attribute(&attributes, "FRAME-RATE").and_then(parse_frame_rate);
            let playlist_url = resolve_http_url(playlist_url, uri, "variant URI is invalid")?;
            if playlist_url.as_str().len() > MAX_HLS_VARIANT_URL_BYTES {
                return Err(HlsProbeError::MetadataTooLarge);
            }
            let codecs = bounded_attribute(&attributes, "CODECS")?
                .unwrap_or_default()
                .to_owned();
            variants.push(HlsVariantProbe {
                playlist_url: playlist_url.to_string(),
                bandwidth,
                average_bandwidth,
                resolution,
                frame_rate_milli,
                codecs,
                audio_group: bounded_optional_attribute(&attributes, "AUDIO")?,
                subtitles_group: bounded_optional_attribute(&attributes, "SUBTITLES")?,
            });
        } else if let Some(attributes) = line.strip_prefix("#EXT-X-MEDIA:") {
            let attributes = parse_attributes(attributes)?;
            let media_type = attribute(&attributes, "TYPE")
                .ok_or(HlsProbeError::InvalidManifest("media tag TYPE is missing"))?;
            if media_type.eq_ignore_ascii_case("AUDIO") {
                if audio_tracks.len() >= MAX_HLS_AUDIO_TRACKS {
                    return Err(HlsProbeError::TooManyVariants);
                }
                let group_id = bounded_attribute(&attributes, "GROUP-ID")?
                    .filter(|value| !value.is_empty())
                    .ok_or(HlsProbeError::InvalidManifest("audio GROUP-ID is missing"))?
                    .to_owned();
                let name = bounded_attribute(&attributes, "NAME")?
                    .filter(|value| !value.is_empty())
                    .ok_or(HlsProbeError::InvalidManifest("audio NAME is missing"))?
                    .to_owned();
                let language = bounded_optional_attribute(&attributes, "LANGUAGE")?;
                let track_url = bounded_optional_attribute(&attributes, "URI")?
                    .map(|uri| {
                        let resolved =
                            resolve_http_url(playlist_url, &uri, "audio media URI is invalid")?;
                        if resolved.as_str().len() > MAX_HLS_VARIANT_URL_BYTES {
                            return Err(HlsProbeError::MetadataTooLarge);
                        }
                        Ok(resolved.to_string())
                    })
                    .transpose()?;
                let is_default = attribute(&attributes, "DEFAULT")
                    .is_some_and(|value| value.eq_ignore_ascii_case("YES"));
                let autoselect = attribute(&attributes, "AUTOSELECT")
                    .is_some_and(|value| value.eq_ignore_ascii_case("YES"));
                audio_tracks.push(HlsAudioTrackProbe {
                    group_id,
                    name,
                    language,
                    playlist_url: track_url,
                    is_default,
                    autoselect,
                });
            }
        } else if line.starts_with("#EXTINF:") {
            let uri = following_media_uri(&lines, index)?;
            resolve_http_url(playlist_url, uri, "media segment URI is invalid")?;
            has_media_segment = true;
        }
        index += 1;
    }
    if variants.is_empty() && !has_media_segment {
        return Err(HlsProbeError::InvalidManifest(
            "playlist contains no playable entries",
        ));
    }
    variants.sort_by(|left, right| {
        effective_bandwidth(right)
            .cmp(&effective_bandwidth(left))
            .then_with(|| right.resolution.cmp(&left.resolution))
            .then_with(|| left.playlist_url.cmp(&right.playlist_url))
    });
    Ok(HlsProbe {
        is_master: !variants.is_empty(),
        variants,
        audio_tracks,
    })
}

pub(crate) fn parse_hls_media_playlist(
    playlist_url: &Url,
    bytes: &[u8],
) -> Result<HlsMediaPlaylist, HlsProbeError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| HlsProbeError::InvalidManifest("manifest is not UTF-8"))?;
    let text = text.trim_start_matches('\u{feff}');
    if text
        .lines()
        .next()
        .is_none_or(|line| line.trim() != "#EXTM3U")
    {
        return Err(HlsProbeError::InvalidManifest("missing EXTM3U header"));
    }
    let lines = text.lines().map(str::trim).collect::<Vec<_>>();
    if !lines.contains(&"#EXT-X-ENDLIST") {
        return Err(HlsProbeError::UnsupportedFeature("live_playlist"));
    }
    if lines
        .iter()
        .any(|line| line.starts_with("#EXT-X-STREAM-INF:"))
    {
        return Err(HlsProbeError::InvalidManifest(
            "selected playlist is still a master playlist",
        ));
    }

    let media_sequence = lines
        .iter()
        .find_map(|line| line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:"))
        .map(str::trim)
        .map(str::parse::<u64>)
        .transpose()
        .map_err(|_| HlsProbeError::InvalidManifest("media sequence is invalid"))?
        .unwrap_or(0);
    let mut pending_duration = None;
    let mut segments = Vec::new();
    let mut resolved_url_bytes = 0_usize;
    let mut encryption = HlsSegmentEncryption::None;
    let mut next_key_slot = 0_u32;
    let mut current_map: Option<HlsMapSegment> = None;
    let mut next_map_slot = 0_u32;
    for line in lines.into_iter().skip(1) {
        if line.is_empty() {
            continue;
        }
        if let Some(value) = line.strip_prefix("#EXTINF:") {
            let duration = value.split(',').next().unwrap_or_default().trim();
            let duration = duration
                .parse::<f64>()
                .ok()
                .filter(|duration| {
                    duration.is_finite()
                        && *duration >= 0.0
                        && *duration <= u64::MAX as f64 / 1_000.0
                })
                .ok_or(HlsProbeError::InvalidManifest(
                    "media segment duration is invalid",
                ))?;
            pending_duration = Some((duration * 1_000.0).round() as u64);
            continue;
        }
        if let Some(value) = line.strip_prefix("#EXT-X-KEY:") {
            let attributes = parse_attributes(value)?;
            let method = attribute(&attributes, "METHOD").ok_or(HlsProbeError::InvalidManifest(
                "encryption method is missing",
            ))?;
            if method.eq_ignore_ascii_case("NONE") {
                if attributes.len() != 1 {
                    return Err(HlsProbeError::InvalidManifest(
                        "METHOD=NONE has unexpected attributes",
                    ));
                }
                encryption = HlsSegmentEncryption::None;
                continue;
            }
            if !method.eq_ignore_ascii_case("AES-128") {
                return Err(HlsProbeError::UnsupportedFeature("encryption_method"));
            }
            if attribute(&attributes, "KEYFORMAT")
                .is_some_and(|value| !value.eq_ignore_ascii_case("identity"))
            {
                return Err(HlsProbeError::UnsupportedFeature("key_format"));
            }
            if attribute(&attributes, "KEYFORMATVERSIONS").is_some_and(|value| value != "1") {
                return Err(HlsProbeError::UnsupportedFeature("key_format_version"));
            }
            let key_uri = bounded_attribute(&attributes, "URI")?
                .filter(|value| !value.is_empty())
                .ok_or(HlsProbeError::InvalidManifest("AES-128 key URI is missing"))?;
            let key_url = resolve_http_url(playlist_url, key_uri, "AES-128 key URI is invalid")?;
            if key_url.as_str().len() > MAX_HLS_VARIANT_URL_BYTES {
                return Err(HlsProbeError::MetadataTooLarge);
            }
            let explicit_iv = attribute(&attributes, "IV")
                .map(parse_aes128_iv)
                .transpose()?;
            let key_slot = next_key_slot;
            next_key_slot = next_key_slot
                .checked_add(1)
                .ok_or(HlsProbeError::TooManyMediaSegments)?;
            encryption = HlsSegmentEncryption::Aes128 {
                key_url: key_url.to_string(),
                key_slot,
                explicit_iv,
            };
            continue;
        }
        if let Some(value) = line.strip_prefix("#EXT-X-MAP:") {
            let attributes = parse_attributes(value)?;
            let map_uri = bounded_attribute(&attributes, "URI")?
                .filter(|value| !value.is_empty())
                .ok_or(HlsProbeError::InvalidManifest(
                    "initialization map URI is missing",
                ))?;
            let map_url =
                resolve_http_url(playlist_url, map_uri, "initialization map URI is invalid")?;
            if map_url.as_str().len() > MAX_HLS_VARIANT_URL_BYTES {
                return Err(HlsProbeError::MetadataTooLarge);
            }
            let previous_same_range = current_map
                .as_ref()
                .filter(|previous| previous.url == map_url.as_str())
                .and_then(|previous| previous.byte_range);
            let byte_range = bounded_attribute(&attributes, "BYTERANGE")?
                .map(|raw| parse_hls_byte_range(raw, previous_same_range))
                .transpose()?;
            if let HlsSegmentEncryption::Aes128 {
                explicit_iv: None, ..
            } = &encryption
            {
                return Err(HlsProbeError::InvalidManifest(
                    "encrypted initialization map requires an explicit IV",
                ));
            }
            let map_slot = next_map_slot;
            next_map_slot = next_map_slot
                .checked_add(1)
                .ok_or(HlsProbeError::TooManyMediaSegments)?;
            current_map = Some(HlsMapSegment {
                url: map_url.to_string(),
                map_slot,
                byte_range,
                encryption: encryption.clone(),
            });
            continue;
        }
        if line.starts_with("#EXT-X-BYTERANGE:") {
            return Err(HlsProbeError::UnsupportedFeature("byte_range"));
        }
        if line.starts_with('#') {
            continue;
        }
        let duration_millis = pending_duration
            .take()
            .ok_or(HlsProbeError::InvalidManifest(
                "media segment is missing EXTINF",
            ))?;
        if segments.len() >= MAX_HLS_MEDIA_SEGMENTS {
            return Err(HlsProbeError::TooManyMediaSegments);
        }
        let url = resolve_http_url(playlist_url, line, "media segment URI is invalid")?;
        if url.as_str().len() > MAX_HLS_VARIANT_URL_BYTES {
            return Err(HlsProbeError::MetadataTooLarge);
        }
        resolved_url_bytes = resolved_url_bytes.saturating_add(url.as_str().len());
        if let HlsSegmentEncryption::Aes128 { key_url, .. } = &encryption {
            resolved_url_bytes = resolved_url_bytes.saturating_add(key_url.len());
        }
        if let Some(map) = &current_map {
            resolved_url_bytes = resolved_url_bytes.saturating_add(map.url.len());
        }
        if resolved_url_bytes > MAX_HLS_MEDIA_URL_BYTES {
            return Err(HlsProbeError::MetadataTooLarge);
        }
        let index =
            u32::try_from(segments.len()).map_err(|_| HlsProbeError::TooManyMediaSegments)?;
        let sequence = media_sequence
            .checked_add(u64::from(index))
            .ok_or(HlsProbeError::InvalidManifest("media sequence overflowed"))?;
        segments.push(HlsMediaSegment {
            index,
            sequence,
            url: url.to_string(),
            duration_millis,
            encryption: encryption.clone(),
            map: current_map.clone(),
        });
    }
    if pending_duration.is_some() {
        return Err(HlsProbeError::InvalidManifest(
            "media segment URI is missing",
        ));
    }
    if segments.is_empty() {
        return Err(HlsProbeError::InvalidManifest(
            "playlist contains no playable entries",
        ));
    }
    Ok(HlsMediaPlaylist {
        final_url: playlist_url.to_string(),
        media_sequence,
        segments,
    })
}

fn parse_aes128_iv(value: &str) -> Result<[u8; 16], HlsProbeError> {
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .ok_or(HlsProbeError::InvalidManifest("AES-128 IV is invalid"))?;
    if hex.is_empty() || hex.len() > 32 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(HlsProbeError::InvalidManifest("AES-128 IV is invalid"));
    }
    let mut normalized = String::with_capacity(hex.len().next_multiple_of(2));
    if hex.len() % 2 != 0 {
        normalized.push('0');
    }
    normalized.push_str(hex);
    let mut iv = [0_u8; 16];
    let offset = 16_usize.saturating_sub(normalized.len() / 2);
    for (index, pair) in normalized.as_bytes().chunks_exact(2).enumerate() {
        let digits = std::str::from_utf8(pair)
            .map_err(|_| HlsProbeError::InvalidManifest("AES-128 IV is invalid"))?;
        iv[offset + index] = u8::from_str_radix(digits, 16)
            .map_err(|_| HlsProbeError::InvalidManifest("AES-128 IV is invalid"))?;
    }
    Ok(iv)
}

fn following_variant_uri<'a>(lines: &'a [&str], index: usize) -> Result<&'a str, HlsProbeError> {
    for candidate in &lines[index + 1..] {
        if candidate.is_empty() {
            continue;
        }
        if candidate.starts_with('#') {
            return Err(HlsProbeError::InvalidManifest("variant URI is missing"));
        }
        return Ok(candidate);
    }
    Err(HlsProbeError::InvalidManifest("variant URI is missing"))
}

fn following_media_uri<'a>(lines: &'a [&str], index: usize) -> Result<&'a str, HlsProbeError> {
    for candidate in &lines[index + 1..] {
        if candidate.is_empty() || candidate.starts_with('#') {
            if candidate.starts_with("#EXTINF:") || candidate.starts_with("#EXT-X-STREAM-INF:") {
                break;
            }
            continue;
        }
        return Ok(candidate);
    }
    Err(HlsProbeError::InvalidManifest(
        "media segment URI is missing",
    ))
}

fn resolve_http_url(
    base_url: &Url,
    value: &str,
    invalid_reason: &'static str,
) -> Result<Url, HlsProbeError> {
    let url = base_url
        .join(value)
        .map_err(|_| HlsProbeError::InvalidManifest(invalid_reason))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(HlsProbeError::InvalidManifest(invalid_reason));
    }
    Ok(url)
}

fn effective_bandwidth(variant: &HlsVariantProbe) -> u64 {
    variant.average_bandwidth.unwrap_or(variant.bandwidth)
}

fn parse_attributes(input: &str) -> Result<Vec<(String, String)>, HlsProbeError> {
    let mut attributes = Vec::new();
    let mut cursor = 0;
    let bytes = input.as_bytes();
    while cursor < bytes.len() {
        while cursor < bytes.len() && matches!(bytes[cursor], b',' | b' ' | b'\t') {
            cursor += 1;
        }
        if cursor == bytes.len() {
            break;
        }
        let key_start = cursor;
        while cursor < bytes.len() && bytes[cursor] != b'=' {
            cursor += 1;
        }
        if cursor == bytes.len() {
            return Err(HlsProbeError::InvalidManifest("malformed attribute"));
        }
        let key = input[key_start..cursor].trim().to_ascii_uppercase();
        cursor += 1;
        let value = if cursor < bytes.len() && bytes[cursor] == b'"' {
            cursor += 1;
            let value_start = cursor;
            while cursor < bytes.len() && bytes[cursor] != b'"' {
                cursor += 1;
            }
            if cursor == bytes.len() {
                return Err(HlsProbeError::InvalidManifest(
                    "unterminated quoted attribute",
                ));
            }
            let value = input[value_start..cursor].to_owned();
            cursor += 1;
            value
        } else {
            let value_start = cursor;
            while cursor < bytes.len() && bytes[cursor] != b',' {
                cursor += 1;
            }
            input[value_start..cursor].trim().to_owned()
        };
        attributes.push((key, value));
    }
    Ok(attributes)
}

fn attribute<'a>(attributes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn bounded_attribute<'a>(
    attributes: &'a [(String, String)],
    name: &str,
) -> Result<Option<&'a str>, HlsProbeError> {
    let value = attribute(attributes, name);
    if value.is_some_and(|value| value.len() > MAX_HLS_ATTRIBUTE_BYTES) {
        return Err(HlsProbeError::MetadataTooLarge);
    }
    Ok(value)
}

fn bounded_optional_attribute(
    attributes: &[(String, String)],
    name: &str,
) -> Result<Option<String>, HlsProbeError> {
    Ok(bounded_attribute(attributes, name)?
        .filter(|value| !value.is_empty())
        .map(str::to_owned))
}

fn parse_hls_byte_range(
    raw: &str,
    previous_same_range: Option<HlsByteRange>,
) -> Result<HlsByteRange, HlsProbeError> {
    let (length_str, offset_str) = match raw.split_once('@') {
        Some((length, offset)) => (length, Some(offset)),
        None => (raw, None),
    };
    let length = length_str
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|length| *length > 0 && *length <= MAX_HLS_MAP_BYTE_RANGE_BYTES)
        .ok_or(HlsProbeError::InvalidManifest(
            "initialization map byte range length is invalid",
        ))?;
    let offset = match offset_str {
        Some(offset) => offset.trim().parse::<u64>().map_err(|_| {
            HlsProbeError::InvalidManifest("initialization map byte range offset is invalid")
        })?,
        None => previous_same_range
            .and_then(|previous| previous.offset.checked_add(previous.length))
            .unwrap_or(0),
    };
    if offset.checked_add(length).is_none() {
        return Err(HlsProbeError::InvalidManifest(
            "initialization map byte range overflows u64",
        ));
    }
    Ok(HlsByteRange { length, offset })
}

fn parse_u64(value: Option<&str>) -> Option<u64> {
    value?.parse().ok()
}

fn parse_resolution(value: &str) -> Option<(u32, u32)> {
    let (width, height) = value.split_once(['x', 'X'])?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn parse_frame_rate(value: &str) -> Option<u32> {
    let value: f64 = value.parse().ok()?;
    value
        .is_finite()
        .then(|| (value * 1000.0).round())
        .filter(|value| *value >= 0.0 && *value <= u32::MAX as f64)
        .map(|value| value as u32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(crate) enum HlsProbeError {
    #[error("invalid HLS manifest: {0}")]
    InvalidManifest(&'static str),
    #[error("HLS manifest contains more than 32 variants")]
    TooManyVariants,
    #[error("HLS presentation metadata exceeds its bounded field limits")]
    MetadataTooLarge,
    #[error("HLS media playlist contains too many segments")]
    TooManyMediaSegments,
    #[error("HLS feature is not supported in this transfer slice: {0}")]
    UnsupportedFeature(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variant_cannot_steal_the_uri_from_a_later_stream_entry() {
        let manifest = br#"#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=800000
#EXT-X-STREAM-INF:BANDWIDTH=4200000
high/index.m3u8
"#;

        let error = parse_hls_probe(
            &Url::parse("https://example.test/master.m3u8").expect("base URL"),
            manifest,
        )
        .expect_err("reject missing first variant URI");

        assert_eq!(
            error,
            HlsProbeError::InvalidManifest("variant URI is missing")
        );
    }

    #[test]
    fn presentation_strings_are_bounded_before_they_reach_ipc() {
        let oversized_codecs = "x".repeat(MAX_HLS_ATTRIBUTE_BYTES + 1);
        let manifest = format!(
            "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,CODECS=\"{oversized_codecs}\"\nlow.m3u8\n"
        );

        let error = parse_hls_probe(
            &Url::parse("https://example.test/master.m3u8").expect("base URL"),
            manifest.as_bytes(),
        )
        .expect_err("reject oversized presentation metadata");

        assert_eq!(error, HlsProbeError::MetadataTooLarge);
    }

    #[test]
    fn aggregate_probe_budget_includes_top_level_response_fields() {
        let probe = crate::DownloadProbe {
            final_url: "u".repeat(MAX_HLS_PROBE_SERIALIZED_BYTES),
            file_name: Some("master.m3u8".into()),
            total_bytes: Some(1),
            supports_ranges: false,
            content_type: Some("application/vnd.apple.mpegurl".into()),
            validator: crate::ResourceValidator::default(),
            media: Some(crate::DownloadMediaProbe::Hls(HlsProbe {
                is_master: true,
                variants: Vec::new(),
                audio_tracks: Vec::new(),
            })),
            resolution: None,
            server_observation: None,
        };

        assert_eq!(
            validate_hls_probe_size(&probe),
            Err(HlsProbeError::MetadataTooLarge)
        );
    }

    #[test]
    fn finite_unencrypted_media_playlist_preserves_sequence_and_order() {
        let playlist = parse_hls_media_playlist(
            &Url::parse("https://example.test/vod/index.m3u8").expect("base URL"),
            br#"#EXTM3U
#EXT-X-MEDIA-SEQUENCE:17
#EXTINF:4.0,
a.ts
#EXT-X-KEY:METHOD=NONE
#EXTINF:2.5,
b.ts
#EXT-X-ENDLIST
"#,
        )
        .expect("parse finite media playlist");

        assert_eq!(playlist.media_sequence, 17);
        assert_eq!(playlist.segments.len(), 2);
        assert_eq!(playlist.segments[0].sequence, 17);
        assert_eq!(playlist.segments[0].duration_millis, 4_000);
        assert_eq!(playlist.segments[1].sequence, 18);
        assert_eq!(playlist.segments[1].duration_millis, 2_500);
    }

    #[test]
    fn aes128_key_rotation_and_sequence_iv_are_preserved() {
        let playlist = parse_hls_media_playlist(
            &Url::parse("https://example.test/vod/index.m3u8").expect("base URL"),
            br#"#EXTM3U
#EXT-X-VERSION:5
#EXT-X-MEDIA-SEQUENCE:7794
#EXT-X-KEY:METHOD=AES-128,URI="keys/first.bin"
#EXTINF:4,
a.ts
#EXTINF:4,
b.ts
#EXT-X-KEY:METHOD=AES-128,URI="keys/second.bin",IV=0xF0F1F2F3F4F5F6F7F8F9FAFBFCFDFEFF,KEYFORMAT="identity"
#EXTINF:4,
c.ts
#EXT-X-KEY:METHOD=NONE
#EXTINF:4,
d.ts
#EXT-X-ENDLIST
"#,
        )
        .expect("parse encrypted finite playlist");

        assert_eq!(
            playlist.segments[0].encryption,
            HlsSegmentEncryption::Aes128 {
                key_url: "https://example.test/vod/keys/first.bin".into(),
                key_slot: 0,
                explicit_iv: None,
            }
        );
        assert_eq!(
            playlist.segments[1].encryption,
            playlist.segments[0].encryption
        );
        assert_eq!(
            playlist.segments[2].encryption,
            HlsSegmentEncryption::Aes128 {
                key_url: "https://example.test/vod/keys/second.bin".into(),
                key_slot: 1,
                explicit_iv: Some([
                    0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xfb, 0xfc,
                    0xfd, 0xfe, 0xff,
                ]),
            }
        );
        assert_eq!(playlist.segments[3].encryption, HlsSegmentEncryption::None);
    }

    #[test]
    fn repeated_aes128_key_metadata_stays_within_the_aggregate_plan_budget() {
        let key_uri = format!("{}.bin", "k".repeat(MAX_HLS_VARIANT_URL_BYTES - 64));
        let mut manifest = format!("#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"{key_uri}\"\n");
        for index in 0..2_000 {
            manifest.push_str(&format!("#EXTINF:1,\n{index}.ts\n"));
        }
        manifest.push_str("#EXT-X-ENDLIST\n");

        let error = parse_hls_media_playlist(
            &Url::parse("https://example.test/vod/index.m3u8").expect("base URL"),
            manifest.as_bytes(),
        )
        .expect_err("reject a plan whose repeated key metadata exceeds the aggregate budget");

        assert_eq!(error, HlsProbeError::MetadataTooLarge);
    }

    #[test]
    fn unsupported_key_format_is_rejected_before_transfer() {
        let error = parse_hls_media_playlist(
            &Url::parse("https://example.test/vod/index.m3u8").expect("base URL"),
            b"#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\",KEYFORMAT=\"com.example.drm\"\n#EXTINF:1,\na.ts\n#EXT-X-ENDLIST\n",
        )
        .expect_err("reject unsupported key format");

        assert_eq!(error, HlsProbeError::UnsupportedFeature("key_format"));
    }

    #[test]
    fn unsupported_hls_transfer_features_fail_with_typed_reasons() {
        let base = Url::parse("https://example.test/vod/index.m3u8").expect("base URL");
        let cases: [(&[u8], HlsProbeError); 3] = [
            (
                b"#EXTM3U\n#EXTINF:4,\na.ts\n",
                HlsProbeError::UnsupportedFeature("live_playlist"),
            ),
            (
                b"#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"key.bin\"\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n",
                HlsProbeError::UnsupportedFeature("encryption_method"),
            ),
            (
                b"#EXTM3U\n#EXTINF:4,\n#EXT-X-BYTERANGE:100@0\na.ts\n#EXT-X-ENDLIST\n",
                HlsProbeError::UnsupportedFeature("byte_range"),
            ),
        ];

        for (manifest, expected) in cases {
            assert_eq!(parse_hls_media_playlist(&base, manifest), Err(expected));
        }
    }

    #[test]
    fn ext_x_map_associates_fmp4_init_segments_and_byte_ranges() {
        let playlist = parse_hls_media_playlist(
            &Url::parse("https://example.test/vod/index.m3u8").expect("base URL"),
            br#"#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI="init.mp4",BYTERANGE="720@0"
#EXTINF:4.0,
seg0.m4s
#EXTINF:4.0,
seg1.m4s
#EXT-X-MAP:URI="init-2.mp4"
#EXTINF:4.0,
seg2.m4s
#EXT-X-ENDLIST
"#,
        )
        .expect("parse fMP4 media playlist");

        assert_eq!(
            playlist.segments[0].map,
            Some(HlsMapSegment {
                url: "https://example.test/vod/init.mp4".into(),
                map_slot: 0,
                byte_range: Some(HlsByteRange {
                    length: 720,
                    offset: 0,
                }),
                encryption: HlsSegmentEncryption::None,
            })
        );
        assert_eq!(playlist.segments[1].map, playlist.segments[0].map);
        assert_eq!(
            playlist.segments[2].map,
            Some(HlsMapSegment {
                url: "https://example.test/vod/init-2.mp4".into(),
                map_slot: 1,
                byte_range: None,
                encryption: HlsSegmentEncryption::None,
            })
        );

        let missing_uri = parse_hls_media_playlist(
            &Url::parse("https://example.test/vod/index.m3u8").expect("base URL"),
            b"#EXTM3U\n#EXT-X-MAP:BYTERANGE=\"10@0\"\n#EXTINF:1,\na.m4s\n#EXT-X-ENDLIST\n",
        )
        .expect_err("reject map without URI");
        assert_eq!(
            missing_uri,
            HlsProbeError::InvalidManifest("initialization map URI is missing")
        );

        let zero_len = parse_hls_media_playlist(
            &Url::parse("https://example.test/vod/index.m3u8").expect("base URL"),
            b"#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"0@0\"\n#EXTINF:1,\na.m4s\n#EXT-X-ENDLIST\n",
        )
        .expect_err("reject zero byte range length");
        assert_eq!(
            zero_len,
            HlsProbeError::InvalidManifest("initialization map byte range length is invalid")
        );
    }

    #[test]
    fn ext_x_media_audio_tracks_are_parsed_and_matched_by_group() {
        let probe = parse_hls_probe(
            &Url::parse("https://example.test/stream/master.m3u8").expect("base URL"),
            br#"#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac",NAME="English",LANGUAGE="en",DEFAULT=NO,AUTOSELECT=YES,URI="audio/en.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac",NAME="Main",LANGUAGE="zh",DEFAULT=YES,AUTOSELECT=YES,URI="audio/zh.m3u8"
#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="Subs",URI="subs/en.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,CODECS="avc1.64001f",AUDIO="aac"
video/720p.m3u8
"#,
        )
        .expect("parse master playlist with EXT-X-MEDIA");

        assert!(probe.is_master);
        assert_eq!(probe.variants.len(), 1);
        assert_eq!(probe.audio_tracks.len(), 2);
        let selected = probe
            .default_audio_track_for_variant(&probe.variants[0])
            .expect("select default audio track");
        assert_eq!(selected.name, "Main");
        assert_eq!(
            selected.playlist_url.as_deref(),
            Some("https://example.test/stream/audio/zh.m3u8")
        );
    }

    #[test]
    fn encrypted_ext_x_map_captures_key_and_requires_explicit_iv() {
        let base = Url::parse("https://example.test/vod/index.m3u8").expect("base URL");
        let parsed = parse_hls_media_playlist(
            &base,
            br#"#EXTM3U
#EXT-X-VERSION:7
#EXT-X-KEY:METHOD=AES-128,URI="key.bin",IV=0x000102030405060708090a0b0c0d0e0f
#EXT-X-MAP:URI="init.mp4"
#EXTINF:4.0,
seg0.m4s
#EXT-X-ENDLIST
"#,
        )
        .expect("parse encrypted EXT-X-MAP with explicit IV");
        let map = parsed.segments[0].map.as_ref().expect("map segment");
        assert_eq!(
            map.encryption,
            HlsSegmentEncryption::Aes128 {
                key_url: "https://example.test/vod/key.bin".into(),
                key_slot: 0,
                explicit_iv: Some([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]),
            }
        );

        let missing_iv = parse_hls_media_playlist(
            &base,
            br#"#EXTM3U
#EXT-X-VERSION:7
#EXT-X-KEY:METHOD=AES-128,URI="key.bin"
#EXT-X-MAP:URI="init.mp4"
#EXTINF:4.0,
seg0.m4s
#EXT-X-ENDLIST
"#,
        )
        .expect_err("reject encrypted EXT-X-MAP without explicit IV per RFC 8216");
        assert_eq!(
            missing_iv,
            HlsProbeError::InvalidManifest("encrypted initialization map requires an explicit IV")
        );
    }
}
