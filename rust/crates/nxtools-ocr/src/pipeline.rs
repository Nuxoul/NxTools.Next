//! Dynamic ONNX Runtime PP-OCRv5 inference pipeline (det -> cls -> rec).

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::Instant;

use ort::session::{Session, builder::GraphOptimizationLevel};
use ort::value::Tensor;

use crate::geometry::{BgrImage, DbPostProcessParams, extract_text_boxes, perspective_crop};
use crate::pack::{
    CLS_MODEL_FILE, DET_MODEL_FILE, ORT_DLL_FILE, REC_DICT_FILE, REC_MODEL_FILE, is_pack_installed,
};
use crate::{OcrError, OcrLine, OcrRecognition};

const GLOBAL_MAX_SIDE_LEN: usize = 1600;
const GLOBAL_MIN_SIDE_LEN: usize = 30;
const GLOBAL_MIN_HEIGHT: usize = 30;
const GLOBAL_WIDTH_HEIGHT_RATIO: f32 = 8.0;
const DET_MAX_RESIZED_SIDE: usize = 1600;
const CLS_HEIGHT: usize = 48;
const CLS_WIDTH: usize = 192;
const CLS_BATCH_SIZE: usize = 4;
const CLS_THRESH: f32 = 0.9;
const REC_HEIGHT: usize = 48;
const REC_MIN_WIDTH: usize = 320;
const REC_MAX_BATCH_SIZE: usize = 4;
const TEXT_SCORE_THRESH: f32 = 0.5;

