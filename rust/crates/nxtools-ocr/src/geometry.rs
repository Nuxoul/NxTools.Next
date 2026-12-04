//! Pure safe Rust image transforms, DBNet text box extraction, and perspective cropping.

use std::collections::VecDeque;

use image::DynamicImage;

use crate::OcrError;

pub type Quad = [[f32; 2]; 4];

#[derive(Debug, Clone)]
pub struct BgrImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl BgrImage {
    pub fn from_dynamic_image(img: DynamicImage) -> Result<Self, OcrError> {
        let rgb = img.to_rgb8();
        let width = rgb.width() as usize;
        let height = rgb.height() as usize;
        if width == 0 || height == 0 {
            return Err(OcrError::Image("图片尺寸为空".to_owned()));
        }
        let raw = rgb.into_raw();
        let mut data = vec![0u8; raw.len()];
        for (src, dst) in raw.chunks_exact(3).zip(data.chunks_exact_mut(3)) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub fn resize_bilinear(&self, dst_w: usize, dst_h: usize) -> Self {
        let dst_w = dst_w.max(1);
        let dst_h = dst_h.max(1);
        if self.width == dst_w && self.height == dst_h {
            return self.clone();
        }
        let mut out = vec![0u8; dst_w * dst_h * 3];
        let scale_x = self.width as f32 / dst_w as f32;
        let scale_y = self.height as f32 / dst_h as f32;

        for y in 0..dst_h {
            let sy = ((y as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (self.height - 1) as f32);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(self.height - 1);
            let fy = sy - y0 as f32;
            let wy0 = 1.0 - fy;
            let wy1 = fy;
            let row0 = y0 * self.width * 3;
            let row1 = y1 * self.width * 3;
            let dst_row = y * dst_w * 3;

            for x in 0..dst_w {
                let sx = ((x as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (self.width - 1) as f32);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(self.width - 1);
                let fx = sx - x0 as f32;
                let wx0 = 1.0 - fx;
                let wx1 = fx;

                let i00 = row0 + x0 * 3;
                let i01 = row0 + x1 * 3;
                let i10 = row1 + x0 * 3;
                let i11 = row1 + x1 * 3;
                let dst = dst_row + x * 3;

                for c in 0..3 {
                    let top = self.data[i00 + c] as f32 * wx0 + self.data[i01 + c] as f32 * wx1;
                    let bot = self.data[i10 + c] as f32 * wx0 + self.data[i11 + c] as f32 * wx1;
                    let value = (top * wy0 + bot * wy1).round().clamp(0.0, 255.0);
                    out[dst + c] = value as u8;
                }
            }
        }
        Self {
            width: dst_w,
            height: dst_h,
            data: out,
        }
    }

    pub fn pad_vertical(&self, pad_top: usize, pad_bottom: usize) -> Self {
        if pad_top == 0 && pad_bottom == 0 {
            return self.clone();
        }
        let new_h = self.height + pad_top + pad_bottom;
        let row_bytes = self.width * 3;
        let mut out = vec![0u8; new_h * row_bytes];
        let offset = pad_top * row_bytes;
        out[offset..offset + self.data.len()].copy_from_slice(&self.data);
        Self {
            width: self.width,
            height: new_h,
            data: out,
        }
    }

    pub fn rotate_180(&self) -> Self {
        let mut out = vec![0u8; self.data.len()];
        let pixels = self.width * self.height;
        for idx in 0..pixels {
            let src = idx * 3;
            let dst = (pixels - 1 - idx) * 3;
            out[dst..dst + 3].copy_from_slice(&self.data[src..src + 3]);
        }
        Self {
            width: self.width,
            height: self.height,
            data: out,
        }
    }

    pub fn rotate_90_ccw(&self) -> Self {
        let dst_w = self.height;
        let dst_h = self.width;
        let mut out = vec![0u8; self.data.len()];
        for y in 0..self.height {
            for x in 0..self.width {
                let dst_x = y;
                let dst_y = self.width - 1 - x;
                let src = (y * self.width + x) * 3;
                let dst = (dst_y * dst_w + dst_x) * 3;
                out[dst..dst + 3].copy_from_slice(&self.data[src..src + 3]);
            }
        }
        Self {
            width: dst_w,
            height: dst_h,
            data: out,
        }
    }

    fn sample_bilinear(&self, x: f32, y: f32) -> [u8; 3] {
        let sx = x.clamp(0.0, (self.width - 1) as f32);
        let sy = y.clamp(0.0, (self.height - 1) as f32);
        let x0 = sx.floor() as usize;
        let y0 = sy.floor() as usize;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let fx = sx - x0 as f32;
        let fy = sy - y0 as f32;
        let i00 = (y0 * self.width + x0) * 3;
        let i01 = (y0 * self.width + x1) * 3;
        let i10 = (y1 * self.width + x0) * 3;
        let i11 = (y1 * self.width + x1) * 3;
        let mut pixel = [0u8; 3];
        for (c, channel) in pixel.iter_mut().enumerate() {
            let top = self.data[i00 + c] as f32 * (1.0 - fx) + self.data[i01 + c] as f32 * fx;
            let bot = self.data[i10 + c] as f32 * (1.0 - fx) + self.data[i11 + c] as f32 * fx;
            *channel = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
        }
        pixel
    }
}

pub struct DbPostProcessParams {
    pub thresh: f32,
    pub box_thresh: f32,
    pub max_candidates: usize,
    pub unclip_ratio: f32,
    pub use_dilation: bool,
}

impl Default for DbPostProcessParams {
    fn default() -> Self {
        Self {
            thresh: 0.3,
            box_thresh: 0.5,
            max_candidates: 1000,
            unclip_ratio: 1.6,
            use_dilation: true,
        }
    }
}

pub fn extract_text_boxes(
    prob_map: &[f32],
    map_w: usize,
    map_h: usize,
    src_w: usize,
    src_h: usize,
    params: &DbPostProcessParams,
) -> Vec<Quad> {
    if map_w == 0 || map_h == 0 || prob_map.len() < map_w * map_h {
        return Vec::new();
    }
    let mut mask = vec![0u8; map_w * map_h];
    for (dst, &prob) in mask.iter_mut().zip(prob_map.iter()) {
        if prob > params.thresh {
            *dst = 1;
        }
    }
    if params.use_dilation {
        mask = dilate_2x2(&mask, map_w, map_h);
    }

    let mut visited = vec![false; map_w * map_h];
    let mut queue = VecDeque::new();
    let mut quads = Vec::new();
    let scale_x = src_w as f32 / map_w as f32;
    let scale_y = src_h as f32 / map_h as f32;

    for y in 0..map_h {
        for x in 0..map_w {
            let start = y * map_w + x;
            if mask[start] == 0 || visited[start] {
                continue;
            }
            if quads.len() >= params.max_candidates {
                break;
            }
            visited[start] = true;
            queue.clear();
            queue.push_back((x, y));

            let mut boundary = Vec::new();
            let mut min_x = x;
            let mut max_x = x;
            let mut min_y = y;
            let mut max_y = y;
            let mut count = 0usize;

            while let Some((cx, cy)) = queue.pop_front() {
                count += 1;
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);

                let mut is_edge = cx == 0 || cy == 0 || cx + 1 == map_w || cy + 1 == map_h;
                let y_lo = cy.saturating_sub(1);
                let y_hi = (cy + 1).min(map_h - 1);
                let x_lo = cx.saturating_sub(1);
                let x_hi = (cx + 1).min(map_w - 1);
                for ny in y_lo..=y_hi {
                    for nx in x_lo..=x_hi {
                        if nx == cx && ny == cy {
                            continue;
                        }
                        let nidx = ny * map_w + nx;
                        if mask[nidx] == 0 {
                            is_edge = true;
                        } else if !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
                if is_edge {
                    boundary.push([cx as f32, cy as f32]);
                }
            }

            if count < 4 || boundary.len() < 3 {
                continue;
            }

            let hull = convex_hull(&boundary);
            if hull.len() < 3 {
                continue;
            }
            let Some(rect) = min_area_rect(&hull) else {
                continue;
            };
            if rect.width.min(rect.height) < 3.0 {
                continue;
            }

            // Compute fast box score over the oriented minimum-area rectangle in the probability map.
            let score = box_score_fast(prob_map, map_w, min_x, max_x, min_y, max_y, &rect);
            if score < params.box_thresh {
                continue;
            }

            // Exact outward offset of a convex 4-corner rectangle by d = area * unclip_ratio / perimeter.
            let perimeter = 2.0 * (rect.width + rect.height);
            if perimeter <= f32::EPSILON {
                continue;
            }
            let distance = (rect.width * rect.height) * params.unclip_ratio / perimeter;
            let expanded = rect.expanded_corners(distance);
            let mut quad = order_quad_clockwise(expanded);
            for pt in &mut quad {
                pt[0] = (pt[0] * scale_x).clamp(0.0, src_w as f32);
                pt[1] = (pt[1] * scale_y).clamp(0.0, src_h as f32);
            }
            let w_top = dist(quad[0], quad[1]);
            let w_bot = dist(quad[3], quad[2]);
            let h_left = dist(quad[0], quad[3]);
            let h_right = dist(quad[1], quad[2]);
            if w_top.max(w_bot) < 4.0 || h_left.max(h_right) < 4.0 {
                continue;
            }
            quads.push(quad);
        }
    }

    sort_quads(&mut quads);
    quads
}

pub fn sort_quads(quads: &mut [Quad]) {
    quads.sort_by(|a, b| {
        a[0][1]
            .total_cmp(&b[0][1])
            .then_with(|| a[0][0].total_cmp(&b[0][0]))
    });
    if quads.len() < 2 {
        return;
    }
    for i in 0..quads.len() - 1 {
        for j in (0..=i).rev() {
            if (quads[j + 1][0][1] - quads[j][0][1]).abs() < 10.0
                && quads[j + 1][0][0] < quads[j][0][0]
            {
                quads.swap(j, j + 1);
            } else {
                break;
            }
        }
    }
}

pub fn perspective_crop(img: &BgrImage, quad: Quad) -> BgrImage {
    let crop_w = dist(quad[0], quad[1])
        .max(dist(quad[2], quad[3]))
        .round()
        .max(1.0) as usize;
    let crop_h = dist(quad[0], quad[3])
        .max(dist(quad[1], quad[2]))
        .round()
        .max(1.0) as usize;

    let dst_corners = [
        [0.0, 0.0],
        [(crop_w - 1) as f32, 0.0],
        [(crop_w - 1) as f32, (crop_h - 1) as f32],
        [0.0, (crop_h - 1) as f32],
    ];
    let homography = solve_homography(dst_corners, quad);

    let mut out = vec![0u8; crop_w * crop_h * 3];
    for y in 0..crop_h {
        for x in 0..crop_w {
            let (sx, sy) = match homography {
                Some(h) => {
                    let xf = x as f32;
                    let yf = y as f32;
                    let denom = h[6] * xf + h[7] * yf + 1.0;
                    if denom.abs() > 1e-6 {
                        (
                            (h[0] * xf + h[1] * yf + h[2]) / denom,
                            (h[3] * xf + h[4] * yf + h[5]) / denom,
                        )
                    } else {
                        (quad[0][0], quad[0][1])
                    }
                }
                None => {
                    let u = if crop_w > 1 {
                        x as f32 / (crop_w - 1) as f32
                    } else {
                        0.0
                    };
                    let v = if crop_h > 1 {
                        y as f32 / (crop_h - 1) as f32
                    } else {
                        0.0
                    };
                    let top_x = quad[0][0] * (1.0 - u) + quad[1][0] * u;
                    let top_y = quad[0][1] * (1.0 - u) + quad[1][1] * u;
                    let bot_x = quad[3][0] * (1.0 - u) + quad[2][0] * u;
                    let bot_y = quad[3][1] * (1.0 - u) + quad[2][1] * u;
                    (top_x * (1.0 - v) + bot_x * v, top_y * (1.0 - v) + bot_y * v)
                }
            };
            let pixel = img.sample_bilinear(sx, sy);
            let dst = (y * crop_w + x) * 3;
            out[dst..dst + 3].copy_from_slice(&pixel);
        }
    }

    let cropped = BgrImage {
        width: crop_w,
        height: crop_h,
        data: out,
    };
    if cropped.height as f32 / cropped.width.max(1) as f32 >= 1.5 {
        cropped.rotate_90_ccw()
    } else {
        cropped
    }
}

fn dilate_2x2(mask: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height];
    for y in 0..height {
        let row = y * width;
        let prev_row = y.checked_sub(1).map(|py| py * width);
        for x in 0..width {
            let mut active = mask[row + x];
            if x > 0 {
                active |= mask[row + x - 1];
            }
            if let Some(prev) = prev_row {
                active |= mask[prev + x];
                if x > 0 {
                    active |= mask[prev + x - 1];
                }
            }
            out[row + x] = active;
        }
    }
    out
}

fn box_score_fast(
    prob_map: &[f32],
    map_w: usize,
    min_x: usize,
    max_x: usize,
    min_y: usize,
    max_y: usize,
    rect: &OrientedRect,
) -> f32 {
    let half_w = rect.width * 0.5 + 0.5;
    let half_h = rect.height * 0.5 + 0.5;
    let [cx, cy] = rect.center;
    let [ux, uy] = rect.axis_u;
    let [vx, vy] = rect.axis_v;
    let mut sum = 0.0_f32;
    let mut count = 0usize;
    for y in min_y..=max_y {
        let dy = y as f32 - cy;
        let row = y * map_w;
        for x in min_x..=max_x {
            let dx = x as f32 - cx;
            if (dx * ux + dy * uy).abs() <= half_w && (dx * vx + dy * vy).abs() <= half_h {
                sum += prob_map[row + x];
                count += 1;
            }
        }
    }
    if count == 0 { 0.0 } else { sum / count as f32 }
}

fn convex_hull(points: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4);
    if pts.len() < 3 {
        return pts;
    }

    let mut lower = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

struct OrientedRect {
    center: [f32; 2],
    axis_u: [f32; 2],
    axis_v: [f32; 2],
    width: f32,
    height: f32,
}

impl OrientedRect {
    fn expanded_corners(&self, delta: f32) -> Quad {
        let hw = self.width * 0.5 + delta;
        let hh = self.height * 0.5 + delta;
        let [cx, cy] = self.center;
        let [ux, uy] = self.axis_u;
        let [vx, vy] = self.axis_v;
        [
            [cx - ux * hw - vx * hh, cy - uy * hw - vy * hh],
            [cx + ux * hw - vx * hh, cy + uy * hw - vy * hh],
            [cx + ux * hw + vx * hh, cy + uy * hw + vy * hh],
            [cx - ux * hw + vx * hh, cy - uy * hw + vy * hh],
        ]
    }
}

fn min_area_rect(hull: &[[f32; 2]]) -> Option<OrientedRect> {
    if hull.len() < 3 {
        return None;
    }
    let mut best_area = f32::INFINITY;
    let mut best: Option<OrientedRect> = None;

    for i in 0..hull.len() {
        let p0 = hull[i];
        let p1 = hull[(i + 1) % hull.len()];
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len = (dx * dx + dy * dy).sqrt();
        if len <= 1e-6 {
            continue;
        }
        let ux = dx / len;
        let uy = dy / len;
        let vx = -uy;
        let vy = ux;

        let mut min_u = f32::INFINITY;
        let mut max_u = f32::NEG_INFINITY;
        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        for &[px, py] in hull {
            let proj_u = px * ux + py * uy;
            let proj_v = px * vx + py * vy;
            min_u = min_u.min(proj_u);
            max_u = max_u.max(proj_u);
            min_v = min_v.min(proj_v);
            max_v = max_v.max(proj_v);
        }
        let width = max_u - min_u;
        let height = max_v - min_v;
        let area = width * height;
        if area < best_area {
            best_area = area;
            let cu = (min_u + max_u) * 0.5;
            let cv = (min_v + max_v) * 0.5;
            best = Some(OrientedRect {
                center: [cu * ux + cv * vx, cu * uy + cv * vy],
                axis_u: [ux, uy],
                axis_v: [vx, vy],
                width,
                height,
            });
        }
    }
    best
}

fn order_quad_clockwise(mut pts: Quad) -> Quad {
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    let (tl, bl) = if pts[0][1] <= pts[1][1] {
        (pts[0], pts[1])
    } else {
        (pts[1], pts[0])
    };
    let (tr, br) = if pts[2][1] <= pts[3][1] {
        (pts[2], pts[3])
    } else {
        (pts[3], pts[2])
    };
    [tl, tr, br, bl]
}

fn solve_homography(src: Quad, dst: Quad) -> Option<[f32; 8]> {
    let mut a = [[0.0_f64; 9]; 8];
    for i in 0..4 {
        let x = src[i][0] as f64;
        let y = src[i][1] as f64;
        let u = dst[i][0] as f64;
        let v = dst[i][1] as f64;
        let r0 = i * 2;
        let r1 = r0 + 1;
        a[r0] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        a[r1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }

    for col in 0..8 {
        let mut pivot = col;
        let mut best = a[col][col].abs();
        for (row, item) in a.iter().enumerate().skip(col + 1) {
            if item[col].abs() > best {
                best = item[col].abs();
                pivot = row;
            }
        }
        if best < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        let div = a[col][col];
        for val in &mut a[col][col..=8] {
            *val /= div;
        }
        for row in 0..8 {
            if row == col {
                continue;
            }
            let factor = a[row][col];
            if factor.abs() < 1e-15 {
                continue;
            }
            let pivot_row = a[col];
            for (dst, &piv) in a[row][col..=8].iter_mut().zip(&pivot_row[col..=8]) {
                *dst -= factor * piv;
            }
        }
    }

    let mut out = [0.0_f32; 8];
    for i in 0..8 {
        out[i] = a[i][8] as f32;
    }
    Some(out)
}

fn cross(o: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    (dx * dx + dy * dy).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_text_boxes_finds_and_sorts_multiple_lines() {
        let w = 160;
        let h = 120;
        let mut prob = vec![0.0_f32; w * h];
        // Second line drawn first in coordinate space (lower y = 70..86)
        for y in 70..86 {
            for x in 20..120 {
                prob[y * w + x] = 0.92;
            }
        }
        // First line (upper y = 20..36)
        for y in 20..36 {
            for x in 30..130 {
                prob[y * w + x] = 0.95;
            }
        }
        let boxes = extract_text_boxes(&prob, w, h, w * 2, h * 2, &DbPostProcessParams::default());
        assert_eq!(boxes.len(), 2);
        assert!(
            boxes[0][0][1] < boxes[1][0][1],
            "upper line must precede lower line"
        );
        assert!(boxes[0][1][0] - boxes[0][0][0] > 200.0);
    }

    #[test]
    fn perspective_crop_preserves_horizontal_patch_color() {
        let mut img = BgrImage {
            width: 80,
            height: 40,
            data: vec![0u8; 80 * 40 * 3],
        };
        for y in 10..26 {
            for x in 15..65 {
                let idx = (y * 80 + x) * 3;
                img.data[idx] = 200;
                img.data[idx + 1] = 100;
                img.data[idx + 2] = 50;
            }
        }
        let crop = perspective_crop(
            &img,
            [[16.0, 11.0], [64.0, 11.0], [64.0, 25.0], [16.0, 25.0]],
        );
        assert_eq!(crop.width, 48);
        assert_eq!(crop.height, 14);
        let center = (7 * crop.width + 24) * 3;
        assert_eq!(&crop.data[center..center + 3], &[200, 100, 50]);
    }
}
