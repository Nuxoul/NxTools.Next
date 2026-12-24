use super::{
    CANCELLED, MAX_BYTES, NetworkPolicy, Source, TOO_LARGE, decode, load, load_cancellable,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::io::{BufRead, BufReader, Cursor, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

fn raster(format: image::ImageFormat) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(3, 2)
        .write_to(&mut output, format)
        .expect("encode fixture");
    output.into_inner()
}

#[test]
fn local_retry_and_replacement_use_content_not_extension() {
    let dir = tempfile::tempdir().expect("temp folder");
    let path = dir.path().join("测试.jpg");
    let source = Source::Local(path.clone());
    assert_eq!(load(&source, None).err(), Some("无法读取本地图片"));
    let mut fixture = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(7, 11)
        .write_to(&mut fixture, image::ImageFormat::Png)
        .expect("local fixture");
    let png = fixture.into_inner();
    std::fs::write(&path, &png[..12]).expect("truncated PNG");
    assert_eq!(load(&source, None).err(), Some("图片解码失败"));
    std::fs::write(&path, &png).expect("replace PNG");
    let first = load(&source, None).expect("retry");
    assert_eq!(first.mime, "image/png");
    assert_eq!(first.bytes.as_ref(), &png);
    let second = load(&source, None).expect("cached");
    assert!(Arc::ptr_eq(&first.image, &second.image));
    std::fs::write(&path, raster(image::ImageFormat::Bmp)).expect("replace BMP");
    assert_eq!(load(&source, None).expect("reload").mime, "image/bmp");
    std::fs::File::create(&path)
        .expect("create file")
        .set_len(MAX_BYTES as u64 + 1)
        .expect("size file");
    assert_eq!(load(&source, None).err(), Some(TOO_LARGE));
}

#[test]
fn data_images_match_the_actual_gpui_decoder_and_export_mime() {
    use image::ImageFormat as Format;
    for (format, mime) in [
        (Format::Png, "image/png"),
        (Format::Jpeg, "image/jpeg"),
        (Format::Gif, "image/gif"),
        (Format::WebP, "image/webp"),
        (Format::Bmp, "image/bmp"),
    ] {
        let bytes = raster(format);
        let source = Source::Data(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)));
        let loaded = load(&source, None).expect("supported data URI");
        assert_eq!((loaded.width, loaded.height), (3, 2));
        assert_eq!(loaded.mime, mime);
        assert_eq!(loaded.image.format.mime_type(), mime);
        assert_eq!(loaded.image.bytes, bytes);
        loaded
            .image
            .to_image_data(gpui_kit::SvgRenderer::new(Arc::new(())))
            .expect("GPUI render image");
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            load_cancellable(&source, None, &cancelled).err(),
            Some(CANCELLED)
        );
    }
    let png = STANDARD.encode(raster(Format::Png));
    for uri in [
        format!("data:text/plain;base64,{png}"),
        format!("data:image/jpeg;base64,{png}"),
        format!("data:image/png,{png}"),
        "data:image/png;base64,***".to_string(),
    ] {
        assert!(load(&Source::Data(uri), None).is_err());
    }
}

#[test]
fn oversized_canvas_and_animation_are_not_handed_to_gpui() {
    let mut gif = raster(image::ImageFormat::Gif);
    gif[6..10].copy_from_slice(&[0xff; 4]);
    let source = Source::Data(format!("data:image/gif;base64,{}", STANDARD.encode(gif)));
    assert_eq!(load(&source, None).err(), Some(TOO_LARGE));
    let mut animation = Vec::new();
    image::codecs::gif::GifEncoder::new(&mut animation)
        .encode_frames((0..3).map(|_| image::Frame::new(image::RgbaImage::new(2, 2))))
        .expect("three frames");
    let sample = Source::Data(format!(
        "data:image/gif;base64,{}",
        STANDARD.encode(&animation)
    ));
    assert_eq!(
        load(&sample, None).expect("animation").decoded_bytes,
        3 * 2 * 2 * 4
    );
    animation.clear();
    image::codecs::gif::GifEncoder::new(&mut animation)
        .encode_frames(
            (0..=decode::MAX_FRAMES).map(|_| image::Frame::new(image::RgbaImage::new(1, 1))),
        )
        .expect("animated fixture");
    let source = Source::Data(format!(
        "data:image/gif;base64,{}",
        STANDARD.encode(animation)
    ));
    assert_eq!(load(&source, None).err(), Some(TOO_LARGE));
}

