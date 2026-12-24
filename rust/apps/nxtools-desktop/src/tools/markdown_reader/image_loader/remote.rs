use super::{
    AtomicBool, CANCELLED, Loaded, MAX_BYTES, NetworkPolicy, TOO_LARGE, cache, current, decode,
};
use nxtools_network::NetworkOperationSnapshot;
use reqwest::{Url, header};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_URL: usize = 8192;
const MAX_REDIRECTS: usize = 3;
const ADDRESS: &str = "网络图片地址无效";
const NETWORK: &str = "网络图片请求失败";
const TIMED_OUT: &str = "网络图片加载超时";

pub(super) fn load(
    address: &str,
    policy: &NetworkPolicy,
    cancelled: &AtomicBool,
) -> Result<Loaded, &'static str> {
    if address.len() > MAX_URL {
        return Err(ADDRESS);
    }
    let url = checked_url(Url::parse(address).map_err(|_| ADDRESS)?)?;
    let generation = policy.generation();
    let snapshot = policy.snapshot().map_err(|_| "网络设置不可用")?;
    let key = cache::RemoteKey {
        url: url.to_string(),
        route: snapshot.route_key(),
        generation,
    };
    if let Some(hit) = cache::find(Some(&key), &[]) {
        current(cancelled)?;
        return Ok(hit);
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| NETWORK)?;
    let result = runtime.block_on(async {
        tokio::select! {
            result = tokio::time::timeout(TIMEOUT, request(url, &snapshot, cancelled)) => {
                result.map_err(|_| TIMED_OUT)?
            },
            () = async {
                while current(cancelled).is_ok() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            } => Err(CANCELLED),
        }
    });
    // A blocking OS DNS lookup may outlive its dropped HTTP future.
    runtime.shutdown_background();
    current(cancelled)?;
    let (bytes, cacheable) = result?;
    let loaded = decode::validate(bytes, false, cancelled)?;
    if cacheable {
        cache::insert(Some(key), &loaded);
    }
    Ok(loaded)
}

fn checked_url(mut url: Url) -> Result<Url, &'static str> {
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > MAX_URL
    {
        return Err(ADDRESS);
    }
    url.set_fragment(None);
    Ok(url)
}

async fn request(
    mut url: Url,
    snapshot: &NetworkOperationSnapshot,
    cancelled: &AtomicBool,
) -> Result<(Vec<u8>, bool), &'static str> {
    let builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .connect_timeout(Duration::from_secs(6));
    let client = snapshot
        .build_client_for_url(builder, url.as_str())
        .map_err(|_| NETWORK)?;
    let mut cacheable = true;
    for hop in 0..=MAX_REDIRECTS {
        current(cancelled)?;
        snapshot.prewarm_system_proxy(url.as_str()).await;
        current(cancelled)?;
        let mut response = client
            .get(url.clone())
            .send()
            .await
            .map_err(network_error)?;
        cacheable &= !response
            .headers()
            .get_all(header::CACHE_CONTROL)
            .iter()
            .any(|value| {
                value.to_str().is_ok_and(|raw| {
                    raw.split(',').any(|directive| {
                        let name = directive.trim();
                        name.eq_ignore_ascii_case("no-store")
                            || name.eq_ignore_ascii_case("no-cache")
                    })
                })
            });
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECTS {
                return Err("网络图片重定向次数过多");
            }
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|header| header.to_str().ok())
                .filter(|value| value.len() <= MAX_URL)
                .ok_or(ADDRESS)?;
            let next = checked_url(url.join(location).map_err(|_| ADDRESS)?)?;
            if url.scheme() == "https" && next.scheme() != "https" {
                return Err(ADDRESS);
            }
            url = next;
            continue;
        }
        if !response.status().is_success() {
            return Err("网络图片服务器返回错误");
        }
        let length = response.content_length().unwrap_or_default();
        if length > MAX_BYTES as u64 {
            return Err(TOO_LARGE);
        }
        let mut bytes = Vec::with_capacity(length as usize);
        while let Some(chunk) = response.chunk().await.map_err(network_error)? {
            current(cancelled)?;
            if chunk.len() > MAX_BYTES - bytes.len() {
                return Err(TOO_LARGE);
            }
            bytes.extend_from_slice(&chunk);
        }
        return Ok((bytes, cacheable));
    }
    Err(NETWORK)
}

fn network_error(error: reqwest::Error) -> &'static str {
    if error.is_timeout() {
        TIMED_OUT
    } else {
        NETWORK
    }
}
