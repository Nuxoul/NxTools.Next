use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use aes::Aes128;
use cbc::cipher::{BlockDecryptMut, KeyIvInit, generic_array::GenericArray};
use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, ACCEPT_LANGUAGE, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE,
    CONTENT_TYPE, COOKIE, ETAG, HeaderName, HeaderValue, IF_RANGE, LAST_MODIFIED, RANGE, REFERER,
    USER_AGENT,
};
use reqwest::{Client, Method, Response, StatusCode};
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;
use tracing::{info, warn};

use crate::dash::{
    DashError, MAX_DASH_MANIFEST_BYTES, MAX_DASH_URL_BYTES, parse_dash_manifest,
    validate_dash_probe_size,
};
use crate::hls::{
    HlsMediaPlaylist, HlsProbeError, MAX_HLS_MANIFEST_BYTES, MAX_HLS_VARIANT_URL_BYTES,
    parse_hls_media_playlist, parse_hls_probe, validate_hls_probe_size,
};
use crate::{
    DownloadCertificatePolicy, DownloadMediaProbe, DownloadProbe, DownloadRateLimitError,
    DownloadRateLimiter, DownloadRequest, DownloadRequestError, DownloadRouteKind, DownloadSegment,
    DownloadServerObservation, DownloadTaskId, ResourceValidator, SegmentedArtifact,
    SegmentedArtifactError, is_safe_windows_file_name,
};
use crate::{NetworkOperationSnapshot, NetworkPolicy, NetworkPolicyError};
use nxtools_core::{NetworkProxyMode, NetworkSettings};
use nxtools_network::ResolvedSiteRoute;
use url::Url;

mod content_encoding;
mod cookie_jar;
mod family_fallback;
pub(crate) mod segmented;
mod web_page;
pub(crate) use web_page::probe_returns_unexpected_web_page;

const PROBE_RANGE: &str = "bytes=0-0";
const DEFAULT_STALL_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: usize = 20;
pub(crate) const RESUME_OVERLAP_VERIFY_BYTES: u64 = 4096;
/// Deadline for a single probe request (headers only). Covers slow overseas/proxied
/// hosts plus one 403/412 browser-header fallback retry without stalling indefinitely.
const PROBE_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(20);
/// A usable response may briefly collect complementary headers, never wait a full stalled request.
const PROBE_COMPANION_GRACE: Duration = Duration::from_millis(350);
const BROWSER_FALLBACK_USER_AGENT: &str = nxtools_core::DEFAULT_DOWNLOAD_USER_AGENT;

fn request_has_header(request: &DownloadRequest, name: &str) -> bool {
    request
        .headers
        .iter()
        .any(|header| header.name.eq_ignore_ascii_case(name))
}

fn request_uses_legacy_default_agent(request: &DownloadRequest) -> bool {
    request.headers.iter().any(|header| {
        header.name.eq_ignore_ascii_case("user-agent")
            && header
                .value
                .trim()
                .eq_ignore_ascii_case(nxtools_core::LEGACY_DOWNLOAD_USER_AGENT)
    })
}

fn should_retry_with_browser_headers(request: &DownloadRequest, status: StatusCode) -> bool {
    if !matches!(
        status,
        StatusCode::FORBIDDEN | StatusCode::PRECONDITION_FAILED
    ) {
        return false;
    }
    !(request_has_header(request, "sec-fetch-mode")
        && request_has_header(request, "sec-fetch-dest"))
}

fn infer_sec_fetch_site(target_url: &str, referrer: Option<&str>) -> &'static str {
    let Some(referrer) = referrer else {
        return "none";
    };
    let (Ok(target), Ok(origin)) = (url::Url::parse(target_url), url::Url::parse(referrer)) else {
        return "cross-site";
    };
    if target.scheme() == origin.scheme()
        && target.host_str() == origin.host_str()
        && target.port_or_known_default() == origin.port_or_known_default()
    {
        return "same-origin";
    }
    if let (Some(target_host), Some(origin_host)) = (target.host_str(), origin.host_str()) {
        let same_site = target_host
            .rsplit('.')
            .take(2)
            .eq(origin_host.rsplit('.').take(2));
        if same_site {
            return "same-site";
        }
    }
    "cross-site"
}

fn infer_sec_fetch_dest_mode(
    target_url: &str,
    file_name: Option<&str>,
) -> (&'static str, &'static str) {
    let candidate = file_name
        .map(str::to_owned)
        .or_else(|| {
            url::Url::parse(target_url)
                .ok()
                .and_then(|parsed| parsed.path_segments()?.next_back().map(str::to_owned))
        })
        .unwrap_or_default()
        .to_ascii_lowercase();
    let ext = std::path::Path::new(&candidate)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default();
    match ext {
        "mp4" | "m4v" | "webm" | "mkv" | "mov" | "ts" | "m4s" | "m3u8" | "mpd" => {
            ("video", "no-cors")
        }
        "mp3" | "m4a" | "aac" | "flac" | "ogg" | "wav" | "opus" => ("audio", "no-cors"),
        _ => ("document", "navigate"),
    }
}

fn apply_browser_fallback_headers(
    mut builder: reqwest::RequestBuilder,
    request: &DownloadRequest,
    target_url: &str,
) -> reqwest::RequestBuilder {
    let fallback_referrer = request.referrer.as_deref().or_else(|| {
        request
            .source_page
            .as_ref()
            .map(|page| page.url.trim())
            .filter(|url| !url.is_empty())
    });
    if request.referrer.is_none()
        && let Some(referrer) = fallback_referrer
        && let Ok(mut parsed) = url::Url::parse(referrer)
    {
        parsed.set_fragment(None);
        builder = builder.header(REFERER, parsed.as_str());
    }
    if !request_has_header(request, "user-agent") || request_uses_legacy_default_agent(request) {
        builder = builder.header(USER_AGENT, BROWSER_FALLBACK_USER_AGENT);
    }
    if !request_has_header(request, "accept") {
        builder = builder.header(ACCEPT, "*/*");
    }
    if !request_has_header(request, "accept-language") {
        builder = builder.header(ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8");
    }
    let (dest, mode) = infer_sec_fetch_dest_mode(target_url, request.file_name.as_deref());
    if !request_has_header(request, "sec-fetch-dest") {
        builder = builder.header("Sec-Fetch-Dest", dest);
    }
    if !request_has_header(request, "sec-fetch-mode") {
        builder = builder.header("Sec-Fetch-Mode", mode);
    }
    if !request_has_header(request, "sec-fetch-site") {
        builder = builder.header(
            "Sec-Fetch-Site",
            infer_sec_fetch_site(target_url, fallback_referrer),
        );
    }
    if mode == "navigate" && !request_has_header(request, "sec-fetch-user") {
        builder = builder.header("Sec-Fetch-User", "?1");
    }
    builder
}

/// Publish a completed artifact without replacing a destination created after admission.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn move_final_no_replace(
    source: &Path,
    destination: &Path,
) -> Result<(), HttpDownloadError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let source_wide = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let destination_wide = destination
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    // SAFETY: Both nul-terminated UTF-16 buffers stay alive through the synchronous call;
    // zero flags prohibit MOVEFILE_REPLACE_EXISTING and cross-volume copying.
    if unsafe { MoveFileExW(source_wide.as_ptr(), destination_wide.as_ptr(), 0) } != 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    if matches!(error.raw_os_error(), Some(code) if code == ERROR_ALREADY_EXISTS as i32 || code == ERROR_FILE_EXISTS as i32)
    {
        Err(HttpDownloadError::DestinationExists(destination.to_owned()))
    } else {
        Err(HttpDownloadError::Io(error))
    }
}

#[cfg(not(windows))]
pub(crate) fn move_final_no_replace(
    source: &Path,
    destination: &Path,
) -> Result<(), HttpDownloadError> {
    std::fs::hard_link(source, destination).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            HttpDownloadError::DestinationExists(destination.to_owned())
        } else {
            HttpDownloadError::Io(error)
        }
    })?;
    std::fs::remove_file(source)?;
    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct HttpConnectionScope {
    pub generation: u64,
    pub route: String,
    pub certificate_invalid: bool,
    pub system_client: Option<uuid::Uuid>,
}

pub(crate) struct HttpOperationSession {
    correlation_id: uuid::Uuid,
    cookie_jar: std::sync::Mutex<cookie_jar::TemporaryCookieJar>,
    preferred_family: std::sync::Mutex<Option<family_fallback::AddressFamily>>,
}

impl HttpOperationSession {
    pub(crate) fn new(correlation_id: uuid::Uuid) -> Self {
        Self {
            correlation_id,
            cookie_jar: std::sync::Mutex::new(cookie_jar::TemporaryCookieJar::default()),
            preferred_family: std::sync::Mutex::new(None),
        }
    }

    fn preferred_family(&self) -> Option<family_fallback::AddressFamily> {
        self.preferred_family.lock().ok().and_then(|guard| *guard)
    }

    fn set_preferred_family(&self, family: family_fallback::AddressFamily) {
        if let Ok(mut guard) = self.preferred_family.lock() {
            *guard = Some(family);
        }
    }
}

#[derive(Clone)]
pub struct HttpDownloadClient {
    client: Client,
    stall_timeout: Duration,
    network_snapshot: NetworkOperationSnapshot,
    network_proxy_mode: NetworkProxyMode,
    network_proxy_source: &'static str,
    certificate_policy: DownloadCertificatePolicy,
    connection_scope: HttpConnectionScope,
    family_clients: std::sync::Arc<family_fallback::FamilyClientPool>,
    family_observations: std::sync::Arc<family_fallback::FamilyObservation>,
    operation_session: Option<std::sync::Arc<HttpOperationSession>>,
    #[cfg(test)]
    injected_artifact_fault: Option<InjectedArtifactFault>,
    #[cfg(test)]
    fixture_resolver: Option<std::sync::Arc<dyn reqwest::dns::Resolve>>,
    #[cfg(test)]
    fixture_errors: std::sync::Arc<[std::sync::atomic::AtomicU64; 2]>,
    #[cfg(test)]
    fixture_address_observer: Option<std::sync::Arc<connection_experiments::ref16::Observation>>,
}

impl HttpDownloadClient {
    pub fn new() -> Result<Self, HttpDownloadError> {
        Self::with_stall_timeout(DEFAULT_STALL_TIMEOUT)
    }

    pub fn with_stall_timeout(stall_timeout: Duration) -> Result<Self, HttpDownloadError> {
        let policy = NetworkPolicy::new(NetworkSettings::default())?;
        let snapshot = policy.snapshot()?;
        Self::with_stall_timeout_and_network_and_certificate(
            stall_timeout,
            &snapshot,
            DownloadCertificatePolicy::Strict,
        )
    }

    pub fn with_stall_timeout_and_network(
        stall_timeout: Duration,
        network: &NetworkOperationSnapshot,
    ) -> Result<Self, HttpDownloadError> {
        Self::with_stall_timeout_and_network_and_certificate(
            stall_timeout,
            network,
            DownloadCertificatePolicy::Strict,
        )
    }

    pub fn with_stall_timeout_and_network_and_certificate(
        stall_timeout: Duration,
        network: &NetworkOperationSnapshot,
        certificate_policy: DownloadCertificatePolicy,
    ) -> Result<Self, HttpDownloadError> {
        Self::build_for_snapshot(
            stall_timeout,
            network,
            certificate_policy,
            #[cfg(test)]
            None,
        )
    }

    fn build_for_snapshot(
        stall_timeout: Duration,
        network: &NetworkOperationSnapshot,
        certificate_policy: DownloadCertificatePolicy,
        #[cfg(test)] fixture_resolver: Option<std::sync::Arc<dyn reqwest::dns::Resolve>>,
    ) -> Result<Self, HttpDownloadError> {
        if stall_timeout.is_zero() {
            return Err(HttpDownloadError::InvalidStallTimeout);
        }
        // Keep the ordinary client fallback consistent with accepted request defaults.
        // Autoref (`.referer(true)`) must stay off: it rewrites the task's
        // explicit Referer on every redirect and would silently replace the
        // request context the task was accepted with. Redirects are followed
        // manually (bounded to MAX_REDIRECTS = 20) so host-scoped cookies and
        // cross-origin stripping remain strictly under our control.
        let family_observations =
            std::sync::Arc::new(family_fallback::FamilyObservation::default());
        #[cfg(test)]
        let inner_resolver = fixture_resolver.clone();
        #[cfg(not(test))]
        let inner_resolver: Option<std::sync::Arc<dyn reqwest::dns::Resolve>> = None;
        let resolver = std::sync::Arc::new(family_fallback::FamilyAwareResolver::new(
            inner_resolver,
            None,
            std::sync::Arc::clone(&family_observations),
        ));
        let builder = Client::builder()
            .user_agent(nxtools_core::DEFAULT_DOWNLOAD_USER_AGENT)
            // Use conventional HTTP/1.1 field names and tolerate quirky origin response headers.
            .http1_title_case_headers()
            .http1_ignore_invalid_headers_in_responses(true)
            .http1_allow_spaces_after_header_name_in_responses(true)
            .http1_allow_obsolete_multiline_headers_in_responses(true)
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .read_timeout(stall_timeout)
            .connect_timeout(stall_timeout)
            .danger_accept_invalid_certs(
                certificate_policy == DownloadCertificatePolicy::AcceptInvalid,
            )
            .dns_resolver(resolver);
        let client = network.build_client(builder)?;
        Ok(Self {
            client,
            stall_timeout,
            network_snapshot: network.clone(),
            network_proxy_mode: network.mode(),
            network_proxy_source: network.source(),
            certificate_policy,
            connection_scope: HttpConnectionScope {
                generation: 0,
                route: network.route_key(),
                certificate_invalid: certificate_policy == DownloadCertificatePolicy::AcceptInvalid,
                system_client: network.uses_system_proxy().then(uuid::Uuid::new_v4),
            },
            family_clients: std::sync::Arc::new(family_fallback::FamilyClientPool::default()),
            family_observations,
            operation_session: None,
            #[cfg(test)]
            injected_artifact_fault: None,
            #[cfg(test)]
            fixture_resolver,
            #[cfg(test)]
            fixture_errors: std::sync::Arc::new([
                std::sync::atomic::AtomicU64::new(0),
                std::sync::atomic::AtomicU64::new(0),
            ]),
            #[cfg(test)]
            fixture_address_observer: None,
        })
    }

    pub const fn network_proxy_mode(&self) -> NetworkProxyMode {
        self.network_proxy_mode
    }