#[test]
fn svg_is_local_passive_and_bounded_even_after_a_cache_hit() {
    let dir = tempfile::tempdir().expect("temp folder");
    let path = dir.path().join("icon.svg");
    let local = Source::Local(path.clone());
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 24"><rect width="8" height="8"/></svg>"#;
    std::fs::write(&path, svg).expect("write SVG");
    let loaded = load(&local, None).expect("local SVG");
    assert_eq!((loaded.width, loaded.height), (32, 24));
    assert_eq!(loaded.image.format, gpui_kit::ImageFormat::Svg);
    assert_eq!(loaded.decoded_bytes, 32 * 24 * 4 * 4);
    loaded
        .image
        .to_image_data(gpui_kit::SvgRenderer::new(Arc::new(())))
        .expect("rasterize");
    let data = Source::Data(format!(
        "data:image/svg+xml;base64,{}",
        STANDARD.encode(svg)
    ));
    assert!(load(&data, None).is_err());
    for contents in [
        "<script>alert(1)</script>",
        "<g onload='alert(1)'/>",
        "<image href='//example.invalid/x.png'/>",
        "<path fill='url(https://example.invalid/x)'/>",
        "<style>@import 'x.css';</style>",
        "<foreignObject/>",
        "<path>",
    ] {
        std::fs::write(
            &path,
            format!("<svg width='10' height='8'>{contents}</svg>"),
        )
        .expect("write invalid SVG");
        assert!(load(&local, None).is_err());
    }
    std::fs::write(&path, "<svg width='50000' height='40000'/>").expect("large SVG");
    assert_eq!(load(&local, None).err(), Some(TOO_LARGE));
}

#[test]
fn remote_uses_the_policy_proxy_retries_and_never_bypasses_permission() {
    use nxtools_core::{NetworkProxyMode, NetworkProxySettings, NetworkSettings};
    let listener = TcpListener::bind("127.0.0.1:0").expect("fixture proxy");
    listener.set_nonblocking(true).expect("bounded accept");
    let port = listener.local_addr().expect("proxy address").port();
    let policy = NetworkPolicy::new(NetworkSettings {
        proxy: NetworkProxySettings {
            mode: NetworkProxyMode::ManualHttp,
            host: "127.0.0.1".into(),
            port,
        },
        site_rules: Vec::new(),
    })
    .expect("manual policy");
    let worker = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        for attempt in 0..3 {
            let mut stream = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(Instant::now() < deadline, "proxy accept timeout");
                thread::sleep(Duration::from_millis(5));
            };
            stream.set_nonblocking(false).expect("blocking stream");
            let timeout = Some(Duration::from_secs(2));
            stream.set_read_timeout(timeout).expect("read deadline");
            stream.set_write_timeout(timeout).expect("write deadline");
            let headers: Vec<_> = BufReader::new(&stream)
                .lines()
                .take(64)
                .map(|line| line.expect("request line").to_ascii_lowercase())
                .take_while(|line| !line.is_empty())
                .collect();
            assert!(headers[0].starts_with("get http://reader.invalid/asset "));
            assert!(headers.iter().all(|h| !h.contains("authorization:")
                && !h.starts_with("cookie:")
                && !h.starts_with("referer:")));
            if attempt == 0 {
                stream
                    .write_all(b"HTTP/1.1 302 Found\r\nLocation: http://user:secret@reader.invalid/other\r\nContent-Length: 0\r\n\r\n")
                    .expect("unsafe redirect");
            } else if attempt == 1 {
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                    MAX_BYTES + 1
                )
                .expect("oversized response");
            } else {
                let png = raster(image::ImageFormat::Png);
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                    png.len()
                )
                .expect("headers");
                stream.write_all(&png).expect("body");
            }
        }
    });
    let source = Source::Remote("http://reader.invalid/asset".into());
    let unauthorized = Source::Remote("http://user:secret@reader.invalid/asset".into());
    assert!(load(&unauthorized, Some(&policy)).is_err());
    assert!(load(&source, None).is_err());
    assert!(load(&source, Some(&policy)).is_err());
    assert_eq!(load(&source, Some(&policy)).err(), Some(TOO_LARGE));
    let loaded = load(&source, Some(&policy)).expect("retry via manual proxy");
    worker.join().expect("proxy assertions");
    assert_eq!(loaded.mime, "image/png");
    assert!(load(&source, None).is_err());
    assert!(load(&source, Some(&policy)).is_ok());
}

#[test]
fn cancellation_retires_an_in_flight_proxy_look_up() {
    use nxtools_core::{NetworkProxyMode, NetworkProxySettings, NetworkSettings};
    use nxtools_network::{SystemPacFuture, SystemPacResolver};

    struct PendingProxy(Arc<AtomicBool>);
    impl SystemPacResolver for PendingProxy {
        fn resolve_for_url<'a>(&'a self, _: &'a str) -> SystemPacFuture<'a> {
            Box::pin(async move {
                self.0.store(true, Ordering::Relaxed);
                std::future::pending().await
            })
        }
    }

    let policy = NetworkPolicy::new(NetworkSettings {
        proxy: NetworkProxySettings {
            mode: NetworkProxyMode::System,
            ..Default::default()
        },
        site_rules: Vec::new(),
    })
    .expect("system policy");
    let flag = Arc::new(AtomicBool::new(false));
    policy.set_system_pac_resolver(Some(Arc::new(PendingProxy(flag.clone()))));
    let source = Source::Remote("https://pending.invalid/image".into());
    let start = Instant::now();
    assert_eq!(
        load_cancellable(&source, Some(&policy), &flag).err(),
        Some(CANCELLED)
    );
    assert!(start.elapsed() < Duration::from_secs(5));
}
