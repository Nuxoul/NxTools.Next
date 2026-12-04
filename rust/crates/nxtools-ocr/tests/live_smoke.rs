use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use nxtools_ocr::{OcrPackSources, default_pack_dir, install_pack, recognize_image_file};
use uuid::Uuid;

const CHECK_IMG_URL: &str = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.1.0/resources/test_files/ch_en_num.jpg";

#[tokio::test]
#[ignore = "downloads live ONNX Runtime and PP-OCRv5 models over the network"]
async fn live_download_and_recognize_chinese_sample() {
    let temp = tempfile::tempdir().expect("tempdir");
    let pack_dir = default_pack_dir(temp.path());
    let client = reqwest::Client::builder().build().expect("http client");

    let inspection = install_pack(
        &pack_dir,
        &OcrPackSources::default(),
        &client,
        Uuid::new_v4(),
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await
    .expect("live OCR pack install should succeed");
    assert!(inspection.installed);
    println!(
        "Installed pack: {:?} ({} bytes)",
        inspection.pack_version, inspection.total_bytes
    );

    let img_bytes = client
        .get(CHECK_IMG_URL)
        .header(reqwest::header::REFERER, "https://www.modelscope.cn/")
        .send()
        .await
        .expect("fetch check image")
        .error_for_status()
        .expect("check image status")
        .bytes()
        .await
        .expect("read check image bytes");
    let img_path = temp.path().join("ch_en_num.jpg");
    std::fs::write(&img_path, &img_bytes).expect("write check image");

    let recognition =
        recognize_image_file(&pack_dir, &img_path).expect("live OCR inference should succeed");
    println!(
        "OCR elapsed={}ms lines={:?}",
        recognition.elapsed_ms, recognition.lines
    );
    assert!(
        recognition.text.contains("正品促销"),
        "expected '正品促销' in OCR output, got: {:?}",
        recognition.text
    );
}