    pub const fn network_proxy_source(&self) -> &'static str {
        self.network_proxy_source
    }

    pub const fn certificate_policy(&self) -> DownloadCertificatePolicy {
        self.certificate_policy
    }

    pub(crate) fn for_network_snapshot(
        &self,
        network: &NetworkOperationSnapshot,
        certificate_policy: DownloadCertificatePolicy,
    ) -> Result<Self, HttpDownloadError> {
        #[allow(unused_mut)]
        let mut rebuilt = Self::build_for_snapshot(
            self.stall_timeout,
            network,
            certificate_policy,
            #[cfg(test)]
            self.fixture_resolver.clone(),
        )?;
        #[cfg(test)]
        {
            rebuilt.injected_artifact_fault = self.injected_artifact_fault;
            rebuilt.fixture_errors = std::sync::Arc::clone(&self.fixture_errors);
        }
        Ok(rebuilt)
    }
    pub(crate) fn connection_scope(&self) -> HttpConnectionScope {
        self.connection_scope.clone()
    }

    pub(crate) fn with_policy_generation(mut self, generation: u64) -> Self {
        self.connection_scope.generation = generation;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_fixture_resolver(
        mut self,
        resolver: std::sync::Arc<dyn reqwest::dns::Resolve>,
    ) -> Self {
        self.fixture_resolver = Some(resolver);
        self.family_clients = std::sync::Arc::new(family_fallback::FamilyClientPool::default());
        self
    }

    #[allow(dead_code)]
    pub(crate) fn with_fresh_operation_session(mut self, correlation_id: uuid::Uuid) -> Self {
        self.operation_session = Some(std::sync::Arc::new(HttpOperationSession::new(
            correlation_id,
        )));
        self
    }

    pub(crate) fn resolve_operation_session(
        &self,
        correlation_id: Option<uuid::Uuid>,
    ) -> std::sync::Arc<HttpOperationSession> {
        match &self.operation_session {
            Some(session) => std::sync::Arc::clone(session),
            None => std::sync::Arc::new(HttpOperationSession::new(
                correlation_id.unwrap_or_else(uuid::Uuid::nil),
            )),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_error_counts(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering;
        (
            self.fixture_errors[0].load(Ordering::Acquire),
            self.fixture_errors[1].load(Ordering::Acquire),
        )
    }

    fn observe_response(
        &self,
        response: &Response,
        final_url: &Url,
        response_ms: u64,
    ) -> DownloadServerObservation {
        let effective_mode = self
            .network_snapshot
            .resolve_route_for_url(final_url)
            .mode();
        DownloadServerObservation {
            host: final_url.host_str().expect("HTTP response host").to_owned(),
            peer_ip: response.remote_addr().map(|peer| peer.ip()),
            route_kind: match effective_mode {
                NetworkProxyMode::Direct => DownloadRouteKind::Direct,
                NetworkProxyMode::ManualHttp | NetworkProxyMode::ManualSocks5 => {
                    DownloadRouteKind::ManualProxy
                }
                NetworkProxyMode::System => DownloadRouteKind::SystemPolicy,
            },
            response_ms,
        }
    }

    pub async fn probe(
        &self,
        request: &DownloadRequest,
    ) -> Result<DownloadProbe, HttpDownloadError> {
        self.probe_timed(request).await.map(|(probe, _)| probe)
    }

    /// Probes the resource and reports per-stage latency so a slow probe can be
    /// attributed to HEAD, the Range GET, the fallback GET or manifest parsing.
    pub(crate) async fn probe_timed(
        &self,
        request: &DownloadRequest,
    ) -> Result<(DownloadProbe, ProbeTimings), HttpDownloadError> {
        request.validate()?;
        let probe_started = Instant::now();
        let mut timings = ProbeTimings::default();
        let session = self.resolve_operation_session(None);
        self.network_snapshot
            .prewarm_system_proxy(&request.source_url)
            .await;

        // Start both methods on the same immutable routed client. Once usable headers arrive,
        // collect complementary metadata for a bounded grace period (including HEAD-only names).
        // Dropping an overdue companion cancels it; no detached response can mutate accepted state.
        // A failed first response still waits for the other attempt before the original GET fallback.
        let head_future = async {
            let started = Instant::now();
            let result = self
                .probe_attempt(Method::HEAD, request, false, &session)
                .await;
            (result, started.elapsed().as_millis() as u64)
        };
        let ranged_future = async {
            let started = Instant::now();
            let result = self
                .probe_attempt(Method::GET, request, true, &session)
                .await;
            (result, started.elapsed().as_millis() as u64)
        };
        tokio::pin!(head_future, ranged_future);
        let (head_result, ranged_result) = tokio::select! {
            head = &mut head_future => {
                let ranged = if head.0.as_ref().is_ok_and(|(resp, url)| usable_probe_response(resp, url)) {
                    tokio::time::timeout(PROBE_COMPANION_GRACE, &mut ranged_future).await.ok()
                } else { Some(ranged_future.await) };
                (Some(head), ranged)
            },
            ranged = &mut ranged_future => {
                let head = if ranged.0.as_ref().is_ok_and(|(resp, url)| usable_probe_response(resp, url)) {
                    tokio::time::timeout(PROBE_COMPANION_GRACE, &mut head_future).await.ok()
                } else { Some(head_future.await) };
                (head, Some(ranged))
            },
        };
        timings.head_companion_skipped = head_result.is_none();
        timings.range_companion_skipped = ranged_result.is_none();
        let head = match head_result {
            Some((result, elapsed_ms)) => {
                timings.head_ms = Some(elapsed_ms);
                match result {
                    Ok((response, url)) if response.status().is_success() => Some((response, url)),
                    _ => None,
                }
            }
            None => None,
        };
        let ranged_probe_timed_out = ranged_result.is_none();
        let mut ranged_failure = None;
        let ranged = match ranged_result {
            Some((result, elapsed_ms)) => {
                timings.range_ms = Some(elapsed_ms);
                match result {
                    Ok((response, url)) if response.status().is_success() => Some((response, url)),
                    Ok((response, _)) => {
                        ranged_failure =
                            Some(HttpDownloadError::Status(response.status().as_u16()));
                        None
                    }
                    Err(error) => {
                        ranged_failure = Some(error);
                        None
                    }
                }
            }
            None => None,
        };
        let fallback = if head.is_none() && ranged.is_none() {
            let started = Instant::now();
            let result = self
                .probe_attempt(Method::GET, request, false, &session)
                .await;
            timings.fallback_ms = Some(started.elapsed().as_millis() as u64);
            match result {
                Ok((response, url)) if response.status().is_success() => Some((response, url)),
                Ok((response, _)) => {
                    ranged_failure = Some(HttpDownloadError::Status(response.status().as_u16()));
                    None
                }
                Err(error) => {
                    ranged_failure = Some(error);
                    None
                }
            }
        } else {
            None
        };
        if head.is_none() && ranged.is_none() && fallback.is_none() {
            return Err(ranged_failure
                .unwrap_or(HttpDownloadError::Status(StatusCode::BAD_GATEWAY.as_u16())));
        }
        let range_confirmed = ranged
            .as_ref()
            .is_some_and(|(response, _)| valid_probe_range(response));
        let range_metadata = ranged
            .as_ref()
            .map(|(response, _)| ProbeMetadata::from_response(response));
        let fallback_metadata = fallback
            .as_ref()
            .map(|(response, _)| ProbeMetadata::from_response(response));
        let head_metadata = head
            .as_ref()
            .map(|(response, _)| ProbeMetadata::from_response(response));
        // When the companion Range GET exceeded the grace window (rather than returning 200 or an
        // explicit error), honor an explicit HEAD `Accept-Ranges: bytes` + non-zero Content-Length
        // instead of silently downgrading to non-resumable single-stream.
        let head_advertises_ranges = ranged_probe_timed_out
            && head_metadata.as_ref().is_some_and(|meta| {
                meta.advertises_ranges
                    && !meta.denies_ranges
                    && !meta.has_content_encoding
                    && meta.content_length.is_some_and(|length| length > 0)
            });
        let metadata = [head_metadata, range_metadata, fallback_metadata]
            .into_iter()
            .flatten()
            .reduce(ProbeMetadata::merge)
            .expect("probe metadata");
        let (response, probed_url) = ranged
            .as_ref()
            .or(fallback.as_ref())
            .or(head.as_ref())
            .expect("probe response");
        let response_ms = if ranged.is_some() {
            timings.range_ms
        } else if fallback.is_some() {
            timings.fallback_ms
        } else {
            timings.head_ms
        }
        .expect("selected response timing");
        let mut server_observation = self.observe_response(response, probed_url, response_ms);
        let probed_url = probed_url.clone();
        let manifest_started = Instant::now();
        let (final_url, media) = if is_hls_candidate(&probed_url, metadata.content_type.as_deref())
        {
            let (manifest_url, hls, observation) =
                self.probe_hls_manifest(request, &session).await?;
            server_observation = observation;
            timings.manifest_ms = Some(manifest_started.elapsed().as_millis() as u64);
            (manifest_url, Some(DownloadMediaProbe::Hls(hls)))
        } else if is_dash_candidate(&probed_url, metadata.content_type.as_deref()) {
            let (manifest_url, dash, observation) =
                self.probe_dash_manifest(request, &session).await?;
            server_observation = observation;
            timings.manifest_ms = Some(manifest_started.elapsed().as_millis() as u64);
            (manifest_url, Some(DownloadMediaProbe::Dash(dash)))
        } else {
            (probed_url, None)
        };

        let has_content_encoding = metadata.has_content_encoding;
        let supports_ranges = !has_content_encoding && (range_confirmed || head_advertises_ranges);
        let total_bytes = if has_content_encoding {
            None
        } else {
            metadata.total_bytes(supports_ranges)
        };

        let probe = DownloadProbe {
            final_url: final_url.to_string(),
            file_name: Some(resolve_file_name(
                metadata.content_disposition.as_deref(),
                &final_url,
            )),
            total_bytes,
            supports_ranges,
            content_type: metadata.content_type,
            validator: ResourceValidator {
                etag: metadata.etag,
                last_modified: metadata.last_modified,
            },
            media,
            resolution: None,
            server_observation: Some(server_observation),
        };
        match probe.media.as_ref() {
            Some(DownloadMediaProbe::Hls(_)) => {
                validate_hls_probe_size(&probe).map_err(map_hls_probe_error)?;
            }
            Some(DownloadMediaProbe::Dash(_)) => {
                validate_dash_probe_size(&probe).map_err(map_dash_error)?;
            }
            None => {}
        }
        timings.total_ms = probe_started.elapsed().as_millis() as u64;
        Ok((probe, timings))
    }

    async fn probe_dash_manifest(
        &self,
        request: &DownloadRequest,
        session: &HttpOperationSession,
    ) -> Result<(url::Url, crate::DashProbe, DownloadServerObservation), HttpDownloadError> {
        let started = Instant::now();
        let (mut response, final_url) = self
            .send_with_session(Method::GET, request, false, session)
            .await?;
        let observation =
            self.observe_response(&response, &final_url, started.elapsed().as_millis() as u64);
        if !response.status().is_success() {
            return Err(HttpDownloadError::Status(response.status().as_u16()));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_DASH_MANIFEST_BYTES as u64)
        {
            return Err(HttpDownloadError::DashManifestTooLarge);
        }
        if final_url.as_str().len() > MAX_DASH_URL_BYTES {
            return Err(HttpDownloadError::DashMetadataTooLarge);
        }
        let mut manifest = Vec::with_capacity(
            response
                .content_length()
                .unwrap_or(4096)
                .min(MAX_DASH_MANIFEST_BYTES as u64) as usize,
        );
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| self.client_error(error))?
        {
            if manifest.len().saturating_add(chunk.len()) > MAX_DASH_MANIFEST_BYTES {
                return Err(HttpDownloadError::DashManifestTooLarge);
            }
            manifest.extend_from_slice(&chunk);
        }
        let dash = parse_dash_manifest(&final_url, &manifest)
            .map_err(map_dash_error)?
            .probe();
        Ok((final_url, dash, observation))
    }

    pub(crate) async fn load_dash_manifest(
        &self,
        request: &DownloadRequest,
        manifest_url: &str,
    ) -> Result<(crate::dash::DashManifest, DownloadServerObservation), HttpDownloadError> {
        let mut manifest_request = request.clone();
        manifest_request.source_url = manifest_url.to_owned();
        manifest_request.media = None;
        manifest_request.validate()?;
        let session = self.resolve_operation_session(None);
        self.network_snapshot
            .prewarm_system_proxy(&request.source_url)
            .await;
        let started = Instant::now();
        let (mut response, final_url) = self
            .send_with_session(Method::GET, &manifest_request, false, &session)
            .await?;
        let observation =
            self.observe_response(&response, &final_url, started.elapsed().as_millis() as u64);
        if !response.status().is_success() {
            return Err(HttpDownloadError::Status(response.status().as_u16()));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_DASH_MANIFEST_BYTES as u64)
        {
            return Err(HttpDownloadError::DashManifestTooLarge);
        }
        if final_url.as_str().len() > MAX_DASH_URL_BYTES {
            return Err(HttpDownloadError::DashMetadataTooLarge);
        }
        let mut manifest = Vec::with_capacity(
            response
                .content_length()
                .unwrap_or(4096)
                .min(MAX_DASH_MANIFEST_BYTES as u64) as usize,
        );
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| self.client_error(error))?
        {
            if manifest.len().saturating_add(chunk.len()) > MAX_DASH_MANIFEST_BYTES {
                return Err(HttpDownloadError::DashManifestTooLarge);
            }
            manifest.extend_from_slice(&chunk);
        }
        let manifest = parse_dash_manifest(&final_url, &manifest).map_err(map_dash_error)?;
        Ok((manifest, observation))
    }

    async fn probe_hls_manifest(
        &self,
        request: &DownloadRequest,
        session: &HttpOperationSession,
    ) -> Result<(url::Url, crate::HlsProbe, DownloadServerObservation), HttpDownloadError> {
        let started = Instant::now();
        let (mut response, final_url) = self
            .send_with_session(Method::GET, request, false, session)
            .await?;
        let observation =
            self.observe_response(&response, &final_url, started.elapsed().as_millis() as u64);
        if !response.status().is_success() {
            return Err(HttpDownloadError::Status(response.status().as_u16()));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_HLS_MANIFEST_BYTES as u64)
        {
            return Err(HttpDownloadError::HlsManifestTooLarge);
        }
        if final_url.as_str().len() > MAX_HLS_VARIANT_URL_BYTES {
            return Err(HttpDownloadError::HlsMetadataTooLarge);
        }
        let mut manifest = Vec::with_capacity(
            response
                .content_length()
                .unwrap_or(4096)
                .min(MAX_HLS_MANIFEST_BYTES as u64) as usize,
        );
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| self.client_error(error))?
        {
            if manifest.len().saturating_add(chunk.len()) > MAX_HLS_MANIFEST_BYTES {
                return Err(HttpDownloadError::HlsManifestTooLarge);
            }
            manifest.extend_from_slice(&chunk);
        }
        let hls = parse_hls_probe(&final_url, &manifest).map_err(map_hls_probe_error)?;
        Ok((final_url, hls, observation))
    }

    pub(crate) async fn load_hls_media_playlist(
        &self,
        request: &DownloadRequest,
        playlist_url: &str,
    ) -> Result<(HlsMediaPlaylist, DownloadServerObservation), HttpDownloadError> {
        let mut playlist_request = request.clone();
        playlist_request.source_url = playlist_url.to_owned();
        playlist_request.media = None;
        playlist_request.validate()?;
        let session = self.resolve_operation_session(None);
        self.network_snapshot
            .prewarm_system_proxy(&request.source_url)
            .await;
        let started = Instant::now();
        let (mut response, final_url) = self
            .send_with_session(Method::GET, &playlist_request, false, &session)
            .await?;
        let observation =
            self.observe_response(&response, &final_url, started.elapsed().as_millis() as u64);
        if !response.status().is_success() {
            return Err(HttpDownloadError::Status(response.status().as_u16()));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_HLS_MANIFEST_BYTES as u64)
        {
            return Err(HttpDownloadError::HlsManifestTooLarge);
        }
        if final_url.as_str().len() > MAX_HLS_VARIANT_URL_BYTES {
            return Err(HttpDownloadError::HlsMetadataTooLarge);
        }
        let mut manifest = Vec::with_capacity(
            response
                .content_length()
                .unwrap_or(4096)
                .min(MAX_HLS_MANIFEST_BYTES as u64) as usize,
        );
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| self.client_error(error))?
        {
            if manifest.len().saturating_add(chunk.len()) > MAX_HLS_MANIFEST_BYTES {
                return Err(HttpDownloadError::HlsManifestTooLarge);
            }
            manifest.extend_from_slice(&chunk);
        }
        let playlist =
            parse_hls_media_playlist(&final_url, &manifest).map_err(map_hls_probe_error)?;
        Ok((playlist, observation))
    }

    pub(crate) async fn download_hls_segment<F>(
        &self,
        request: &DownloadRequest,
        segment_url: &str,
        staging_path: &PathBuf,
        control: &DownloadTransferControl,
        on_progress: F,
    ) -> Result<HlsSegmentDownloadOutcome, HttpDownloadError>
    where
        F: FnMut(u64),
    {
        self.download_hls_resource(
            request,
            segment_url,
            None,
            staging_path,
            control,
            on_progress,
        )
        .await
    }

    pub(crate) async fn download_hls_resource<F>(
        &self,
        request: &DownloadRequest,
        resource_url: &str,
        byte_range: Option<crate::hls::HlsByteRange>,
        staging_path: &PathBuf,
        control: &DownloadTransferControl,
        mut on_progress: F,
    ) -> Result<HlsSegmentDownloadOutcome, HttpDownloadError>
    where
        F: FnMut(u64),
    {
        let mut resource_request = request.clone();
        resource_request.source_url = resource_url.to_owned();
        resource_request.media = None;
        resource_request.validate()?;
        remove_file_if_exists(staging_path).await?;
        let mut directives = control.subscribe();
        match *directives.borrow() {
            TransferDirective::Running => {}
            TransferDirective::Pause => return Ok(HlsSegmentDownloadOutcome::Paused),
            TransferDirective::Cancel => return Ok(HlsSegmentDownloadOutcome::Cancelled),
        }
        let _active_transfer = control.statistics.worker();
        let session = self.resolve_operation_session(None);
        self.network_snapshot
            .prewarm_system_proxy(&request.source_url)
            .await;
        let mut response = {
            let response_request = async {
                match byte_range {
                    Some(range) => {
                        let end_byte = range
                            .offset
                            .checked_add(range.length.saturating_sub(1))
                            .ok_or(HttpDownloadError::LengthOverflow)?;
                        self.send_range_with_session(
                            &resource_request,
                            resource_url,
                            range.offset,
                            end_byte,
                            &ResourceValidator::default(),
                            false,
                            &session,
                        )
                        .await
                        .map(|(resp, _)| resp)
                    }
                    None => self
                        .send_with_session(Method::GET, &resource_request, false, &session)
                        .await
                        .map(|(resp, _)| resp),
                }
            };
            tokio::pin!(response_request);
            tokio::select! {
                biased;
                changed = directives.changed() => {
                    let _ = changed;
                    return Ok(match *directives.borrow() {
                        TransferDirective::Cancel => HlsSegmentDownloadOutcome::Cancelled,
                        TransferDirective::Pause | TransferDirective::Running => HlsSegmentDownloadOutcome::Paused,
                    });
                }
                result = &mut response_request => result?,
                _ = tokio::time::sleep(self.stall_timeout) => {
                    return Err(HttpDownloadError::Stalled {
                        timeout_ms: duration_millis(self.stall_timeout),
                    });
                }
            }
        };
        let status = response.status();
        if !status.is_success() {
            return Err(HttpDownloadError::Status(status.as_u16()));
        }
        let mut skip_prefix = match (byte_range, status) {
            (Some(range), StatusCode::PARTIAL_CONTENT) => {
                if let Some(raw_content_range) = response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok())
                {
                    let (actual_start, actual_end, _) = parse_content_range(raw_content_range)
                        .ok_or_else(|| {
                            HttpDownloadError::MalformedContentRange(raw_content_range.to_owned())
                        })?;
                    let expected_end = range.offset + range.length - 1;
                    if actual_start != range.offset || actual_end != expected_end {
                        return Err(HttpDownloadError::ContentRangeMismatch {
                            expected_start: range.offset,
                            expected_end,
                            expected_total: actual_end + 1,
                            actual_start,
                            actual_end,
                            actual_total: actual_end + 1,
                        });
                    }
                }
                0_u64
            }
            (Some(range), _) => range.offset,
            (None, _) => 0_u64,
        };
        let target_bytes = byte_range.map(|range| range.length);
        let mut output = tokio::io::BufWriter::with_capacity(
            256 * 1024,
            tokio::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(staging_path)
                .await?,
        );
        let mut downloaded_bytes = 0_u64;
        loop {
            if target_bytes.is_some_and(|expected| downloaded_bytes >= expected) {
                break;
            }
            let next_chunk = response.chunk();
            tokio::pin!(next_chunk);
            let chunk = tokio::select! {
                biased;
                changed = directives.changed() => {
                    let _ = changed;
                    drop(output);
                    remove_file_if_exists(staging_path).await?;
                    return Ok(match *directives.borrow() {
                        TransferDirective::Cancel => HlsSegmentDownloadOutcome::Cancelled,
                        TransferDirective::Pause | TransferDirective::Running => HlsSegmentDownloadOutcome::Paused,
                    });
                }
                result = &mut next_chunk => result.map_err(|error| self.client_error(error))?,
                _ = tokio::time::sleep(self.stall_timeout) => {
                    drop(output);
                    remove_file_if_exists(staging_path).await?;
                    return Err(HttpDownloadError::Stalled {
                        timeout_ms: duration_millis(self.stall_timeout),
                    });
                }
            };
            let Some(chunk) = chunk else {
                break;
            };
            let mut slice = chunk.as_ref();
            if skip_prefix > 0 {
                let to_skip =
                    usize::try_from(skip_prefix.min(slice.len() as u64)).unwrap_or(slice.len());
                skip_prefix -= to_skip as u64;
                slice = &slice[to_skip..];
                if slice.is_empty() {
                    continue;
                }
            }
            if let Some(expected) = target_bytes {
                let remaining = expected.saturating_sub(downloaded_bytes);
                let keep =
                    usize::try_from(remaining.min(slice.len() as u64)).unwrap_or(slice.len());
                slice = &slice[..keep];
            }
            if slice.is_empty() {
                continue;
            }
            let slice_len =
                u64::try_from(slice.len()).map_err(|_| HttpDownloadError::LengthOverflow)?;
            let bandwidth = control.acquire_bandwidth(slice_len);
            tokio::pin!(bandwidth);
            tokio::select! {
                biased;
                changed = directives.changed() => {
                    let _ = changed;
                    drop(output);
                    remove_file_if_exists(staging_path).await?;
                    return Ok(match *directives.borrow() {
                        TransferDirective::Cancel => HlsSegmentDownloadOutcome::Cancelled,
                        TransferDirective::Pause | TransferDirective::Running => {
                            HlsSegmentDownloadOutcome::Paused
                        }
                    });
                }
                () = &mut bandwidth => {}
            }
            output.write_all(slice).await?;
            control.statistics.add_bytes(slice_len);
            // Flush per chunk: cancellation and checkpoint cleanup observe the
            // staging file on disk, so buffered bytes must reach the filesystem
            // as they arrive rather than waiting for segment completion.
            output.flush().await?;
            downloaded_bytes = downloaded_bytes
                .checked_add(slice_len)
                .ok_or(HttpDownloadError::LengthOverflow)?;
            on_progress(downloaded_bytes);
        }
        if let Some(expected) = target_bytes
            && downloaded_bytes != expected
        {
            drop(output);
            remove_file_if_exists(staging_path).await?;
            return Err(HttpDownloadError::LengthMismatch {
                expected_bytes: expected,
                downloaded_bytes,
            });
        }
        if downloaded_bytes == 0 {
            drop(output);
            remove_file_if_exists(staging_path).await?;
            return Err(HttpDownloadError::EmptyHlsSegment);
        }
        sync_buffered_file_output(&mut output).await?;
        Ok(HlsSegmentDownloadOutcome::Completed { downloaded_bytes })
    }

    pub(crate) async fn fetch_hls_aes128_key(
        &self,
        request: &DownloadRequest,
        key_url: &str,
        control: &DownloadTransferControl,
    ) -> Result<HlsKeyFetchOutcome, HttpDownloadError> {
        let mut key_request = request.clone();
        key_request.source_url = key_url.to_owned();
        key_request.media = None;
        key_request.validate()?;
        let mut directives = control.subscribe();
        match *directives.borrow() {
            TransferDirective::Running => {}
            TransferDirective::Pause => return Ok(HlsKeyFetchOutcome::Paused),
            TransferDirective::Cancel => return Ok(HlsKeyFetchOutcome::Cancelled),
        }
        let session = self.resolve_operation_session(None);
        self.network_snapshot
            .prewarm_system_proxy(&request.source_url)
            .await;
        let response_request = self.send_with_session(Method::GET, &key_request, false, &session);
        tokio::pin!(response_request);
        let (mut response, _) = tokio::select! {
            biased;
            changed = directives.changed() => {
                let _ = changed;
                return Ok(match *directives.borrow() {
                    TransferDirective::Cancel => HlsKeyFetchOutcome::Cancelled,
                    TransferDirective::Pause | TransferDirective::Running => HlsKeyFetchOutcome::Paused,
                });
            }
            result = &mut response_request => result?,
            _ = tokio::time::sleep(self.stall_timeout) => {
                return Err(HttpDownloadError::Stalled {
                    timeout_ms: duration_millis(self.stall_timeout),
                });
            }
        };
        if !response.status().is_success() {
            return Err(HttpDownloadError::Status(response.status().as_u16()));
        }
        if response.content_length().is_some_and(|length| length != 16) {
            return Err(HttpDownloadError::InvalidHlsKeyLength {
                actual_bytes: response.content_length().unwrap_or_default(),
            });
        }
        let mut key = Vec::with_capacity(16);
        loop {
            let next_chunk = response.chunk();
            tokio::pin!(next_chunk);
            let chunk = tokio::select! {
                biased;
                changed = directives.changed() => {
                    let _ = changed;
                    return Ok(match *directives.borrow() {
                        TransferDirective::Cancel => HlsKeyFetchOutcome::Cancelled,
                        TransferDirective::Pause | TransferDirective::Running => HlsKeyFetchOutcome::Paused,
                    });
                }
                result = &mut next_chunk => result.map_err(|error| self.client_error(error))?,
                _ = tokio::time::sleep(self.stall_timeout) => {
                    return Err(HttpDownloadError::Stalled {
                        timeout_ms: duration_millis(self.stall_timeout),
                    });
                }
            };
            let Some(chunk) = chunk else {
                break;
            };
            if key.len().saturating_add(chunk.len()) > 16 {
                return Err(HttpDownloadError::InvalidHlsKeyLength {
                    actual_bytes: u64::try_from(key.len().saturating_add(chunk.len()))
                        .unwrap_or(u64::MAX),
                });
            }
            let chunk_len =
                u64::try_from(chunk.len()).map_err(|_| HttpDownloadError::LengthOverflow)?;
            let bandwidth = control.acquire_bandwidth(chunk_len);
            tokio::pin!(bandwidth);
            tokio::select! {
                biased;
                changed = directives.changed() => {
                    let _ = changed;
                    return Ok(match *directives.borrow() {
                        TransferDirective::Cancel => HlsKeyFetchOutcome::Cancelled,
                        TransferDirective::Pause | TransferDirective::Running => HlsKeyFetchOutcome::Paused,
                    });
                }
                () = &mut bandwidth => {}
            }
            key.extend_from_slice(&chunk);
        }
        let actual_bytes = u64::try_from(key.len()).unwrap_or(u64::MAX);
        let key = <[u8; 16]>::try_from(key)
            .map_err(|_| HttpDownloadError::InvalidHlsKeyLength { actual_bytes })?;
        Ok(HlsKeyFetchOutcome::Loaded(key))
    }

    pub async fn download<F>(
        &self,
        request: &DownloadRequest,
        probe: &DownloadProbe,
        task_id: DownloadTaskId,
        control: &DownloadTransferControl,
        mut on_progress: F,
    ) -> Result<DownloadTransferOutcome, HttpDownloadError>
    where
        F: FnMut(DownloadTransferProgress),
    {
        match self
            .prepare_download(request, probe, task_id, control, None, &mut on_progress)
            .await?
        {
            PreparedDownloadOutcome::Ready(ready) => {
                let final_path = ready.final_path.clone();
                let downloaded_bytes = ready.downloaded_bytes;
                self.commit_prepared(ready).await?;
                Ok(DownloadTransferOutcome::Completed {
                    final_path,
                    downloaded_bytes,
                })
            }
            PreparedDownloadOutcome::Paused {
                temporary_path,
                downloaded_bytes,
            } => Ok(DownloadTransferOutcome::Paused {
                temporary_path,
                downloaded_bytes,
            }),
            PreparedDownloadOutcome::Cancelled { downloaded_bytes } => {
                Ok(DownloadTransferOutcome::Cancelled { downloaded_bytes })
            }
        }
    }

    pub async fn download_segment<F>(
        &self,
        transfer: DownloadSegmentTransferRequest<'_>,
        on_progress: F,
    ) -> Result<DownloadSegmentTransferOutcome, HttpDownloadError>
    where
        F: FnMut(DownloadSegmentTransferProgress),
    {
        use crate::engine::segment_planner::SegmentPlanner;
        use segmented::{SegmentReceiveOutcome, SegmentReceiveState};
        transfer.request.validate()?;
        transfer
            .probe
            .total_bytes
            .ok_or(HttpDownloadError::SegmentedTransferNeedsKnownLength)?;
        let segment = transfer.segment;
        let mut planner = SegmentPlanner::new(std::slice::from_ref(segment), Duration::ZERO);
        let Some(assignment) = planner.assign(0, None) else {
            return Ok(DownloadSegmentTransferOutcome::Completed {
                downloaded_bytes: segment.downloaded_bytes(),
            });
        };
        let state = SegmentReceiveState::new(planner);
        let outcome = self
            .download_planned_segment(transfer, assignment, &state, 0, on_progress)
            .await?;
        let downloaded_bytes = state.lock()?.segments()[0].cursor - segment.start_byte();
        Ok(match outcome {
            SegmentReceiveOutcome::Completed { .. } => {
                DownloadSegmentTransferOutcome::Completed { downloaded_bytes }
            }
            SegmentReceiveOutcome::Paused => {
                DownloadSegmentTransferOutcome::Paused { downloaded_bytes }
            }
            SegmentReceiveOutcome::Cancelled | SegmentReceiveOutcome::Stopped => {
                DownloadSegmentTransferOutcome::Cancelled { downloaded_bytes }
            }
            SegmentReceiveOutcome::Lost | SegmentReceiveOutcome::Rebalanced => {
                DownloadSegmentTransferOutcome::Rebalanced { downloaded_bytes }
            }
        })
    }

    pub(crate) async fn prepare_download<F>(
        &self,
        request: &DownloadRequest,
        probe: &DownloadProbe,
        task_id: DownloadTaskId,
        control: &DownloadTransferControl,
        existing_temporary_path: Option<&Path>,
        mut on_progress: F,
    ) -> Result<PreparedDownloadOutcome, HttpDownloadError>
    where
        F: FnMut(DownloadTransferProgress),
    {
        let mut directives = control.subscribe();
        let initial_directive = *directives.borrow_and_update();
        request.validate()?;
        let (derived_temporary, final_path) = Self::artifact_paths(request, probe, task_id)?;
        let temporary_path = existing_temporary_path.map_or(derived_temporary, Path::to_path_buf);
        match initial_directive {
            TransferDirective::Running => {}
            TransferDirective::Pause => {
                return Ok(PreparedDownloadOutcome::Paused {
                    temporary_path,
                    downloaded_bytes: 0,
                });
            }
            TransferDirective::Cancel => {
                remove_file_if_exists(&temporary_path).await?;
                return Ok(PreparedDownloadOutcome::Cancelled {
                    downloaded_bytes: 0,
                });
            }
        }
        #[cfg(test)]
        if let Some(fault) = self.injected_artifact_fault {
            return Err(HttpDownloadError::Artifact(SegmentedArtifactError::Io(
                fault.into_io_error(),
            )));
        }
        tokio::fs::create_dir_all(&request.save_directory).await?;

        if tokio::fs::try_exists(&final_path).await? {
            return Err(HttpDownloadError::DestinationExists(final_path));
        }
        let mut output = tokio::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&temporary_path)
            .await?;

        let prepared_directive = *directives.borrow_and_update();
        match prepared_directive {
            TransferDirective::Running => {}
            TransferDirective::Pause => {
                sync_file_output(&mut output).await?;
                return Ok(PreparedDownloadOutcome::Paused {
                    temporary_path,
                    downloaded_bytes: 0,
                });
            }
            TransferDirective::Cancel => {
                drop(output);
                remove_file_if_exists(&temporary_path).await?;
                return Ok(PreparedDownloadOutcome::Cancelled {
                    downloaded_bytes: 0,
                });
            }
        }
        let _active_transfer = control.statistics.worker();
        let session = self.resolve_operation_session(Some(*task_id.as_uuid()));
        let response_request = self.send_with_session(Method::GET, request, false, &session);
        tokio::pin!(response_request);
        let (mut response, _) = tokio::select! {
            biased;
            changed = directives.changed() => {
                let _ = changed;
                let directive = *directives.borrow();
                match directive {
                    TransferDirective::Running => response_request.await?,
                    TransferDirective::Pause => {
                        sync_file_output(&mut output).await?;
                        return Ok(PreparedDownloadOutcome::Paused {
                            temporary_path,
                            downloaded_bytes: 0,
                        });
                    }
                    TransferDirective::Cancel => {
                        drop(output);
                        remove_file_if_exists(&temporary_path).await?;
                        return Ok(PreparedDownloadOutcome::Cancelled {
                            downloaded_bytes: 0,
                        });
                    }
                }
            }
            result = &mut response_request => result?,
            _ = tokio::time::sleep(self.stall_timeout) => {
                return Err(HttpDownloadError::Stalled {
                    timeout_ms: duration_millis(self.stall_timeout),
                });
            }
        };
        if !response.status().is_success() {
            return Err(HttpDownloadError::Status(response.status().as_u16()));
        }
        // This GET starts at zero; its representation may differ from the earlier probe.
        let encoding_chain = content_encoding::parse_encoding_chain(response.headers())?;
        let is_compressed = !encoding_chain.is_empty();
        let encoding_label = content_encoding::format_encoding_chain(&encoding_chain);
        let expected_wire_bytes = response.content_length();
        let reported_total_bytes = if is_compressed {
            None
        } else {
            expected_wire_bytes
        };
        let mut decoder = content_encoding::BodyDecoder::new(&encoding_chain)?;
        let mut content_guard = web_page::ContentGuard::new(request, probe, &response, true)
            .inspect_err(|error| {
                if matches!(error, HttpDownloadError::UnexpectedWebPage) {
                    warn!(
                        event = "download.guard.rejected_truncated_or_error",
                        correlation_id = %session.correlation_id,
                        ?task_id,
                        reason = "unexpected_content_type",
                        "rejected non-binary error payload before body read"
                    );
                }
            })?;
        let mut wire_bytes_received = 0_u64;
        let mut downloaded_bytes = 0_u64;
        let mut scratch = if is_compressed {
            vec![0_u8; content_encoding::DECODE_SCRATCH_BYTES]
        } else {
            Vec::new()
        };
        loop {
            let directive = *directives.borrow();
            match directive {
                TransferDirective::Running => {}
                TransferDirective::Pause => {
                    sync_file_output(&mut output).await?;
                    return Ok(PreparedDownloadOutcome::Paused {
                        temporary_path,
                        downloaded_bytes,
                    });
                }
                TransferDirective::Cancel => {
                    drop(output);
                    remove_file_if_exists(&temporary_path).await?;
                    return Ok(PreparedDownloadOutcome::Cancelled { downloaded_bytes });
                }
            }

            tokio::select! {
                biased;
                changed = directives.changed() => {
                    if changed.is_err() {
                        continue;
                    }
                }
                _ = tokio::time::sleep(self.stall_timeout) => {
                    return Err(HttpDownloadError::Stalled {
                        timeout_ms: duration_millis(self.stall_timeout),
                    });
                }
                chunk = response.chunk() => {
                    let chunk = chunk.map_err(|error| self.client_error(error))?;
                    let ended = chunk.is_none();
                    let bytes = chunk.as_deref().unwrap_or_default();
                    let wire_len = u64::try_from(bytes.len())
                        .map_err(|_| HttpDownloadError::LengthOverflow)?;
                    wire_bytes_received = wire_bytes_received
                        .checked_add(wire_len)
                        .ok_or(HttpDownloadError::LengthOverflow)?;

                    if !is_compressed {
                        let (prefix, consumed) =
                            content_guard.accept(bytes, ended).inspect_err(|error| {
                                if matches!(error, HttpDownloadError::UnexpectedWebPage) {
                                    warn!(
                                        event = "download.guard.rejected_truncated_or_error",
                                        correlation_id = %session.correlation_id,
                                        ?task_id,
                                        reason = "unexpected_error_payload_prefix",
                                        "rejected tiny error or web page payload"
                                    );
                                }
                            })?;
                        for piece in [prefix.as_slice(), &bytes[consumed..]] {
                            if piece.is_empty() { continue; }
                            let bandwidth = control.acquire_bandwidth(piece.len() as u64);
                            tokio::pin!(bandwidth);
                            tokio::select! {
                                biased;
                                changed = directives.changed() => {
                                    let _ = changed;
                                    let directive = *directives.borrow();
                                    match directive {
                                        TransferDirective::Running => bandwidth.await,
                                        TransferDirective::Pause => {
                                            sync_file_output(&mut output).await?;
                                            return Ok(PreparedDownloadOutcome::Paused {
                                                temporary_path,
                                                downloaded_bytes,
                                            });
                                        }
                                        TransferDirective::Cancel => {
                                            drop(output);
                                            remove_file_if_exists(&temporary_path).await?;
                                            return Ok(PreparedDownloadOutcome::Cancelled {
                                                downloaded_bytes,
                                            });
                                        }
                                    }
                                }
                                () = &mut bandwidth => {}
                            }
                            output.write_all(piece).await?;
                            control.statistics.add_bytes(piece.len() as u64);
                            downloaded_bytes = downloaded_bytes
                                .checked_add(piece.len() as u64)
                                .ok_or(HttpDownloadError::LengthOverflow)?;
                            on_progress(DownloadTransferProgress {
                                downloaded_bytes,
                                total_bytes: reported_total_bytes,
                            });
                        }
                        if ended { break; }
                    } else {
                        if wire_len > 0 {
                            let bandwidth = control.acquire_bandwidth(wire_len);
                            tokio::pin!(bandwidth);
                            tokio::select! {
                                biased;
                                changed = directives.changed() => {
                                    let _ = changed;
                                    let directive = *directives.borrow();
                                    match directive {
                                        TransferDirective::Running => bandwidth.await,
                                        TransferDirective::Pause => {
                                            sync_file_output(&mut output).await?;
                                            return Ok(PreparedDownloadOutcome::Paused {
                                                temporary_path,
                                                downloaded_bytes,
                                            });
                                        }
                                        TransferDirective::Cancel => {
                                            drop(output);
                                            remove_file_if_exists(&temporary_path).await?;
                                            return Ok(PreparedDownloadOutcome::Cancelled {
                                                downloaded_bytes,
                                            });
                                        }
                                    }
                                }
                                () = &mut bandwidth => {}
                            }
                            control.statistics.add_bytes(wire_len);

                            decoder.reset_chunk();
                            loop {
                                let directive = *directives.borrow();
                                match directive {
                                    TransferDirective::Running => {}
                                    TransferDirective::Pause => {
                                        sync_file_output(&mut output).await?;
                                        return Ok(PreparedDownloadOutcome::Paused {
                                            temporary_path,
                                            downloaded_bytes,
                                        });
                                    }
                                    TransferDirective::Cancel => {
                                        drop(output);
                                        remove_file_if_exists(&temporary_path).await?;
                                        return Ok(PreparedDownloadOutcome::Cancelled {
                                            downloaded_bytes,
                                        });
                                    }
                                }
                                let (produced, more) = decoder.decode_step(bytes, &mut scratch)?;
                                if produced > 0 {
                                    let decoded = &scratch[..produced];
                                    let (prefix, consumed) = content_guard
                                        .accept(decoded, false)
                                        .inspect_err(|error| {
                                            if matches!(error, HttpDownloadError::UnexpectedWebPage) {
                                                warn!(
                                                    event = "download.guard.rejected_truncated_or_error",
                                                    correlation_id = %session.correlation_id,
                                                    ?task_id,
                                                    reason = "unexpected_error_payload_prefix",
                                                    "rejected tiny error or web page payload"
                                                );
                                            }
                                        })?;
                                    for piece in [prefix.as_slice(), &decoded[consumed..]] {
                                        if piece.is_empty() { continue; }
                                        output.write_all(piece).await?;
                                        let piece_len = u64::try_from(piece.len())
                                            .map_err(|_| HttpDownloadError::LengthOverflow)?;
                                        downloaded_bytes = downloaded_bytes
                                            .checked_add(piece_len)
                                            .ok_or(HttpDownloadError::LengthOverflow)?;
                                        on_progress(DownloadTransferProgress {
                                            downloaded_bytes,
                                            total_bytes: None,
                                        });
                                    }
                                }
                                if !more {
                                    break;
                                }
                            }
                        }
                        if ended {
                            if let Some(expected_wire) = expected_wire_bytes
                                && wire_bytes_received != expected_wire
                            {
                                return Err(HttpDownloadError::LengthMismatch {
                                    expected_bytes: expected_wire,
                                    downloaded_bytes: wire_bytes_received,
                                });
                            }
                            loop {
                                let (produced, done) = decoder.finish_step(&mut scratch)?;
                                if produced > 0 || done {
                                    let decoded = &scratch[..produced];
                                    let (prefix, consumed) = content_guard
                                        .accept(decoded, done)
                                        .inspect_err(|error| {
                                            if matches!(error, HttpDownloadError::UnexpectedWebPage) {
                                                warn!(
                                                    event = "download.guard.rejected_truncated_or_error",
                                                    correlation_id = %session.correlation_id,
                                                    ?task_id,
                                                    reason = "unexpected_error_payload_prefix",
                                                    "rejected tiny error or web page payload"
                                                );
                                            }
                                        })?;
                                    for piece in [prefix.as_slice(), &decoded[consumed..]] {
                                        if piece.is_empty() { continue; }
                                        output.write_all(piece).await?;
                                        let piece_len = u64::try_from(piece.len())
                                            .map_err(|_| HttpDownloadError::LengthOverflow)?;
                                        downloaded_bytes = downloaded_bytes
                                            .checked_add(piece_len)
                                            .ok_or(HttpDownloadError::LengthOverflow)?;
                                        on_progress(DownloadTransferProgress {
                                            downloaded_bytes,
                                            total_bytes: None,
                                        });
                                    }
                                }
                                if done {
                                    break;
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }

        if let Some(expected_wire) = expected_wire_bytes
            && wire_bytes_received != expected_wire
        {
            return Err(HttpDownloadError::LengthMismatch {
                expected_bytes: expected_wire,
                downloaded_bytes: wire_bytes_received,
            });
        }
        if downloaded_bytes == 0 && probe.total_bytes.is_some_and(|n| n > 0) {
            warn!(
                event = "download.guard.rejected_truncated_or_error",
                correlation_id = %session.correlation_id,
                ?task_id,
                reason = "empty_response_against_nonempty_probe",
                expected_bytes = probe.total_bytes,
                downloaded_bytes,
                "response ended with zero bytes while probe reported non-zero total_bytes"
            );
            return Err(HttpDownloadError::ShortBody);
        }
        if expected_wire_bytes.is_none() && !is_compressed {
            if let Some(probe_total) = probe.total_bytes
                && downloaded_bytes != probe_total
            {
                warn!(
                    event = "download.guard.rejected_truncated_or_error",
                    correlation_id = %session.correlation_id,
                    ?task_id,
                    reason = "probe_length_mismatch",
                    expected_bytes = probe_total,
                    downloaded_bytes,
                    "unknown-length stream ended with unexpected byte count"
                );
                return Err(HttpDownloadError::LengthMismatch {
                    expected_bytes: probe_total,
                    downloaded_bytes,
                });
            }
            if downloaded_bytes == 0 && probe.total_bytes.is_none_or(|n| n > 0) {
                warn!(
                    event = "download.guard.rejected_truncated_or_error",
                    correlation_id = %session.correlation_id,
                    ?task_id,
                    reason = "empty_unknown_length_stream",
                    downloaded_bytes,
                    "unknown-length stream ended with zero bytes"
                );
                return Err(HttpDownloadError::ShortBody);
            }
        }

        if is_compressed {
            info!(
                event = "download.http.content_encoding_decoded",
                correlation_id = %session.correlation_id,
                ?task_id,
                encoding = %encoding_label,
                wire_bytes = wire_bytes_received,
                decoded_bytes = downloaded_bytes,
                "decoded compressed download stream"
            );
        }

        sync_file_output(&mut output).await?;
        drop(output);
        Ok(PreparedDownloadOutcome::Ready(PreparedDownload {
            temporary_path,
            final_path,
            downloaded_bytes,
        }))
    }

    #[cfg(test)]
    pub(crate) fn with_injected_artifact_fault(mut self, fault: InjectedArtifactFault) -> Self {
        self.injected_artifact_fault = Some(fault);
        self
    }

    pub(crate) async fn commit_prepared(
        &self,
        prepared: PreparedDownload,
    ) -> Result<(), HttpDownloadError> {
        const RETRY_DELAYS: [Duration; 4] = [
            Duration::from_millis(100),
            Duration::from_millis(250),
            Duration::from_millis(500),
            Duration::from_millis(1000),
        ];
        let correlation_id = self.resolve_operation_session(None).correlation_id;
        let started = Instant::now();
        let mut attempt = 0_usize;
        loop {
            let temporary_path = prepared.temporary_path.clone();
            let final_path = prepared.final_path.clone();
            let result = tokio::task::spawn_blocking(move || {
                move_final_no_replace(&temporary_path, &final_path)
            })
            .await
            .map_err(|error| HttpDownloadError::Io(std::io::Error::other(error)))?;
            match result {
                Ok(()) => return Ok(()),
                Err(HttpDownloadError::Io(error))
                    if is_file_in_use_error(&error) && attempt < RETRY_DELAYS.len() =>
                {
                    let delay = RETRY_DELAYS[attempt];
                    attempt += 1;
                    let native_error_code = error.raw_os_error().unwrap_or_default();
                    warn!(
                        event = "download.commit.retry_in_use",
                        %correlation_id,
                        attempt,
                        delay_ms = delay.as_millis() as u64,
                        native_error_code,
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        final_path = %prepared.final_path.display(),
                        "final publish hit file-in-use lock; retrying commit"
                    );
                    tokio::time::sleep(delay).await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    pub(crate) fn artifact_paths(
        request: &DownloadRequest,
        probe: &DownloadProbe,
        task_id: DownloadTaskId,
    ) -> Result<(PathBuf, PathBuf), HttpDownloadError> {
        let file_name = request
            .file_name
            .as_deref()
            .or(probe.file_name.as_deref())
            .filter(|file_name| is_safe_windows_file_name(file_name))
            .ok_or(HttpDownloadError::MissingFileName)?;
        Ok((
            request
                .save_directory
                .join(format!(".{file_name}.{}.nxtools-part", task_id.as_uuid())),
            request.save_directory.join(file_name),
        ))
    }

    /// One probe request bounded by `PROBE_ATTEMPT_TIMEOUT`. Slow servers
    /// surface as `Stalled` instead of holding the dialog for the 30 s
    /// transfer timeout.
    async fn probe_attempt(
        &self,
        method: Method,
        request: &DownloadRequest,
        range_probe: bool,
        session: &HttpOperationSession,
    ) -> Result<(Response, Url), HttpDownloadError> {
        match tokio::time::timeout(
            PROBE_ATTEMPT_TIMEOUT,
            self.send_with_session(method, request, range_probe, session),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(HttpDownloadError::Stalled {
                timeout_ms: duration_millis(PROBE_ATTEMPT_TIMEOUT),
            }),
        }
    }

    fn is_direct_domain_route(&self, url: &Url) -> bool {
        self.network_snapshot.resolve_route_for_url(url) == ResolvedSiteRoute::Direct
            && matches!(url.host(), Some(url::Host::Domain(_)))
    }

    fn observed_first_family(&self, url: &Url) -> Option<family_fallback::AddressFamily> {
        let host = url.host_str()?;
        self.family_observations
            .get(host)
            .and_then(|record| record.first_family)
    }

    fn host_has_family(&self, url: &Url, family: family_fallback::AddressFamily) -> bool {
        url.host_str()
            .and_then(|host| self.family_observations.get(host))
            .is_some_and(|record| record.has_family(family))
    }

    fn client_for_family(
        &self,
        family: family_fallback::AddressFamily,
    ) -> Result<Client, HttpDownloadError> {
        if let Some(existing) = self.family_clients.get(family) {
            return Ok(existing);
        }
        #[cfg(test)]
        let inner_resolver = self.fixture_resolver.clone();
        #[cfg(not(test))]
        let inner_resolver: Option<std::sync::Arc<dyn reqwest::dns::Resolve>> = None;
        let resolver = std::sync::Arc::new(family_fallback::FamilyAwareResolver::new(
            inner_resolver,
            Some(family),
            std::sync::Arc::clone(&self.family_observations),
        ));
        let client = Client::builder()
            .user_agent(nxtools_core::DEFAULT_DOWNLOAD_USER_AGENT)
            .http1_title_case_headers()
            .http1_ignore_invalid_headers_in_responses(true)
            .http1_allow_spaces_after_header_name_in_responses(true)
            .http1_allow_obsolete_multiline_headers_in_responses(true)
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .read_timeout(self.stall_timeout)
            .connect_timeout(self.stall_timeout)
            .danger_accept_invalid_certs(
                self.certificate_policy == DownloadCertificatePolicy::AcceptInvalid,
            )
            .no_proxy()
            .pool_max_idle_per_host(16)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .dns_resolver(resolver)
            .build()
            .map_err(NetworkPolicyError::Client)?;
        self.family_clients.set(family, client.clone());
        Ok(client)
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_single_hop(
        &self,
        client: &Client,
        method: Method,
        request: &DownloadRequest,
        target_url: &Url,
        cookie_header: Option<&str>,
        strip_cross_origin_auth: bool,
        auth_mode: &TransferAuthMode<'_>,
        browser_fallback: bool,
    ) -> Result<Response, HttpDownloadError> {
        let mut builder = client.request(method, target_url.as_str());
        for header in &request.headers {
            if header.name.eq_ignore_ascii_case("cookie") {
                continue;
            }
            if strip_cross_origin_auth
                && (header.name.eq_ignore_ascii_case("authorization")
                    || header.name.eq_ignore_ascii_case("proxy-authorization"))
            {
                continue;
            }
            let name = HeaderName::from_bytes(header.name.as_bytes())
                .map_err(|_| HttpDownloadError::InvalidHeaderName(header.name.clone()))?;
            let value = HeaderValue::from_str(&header.value)
                .map_err(|_| HttpDownloadError::InvalidHeaderValue(header.name.clone()))?;
            builder = builder.header(name, value);
        }
        if let Some(cookie) = cookie_header {
            builder = builder.header(COOKIE, cookie);
        }
        if let Some(referrer) = request.referrer.as_deref() {
            builder = builder.header(REFERER, referrer);
        }
        if browser_fallback {
            builder = apply_browser_fallback_headers(builder, request, target_url.as_str());
        }
        match auth_mode {
            TransferAuthMode::Simple { range_probe } => {
                if !request_has_header(request, "accept-encoding") {
                    builder = builder.header(ACCEPT_ENCODING, "identity");
                }
                if *range_probe {
                    builder = builder.header(RANGE, PROBE_RANGE);
                }
            }
            TransferAuthMode::Range {
                start_byte,
                end_byte,
                validator,
                use_if_range,
                ..
            } => {
                builder = builder
                    .header(ACCEPT_ENCODING, "identity")
                    .header(RANGE, format!("bytes={start_byte}-{end_byte}"));
                if *use_if_range && let Some((_, if_range)) = validator.if_range() {
                    builder = builder.header(IF_RANGE, if_range);
                }
            }
        }
        builder
            .send()
            .await
            .map_err(|error| self.client_error(error))
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_hop_with_fallback(
        &self,
        method: Method,
        request: &DownloadRequest,
        target_url: &Url,
        cookie_header: Option<&str>,
        strip_cross_origin_auth: bool,
        auth_mode: &TransferAuthMode<'_>,
        session: &HttpOperationSession,
    ) -> Result<Response, HttpDownloadError> {
        #[cfg(test)]
        let fixture_started = Instant::now();
        let direct_domain = self.is_direct_domain_route(target_url);
        let used_preferred = if direct_domain {
            session.preferred_family()
        } else {
            None
        };
        let initial_client = match used_preferred {
            Some(family) => self.client_for_family(family)?,
            None => self.client.clone(),
        };
        let ranged_flag = !matches!(auth_mode, TransferAuthMode::Simple { range_probe: false });

        let initial_result = self
            .send_single_hop(
                &initial_client,
                method.clone(),
                request,
                target_url,
                cookie_header,
                strip_cross_origin_auth,
                auth_mode,
                false,
            )
            .await;

        let response = match initial_result {
            Ok(mut response) => {
                let status = response.status();
                if should_retry_with_browser_headers(request, status) {
                    drop(response);
                    let retry = self
                        .send_single_hop(
                            &initial_client,
                            method.clone(),
                            request,
                            target_url,
                            cookie_header,
                            strip_cross_origin_auth,
                            auth_mode,
                            true,
                        )
                        .await?;
                    info!(
                        event = "download.http.browser_header_fallback",
                        initial_status = status.as_u16(),
                        retry_status = retry.status().as_u16(),
                        succeeded = retry.status().is_success(),
                        ranged = ranged_flag,
                        "retried refused download request with browser-style headers"
                    );
                    response = retry;
                }
                let final_status = response.status();
                if direct_domain
                    && matches!(
                        final_status,
                        StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED
                    )
                    && let Some(from_family) = response
                        .remote_addr()
                        .map(family_fallback::AddressFamily::from_socket_addr)
                        .or(used_preferred)
                        .or_else(|| self.observed_first_family(target_url))
                {
                    let to_family = from_family.opposite();
                    if self.host_has_family(target_url, to_family) {
                        drop(response);
                        let fallback_started = Instant::now();
                        let fallback_client = self.client_for_family(to_family)?;
                        let trigger = if final_status == StatusCode::FORBIDDEN {
                            "http_403"
                        } else {
                            "http_401"
                        };
                        match self
                            .send_single_hop(
                                &fallback_client,
                                method,
                                request,
                                target_url,
                                cookie_header,
                                strip_cross_origin_auth,
                                auth_mode,
                                false,
                            )
                            .await
                        {
                            Ok(retry_response) => {
                                let retry_status = retry_response.status();
                                let succeeded =
                                    retry_status.is_success() || retry_status.is_redirection();
                                if succeeded {
                                    session.set_preferred_family(to_family);
                                }
                                info!(
                                    event = "download.http.ip_family_fallback",
                                    correlation_id = %session.correlation_id,
                                    from_family = from_family.as_str(),
                                    to_family = to_family.as_str(),
                                    trigger,
                                    succeeded,
                                    retry_status = Some(retry_status.as_u16()),
                                    elapsed_ms = fallback_started.elapsed().as_millis(),
                                    "direct-route IP family fallback evaluated"
                                );
                                response = retry_response;
                            }
                            Err(retry_err) => {
                                info!(
                                    event = "download.http.ip_family_fallback",
                                    correlation_id = %session.correlation_id,
                                    from_family = from_family.as_str(),
                                    to_family = to_family.as_str(),
                                    trigger,
                                    succeeded = false,
                                    retry_status = Option::<u16>::None,
                                    elapsed_ms = fallback_started.elapsed().as_millis(),
                                    "direct-route IP family fallback evaluated"
                                );
                                return Err(retry_err);
                            }
                        }
                    }
                }
                response
            }
            Err(error) => {
                if direct_domain
                    && is_connect_phase_fallback_error(&error)
                    && let Some(from_family) =
                        used_preferred.or_else(|| self.observed_first_family(target_url))
                {
                    let to_family = from_family.opposite();
                    if self.host_has_family(target_url, to_family) {
                        let fallback_started = Instant::now();
                        let fallback_client = self.client_for_family(to_family)?;
                        match self
                            .send_single_hop(
                                &fallback_client,
                                method,
                                request,
                                target_url,
                                cookie_header,
                                strip_cross_origin_auth,
                                auth_mode,
                                false,
                            )
                            .await
                        {
                            Ok(retry_response) => {
                                let retry_status = retry_response.status();
                                let succeeded =
                                    retry_status.is_success() || retry_status.is_redirection();
                                if succeeded {
                                    session.set_preferred_family(to_family);
                                }
                                info!(
                                    event = "download.http.ip_family_fallback",
                                    correlation_id = %session.correlation_id,
                                    from_family = from_family.as_str(),
                                    to_family = to_family.as_str(),
                                    trigger = "connect_failure",
                                    succeeded,
                                    retry_status = Some(retry_status.as_u16()),
                                    elapsed_ms = fallback_started.elapsed().as_millis(),
                                    "direct-route IP family fallback evaluated"
                                );
                                #[cfg(test)]
                                if let Some(observer) = &self.fixture_address_observer {
                                    observer.record(&retry_response, fixture_started.elapsed());
                                }
                                return Ok(retry_response);
                            }
                            Err(retry_err) => {
                                info!(
                                    event = "download.http.ip_family_fallback",
                                    correlation_id = %session.correlation_id,
                                    from_family = from_family.as_str(),
                                    to_family = to_family.as_str(),
                                    trigger = "connect_failure",
                                    succeeded = false,
                                    retry_status = Option::<u16>::None,
                                    elapsed_ms = fallback_started.elapsed().as_millis(),
                                    "direct-route IP family fallback evaluated"
                                );
                                return Err(retry_err);
                            }
                        }
                    }
                }
                return Err(error);
            }
        };

        #[cfg(test)]
        if let Some(observer) = &self.fixture_address_observer {
            observer.record(&response, fixture_started.elapsed());
        }
        Ok(response)
    }

    async fn send_following_redirects(
        &self,
        method: Method,
        request: &DownloadRequest,
        initial_url: &str,
        auth_mode: TransferAuthMode<'_>,
        session: &HttpOperationSession,
    ) -> Result<(Response, Url), HttpDownloadError> {
        let origin_url = Url::parse(initial_url).map_err(|_| DownloadRequestError::InvalidUrl)?;
        let static_cookie = request.cookie.as_deref().or_else(|| {
            request
                .headers
                .iter()
                .find(|header| header.name.eq_ignore_ascii_case("cookie"))
                .map(|header| header.value.as_str())
        });
        let mut current_url = origin_url.clone();
        let mut current_method = method;
        let mut hop_count = 0_usize;
        let mut cross_origin_stripped = false;

        self.network_snapshot
            .prewarm_system_proxy(origin_url.as_str())
            .await;

        loop {
            let allow_static_cookie = same_origin(&origin_url, &current_url)
                && !is_scheme_downgrade(&origin_url, &current_url);
            if !allow_static_cookie && static_cookie.is_some() {
                cross_origin_stripped = true;
            }
            let strip_cross_origin_auth =
                should_strip_cross_origin_auth(origin_url.as_str(), current_url.as_str())
                    || matches!(
                        auth_mode,
                        TransferAuthMode::Range { source_url, .. }
                            if should_strip_cross_origin_auth(source_url, current_url.as_str())
                    );
            let cookie_header = {
                let jar = session.cookie_jar.lock().map_err(|_| {
                    HttpDownloadError::Io(std::io::Error::other("cookie jar lock poisoned"))
                })?;
                jar.cookie_header_for(
                    &current_url,
                    if allow_static_cookie {
                        static_cookie
                    } else {
                        None
                    },
                )
            };

            let response = self
                .send_hop_with_fallback(
                    current_method.clone(),
                    request,
                    &current_url,
                    cookie_header.as_deref(),
                    strip_cross_origin_auth,
                    &auth_mode,
                    session,
                )
                .await?;

            let jar_cookie_count = {
                let mut jar = session.cookie_jar.lock().map_err(|_| {
                    HttpDownloadError::Io(std::io::Error::other("cookie jar lock poisoned"))
                })?;
                jar.ingest_response(&current_url, response.headers());
                jar.len()
            };

            if is_redirect_status(response.status())
                && let Some(location) = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                && let Ok(next_url) = current_url.join(location.trim())
                && matches!(next_url.scheme(), "http" | "https")
            {
                if hop_count >= MAX_REDIRECTS {
                    return Err(HttpDownloadError::RedirectLimitExceeded);
                }
                hop_count += 1;
                if matches!(
                    response.status(),
                    StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND | StatusCode::SEE_OTHER
                ) && !matches!(current_method, Method::GET | Method::HEAD)
                {
                    current_method = Method::GET;
                }
                drop(response);
                current_url = next_url;
                self.network_snapshot
                    .prewarm_system_proxy(current_url.as_str())
                    .await;
                continue;
            }

            if hop_count > 0 {
                tracing::debug!(
                    event = "download.http.redirect_cookie_jar",
                    correlation_id = %session.correlation_id,
                    hop_count,
                    jar_cookie_count,
                    cross_origin_stripped,
                    "processed HTTP redirect chain"
                );
            }
            return Ok((response, current_url));
        }
    }

    async fn send_with_session(
        &self,
        method: Method,
        request: &DownloadRequest,
        range_probe: bool,
        session: &HttpOperationSession,
    ) -> Result<(Response, Url), HttpDownloadError> {
        self.send_following_redirects(
            method,
            request,
            &request.source_url,
            TransferAuthMode::Simple { range_probe },
            session,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_range_with_session(
        &self,
        request: &DownloadRequest,
        final_url: &str,
        start_byte: u64,
        end_byte: u64,
        validator: &ResourceValidator,
        use_if_range: bool,
        session: &HttpOperationSession,
    ) -> Result<(Response, Url), HttpDownloadError> {
        self.send_following_redirects(
            Method::GET,
            request,
            final_url,
            TransferAuthMode::Range {
                source_url: &request.source_url,
                start_byte,
                end_byte,
                validator,
                use_if_range,
            },
            session,
        )
        .await
    }

    pub(crate) fn stall_timeout_duration(&self) -> Duration {
        self.stall_timeout
    }

    pub(crate) fn client_error_pub(&self, error: reqwest::Error) -> HttpDownloadError {
        self.client_error(error)
    }

    pub(crate) async fn send_validated_range_stream(
        &self,
        request: &DownloadRequest,
        final_url: &str,
        start_byte: u64,
        end_byte: u64,
        expected_total: u64,
        validator: &ResourceValidator,
    ) -> Result<Response, HttpDownloadError> {
        let session = self.resolve_operation_session(None);
        self.network_snapshot
            .prewarm_system_proxy(&request.source_url)
            .await;
        let use_if_range = validator.if_range().is_some();
        self.send_validated_range_stream_with_options(
            request,
            final_url,
            start_byte,
            end_byte,
            expected_total,
            validator,
            use_if_range,
            &session,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_validated_range_stream_with_options(
        &self,
        request: &DownloadRequest,
        final_url: &str,
        start_byte: u64,
        end_byte: u64,
        expected_total: u64,
        validator: &ResourceValidator,
        use_if_range: bool,
        session: &HttpOperationSession,
    ) -> Result<Response, HttpDownloadError> {
        let (response, _) = tokio::time::timeout(
            self.stall_timeout,
            self.send_range_with_session(
                request,
                final_url,
                start_byte,
                end_byte,
                validator,
                use_if_range,
                session,
            ),
        )
        .await
        .map_err(|_| HttpDownloadError::Stalled {
            timeout_ms: duration_millis(self.stall_timeout),
        })??;
        validate_segment_response(
            &response,
            start_byte,
            end_byte,
            expected_total,
            validator,
            use_if_range,
        )?;
        Ok(response)
    }

    pub(crate) async fn fetch_validated_range_bytes(
        &self,
        request: &DownloadRequest,
        final_url: &str,
        start_byte: u64,
        end_byte: u64,
        expected_total: u64,
        validator: &ResourceValidator,
    ) -> Result<Vec<u8>, HttpDownloadError> {
        let session = self.resolve_operation_session(None);
        self.network_snapshot
            .prewarm_system_proxy(&request.source_url)
            .await;
        let use_if_range = validator.if_range().is_some();
        self.fetch_validated_range_bytes_with_options(
            request,
            final_url,
            start_byte,
            end_byte,
            expected_total,
            validator,
            use_if_range,
            &session,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn fetch_validated_range_bytes_with_options(
        &self,
        request: &DownloadRequest,
        final_url: &str,
        start_byte: u64,
        end_byte: u64,
        expected_total: u64,
        validator: &ResourceValidator,
        use_if_range: bool,
        session: &HttpOperationSession,
    ) -> Result<Vec<u8>, HttpDownloadError> {
        let expected_len = end_byte
            .checked_sub(start_byte)
            .and_then(|diff| diff.checked_add(1))
            .ok_or(HttpDownloadError::LengthOverflow)?;
        let mut response = self
            .send_validated_range_stream_with_options(
                request,
                final_url,
                start_byte,
                end_byte,
                expected_total,
                validator,
                use_if_range,
                session,
            )
            .await?;
        let mut buffer =
            Vec::with_capacity(usize::try_from(expected_len).unwrap_or(0).min(262_144));
        while let Some(chunk) = tokio::time::timeout(self.stall_timeout, response.chunk())
            .await
            .map_err(|_| HttpDownloadError::Stalled {
                timeout_ms: duration_millis(self.stall_timeout),
            })?
            .map_err(|error| self.client_error(error))?
        {
            let next_len = (buffer.len() as u64)
                .checked_add(chunk.len() as u64)
                .ok_or(HttpDownloadError::LengthOverflow)?;
            if next_len > expected_len {
                return Err(HttpDownloadError::LengthMismatch {
                    expected_bytes: expected_len,
                    downloaded_bytes: next_len,
                });
            }
            buffer.extend_from_slice(&chunk);
        }
        if buffer.len() as u64 != expected_len {
            return Err(HttpDownloadError::LengthMismatch {
                expected_bytes: expected_len,
                downloaded_bytes: buffer.len() as u64,
            });
        }
        Ok(buffer)
    }

    fn client_error(&self, error: reqwest::Error) -> HttpDownloadError {
        let failure = if error.is_timeout() {
            HttpDownloadError::Stalled {
                timeout_ms: duration_millis(self.stall_timeout),
            }
        } else {
            HttpDownloadError::Client(error.without_url())
        };
        #[cfg(test)]
        {
            use std::sync::atomic::Ordering;
            self.fixture_errors[0].fetch_add(1, Ordering::AcqRel);
            if failure.is_refused_connection() {
                self.fixture_errors[1].fetch_add(1, Ordering::AcqRel);
            }
        }
        failure
    }
}

#[derive(Debug)]
pub(crate) struct PreparedDownload {
    pub temporary_path: PathBuf,
    pub final_path: PathBuf,
    pub downloaded_bytes: u64,
}

#[derive(Debug)]
pub(crate) enum PreparedDownloadOutcome {
    Ready(PreparedDownload),
    Paused {
        temporary_path: PathBuf,
        downloaded_bytes: u64,
    },
    Cancelled {
        downloaded_bytes: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HlsSegmentDownloadOutcome {
    Completed { downloaded_bytes: u64 },
    Paused,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HlsKeyFetchOutcome {
    Loaded([u8; 16]),
    Paused,
    Cancelled,
}

async fn sync_file_output(output: &mut tokio::fs::File) -> Result<(), std::io::Error> {
    output.flush().await?;
    output.sync_data().await
}

async fn sync_buffered_file_output(
    output: &mut tokio::io::BufWriter<tokio::fs::File>,
) -> Result<(), std::io::Error> {
    output.flush().await?;
    output.get_ref().sync_data().await
}

async fn remove_file_if_exists(path: &PathBuf) -> Result<(), std::io::Error> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(crate) const fn hls_sequence_iv(sequence: u64) -> [u8; 16] {
    let mut iv = [0_u8; 16];
    let sequence = sequence.to_be_bytes();
    let mut index = 0;
    while index < sequence.len() {
        iv[8 + index] = sequence[index];
        index += 1;
    }
    iv
}

pub(crate) async fn decrypt_hls_aes128_segment(
    ciphertext_path: &Path,
    plaintext_path: &Path,
    key: [u8; 16],
    iv: [u8; 16],
    control: &DownloadTransferControl,
) -> Result<HlsSegmentDownloadOutcome, HttpDownloadError> {
    remove_file_if_exists(&plaintext_path.to_path_buf()).await?;
    let ciphertext_path = ciphertext_path.to_path_buf();
    let plaintext_path = plaintext_path.to_path_buf();
    let cleanup_plaintext_path = plaintext_path.clone();
    let control = control.clone();
    let result = tokio::task::spawn_blocking(move || {
        use std::io::{BufReader, BufWriter, Read, Write};
        const HLS_DECRYPT_IO_BUFFER_BYTES: usize = 64 * 1024;

        let ciphertext_bytes = std::fs::metadata(&ciphertext_path)?.len();
        if ciphertext_bytes == 0 || ciphertext_bytes % 16 != 0 {
            return Err(HttpDownloadError::InvalidHlsCiphertextLength {
                actual_bytes: ciphertext_bytes,
            });
        }
        let mut input = BufReader::with_capacity(
            HLS_DECRYPT_IO_BUFFER_BYTES,
            std::fs::File::open(&ciphertext_path)?,
        );
        let output_file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&plaintext_path)?;
        let mut output = BufWriter::with_capacity(HLS_DECRYPT_IO_BUFFER_BYTES, output_file);
        let mut decryptor = cbc::Decryptor::<Aes128>::new((&key).into(), (&iv).into());
        let block_count = ciphertext_bytes / 16;
        let mut plaintext_bytes = 0_u64;
        for block_index in 0..block_count {
            match control.current_directive() {
                TransferDirective::Running => {}
                directive => {
                    drop(output);
                    std::fs::remove_file(&plaintext_path)?;
                    return Ok(match directive {
                        TransferDirective::Cancel => HlsSegmentDownloadOutcome::Cancelled,
                        TransferDirective::Pause | TransferDirective::Running => {
                            HlsSegmentDownloadOutcome::Paused
                        }
                    });
                }
            }
            let mut raw_block = [0_u8; 16];
            input.read_exact(&mut raw_block)?;
            let mut block = GenericArray::clone_from_slice(&raw_block);
            decryptor.decrypt_block_mut(&mut block);
            if block_index + 1 == block_count {
                let padding = usize::from(block[15]);
                if padding == 0
                    || padding > 16
                    || !block[16 - padding..]
                        .iter()
                        .all(|byte| usize::from(*byte) == padding)
                {
                    return Err(HttpDownloadError::InvalidHlsPadding);
                }
                output.write_all(&block[..16 - padding])?;
                plaintext_bytes = plaintext_bytes
                    .checked_add(u64::try_from(16 - padding).unwrap_or_default())
                    .ok_or(HttpDownloadError::LengthOverflow)?;
            } else {
                output.write_all(&block)?;
                plaintext_bytes = plaintext_bytes
                    .checked_add(16)
                    .ok_or(HttpDownloadError::LengthOverflow)?;
            }
        }
        if plaintext_bytes == 0 {
            return Err(HttpDownloadError::EmptyHlsSegment);
        }
        output.flush()?;
        let output_file = output.into_inner().map_err(|error| error.into_error())?;
        output_file.sync_all()?;
        Ok(HlsSegmentDownloadOutcome::Completed {
            downloaded_bytes: plaintext_bytes,
        })
    })
    .await
    .map_err(|error| HttpDownloadError::HlsDecryptionWorker(error.to_string()));
    let result = match result {
        Ok(result) => result,
        Err(error) => Err(error),
    };
    if result.is_err() {
        remove_file_if_exists(&cleanup_plaintext_path).await?;
    }
    result
}

#[derive(Debug, Clone)]
pub struct DownloadTransferControl {
    directive: watch::Sender<TransferDirective>,
    global_rate_limiter: DownloadRateLimiter,
    task_rate_limiter: DownloadRateLimiter,
    pub(crate) statistics: crate::transfer_statistics::TransferStatistics,
}

#[derive(Debug, Clone)]
pub struct DownloadSegmentTransferControl {
    task: DownloadTransferControl,
    rebalance: watch::Sender<bool>,
}

impl DownloadSegmentTransferControl {
    pub fn new(task: DownloadTransferControl) -> Self {
        let (rebalance, _) = watch::channel(false);
        Self { task, rebalance }
    }

    pub fn request_rebalance(&self) {
        self.rebalance.send_replace(true);
    }

    fn subscribe_task(&self) -> watch::Receiver<TransferDirective> {
        self.task.subscribe()
    }

    fn subscribe_rebalance(&self) -> watch::Receiver<bool> {
        self.rebalance.subscribe()
    }

    async fn acquire_bandwidth(&self, byte_count: u64) {
        self.task.acquire_bandwidth(byte_count).await;
    }
}

impl DownloadTransferControl {
    pub fn new() -> Self {
        Self::with_rate_limiters(
            DownloadRateLimiter::new(None).expect("unlimited rate is valid"),
            DownloadRateLimiter::new(None).expect("unlimited rate is valid"),
        )
    }

    pub(crate) fn with_rate_limiters(
        global_rate_limiter: DownloadRateLimiter,
        task_rate_limiter: DownloadRateLimiter,
    ) -> Self {
        let (directive, _) = watch::channel(TransferDirective::Running);
        Self {
            directive,
            global_rate_limiter,
            task_rate_limiter,
            statistics: crate::transfer_statistics::TransferStatistics::new(Some(
                crate::DownloadTransferStatistics::default(),
            )),
        }
    }

    pub fn pause(&self) {
        self.directive.send_replace(TransferDirective::Pause);
    }

    pub fn cancel(&self) {
        self.directive.send_replace(TransferDirective::Cancel);
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<TransferDirective> {
        self.directive.subscribe()
    }

    pub(crate) fn set_task_speed_limit(
        &self,
        bytes_per_second: Option<u64>,
    ) -> Result<(), DownloadRateLimitError> {
        self.task_rate_limiter
            .set_bytes_per_second(bytes_per_second)
    }

    async fn acquire_bandwidth(&self, byte_count: u64) {
        tokio::join!(
            self.global_rate_limiter.acquire(byte_count),
            self.task_rate_limiter.acquire(byte_count)
        );
    }

    pub(crate) async fn acquire_bandwidth_pub(&self, byte_count: u64) {
        self.acquire_bandwidth(byte_count).await;
    }

    pub(crate) async fn wait_for_stop_or_timeout(
        &self,
        duration: std::time::Duration,
    ) -> Option<TransferDirective> {
        let mut directives = self.subscribe();
        let current = *directives.borrow();
        if current != TransferDirective::Running {
            return Some(current);
        }
        tokio::select! {
            _ = tokio::time::sleep(duration) => None,
            changed = directives.changed() => {
                if changed.is_ok() {
                    let directive = *directives.borrow();
                    (directive != TransferDirective::Running).then_some(directive)
                } else {
                    None
                }
            }
        }
    }

    pub(crate) fn current_directive(&self) -> TransferDirective {
        *self.directive.borrow()
    }
}

impl Default for DownloadTransferControl {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransferDirective {
    Running,
    Pause,
    Cancel,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(crate) enum InjectedArtifactFault {
    PermissionDenied,
    DiskFull,
    FileInUse,
    StorageDisconnected,
}

#[cfg(test)]
impl InjectedArtifactFault {
    fn into_io_error(self) -> std::io::Error {
        match self {
            Self::PermissionDenied => std::io::Error::from(std::io::ErrorKind::PermissionDenied),
            Self::DiskFull => std::io::Error::from_raw_os_error(112),
            Self::FileInUse => std::io::Error::from_raw_os_error(32),
            #[cfg(windows)]
            Self::StorageDisconnected => std::io::Error::from_raw_os_error(55),
            #[cfg(not(windows))]
            Self::StorageDisconnected => std::io::Error::from_raw_os_error(19),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadTransferProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadSegmentTransferProgress {
    pub segment_index: u32,
    pub downloaded_bytes: u64,
    pub segment_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadSegmentTransferOutcome {
    Completed { downloaded_bytes: u64 },
    Paused { downloaded_bytes: u64 },
    Cancelled { downloaded_bytes: u64 },
    Rebalanced { downloaded_bytes: u64 },
}

impl DownloadSegmentTransferOutcome {
    pub const fn downloaded_bytes(self) -> u64 {
        match self {
            Self::Completed { downloaded_bytes }
            | Self::Paused { downloaded_bytes }
            | Self::Cancelled { downloaded_bytes }
            | Self::Rebalanced { downloaded_bytes } => downloaded_bytes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadTransferContext {
    pub task_id: DownloadTaskId,
    pub correlation_id: uuid::Uuid,
}

#[derive(Debug, Clone, Copy)]
pub struct DownloadSegmentTransferRequest<'a> {
    pub context: DownloadTransferContext,
    pub request: &'a DownloadRequest,
    pub probe: &'a DownloadProbe,
    pub segment: &'a DownloadSegment,
    pub artifact: &'a SegmentedArtifact,
    pub control: &'a DownloadSegmentTransferControl,
    use_if_range: bool,
}

impl<'a> DownloadSegmentTransferRequest<'a> {
    pub const fn new(
        context: DownloadTransferContext,
        request: &'a DownloadRequest,
        probe: &'a DownloadProbe,
        segment: &'a DownloadSegment,
        artifact: &'a SegmentedArtifact,
        control: &'a DownloadSegmentTransferControl,
    ) -> Self {
        Self {
            context,
            request,
            probe,
            segment,
            artifact,
            control,
            use_if_range: false,
        }
    }

    #[must_use]
    pub const fn with_resume_validator(mut self) -> Self {
        self.use_if_range = true;
        self
    }
}

impl DownloadTransferContext {
    pub const fn new(task_id: DownloadTaskId, correlation_id: uuid::Uuid) -> Self {
        Self {
            task_id,
            correlation_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadTransferOutcome {
    Completed {
        final_path: PathBuf,
        downloaded_bytes: u64,
    },
    Paused {
        temporary_path: PathBuf,
        downloaded_bytes: u64,
    },
    Cancelled {
        downloaded_bytes: u64,
    },
}

/// Per-stage probe latency, in milliseconds. Carries no URL or header data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProbeTimings {
    pub head_ms: Option<u64>,
    pub range_ms: Option<u64>,
    pub fallback_ms: Option<u64>,
    pub manifest_ms: Option<u64>,
    pub total_ms: u64,
    pub head_companion_skipped: bool,
    pub range_companion_skipped: bool,
}

enum TransferAuthMode<'a> {
    Simple {
        range_probe: bool,
    },
    Range {
        source_url: &'a str,
        start_byte: u64,
        end_byte: u64,
        validator: &'a ResourceValidator,
        use_if_range: bool,
    },
}

fn is_redirect_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    )
}

fn same_origin(left: &Url, right: &Url) -> bool {
    left.scheme() == right.scheme()
        && left.host_str() == right.host_str()
        && left.port_or_known_default() == right.port_or_known_default()
}

fn is_scheme_downgrade(origin: &Url, target: &Url) -> bool {
    origin.scheme().eq_ignore_ascii_case("https") && target.scheme().eq_ignore_ascii_case("http")
}

fn is_connect_phase_fallback_error(error: &HttpDownloadError) -> bool {
    matches!(error, HttpDownloadError::Stalled { .. })
        || matches!(error, HttpDownloadError::Client(inner) if inner.is_connect())
}

fn usable_probe_response(response: &Response, url: &Url) -> bool {
    if !response.status().is_success() {
        return false;
    }
    let content_type = header_string(response.headers().get(CONTENT_TYPE));
    valid_probe_range(response)
        || header_u64(response.headers().get(CONTENT_LENGTH)).is_some()
        || is_hls_candidate(url, content_type.as_deref())
        || is_dash_candidate(url, content_type.as_deref())
}

#[derive(Debug, Clone)]
struct ProbeMetadata {
    content_length: Option<u64>,
    content_range_total: Option<u64>,
    content_type: Option<String>,
    content_disposition: Option<String>,
    etag: Option<String>,
    last_modified: Option<String>,
    advertises_ranges: bool,
    denies_ranges: bool,
    has_content_encoding: bool,
}

impl ProbeMetadata {
    fn from_response(response: &Response) -> Self {
        let headers = response.headers();
        let mut advertises_ranges = false;
        let mut denies_ranges = false;
        for value in headers.get_all(reqwest::header::ACCEPT_RANGES) {
            if let Ok(text) = value.to_str() {
                for token in text.split(',').map(str::trim) {
                    if token.eq_ignore_ascii_case("none") {
                        denies_ranges = true;
                    } else if token.eq_ignore_ascii_case("bytes") {
                        advertises_ranges = true;
                    }
                }
            }
        }
        let has_content_encoding = match content_encoding::parse_encoding_chain(headers) {
            Ok(chain) => !chain.is_empty(),
            Err(_) => true,
        };
        Self {
            content_length: header_u64(headers.get(CONTENT_LENGTH)),
            content_range_total: headers
                .get(CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(content_range_total),
            content_type: header_string(headers.get(CONTENT_TYPE)),
            content_disposition: header_string(headers.get(CONTENT_DISPOSITION)),
            etag: header_string(headers.get(ETAG)),
            last_modified: header_string(headers.get(LAST_MODIFIED)),
            advertises_ranges: advertises_ranges && !denies_ranges,
            denies_ranges,
            has_content_encoding,
        }
    }

    fn merge(self, fallback: Self) -> Self {
        let denies_ranges = self.denies_ranges || fallback.denies_ranges;
        Self {
            content_length: self.content_length.or(fallback.content_length),
            content_range_total: self.content_range_total.or(fallback.content_range_total),
            content_type: self.content_type.or(fallback.content_type),
            content_disposition: self.content_disposition.or(fallback.content_disposition),
            etag: self.etag.or(fallback.etag),
            last_modified: self.last_modified.or(fallback.last_modified),
            advertises_ranges: !denies_ranges
                && (self.advertises_ranges || fallback.advertises_ranges),
            denies_ranges,
            has_content_encoding: self.has_content_encoding || fallback.has_content_encoding,
        }
    }

    fn total_bytes(&self, valid_range: bool) -> Option<u64> {
        if valid_range {
            self.content_range_total.or(self.content_length)
        } else {
            self.content_length
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn final_artifact_is_absent_until_the_commit_rename() {
        let directory = tempfile::tempdir().expect("create commit directory");
        let temporary_path = directory.path().join(".fixture.part");
        let final_path = directory.path().join("fixture.bin");
        tokio::fs::write(&temporary_path, b"complete bytes")
            .await
            .expect("write synchronized transfer fixture");
        let output = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&temporary_path)
            .await
            .expect("open temporary artifact");
        output.sync_all().await.expect("sync temporary artifact");

        assert!(temporary_path.exists());
        assert!(!final_path.exists());

        let client = HttpDownloadClient::new().expect("create HTTP client");
        client
            .commit_prepared(PreparedDownload {
                temporary_path: temporary_path.clone(),
                final_path: final_path.clone(),
                downloaded_bytes: 14,
            })
            .await
            .expect("commit prepared artifact");

        assert!(!temporary_path.exists());
        assert_eq!(
            std::fs::read(final_path).expect("read committed artifact"),
            b"complete bytes"
        );
    }

    #[tokio::test]
    async fn final_commit_never_replaces_an_existing_destination() {
        let directory = tempfile::tempdir().expect("create commit directory");
        let temporary_path = directory.path().join(".ready.part");
        let final_path = directory.path().join("existing.bin");
        std::fs::write(&temporary_path, b"new bytes").expect("stage bytes");
        std::fs::write(&final_path, b"existing bytes").expect("create destination");
        let client = HttpDownloadClient::new().expect("create client");
        let result = client
            .commit_prepared(PreparedDownload {
                temporary_path: temporary_path.clone(),
                final_path: final_path.clone(),
                downloaded_bytes: 9,
            })
            .await;
        assert!(matches!(
            result,
            Err(HttpDownloadError::DestinationExists(_))
        ));
        assert_eq!(
            std::fs::read(&temporary_path).expect("staging retained"),
            b"new bytes"
        );
        assert_eq!(
            std::fs::read(&final_path).expect("destination retained"),
            b"existing bytes"
        );
    }

    #[tokio::test]
    async fn aes128_cbc_segment_uses_sequence_iv_and_removes_pkcs7_padding() {
        let directory = tempfile::tempdir().expect("create AES fixture directory");
        let ciphertext_path = directory.path().join("segment.encrypted.part");
        let plaintext_path = directory.path().join("segment.part");
        tokio::fs::write(
            &ciphertext_path,
            [
                0x66, 0xde, 0x9a, 0x0c, 0x54, 0x6f, 0xfc, 0xb6, 0x3e, 0x5e, 0x74, 0x80, 0x80, 0x1e,
                0x42, 0x98,
            ],
        )
        .await
        .expect("write independent ciphertext fixture");
        let key = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
            0x0e, 0x0f,
        ];

        let outcome = decrypt_hls_aes128_segment(
            &ciphertext_path,
            &plaintext_path,
            key,
            hls_sequence_iv(7_794),
            &DownloadTransferControl::new(),
        )
        .await
        .expect("decrypt AES-128 segment");

        assert_eq!(
            outcome,
            HlsSegmentDownloadOutcome::Completed {
                downloaded_bytes: 14
            }
        );
        assert_eq!(
            tokio::fs::read(&plaintext_path)
                .await
                .expect("read decrypted segment"),
            b"encrypted-one|"
        );
    }

    #[tokio::test]
    async fn aes128_cbc_rejects_an_all_padding_segment_and_cleans_plaintext() {
        let directory = tempfile::tempdir().expect("create empty AES fixture directory");
        let ciphertext_path = directory.path().join("empty.encrypted.part");
        let plaintext_path = directory.path().join("empty.part");
        tokio::fs::write(
            &ciphertext_path,
            [
                0xed, 0x75, 0x55, 0xc6, 0x22, 0x21, 0xcc, 0x68, 0xd2, 0x7e, 0xaa, 0xee, 0x41, 0x3e,
                0xbc, 0xca,
            ],
        )
        .await
        .expect("write independently encrypted all-padding fixture");

        let error = decrypt_hls_aes128_segment(
            &ciphertext_path,
            &plaintext_path,
            [
                0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
                0x0e, 0x0f,
            ],
            hls_sequence_iv(7_794),
            &DownloadTransferControl::new(),
        )
        .await
        .expect_err("reject an all-padding media segment");

        assert!(matches!(error, HttpDownloadError::EmptyHlsSegment));
        assert!(!plaintext_path.exists());
    }

    #[tokio::test]
    async fn aes128_cbc_observes_pause_during_local_decryption_and_cleans_plaintext() {
        let directory = tempfile::tempdir().expect("create paused AES fixture directory");
        let ciphertext_path = directory.path().join("paused.encrypted.part");
        let plaintext_path = directory.path().join("paused.part");
        tokio::fs::write(&ciphertext_path, vec![0_u8; 2 * 1024 * 1024])
            .await
            .expect("write paused ciphertext fixture");
        let control = DownloadTransferControl::new();
        let worker_control = control.clone();
        let worker_ciphertext = ciphertext_path.clone();
        let worker_plaintext = plaintext_path.clone();
        let decrypt = tokio::spawn(async move {
            decrypt_hls_aes128_segment(
                &worker_ciphertext,
                &worker_plaintext,
                [0_u8; 16],
                [0_u8; 16],
                &worker_control,
            )
            .await
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if tokio::fs::metadata(&plaintext_path)
                .await
                .is_ok_and(|metadata| metadata.len() > 0)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline && !decrypt.is_finished(),
                "local AES decryption did not enter its real file-write boundary"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        control.pause();
        let outcome = decrypt
            .await
            .expect("join local AES decrypt worker")
            .expect("pause local AES decryption");

        assert_eq!(outcome, HlsSegmentDownloadOutcome::Paused);
        assert!(!plaintext_path.exists());
    }

    #[tokio::test]
    async fn aes128_cbc_buffered_io_decrypts_multi_buffer_payloads_and_rejects_bad_padding() {
        use cbc::cipher::BlockEncryptMut;

        let directory = tempfile::tempdir().expect("create buffered AES fixture directory");
        let key = [0x11_u8; 16];
        let iv = hls_sequence_iv(42);
        // Test both 1-byte PKCS#7 padding and full 16-byte PKCS#7 padding across >128KiB payloads.
        for plaintext_len in [140 * 1024 + 15, 140 * 1024] {
            let plaintext = (0..plaintext_len)
                .map(|index| u8::try_from((index * 31 + 7) % 251).expect("byte"))
                .collect::<Vec<_>>();
            let padding = 16 - (plaintext.len() % 16);
            let mut padded = plaintext.clone();
            padded.resize(
                plaintext.len() + padding,
                u8::try_from(padding).expect("pad"),
            );
            let mut encryptor = cbc::Encryptor::<Aes128>::new((&key).into(), (&iv).into());
            let mut ciphertext = Vec::with_capacity(padded.len());
            for chunk in padded.chunks_exact(16) {
                let mut block = GenericArray::clone_from_slice(chunk);
                encryptor.encrypt_block_mut(&mut block);
                ciphertext.extend_from_slice(&block);
            }
            let ciphertext_path = directory.path().join(format!("multi-{plaintext_len}.enc"));
            let plaintext_path = directory
                .path()
                .join(format!("multi-{plaintext_len}.plain"));
            tokio::fs::write(&ciphertext_path, &ciphertext)
                .await
                .expect("write multi-block ciphertext");

            let outcome = decrypt_hls_aes128_segment(
                &ciphertext_path,
                &plaintext_path,
                key,
                iv,
                &DownloadTransferControl::new(),
            )
            .await
            .expect("buffered AES-128 decryption must succeed");
            assert_eq!(
                outcome,
                HlsSegmentDownloadOutcome::Completed {
                    downloaded_bytes: u64::try_from(plaintext.len()).expect("length")
                }
            );
            let actual = tokio::fs::read(&plaintext_path)
                .await
                .expect("read decrypted multi-block plaintext");
            assert_eq!(actual, plaintext);

            // Corrupt the last ciphertext block so PKCS#7 padding validation fails.
            let mut bad_ciphertext = ciphertext;
            *bad_ciphertext.last_mut().expect("non-empty ciphertext") ^= 0xFF;
            let bad_cipher_path = directory.path().join(format!("bad-{plaintext_len}.enc"));
            let bad_plain_path = directory.path().join(format!("bad-{plaintext_len}.plain"));
            tokio::fs::write(&bad_cipher_path, &bad_ciphertext)
                .await
                .expect("write bad ciphertext");
            let error = decrypt_hls_aes128_segment(
                &bad_cipher_path,
                &bad_plain_path,
                key,
                iv,
                &DownloadTransferControl::new(),
            )
            .await
            .expect_err("corrupted PKCS#7 padding must fail");
            assert!(matches!(error, HttpDownloadError::InvalidHlsPadding));
            assert!(!bad_plain_path.exists());
        }
    }

    #[test]
    fn validator_mismatch_is_retried_before_failing_the_task() {
        let error = HttpDownloadError::ResourceValidatorMismatch {
            validator: "etag",
            expected: "\"stable-replica\"".into(),
            actual: Some("\"stale-replica\"".into()),
        };

        assert!(
            error.is_retryable_transfer(),
            "one inconsistent CDN replica must be retried without accepting its bytes"
        );
    }

    fn name_for(content_disposition: Option<&str>, url: &str) -> String {
        resolve_file_name(
            content_disposition,
            &reqwest::Url::parse(url).expect("test url"),
        )
    }

    const FALLBACK_URL: &str = "https://example.com/dl/fallback-from-url.bin";

    #[test]
    fn rfc5987_extended_filename_decodes_utf8_and_beats_the_plain_name() {
        assert_eq!(
            name_for(
                Some("attachment; filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf"),
                FALLBACK_URL
            ),
            "报告.pdf"
        );
        assert_eq!(
            name_for(
                Some(
                    "attachment; filename=\"report.pdf\"; filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf"
                ),
                FALLBACK_URL
            ),
            "报告.pdf",
            "filename* must win over the ASCII fallback regardless of order"
        );
        assert_eq!(
            name_for(
                Some(
                    "attachment; filename*=UTF-8''%E6%8A%A5%E5%91%8A.pdf; filename=\"report.pdf\""
                ),
                FALLBACK_URL
            ),
            "报告.pdf"
        );
    }

    #[test]
    fn unsupported_or_malformed_extended_filenames_fall_back_safely() {
        assert_eq!(
            name_for(
                Some("attachment; filename=\"plain.zip\"; filename*=ISO-8859-1''%e9.zip"),
                FALLBACK_URL
            ),
            "plain.zip",
            "only UTF-8 is decoded; other charsets use the plain name"
        );
        assert_eq!(
            name_for(Some("attachment; filename*=UTF-8''%E6%8A"), FALLBACK_URL),
            "fallback-from-url.bin",
            "an invalid UTF-8 sequence must not become mojibake"
        );
        assert_eq!(
            name_for(Some("attachment; filename*=UTF-8''%E6%8"), FALLBACK_URL),
            "fallback-from-url.bin",
            "a truncated escape must be rejected"
        );
    }

    #[test]
    fn quoted_filenames_keep_semicolons_and_escaped_quotes() {
        assert_eq!(
            name_for(Some("attachment; filename=\"a;b.zip\""), FALLBACK_URL),
            "a;b.zip"
        );
        assert_eq!(
            name_for(
                Some("attachment; filename=\"say \\\"hi\\\".txt\""),
                FALLBACK_URL
            ),
            "say _hi_.txt",
            "escaped quotes are unescaped and sanitized to underscores for Windows"
        );
        assert_eq!(
            name_for(
                Some("attachment; filename=plain.zip; size=10"),
                FALLBACK_URL
            ),
            "plain.zip"
        );
        assert_eq!(
            name_for(Some("inline; filename=\"x.zip\""), FALLBACK_URL),
            "x.zip"
        );
    }

    #[test]
    fn url_path_names_are_percent_decoded_but_stay_safe() {
        assert_eq!(
            name_for(
                None,
                "https://example.com/files/%E6%8A%A5%E5%91%8A.pdf?token=1"
            ),
            "报告.pdf"
        );
        assert_eq!(
            name_for(None, "https://example.com/files/a%2Fb.zip"),
            "download.bin",
            "an encoded path separator must not smuggle a directory component"
        );
        assert_eq!(
            name_for(None, "https://example.com/files/..%5C..%5Cevil.exe"),
            "download.bin"
        );
        assert_eq!(name_for(None, "https://example.com/files/"), "download.bin");
    }

    #[test]
    fn unsafe_disposition_names_never_reach_the_file_system() {
        for header in [
            "attachment; filename=\"..\\\\..\\\\evil.exe\"",
            "attachment; filename=\"CON.txt\"",
            "attachment; filename*=UTF-8''..%5C..%5Cevil.exe",
            "attachment; filename*=UTF-8''%2e%2e",
        ] {
            assert_eq!(
                name_for(Some(header), "https://example.com/"),
                "download.bin",
                "{header} must be rejected"
            );
        }
    }

    #[tokio::test]
    async fn direct_connect_failure_switches_to_opposite_family_and_latches_session() {
        use reqwest::dns::{Addrs, Name, Resolve, Resolving};
        use std::io::{Read, Write};
        use std::net::{SocketAddr, TcpListener};
        use std::sync::Arc;

        struct DualStackFixtureResolver {
            addrs: Vec<SocketAddr>,
        }
        impl Resolve for DualStackFixtureResolver {
            fn resolve(&self, _name: Name) -> Resolving {
                let addrs = self.addrs.clone();
                Box::pin(async move { Ok(Box::new(addrs.into_iter()) as Addrs) })
            }
        }

        // Bind only IPv4 on a free port; IPv6 (::1 on same port) will fail TCP connect.
        let v4_listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind v4");
        let port = v4_listener.local_addr().expect("v4 addr").port();
        if TcpListener::bind(("::1", port)).is_ok() {
            // Confirm ::1 wasn't already bound; dropping it immediately leaves ::1 closed!
        }
        v4_listener.set_nonblocking(true).expect("nonblocking");
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_ref = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            while !stop_ref.load(std::sync::atomic::Ordering::Acquire) {
                match v4_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut buf = [0_u8; 2048];
                        let _ = stream.read(&mut buf);
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nV4_OK_123",
                        );
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });

        let mut settings = NetworkSettings::default();
        settings.proxy.mode = NetworkProxyMode::Direct;
        let policy = NetworkPolicy::new(settings).expect("direct policy");
        let resolver: Arc<dyn Resolve> = Arc::new(DualStackFixtureResolver {
            addrs: vec![
                SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], port)),
                SocketAddr::from(([127, 0, 0, 1], port)),
            ],
        });
        let client = HttpDownloadClient::build_for_snapshot(
            Duration::from_secs(2),
            &policy.snapshot().expect("snapshot"),
            DownloadCertificatePolicy::Strict,
            Some(resolver),
        )
        .expect("client")
        .with_fresh_operation_session(uuid::Uuid::new_v4());

        // Pre-latch V6 on the session so the initial connect targets closed ::1 and triggers fallback.
        client
            .operation_session
            .as_ref()
            .expect("session")
            .set_preferred_family(family_fallback::AddressFamily::V6);

        let dir = tempfile::tempdir().expect("dir");
        let request = DownloadRequest {
            source_url: format!("http://dual.connect.test:{port}/file.bin"),
            save_directory: dir.path().to_path_buf(),
            save_directory_explicit: true,
            file_name: Some("file.bin".into()),
            headers: Vec::new(),
            cookie: None,
            referrer: None,
            source_page: None,
            certificate_policy: Default::default(),
            route_override: Default::default(),
            connection_limit: Some(1),
            speed_limit_bytes_per_second: None,
            expected_total_bytes: None,
            scheduled_at_unix_ms: None,
            adaptive_segment_policy: None,
            media: None,
            category_id: None,
            category_name: None,
            duplicate_strategy: Default::default(),
        };
        let probe = client
            .probe(&request)
            .await
            .expect("probe falls back to V4");
        assert_eq!(
            client
                .operation_session
                .as_ref()
                .expect("session")
                .preferred_family(),
            Some(family_fallback::AddressFamily::V4)
        );
        let outcome = client
            .download(
                &request,
                &probe,
                DownloadTaskId::new(),
                &DownloadTransferControl::new(),
                |_| {},
            )
            .await
            .expect("download succeeds via latched V4");
        assert!(matches!(
            outcome,
            DownloadTransferOutcome::Completed {
                downloaded_bytes: 9,
                ..
            }
        ));

        stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = std::net::TcpStream::connect(("127.0.0.1", port));
        let _ = server.join();
    }
}

fn valid_probe_range(response: &Response) -> bool {
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return false;
    }
    let Some(value) = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    parse_content_range(value)
        .is_some_and(|(start, end, total)| start == 0 && end == 0 && total > end)
}

fn is_hls_candidate(url: &url::Url, content_type: Option<&str>) -> bool {
    let path_is_hls = url.path().to_ascii_lowercase().ends_with(".m3u8");
    let content_type_is_hls = content_type
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .is_some_and(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "application/vnd.apple.mpegurl"
                    | "application/x-mpegurl"
                    | "application/mpegurl"
                    | "audio/mpegurl"
                    | "audio/x-mpegurl"
            )
        });
    path_is_hls || content_type_is_hls
}

fn is_dash_candidate(url: &url::Url, content_type: Option<&str>) -> bool {
    let path_is_dash = url.path().to_ascii_lowercase().ends_with(".mpd");
    let content_type_is_dash = content_type
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .is_some_and(|value| value.eq_ignore_ascii_case("application/dash+xml"));
    path_is_dash || content_type_is_dash
}

fn map_hls_probe_error(error: HlsProbeError) -> HttpDownloadError {
    match error {
        HlsProbeError::InvalidManifest(reason) => HttpDownloadError::InvalidHlsManifest(reason),
        HlsProbeError::TooManyVariants => HttpDownloadError::TooManyHlsVariants,
        HlsProbeError::MetadataTooLarge => HttpDownloadError::HlsMetadataTooLarge,
        HlsProbeError::TooManyMediaSegments => HttpDownloadError::TooManyHlsMediaSegments,
        HlsProbeError::UnsupportedFeature(feature) => {
            HttpDownloadError::UnsupportedHlsFeature(feature)
        }
    }
}

fn map_dash_error(error: DashError) -> HttpDownloadError {
    match error {
        DashError::Invalid(reason) => HttpDownloadError::InvalidDashManifest(reason),
        DashError::Unsupported(feature) => HttpDownloadError::UnsupportedDashFeature(feature),
        DashError::TooManyRepresentations => HttpDownloadError::TooManyDashRepresentations,
        DashError::TooManySegments => HttpDownloadError::TooManyDashSegments,
        DashError::MetadataTooLarge => HttpDownloadError::DashMetadataTooLarge,
    }
}

fn validate_segment_response(
    response: &Response,
    expected_start: u64,
    expected_end: u64,
    expected_total: u64,
    expected_validator: &ResourceValidator,
    require_validator_match: bool,
) -> Result<(), HttpDownloadError> {
    let status = response.status();
    if matches!(status.as_u16(), 429 | 503) {
        return Err(HttpDownloadError::Throttled {
            status: status.as_u16(),
            retry_after: response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(parse_retry_after),
        });
    }
    if !status.is_success() {
        return Err(HttpDownloadError::Status(status.as_u16()));
    }
    if response.status() != StatusCode::PARTIAL_CONTENT {
        return Err(HttpDownloadError::RangeNotHonored {
            status: response.status().as_u16(),
        });
    }
    let encoding_chain = content_encoding::parse_encoding_chain(response.headers())?;
    if !encoding_chain.is_empty() {
        return Err(HttpDownloadError::UnsupportedContentEncoding(
            content_encoding::format_encoding_chain(&encoding_chain),
        ));
    }
    let raw_content_range = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .ok_or(HttpDownloadError::MissingContentRange)?;
    let (actual_start, actual_end, actual_total) = parse_content_range(raw_content_range)
        .ok_or_else(|| HttpDownloadError::MalformedContentRange(raw_content_range.to_owned()))?;
    if (actual_start, actual_end, actual_total) != (expected_start, expected_end, expected_total) {
        return Err(HttpDownloadError::ContentRangeMismatch {
            expected_start,
            expected_end,
            expected_total,
            actual_start,
            actual_end,
            actual_total,
        });
    }
    let expected_length = expected_end - expected_start + 1;
    let actual_length = response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .or_else(|| response.content_length());
    if let Some(actual_length) = actual_length
        && actual_length != expected_length
    {
        return Err(HttpDownloadError::ContentLengthMismatch {
            expected_bytes: expected_length,
            actual_bytes: actual_length,
        });
    }
    if require_validator_match {
        validate_response_validator(response, expected_validator)?;
    }
    Ok(())
}

fn parse_retry_after(value: &str) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    let now = chrono::Utc::now();
    Some(date.signed_duration_since(now).to_std().unwrap_or_default())
}

fn validate_response_validator(
    response: &Response,
    expected: &ResourceValidator,
) -> Result<(), HttpDownloadError> {
    if let Some((validator, value)) = expected.if_range() {
        let name = if validator == "etag" {
            ETAG
        } else {
            LAST_MODIFIED
        };
        let actual = header_string(response.headers().get(name));
        if actual.as_deref().map(str::trim) != Some(value.trim()) {
            return Err(HttpDownloadError::ResourceValidatorMismatch {
                validator,
                expected: value.to_owned(),
                actual,
            });
        }
    }
    Ok(())
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let trimmed = value.trim();
    if trimmed.len() < 6 || !trimmed[..5].eq_ignore_ascii_case("bytes") {
        return None;
    }
    let rest = trimmed[5..].trim_start();
    if rest.len() == trimmed[5..].len() {
        return None;
    }
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.trim().split_once('-')?;
    Some((
        start.trim().parse().ok()?,
        end.trim().parse().ok()?,
        total.trim().parse().ok()?,
    ))
}

fn content_range_total(value: &str) -> Option<u64> {
    parse_content_range(value).map(|(_, _, total)| total)
}

fn header_u64(value: Option<&HeaderValue>) -> Option<u64> {
    value?.to_str().ok()?.trim().parse().ok()
}

fn header_string(value: Option<&HeaderValue>) -> Option<String> {
    let value = value?;
    value.to_str().ok().map(ToOwned::to_owned).or_else(|| {
        std::str::from_utf8(value.as_bytes())
            .ok()
            .map(ToOwned::to_owned)
    })
}

fn sanitize_windows_file_name(candidate: &str) -> Option<String> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip path prefixes (e.g. "../foo.zip" or "dir/foo.zip") and reject traversal.
    if trimmed == "." || trimmed == ".." || trimmed.contains(['/', '\\']) {
        return None;
    }
    if is_safe_windows_file_name(trimmed) {
        return Some(trimmed.to_owned());
    }
    let sanitized: String = trimmed
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let sanitized = sanitized.trim().trim_end_matches(['.', ' ']).to_owned();
    is_safe_windows_file_name(&sanitized).then_some(sanitized)
}

fn should_strip_cross_origin_auth(source_url: &str, final_url: &str) -> bool {
    let (Ok(src), Ok(dst)) = (url::Url::parse(source_url), url::Url::parse(final_url)) else {
        return false;
    };
    let same_origin = src.scheme() == dst.scheme()
        && src.host_str() == dst.host_str()
        && src.port_or_known_default() == dst.port_or_known_default();
    if same_origin {
        return false;
    }
    dst.query_pairs().any(|(key, _)| {
        key.eq_ignore_ascii_case("x-amz-signature")
            || key.eq_ignore_ascii_case("x-amz-credential")
            || key.eq_ignore_ascii_case("x-goog-signature")
            || key.eq_ignore_ascii_case("ossaccesskeyid")
            || key.eq_ignore_ascii_case("signature")
            || key.eq_ignore_ascii_case("sig")
    })
}

fn resolve_file_name(content_disposition: Option<&str>, final_url: &reqwest::Url) -> String {
    let candidate = content_disposition
        .and_then(content_disposition_file_name)
        .and_then(|name| sanitize_windows_file_name(&name))
        .or_else(|| {
            final_url
                .path_segments()?
                .next_back()
                .and_then(percent_decode_utf8)
                .and_then(|name| sanitize_windows_file_name(&name))
        });
    candidate.unwrap_or_else(|| "download.bin".to_owned())
}

/// Parses `Content-Disposition` parameters per RFC 6266: quoted strings may
/// contain `;` and backslash escapes, and `filename*` (RFC 5987/8187, UTF-8
/// only) wins over the plain `filename`.
fn content_disposition_file_name(value: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    for (name, parameter) in content_disposition_parameters(value) {
        if name.eq_ignore_ascii_case("filename*") {
            extended = extended.or_else(|| decode_extended_parameter(&parameter));
        } else if name.eq_ignore_ascii_case("filename") {
            plain = plain.or_else(|| Some(percent_decode_utf8(&parameter).unwrap_or(parameter)));
        }
    }
    extended.or(plain)
}

/// Splits the parameters that follow the disposition type, honouring quoted
/// strings. Malformed trailing text is ignored rather than failing the probe.
fn content_disposition_parameters(value: &str) -> Vec<(String, String)> {
    let mut parameters = Vec::new();
    let mut characters = value.chars().peekable();
    // Skip the disposition type (`attachment`, `inline`, ...).
    for character in characters.by_ref() {
        if character == ';' {
            break;
        }
    }
    loop {
        while characters
            .peek()
            .is_some_and(|c| c.is_whitespace() || *c == ';')
        {
            characters.next();
        }
        let mut name = String::new();
        while let Some(&character) = characters.peek() {
            if character == '=' || character == ';' {
                break;
            }
            name.push(character);
            characters.next();
        }
        if characters.peek() != Some(&'=') {
            if characters.peek().is_none() {
                break;
            }
            continue;
        }
        characters.next();
        while characters.peek().is_some_and(|c| c.is_whitespace()) {
            characters.next();
        }
        let mut parameter = String::new();
        if characters.peek() == Some(&'"') {
            characters.next();
            while let Some(character) = characters.next() {
                match character {
                    '\\' => {
                        if let Some(escaped) = characters.next() {
                            parameter.push(escaped);
                        }
                    }
                    '"' => break,
                    other => parameter.push(other),
                }
            }
        } else {
            while let Some(&character) = characters.peek() {
                if character == ';' {
                    break;
                }
                parameter.push(character);
                characters.next();
            }
            parameter = parameter.trim().to_owned();
        }
        parameters.push((name.trim().to_owned(), parameter));
    }
    parameters
}

/// Decodes `UTF-8''percent-encoded-name`. Other charsets and malformed values
/// yield `None` so the plain `filename` (or the URL name) is used instead.
fn decode_extended_parameter(value: &str) -> Option<String> {
    let mut parts = value.splitn(3, '\'');
    let charset = parts.next()?;
    let _language = parts.next()?;
    let encoded = parts.next()?;
    if !charset.eq_ignore_ascii_case("utf-8") {
        return None;
    }
    percent_decode_utf8(encoded)
}

/// Strict percent-decoding into UTF-8. `None` when an escape is truncated or
/// the bytes are not valid UTF-8, so a bad name never becomes mojibake.
fn percent_decode_utf8(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = bytes.get(index + 1).copied().and_then(hex_value)?;
            let low = bytes.get(index + 2).copied().and_then(hex_value)?;
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[derive(Debug, Error)]
pub enum HttpDownloadError {
    #[error(transparent)]
    InvalidRequest(#[from] DownloadRequestError),
    #[error(transparent)]
    Client(#[from] reqwest::Error),
    #[error(transparent)]
    NetworkPolicy(#[from] NetworkPolicyError),
    #[error("download followed more than 20 redirects")]
    RedirectLimitExceeded,
    #[error("unsupported HTTP Content-Encoding: {0}")]
    UnsupportedContentEncoding(String),
    #[error("failed to decode HTTP Content-Encoding stream ({0})")]
    ContentDecodingFailed(String),
    #[error("HTTP probe returned status {0}")]
    Status(u16),
    #[error("服务器繁忙（HTTP {status}）")]
    Throttled {
        status: u16,
        retry_after: Option<Duration>,
    },
    #[error("connection closed before the segment was complete")]
    ShortBody,
    #[error("the downloaded file changed; resume overlap does not match")]
    FileChanged,
    #[error("slow connection is being replaced")]
    SlowConnection,
    #[error("网站返回了网页而不是文件，请在浏览器中完成登录、验证或等待后重新下载。")]
    UnexpectedWebPage,
    #[error("download request does not contain a safe file name")]
    MissingFileName,
    #[error("download destination already exists: {0}")]
    DestinationExists(PathBuf),
    #[error(
        "insufficient disk space: {available_bytes} bytes available, {required_bytes} bytes required"
    )]
    InsufficientDiskSpace {
        available_bytes: u64,
        required_bytes: u64,
    },
    #[error("download length overflowed u64")]
    LengthOverflow,
    #[error("HTTP stall timeout must be greater than zero")]
    InvalidStallTimeout,
    #[error("HTTP response made no progress for {timeout_ms} ms")]
    Stalled { timeout_ms: u64 },
    #[error("HLS manifest exceeds the 2 MiB probe limit")]
    HlsManifestTooLarge,
    #[error("invalid HLS manifest: {0}")]
    InvalidHlsManifest(&'static str),
    #[error("HLS manifest contains more than 32 variants")]
    TooManyHlsVariants,
    #[error("HLS presentation metadata exceeds its bounded field limits")]
    HlsMetadataTooLarge,
    #[error("HLS media playlist contains too many segments")]
    TooManyHlsMediaSegments,
    #[error("HLS feature is not supported in this transfer slice: {0}")]
    UnsupportedHlsFeature(&'static str),
    #[error("HLS media segment is empty")]
    EmptyHlsSegment,
    #[error("HLS AES-128 key has {actual_bytes} bytes instead of exactly 16")]
    InvalidHlsKeyLength { actual_bytes: u64 },
    #[error("HLS AES-128 ciphertext length {actual_bytes} is not a positive block multiple")]
    InvalidHlsCiphertextLength { actual_bytes: u64 },
    #[error("HLS AES-128 segment has invalid PKCS#7 padding")]
    InvalidHlsPadding,
    #[error("HLS AES-128 decryption worker failed: {0}")]
    HlsDecryptionWorker(String),
    #[error("DASH MPD exceeds the 2 MiB probe limit")]
    DashManifestTooLarge,
    #[error("invalid DASH MPD: {0}")]
    InvalidDashManifest(&'static str),
    #[error("DASH MPD contains more than 32 Representations")]
    TooManyDashRepresentations,
    #[error("DASH MPD expands to too many Segments")]
    TooManyDashSegments,
    #[error("DASH presentation metadata exceeds its bounded limits")]
    DashMetadataTooLarge,
    #[error("DASH feature is not supported in this transfer slice: {0}")]
    UnsupportedDashFeature(&'static str),
    #[error("HLS media playlist changed since the durable transfer plan was created")]
    HlsResourceChanged,
    #[error(
        "download ended after {downloaded_bytes} bytes, expected exactly {expected_bytes} bytes"
    )]
    LengthMismatch {
        expected_bytes: u64,
        downloaded_bytes: u64,
    },
    #[error("segmented HTTP transfer requires a known resource length")]
    SegmentedTransferNeedsKnownLength,
    #[error("server ignored the requested byte range and returned HTTP {status}")]
    RangeNotHonored { status: u16 },
    #[error("partial response did not include Content-Range")]
    MissingContentRange,
    #[error("partial response contained malformed Content-Range: {0}")]
    MalformedContentRange(String),
    #[error(
        "partial response range mismatch: expected bytes {expected_start}-{expected_end}/{expected_total}, got {actual_start}-{actual_end}/{actual_total}"
    )]
    ContentRangeMismatch {
        expected_start: u64,
        expected_end: u64,
        expected_total: u64,
        actual_start: u64,
        actual_end: u64,
        actual_total: u64,
    },
    #[error(
        "partial response length mismatch: expected {expected_bytes} bytes, got {actual_bytes}"
    )]
    ContentLengthMismatch {
        expected_bytes: u64,
        actual_bytes: u64,
    },
    #[error("partial response {validator} changed: expected {expected}, got {actual:?}")]
    ResourceValidatorMismatch {
        validator: &'static str,
        expected: String,
        actual: Option<String>,
    },
    #[error("invalid HTTP header name: {0}")]
    InvalidHeaderName(String),
    #[error("invalid HTTP header value for {0}")]
    InvalidHeaderValue(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Artifact(#[from] SegmentedArtifactError),
}

impl HttpDownloadError {
    pub(crate) fn is_refused_connection(&self) -> bool {
        matches!(self, Self::Throttled { .. } | Self::Status(403))
            || matches!(self, Self::Client(error) if error.is_connect())
    }

    pub(crate) fn is_dead_link(&self) -> bool {
        matches!(self, Self::Status(401 | 403 | 404 | 410 | 416))
    }

    pub(crate) fn is_fatal_segment(&self) -> bool {
        !matches!(
            self,
            Self::Client(_)
                | Self::Status(_)
                | Self::Throttled { .. }
                | Self::ShortBody
                | Self::Stalled { .. }
                | Self::SlowConnection
        )
    }

    pub(crate) fn native_connection_refusal(&self) -> Option<&std::io::Error> {
        let Self::Client(error) = self else {
            return None;
        };
        if !error.is_connect() {
            return None;
        }
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            if let Some(native) = cause.downcast_ref::<std::io::Error>()
                && native.kind() == std::io::ErrorKind::ConnectionRefused
            {
                return Some(native);
            }
            source = cause.source();
        }
        None
    }

    pub(crate) fn allows_fresh_segmented_restart_after_resume(&self) -> bool {
        matches!(self, Self::RangeNotHonored { status: 200 })
    }

    pub(crate) fn allows_clean_single_stream_fallback(&self) -> bool {
        matches!(
            self,
            Self::RangeNotHonored { status } if (200..300).contains(status)
        ) || matches!(
            self,
            Self::MissingContentRange
                | Self::MalformedContentRange(_)
                | Self::ContentRangeMismatch { .. }
                | Self::ContentLengthMismatch { .. }
                | Self::ResourceValidatorMismatch { .. }
        )
    }

    pub(crate) fn is_retryable_transfer(&self) -> bool {
        match self {
            Self::Client(error) => {
                error.is_timeout()
                    || error.is_connect()
                    || error.is_body()
                    || error.is_request()
                    || error.is_decode()
            }
            Self::Throttled { .. } | Self::ShortBody => true,
            Self::FileChanged | Self::SlowConnection | Self::UnexpectedWebPage => false,
            Self::NetworkPolicy(_) => false,
            Self::Status(status) | Self::RangeNotHonored { status } => {
                matches!(*status, 408 | 425 | 429 | 500..=599)
            }
            Self::LengthMismatch { .. } | Self::ResourceValidatorMismatch { .. } => true,
            Self::RedirectLimitExceeded
            | Self::UnsupportedContentEncoding(_)
            | Self::ContentDecodingFailed(_) => false,
            Self::InvalidHlsKeyLength { .. }
            | Self::InvalidHlsCiphertextLength { .. }
            | Self::InvalidHlsPadding => true,
            Self::Stalled { .. } => true,
            Self::InvalidRequest(_)
            | Self::MissingFileName
            | Self::DestinationExists(_)
            | Self::InsufficientDiskSpace { .. }
            | Self::LengthOverflow
            | Self::InvalidStallTimeout
            | Self::HlsManifestTooLarge
            | Self::InvalidHlsManifest(_)
            | Self::TooManyHlsVariants
            | Self::HlsMetadataTooLarge
            | Self::TooManyHlsMediaSegments
            | Self::UnsupportedHlsFeature(_)
            | Self::EmptyHlsSegment
            | Self::HlsDecryptionWorker(_)
            | Self::HlsResourceChanged
            | Self::DashManifestTooLarge
            | Self::InvalidDashManifest(_)
            | Self::TooManyDashRepresentations
            | Self::TooManyDashSegments
            | Self::DashMetadataTooLarge
            | Self::UnsupportedDashFeature(_)
            | Self::SegmentedTransferNeedsKnownLength
            | Self::MissingContentRange
            | Self::MalformedContentRange(_)
            | Self::ContentRangeMismatch { .. }
            | Self::ContentLengthMismatch { .. }
            | Self::InvalidHeaderName(_)
            | Self::InvalidHeaderValue(_)
            | Self::Io(_)
            | Self::Artifact(_) => false,
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::Client(_) => "client",
            Self::NetworkPolicy(_) => "network_policy",
            Self::RedirectLimitExceeded => "redirect_limit",
            Self::UnsupportedContentEncoding(_) => "unsupported_content_encoding",
            Self::ContentDecodingFailed(_) => "content_decoding_failed",
            Self::Status(_) => "status",
            Self::Throttled { .. } => "throttled",
            Self::ShortBody => "short_body",
            Self::FileChanged => "file_changed",
            Self::SlowConnection => "slow_connection",
            Self::UnexpectedWebPage => "unexpected_web_page",
            Self::MissingFileName => "missing_file_name",
            Self::DestinationExists(_) => "destination_exists",
            Self::InsufficientDiskSpace { .. } => "disk_full",
            Self::LengthOverflow => "length_overflow",
            Self::InvalidStallTimeout => "invalid_stall_timeout",
            Self::Stalled { .. } => "stalled",
            Self::HlsManifestTooLarge => "hls_manifest_too_large",
            Self::InvalidHlsManifest(_) => "invalid_hls_manifest",
            Self::TooManyHlsVariants => "too_many_hls_variants",
            Self::HlsMetadataTooLarge => "hls_metadata_too_large",
            Self::TooManyHlsMediaSegments => "too_many_hls_media_segments",
            Self::UnsupportedHlsFeature(_) => "unsupported_hls_feature",
            Self::EmptyHlsSegment => "empty_hls_segment",
            Self::InvalidHlsKeyLength { .. } => "hls_key_invalid_length",
            Self::InvalidHlsCiphertextLength { .. } => "hls_ciphertext_invalid_length",
            Self::InvalidHlsPadding => "hls_padding_invalid",
            Self::HlsDecryptionWorker(_) => "hls_decryption_worker",
            Self::HlsResourceChanged => "hls_resource_changed",
            Self::DashManifestTooLarge => "dash_manifest_too_large",
            Self::InvalidDashManifest(_) => "dash_manifest_invalid",
            Self::TooManyDashRepresentations => "dash_too_many_representations",
            Self::TooManyDashSegments => "dash_too_many_segments",
            Self::DashMetadataTooLarge => "dash_metadata_too_large",
            Self::UnsupportedDashFeature(_) => "dash_feature_unsupported",
            Self::LengthMismatch { .. } => "length_mismatch",
            Self::SegmentedTransferNeedsKnownLength => "unknown_length",
            Self::RangeNotHonored { .. } => "range_not_honored",
            Self::MissingContentRange => "missing_content_range",
            Self::MalformedContentRange(_) => "malformed_content_range",
            Self::ContentRangeMismatch { .. } => "content_range_mismatch",
            Self::ContentLengthMismatch { .. } => "content_length_mismatch",
            Self::ResourceValidatorMismatch { .. } => "resource_validator_mismatch",
            Self::InvalidHeaderName(_) => "invalid_header_name",
            Self::InvalidHeaderValue(_) => "invalid_header_value",
            Self::Io(_) | Self::Artifact(_) => {
                self.io_error().map(storage_io_kind).unwrap_or("artifact")
            }
        }
    }

    pub(crate) fn io_error(&self) -> Option<&std::io::Error> {
        match self {
            Self::Io(error) | Self::Artifact(SegmentedArtifactError::Io(error)) => Some(error),
            _ => None,
        }
    }
}

fn storage_io_kind(error: &std::io::Error) -> &'static str {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        return "permission";
    }
    if is_disk_full_error(error) {
        return "disk_full";
    }
    if is_file_in_use_error(error) {
        return "file_in_use";
    }
    if is_storage_disconnected_error(error) {
        return "storage_disconnected";
    }
    "io"
}

pub(crate) fn is_disk_full_error(error: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(39 | 112))
    }
    #[cfg(not(windows))]
    {
        error.raw_os_error() == Some(28)
    }
}

pub(crate) fn is_file_in_use_error(error: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(32 | 33))
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(crate) fn is_storage_disconnected_error(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::NotConnected {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_NOT_READY (21), ERROR_GEN_FAILURE (31), ERROR_WRONG_DISK (34),
        // ERROR_BAD_NETPATH (53), ERROR_DEV_NOT_EXIST (55), ERROR_UNEXP_NET_ERR (59),
        // ERROR_NETNAME_DELETED (64), ERROR_NETWORK_ACCESS_DENIED (65),
        // ERROR_BAD_NET_NAME (67), ERROR_VOLUME_DISMOUNTED (306),
        // ERROR_MEDIA_CHANGED (1110), ERROR_NO_MEDIA_IN_DRIVE (1112),
        // ERROR_IO_DEVICE (1117), ERROR_DEVICE_REMOVED (1617),
        // ERROR_NOT_CONNECTED (2250).
        matches!(
            error.raw_os_error(),
            Some(
                21 | 31 | 34 | 53 | 55 | 59 | 64 | 65 | 67 | 306 | 1110 | 1112 | 1117 | 1617 | 2250
            )
        )
    }
    #[cfg(not(windows))]
    {
        matches!(error.raw_os_error(), Some(5 | 6 | 19 | 107 | 116))
    }
}

#[cfg(test)]
mod connection_experiments;
