//! 滚动长截图拼接：以行哈希匹配相邻帧的重叠区域，兼容固定表头 / 页脚与底部停止。

pub struct Stitcher {
    width: u32,
    frame_h: u32,
    max_h: u32,
    rgba: Vec<u8>,
    height: u32,
    last: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub enum Added {
    Rows(u32),
    Unchanged,
    NoOverlap { best: f32 },
    HeightLimit,
}

fn row_hashes(frame: &[u8], w: u32, h: u32) -> Vec<u64> {
    let stride = w as usize * 4;
    (0..h as usize).map(|y| {
        let row = &frame[y * stride..(y + 1) * stride];
        let mut hash = 0xcbf29ce484222325u64;
        // 全宽度采样：步长按宽度自适应，保留足够颜色/边缘信息，同时控制长截图匹配耗时。
        let step = ((w as usize / 160).max(1)) * 4;
        let mut x = 0usize;
        while x + 3 < stride {
            hash ^= u32::from_le_bytes([row[x], row[x + 1], row[x + 2], row[x + 3]]) as u64;
            hash = hash.wrapping_mul(0x100000001b3);
            x += step;
        }
        hash
    }).collect()
}

impl Stitcher {
    pub fn new(width: u32, frame_h: u32, first_frame: Vec<u8>, max_h: u32) -> Self {
        Self { width, frame_h, max_h: max_h.max(frame_h), rgba: first_frame.clone(), height: frame_h, last: first_frame }
    }

    pub fn height(&self) -> u32 { self.height }

    pub fn push(&mut self, next: &[u8]) -> Added {
        let w = self.width as usize;
        let h = self.frame_h;
        if next.len() != w * h as usize * 4 { return Added::NoOverlap { best: 0.0 }; }
        let a = row_hashes(&self.last, self.width, h);
        let b = row_hashes(next, self.width, h);
        let hu = h as usize;
        let mut top = 0usize;
        while top < hu && a[top] == b[top] { top += 1; }
        if top == hu { return Added::Unchanged; }
        let mut bottom = 0usize;
        while top + bottom < hu && a[hu - 1 - bottom] == b[hu - 1 - bottom] { bottom += 1; }
        let usable = hu.saturating_sub(top + bottom);
        if usable < 24 { return Added::NoOverlap { best: 0.0 }; }
        let min_k = ((usable as f32 * 0.18).round() as usize).max(20).min(usable.saturating_sub(2));
        let mut best_score = 0.0f32;
        let mut best_k = 0usize;
        // k = 重叠行数；新增 shift = usable - k。优先最长重叠且匹配率 >= 0.96。
        for k in (min_k..=usable.saturating_sub(2)).rev() {
            let old_start = hu - bottom - k;
            let mut same = 0usize;
            for i in 0..k {
                if a[old_start + i] == b[top + i] { same += 1; }
            }
            let score = same as f32 / k as f32;
            if score > best_score { best_score = score; best_k = k; }
            if score >= 0.96 {
                best_k = k;
                best_score = score;
                break;
            }
        }
        if best_k == 0 || best_score < 0.86 {
            return Added::NoOverlap { best: best_score };
        }
        let append_start = top + best_k;
        let append_end = hu - bottom;
        if append_end <= append_start { return Added::Unchanged; }
        let mut rows = (append_end - append_start) as u32;
        if self.height + rows > self.max_h {
            rows = self.max_h.saturating_sub(self.height);
            if rows == 0 { return Added::HeightLimit; }
        }
        let byte_start = append_start * w * 4;
        let byte_len = rows as usize * w * 4;
        let insert_at = (self.height as usize - bottom) * w * 4;
        self.rgba.splice(insert_at..insert_at, next[byte_start..byte_start + byte_len].iter().copied());
        self.height += rows;
        self.last.clear();
        self.last.extend_from_slice(next);
        if self.height >= self.max_h { Added::HeightLimit } else { Added::Rows(rows) }
    }

    pub fn finish(self) -> (Vec<u8>, u32) { (self.rgba, self.height) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(w: u32, y: u32) -> Vec<u8> {
        let mut v = vec![0u8; w as usize * 4];
        for x in 0..w {
            let n = y.wrapping_mul(2654435761).wrapping_add(x.wrapping_mul(40503));
            v[x as usize * 4..x as usize * 4 + 4].copy_from_slice(&[(n & 255) as u8, (n >> 8 & 255) as u8, (n >> 16 & 255) as u8, 255]);
        }
        v
    }

    #[test]
    fn stitches_scroll_with_fixed_header_and_footer() {
        let (w, h, header, footer, content) = (48u32, 100u32, 12u32, 8u32, 180u32);
        let rows: Vec<Vec<u8>> = (0..content).map(|y| row(w, y)).collect();
        let frame = |offset: u32| {
            let mut f = Vec::new();
            for y in 0..h {
                if y < header || y >= h - footer { f.extend_from_slice(&row(w, 99999 + y)); }
                else { f.extend_from_slice(&rows[(offset + y - header) as usize]); }
            }
            f
        };
        let first = frame(0);
        let mut s = Stitcher::new(w, h, first, 2000);
        assert_eq!(s.push(&frame(0)), Added::Unchanged);
        let step = 18;
        for round in 1..=4u32 {
            assert!(matches!(s.push(&frame(round * step)), Added::Rows(_)));
        }
        assert_eq!(s.push(&frame(4 * step)), Added::Unchanged);
        let (out, height) = s.finish();
        assert_eq!(height, h + 4 * step);
        assert_eq!(out.len(), w as usize * height as usize * 4);
        // 末行仍是固定页脚，且新增内容已插入页脚之前。
        let stride = w as usize * 4;
        assert_eq!(&out[out.len() - stride..], &row(w, 99999 + h - 1)[..]);
        let before_footer = &out[out.len() - (footer as usize + 1) * stride..out.len() - footer as usize * stride];
        assert_eq!(before_footer, &rows[(4 * step + h - header - footer - 1) as usize][..]);
    }
}