pub fn recognize_image_file(
    pack_dir: &Path,
    image_path: &Path,
) -> Result<OcrRecognition, OcrError> {
    let started = Instant::now();
    if !is_pack_installed(pack_dir) {
        return Err(OcrError::PackNotInstalled(pack_dir.display().to_string()));
    }
    if !image_path.is_file() {
        return Err(OcrError::Image(format!(
            "图片文件不存在：{}",
            image_path.display()
        )));
    }

    let dyn_img = image::open(image_path)
        .map_err(|error| OcrError::Image(format!("无法解码图片：{error}")))?;
    let image_width = dyn_img.width();
    let image_height = dyn_img.height();
    let mut image = BgrImage::from_dynamic_image(dyn_img)?;
    image = resize_within_global_bounds(image);
    let scaled_w = image.width;
    let scaled_h = image.height;

    let pad_top = compute_vertical_padding(image.width, image.height);
    if pad_top > 0 {
        image = image.pad_vertical(pad_top, pad_top);
    }

    let ort_dll = pack_dir.join(ORT_DLL_FILE);
    ort::init_from(ort_dll.to_string_lossy())
        .commit()
        .map_err(|error| OcrError::Inference(format!("加载 ONNX Runtime 失败：{error}")))?;

    let threads = std::thread::available_parallelism()
        .map(|count| count.get().clamp(1, 2))
        .unwrap_or(2);

    // Load and release each stage session sequentially so det/cls/rec weights and arenas never overlap.
    let boxes = {
        let mut det_session = load_session(&pack_dir.join(DET_MODEL_FILE), threads)?;
        run_det(&mut det_session, &image)?
    };
    if boxes.is_empty() {
        return Ok(OcrRecognition {
            lines: Vec::new(),
            text: String::new(),
            image_width,
            image_height,
            elapsed_ms: started.elapsed().as_millis() as u64,
        });
    }

    let mut crops: Vec<BgrImage> = boxes
        .iter()
        .map(|quad| perspective_crop(&image, *quad))
        .collect();
    drop(image);

    {
        let mut cls_session = load_session(&pack_dir.join(CLS_MODEL_FILE), threads)?;
        run_cls(&mut cls_session, &mut crops)?;
    }

    let decoded = {
        let mut rec_session = load_session(&pack_dir.join(REC_MODEL_FILE), threads)?;
        let decoder = load_ctc_decoder(&rec_session, &pack_dir.join(REC_DICT_FILE))?;
        run_rec(&mut rec_session, &decoder, &crops)?
    };
    drop(crops);

    let lines: Vec<OcrLine> = boxes
        .into_iter()
        .zip(decoded)
        .filter_map(|(quad, mut line)| {
            if line.score < TEXT_SCORE_THRESH || line.text.trim().is_empty() {
                return None;
            }
            line.quad =
                map_quad_to_original(quad, pad_top, scaled_w, scaled_h, image_width, image_height);
            Some(line)
        })
        .collect();
    let text = lines
        .iter()
        .map(|line| line.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    Ok(OcrRecognition {
        lines,
        text,
        image_width,
        image_height,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

pub(crate) fn map_quad_to_original(
    quad: crate::geometry::Quad,
    pad_top: usize,
    scaled_w: usize,
    scaled_h: usize,
    orig_w: u32,
    orig_h: u32,
) -> [[f32; 2]; 4] {
    let sx = orig_w as f32 / scaled_w.max(1) as f32;
    let sy = orig_h as f32 / scaled_h.max(1) as f32;
    let max_x = orig_w as f32;
    let max_y = orig_h as f32;
    let pad = pad_top as f32;
    quad.map(|[x, y]| {
        [
            (x * sx).clamp(0.0, max_x),
            ((y - pad) * sy).clamp(0.0, max_y),
        ]
    })
}

fn load_session(model_path: &Path, threads: usize) -> Result<Session, OcrError> {
    Session::builder()
        .and_then(|builder| builder.with_optimization_level(GraphOptimizationLevel::Level3))
        .and_then(|builder| builder.with_intra_threads(threads))
        .and_then(|builder| builder.with_inter_threads(1))
        .and_then(|builder| builder.with_parallel_execution(false))
        .and_then(|builder| builder.with_memory_pattern(false))
        .and_then(|builder| builder.with_intra_op_spinning(false))
        .and_then(|builder| builder.with_inter_op_spinning(false))
        .and_then(|builder| builder.commit_from_file(model_path))
        .map_err(|error| {
            OcrError::Inference(format!(
                "加载模型 {} 失败：{error}",
                model_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("model.onnx")
            ))
        })
}

fn resize_within_global_bounds(mut img: BgrImage) -> BgrImage {
    let max_side = img.width.max(img.height);
    if max_side > GLOBAL_MAX_SIDE_LEN {
        let ratio = GLOBAL_MAX_SIDE_LEN as f32 / max_side as f32;
        let nw = ((img.width as f32 * ratio).round() as usize).max(1);
        let nh = ((img.height as f32 * ratio).round() as usize).max(1);
        img = img.resize_bilinear(nw, nh);
    }
    let min_side = img.width.min(img.height);
    if min_side < GLOBAL_MIN_SIDE_LEN {
        let ratio = GLOBAL_MIN_SIDE_LEN as f32 / min_side.max(1) as f32;
        let nw = ((img.width as f32 * ratio).round() as usize).max(1);
        let nh = ((img.height as f32 * ratio).round() as usize).max(1);
        img = img.resize_bilinear(nw, nh);
    }
    img
}

fn compute_vertical_padding(width: usize, height: usize) -> usize {
    let wide_strip = width as f32 / height.max(1) as f32 > GLOBAL_WIDTH_HEIGHT_RATIO;
    if height > GLOBAL_MIN_HEIGHT && !wide_strip {
        return 0;
    }
    let target_h =
        ((width as f32 / GLOBAL_WIDTH_HEIGHT_RATIO).max(GLOBAL_MIN_HEIGHT as f32) as usize) * 2;
    target_h.abs_diff(height) / 2
}

pub(crate) fn det_resize_dimensions(width: usize, height: usize) -> (usize, usize) {
    let max_side = width.max(height).max(1);
    let ratio = if max_side > DET_MAX_RESIZED_SIDE {
        DET_MAX_RESIZED_SIDE as f32 / max_side as f32
    } else {
        1.0
    };
    let resize_w = ((((width as f32 * ratio) / 32.0).round() as usize) * 32).max(32);
    let resize_h = ((((height as f32 * ratio) / 32.0).round() as usize) * 32).max(32);
    (resize_w, resize_h)
}

fn normalize_bgr_to_nchw(img: &BgrImage) -> Vec<f32> {
    let plane = img.width * img.height;
    let mut out = vec![0.0_f32; 3 * plane];
    for idx in 0..plane {
        let src = idx * 3;
        out[idx] = (img.data[src] as f32 / 255.0 - 0.5) / 0.5;
        out[plane + idx] = (img.data[src + 1] as f32 / 255.0 - 0.5) / 0.5;
        out[2 * plane + idx] = (img.data[src + 2] as f32 / 255.0 - 0.5) / 0.5;
    }
    out
}

fn run_det(
    session: &mut Session,
    image: &BgrImage,
) -> Result<Vec<crate::geometry::Quad>, OcrError> {
    let (resize_w, resize_h) = det_resize_dimensions(image.width, image.height);
    let input_data = {
        let resized = image.resize_bilinear(resize_w, resize_h);
        normalize_bgr_to_nchw(&resized)
    };
    let tensor = Tensor::from_array(([1usize, 3, resize_h, resize_w], input_data))
        .map_err(|error| OcrError::Inference(format!("构造检测输入失败：{error}")))?;
    let outputs = session
        .run(ort::inputs![tensor])
        .map_err(|error| OcrError::Inference(format!("文本检测推理失败：{error}")))?;
    let (_, output_value) = outputs
        .iter()
        .next()
        .ok_or_else(|| OcrError::Inference("文本检测模型无输出".to_owned()))?;
    let (shape, prob_map) = output_value
        .try_extract_tensor::<f32>()
        .map_err(|error| OcrError::Inference(format!("读取文本检测输出失败：{error}")))?;
    if shape.len() != 4 {
        return Err(OcrError::Inference(format!(
            "文本检测输出维度异常：{shape:?}"
        )));
    }
    let map_h = shape[2] as usize;
    let map_w = shape[3] as usize;
    Ok(extract_text_boxes(
        prob_map,
        map_w,
        map_h,
        image.width,
        image.height,
        &DbPostProcessParams::default(),
    ))
}

fn run_cls(session: &mut Session, crops: &mut [BgrImage]) -> Result<(), OcrError> {
    let sample_len = 3 * CLS_HEIGHT * CLS_WIDTH;
    for batch_start in (0..crops.len()).step_by(CLS_BATCH_SIZE) {
        let batch_end = (batch_start + CLS_BATCH_SIZE).min(crops.len());
        let batch_len = batch_end - batch_start;
        let mut batch_data = vec![0.0_f32; batch_len * sample_len];

        for (offset, crop) in crops[batch_start..batch_end].iter().enumerate() {
            let ratio = crop.width as f32 / crop.height.max(1) as f32;
            let resized_w = ((CLS_HEIGHT as f32 * ratio).ceil() as usize).clamp(1, CLS_WIDTH);
            let resized = crop.resize_bilinear(resized_w, CLS_HEIGHT);
            write_padded_nchw(
                &resized,
                CLS_HEIGHT,
                CLS_WIDTH,
                &mut batch_data[offset * sample_len..(offset + 1) * sample_len],
            );
        }

        let tensor = Tensor::from_array(([batch_len, 3, CLS_HEIGHT, CLS_WIDTH], batch_data))
            .map_err(|error| OcrError::Inference(format!("构造方向分类输入失败：{error}")))?;
        let outputs = session
            .run(ort::inputs![tensor])
            .map_err(|error| OcrError::Inference(format!("方向分类推理失败：{error}")))?;
        let (_, output_value) = outputs
            .iter()
            .next()
            .ok_or_else(|| OcrError::Inference("方向分类模型无输出".to_owned()))?;
        let (shape, probs) = output_value
            .try_extract_tensor::<f32>()
            .map_err(|error| OcrError::Inference(format!("读取方向分类输出失败：{error}")))?;
        if shape.len() != 2 || shape[1] < 2 {
            continue;
        }
        let cols = shape[1] as usize;
        for (offset, crop) in crops[batch_start..batch_end].iter_mut().enumerate() {
            let base = offset * cols;
            if base + 1 < probs.len()
                && probs[base + 1] > probs[base]
                && probs[base + 1] >= CLS_THRESH
            {
                *crop = crop.rotate_180();
            }
        }
    }
    Ok(())
}

pub(crate) fn rec_batch_limit(dst_w: usize) -> usize {
    if dst_w > 1024 {
        1
    } else if dst_w > 640 {
        2
    } else {
        REC_MAX_BATCH_SIZE
    }
}

fn run_rec(
    session: &mut Session,
    decoder: &CtcDecoder,
    crops: &[BgrImage],
) -> Result<Vec<OcrLine>, OcrError> {
    let mut indices: Vec<usize> = (0..crops.len()).collect();
    indices.sort_by(|&a, &b| {
        let ra = crops[a].width as f32 / crops[a].height.max(1) as f32;
        let rb = crops[b].width as f32 / crops[b].height.max(1) as f32;
        ra.total_cmp(&rb)
    });

    let mut results = vec![
        OcrLine {
            text: String::new(),
            score: 0.0,
            quad: [[0.0; 2]; 4],
        };
        crops.len()
    ];

    let mut start = 0usize;
    while start < indices.len() {
        let first_idx = indices[start];
        let first_ratio = (crops[first_idx].width as f32 / crops[first_idx].height.max(1) as f32)
            .max(REC_MIN_WIDTH as f32 / REC_HEIGHT as f32);
        let first_w = ((REC_HEIGHT as f32 * first_ratio).ceil() as usize).max(REC_MIN_WIDTH);
        let mut end = (start + rec_batch_limit(first_w)).min(indices.len());
        // Shrink batch if its widest crop would exceed the adaptive width threshold.
        while end - start > 1 {
            let widest_idx = indices[end - 1];
            let ratio = (crops[widest_idx].width as f32 / crops[widest_idx].height.max(1) as f32)
                .max(REC_MIN_WIDTH as f32 / REC_HEIGHT as f32);
            let candidate_w = ((REC_HEIGHT as f32 * ratio).ceil() as usize).max(REC_MIN_WIDTH);
            if end - start <= rec_batch_limit(candidate_w) {
                break;
            }
            end -= 1;
        }
        let chunk = &indices[start..end];
        start = end;

        let mut max_wh_ratio = REC_MIN_WIDTH as f32 / REC_HEIGHT as f32;
        for &idx in chunk {
            let ratio = crops[idx].width as f32 / crops[idx].height.max(1) as f32;
            max_wh_ratio = max_wh_ratio.max(ratio);
        }
        let dst_w = ((REC_HEIGHT as f32 * max_wh_ratio).ceil() as usize).max(REC_MIN_WIDTH);
        let sample_len = 3 * REC_HEIGHT * dst_w;
        let mut batch_data = vec![0.0_f32; chunk.len() * sample_len];

        for (offset, &idx) in chunk.iter().enumerate() {
            let crop = &crops[idx];
            let ratio = crop.width as f32 / crop.height.max(1) as f32;
            let resized_w = ((REC_HEIGHT as f32 * ratio).ceil() as usize).clamp(1, dst_w);
            let resized = crop.resize_bilinear(resized_w, REC_HEIGHT);
            write_padded_nchw(
                &resized,
                REC_HEIGHT,
                dst_w,
                &mut batch_data[offset * sample_len..(offset + 1) * sample_len],
            );
        }

        let tensor = Tensor::from_array(([chunk.len(), 3, REC_HEIGHT, dst_w], batch_data))
            .map_err(|error| OcrError::Inference(format!("构造文字识别输入失败：{error}")))?;
        let outputs = session
            .run(ort::inputs![tensor])
            .map_err(|error| OcrError::Inference(format!("文字识别推理失败：{error}")))?;
        let (_, output_value) = outputs
            .iter()
            .next()
            .ok_or_else(|| OcrError::Inference("文字识别模型无输出".to_owned()))?;
        let (shape, logits) = output_value
            .try_extract_tensor::<f32>()
            .map_err(|error| OcrError::Inference(format!("读取文字识别输出失败：{error}")))?;
        if shape.len() != 3 {
            return Err(OcrError::Inference(format!(
                "文字识别输出维度异常：{shape:?}"
            )));
        }
        let batch_size = shape[0] as usize;
        let timesteps = shape[1] as usize;
        let classes = shape[2] as usize;
        let decoded = decoder.decode_batch(logits, batch_size, timesteps, classes);
        for (&orig_idx, line) in chunk.iter().zip(decoded) {
            results[orig_idx] = line;
        }
    }

    Ok(results)
}

fn write_padded_nchw(img: &BgrImage, dst_h: usize, dst_w: usize, dst: &mut [f32]) {
    let plane = dst_h * dst_w;
    let copy_h = img.height.min(dst_h);
    let copy_w = img.width.min(dst_w);
    for y in 0..copy_h {
        let src_row = y * img.width * 3;
        let dst_row = y * dst_w;
        for x in 0..copy_w {
            let s = src_row + x * 3;
            let d = dst_row + x;
            dst[d] = (img.data[s] as f32 / 255.0 - 0.5) / 0.5;
            dst[plane + d] = (img.data[s + 1] as f32 / 255.0 - 0.5) / 0.5;
            dst[2 * plane + d] = (img.data[s + 2] as f32 / 255.0 - 0.5) / 0.5;
        }
    }
}

fn load_ctc_decoder(session: &Session, dict_path: &Path) -> Result<CtcDecoder, OcrError> {
    if let Ok(meta) = session.metadata()
        && let Ok(Some(raw)) = meta.custom("character")
        && !raw.trim().is_empty()
    {
        let chars: Vec<String> = raw.lines().map(ToOwned::to_owned).collect();
        return Ok(CtcDecoder::from_characters(chars));
    }
    let file = File::open(dict_path)?;
    let reader = BufReader::new(file);
    let mut chars = Vec::new();
    for line in reader.lines() {
        let line = line?;
        chars.push(line.trim_end_matches(['\r', '\n']).to_owned());
    }
    if chars.is_empty() {
        return Err(OcrError::Inference("OCR 字典文件为空".to_owned()));
    }
    Ok(CtcDecoder::from_characters(chars))
}

#[derive(Debug, Clone)]
pub(crate) struct CtcDecoder {
    table: Vec<String>,
}

impl CtcDecoder {
    pub(crate) fn from_characters(mut characters: Vec<String>) -> Self {
        characters.insert(0, "blank".to_owned());
        characters.push(" ".to_owned());
        Self { table: characters }
    }

    pub(crate) fn decode_batch(
        &self,
        preds: &[f32],
        batch_size: usize,
        timesteps: usize,
        classes: usize,
    ) -> Vec<OcrLine> {
        let mut out = Vec::with_capacity(batch_size);
        let sample_stride = timesteps.saturating_mul(classes);
        for b in 0..batch_size {
            let sample_start = b * sample_stride;
            let mut text = String::new();
            let mut score_sum = 0.0_f32;
            let mut token_count = 0usize;
            let mut prev_token = 0usize;

            for t in 0..timesteps {
                let row_start = sample_start + t * classes;
                let row_end = (row_start + classes).min(preds.len());
                if row_start >= row_end {
                    break;
                }
                let (mut best_idx, mut best_val) = (0usize, f32::NEG_INFINITY);
                for (c, &val) in preds[row_start..row_end].iter().enumerate() {
                    if val > best_val {
                        best_val = val;
                        best_idx = c;
                    }
                }
                if best_idx != 0
                    && best_idx != prev_token
                    && let Some(ch) = self.table.get(best_idx)
                {
                    text.push_str(ch);
                    score_sum += best_val;
                    token_count += 1;
                }
                prev_token = best_idx;
            }
            let score = if token_count == 0 {
                0.0
            } else {
                score_sum / token_count as f32
            };
            out.push(OcrLine {
                text,
                score,
                quad: [[0.0; 2]; 4],
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctc_decoder_collapses_repeats_skips_blank_and_maps_space() {
        let decoder = CtcDecoder::from_characters(vec!["你".into(), "好".into(), "A".into()]);
        // table: [0="blank", 1="你", 2="好", 3="A", 4=" "]
        let classes = 5;
        let timesteps = 7;
        let mut preds = vec![0.0_f32; timesteps * classes];
        let seq = [
            (1, 0.9),
            (1, 0.8),
            (0, 0.99),
            (2, 0.95),
            (4, 0.85),
            (3, 0.9),
            (3, 0.7),
        ];
        for (t, (tok, prob)) in seq.into_iter().enumerate() {
            preds[t * classes + tok] = prob;
        }
        let decoded = decoder.decode_batch(&preds, 1, timesteps, classes);
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].text, "你好 A");
        assert!((decoded[0].score - ((0.9 + 0.95 + 0.85 + 0.9) / 4.0)).abs() < 1e-5);
    }

    #[test]
    fn det_resize_aligns_to_32_and_respects_bounds() {
        let (w, h) = det_resize_dimensions(323, 430);
        assert_eq!((w, h), (320, 416));
        let (lw, lh) = det_resize_dimensions(3000, 1500);
        assert_eq!(lw % 32, 0);
        assert_eq!(lh % 32, 0);
        assert!(lw <= DET_MAX_RESIZED_SIDE && lh <= DET_MAX_RESIZED_SIDE);
        assert_eq!(rec_batch_limit(320), 4);
        assert_eq!(rec_batch_limit(800), 2);
        assert_eq!(rec_batch_limit(1400), 1);
    }

    #[test]
    fn map_quad_to_original_unpads_scales_and_clamps() {
        let mapped = map_quad_to_original(
            [[100.0, 40.0], [500.0, 40.0], [500.0, 90.0], [100.0, 90.0]],
            20,
            1000,
            500,
            2000,
            1000,
        );
        assert_eq!(
            mapped,
            [
                [200.0, 40.0],
                [1000.0, 40.0],
                [1000.0, 140.0],
                [200.0, 140.0]
            ]
        );

        // Coordinates slightly inside vertical padding clamp cleanly to [0, orig].
        let clamped = map_quad_to_original(
            [[-5.0, 10.0], [1200.0, 10.0], [1200.0, 600.0], [-5.0, 600.0]],
            20,
            1000,
            500,
            2000,
            1000,
        );
        assert_eq!(
            clamped,
            [[0.0, 0.0], [2000.0, 0.0], [2000.0, 1000.0], [0.0, 1000.0]]
        );
    }
}
