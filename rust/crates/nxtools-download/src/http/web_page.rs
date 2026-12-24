use super::{
    CONTENT_DISPOSITION, CONTENT_TYPE, DownloadProbe, DownloadRequest, HttpDownloadError, Response,
};

const PREFIX_LIMIT: usize = 4096;
const STRUCTURED_ERROR_CONTENT_TYPE_MAX_BYTES: u64 = 64 * 1024;
const TINY_ERROR_SNIFF_MAX_BYTES: u64 = 4096;

pub(super) struct ContentGuard {
    pending: Vec<u8>,
    checking: bool,
    sniff_tiny_error: bool,
}

fn has_attachment_disposition(response: &Response) -> bool {
    response
        .headers()
        .get(CONTENT_DISPOSITION)
        .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
        .is_some_and(|value| {
            let lower = value.to_ascii_lowercase();
            lower.contains("attachment") || lower.contains("filename")
        })
}

impl ContentGuard {
    pub(super) fn new(
        request: &DownloadRequest,
        probe: &DownloadProbe,
        response: &Response,
        starts_at_zero: bool,
    ) -> Result<Self, HttpDownloadError> {
        let name = request.file_name.as_deref().or(probe.file_name.as_deref());
        let expected = expects_binary(name, probe.content_type.as_deref());
        let success = response.status().is_success();
        let has_attachment = has_attachment_disposition(response);
        let expected_bytes = response.content_length();
        if expected && success && !has_attachment {
            let content_type = response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok());
            if content_type.is_some_and(is_html_type) {
                return Err(HttpDownloadError::UnexpectedWebPage);
            }
            if content_type.is_some_and(is_structured_error_type)
                && expected_bytes.is_none_or(|len| len <= STRUCTURED_ERROR_CONTENT_TYPE_MAX_BYTES)
            {
                return Err(HttpDownloadError::UnexpectedWebPage);
            }
        }
        let checking = expected && success && (starts_at_zero || response.status() == 200);
        let sniff_tiny_error = checking
            && !has_attachment
            && expected_bytes.is_none_or(|len| len <= TINY_ERROR_SNIFF_MAX_BYTES);
        Ok(Self {
            pending: Vec::new(),
            checking,
            sniff_tiny_error,
        })
    }

    pub(super) fn checking(&self) -> bool {
        self.checking
    }

    /// Returns the accepted prefix and how much of this chunk it already contains.
    pub(super) fn accept(
        &mut self,
        bytes: &[u8],
        ended: bool,
    ) -> Result<(Vec<u8>, usize), HttpDownloadError> {
        if !self.checking {
            return Ok((Vec::new(), 0));
        }
        let consumed = bytes.len().min(PREFIX_LIMIT - self.pending.len());
        self.pending.extend_from_slice(&bytes[..consumed]);
        let start = self
            .pending
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(&self.pending);
        let start = start
            .iter()
            .position(|byte| !byte.is_ascii_whitespace())
            .map_or(&[][..], |at| &start[at..]);
        let markers: &[&[u8]] = &[
            b"<!doctype html",
            b"<html",
            b"<head",
            b"<body",
            b"<title",
            b"<meta",
            b"<script",
            b"<!--",
        ];
        let mut possible = start.is_empty() || b"\xef\xbb\xbf".starts_with(&self.pending);
        for marker in markers {
            let common = marker.len().min(start.len());
            if start[..common].eq_ignore_ascii_case(&marker[..common]) {
                if start.len() >= marker.len() {
                    return Err(HttpDownloadError::UnexpectedWebPage);
                }
                possible = true;
            }
        }
        if self.sniff_tiny_error && consumed == bytes.len() {
            if ended && looks_like_tiny_structured_error(start) {
                return Err(HttpDownloadError::UnexpectedWebPage);
            }
            if starts_like_json_or_xml_prefix(start) {
                possible = true;
            }
        }
        if !possible || ended || self.pending.len() == PREFIX_LIMIT {
            self.checking = false;
            return Ok((std::mem::take(&mut self.pending), consumed));
        }
        Ok((Vec::new(), consumed))
    }
}

fn starts_like_json_or_xml_prefix(start: &[u8]) -> bool {
    if start.is_empty() {
        return false;
    }
    if start[0] == b'{' {
        return true;
    }
    let xml_prefixes: &[&[u8]] = &[b"<?xml", b"<error", b"<Error"];
    xml_prefixes.iter().any(|prefix| {
        let common = prefix.len().min(start.len());
        start[..common].eq_ignore_ascii_case(&prefix[..common])
    })
}

fn looks_like_tiny_structured_error(start: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(start) else {
        return false;
    };
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix('{') {
        let inner = rest.trim_start();
        return ["\"error\"", "\"code\"", "\"message\""].iter().any(|key| {
            inner
                .strip_prefix(key)
                .is_some_and(|after_key| after_key.trim_start().starts_with(':'))
        });
    }
    if lower.starts_with("<?xml") {
        return lower.contains("<error") || lower.contains("<code>");
    }
    lower.starts_with("<error>") || lower.starts_with("<error ")
}

pub(crate) fn probe_returns_unexpected_web_page(
    request: &DownloadRequest,
    prior_probe: Option<&DownloadProbe>,
    candidate_probe: &DownloadProbe,
) -> bool {
    let Some(candidate_mime) = candidate_probe.content_type.as_deref() else {
        return false;
    };
    if !is_html_type(candidate_mime) {
        return false;
    }
    let name = request
        .file_name
        .as_deref()
        .or_else(|| prior_probe.and_then(|probe| probe.file_name.as_deref()));
    let prior_mime = prior_probe.and_then(|probe| probe.content_type.as_deref());
    expects_binary(name, prior_mime) || prior_mime.is_some_and(|mime| !is_html_type(mime))
}

fn is_html_type(value: &str) -> bool {
    let mime = value.split(';').next().unwrap_or_default().trim();
    mime.eq_ignore_ascii_case("text/html") || mime.eq_ignore_ascii_case("application/xhtml+xml")
}

fn is_structured_error_type(value: &str) -> bool {
    let mime = value.split(';').next().unwrap_or_default().trim();
    mime.eq_ignore_ascii_case("application/json")
        || mime.eq_ignore_ascii_case("application/problem+json")
        || mime.eq_ignore_ascii_case("application/xml")
        || mime.eq_ignore_ascii_case("text/xml")
}

fn expects_binary(name: Option<&str>, mime: Option<&str>) -> bool {
    let extension = name
        .and_then(|name| std::path::Path::new(name).extension())
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        extension.as_str(),
        "htm" | "html" | "xhtml" | "shtml" | "doc" | "dot" | "xls" | "ppt" | "pps" | "svg"
    ) {
        return false;
    }
    if matches!(
        extension.as_str(),
        "zip"
            | "rar"
            | "7z"
            | "gz"
            | "tgz"
            | "tar"
            | "bz2"
            | "xz"
            | "zst"
            | "exe"
            | "dll"
            | "msi"
            | "apk"
            | "iso"
            | "img"
            | "dmg"
            | "pdf"
            | "epub"
            | "jar"
            | "torrent"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "avif"
            | "bmp"
            | "ico"
            | "mp4"
            | "mkv"
            | "webm"
            | "mov"
            | "avi"
            | "mp3"
            | "m4a"
            | "aac"
            | "flac"
            | "ogg"
            | "wav"
            | "ts"
    ) {
        return true;
    }
    let mime = mime
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    (mime.starts_with("image/") && mime != "image/svg+xml")
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
        || matches!(
            mime.as_str(),
            "application/zip"
                | "application/x-zip-compressed"
                | "application/vnd.rar"
                | "application/x-rar-compressed"
                | "application/x-7z-compressed"
                | "application/gzip"
                | "application/x-tar"
                | "application/pdf"
                | "application/epub+zip"
                | "application/x-msdownload"
                | "application/vnd.microsoft.portable-executable"
        )
        || mime.starts_with("application/vnd.openxmlformats-officedocument.")
        || mime.starts_with("application/vnd.oasis.opendocument.")
}
