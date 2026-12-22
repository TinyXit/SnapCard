//! 本机文字识别：PP-OCRv6 small（PaddleOCR / RapidOCR 同系 ONNX 检测 + 识别）。
//!
//! 与 PixPin 当前 OCR 使用同一代 PP-OCRv6 small 模型：先由 DBNet 检测文本行，再把每行裁出送入
//! 18,708 字表的多语言识别网络并做 CTC 解码。模型是 Apache-2.0 官方开源权重，随程序嵌入，
//! 首次 OCR 时释放到 `%APPDATA%\SnapCard\ocr-models` 并校验 SHA-256；推理用 ONNX Runtime
//! CPU 在本机完成，不下载模型、不向网络发送图片或文字。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use rapidocr_core::{
    config::PipelineConfig,
    model::{model_set_by_name, ModelCache, ModelDownloadMode},
    RapidOcr,
};

pub const ENGINE_LABEL: &str = "PP-OCRv6 small ONNX（PaddleOCR / RapidOCR 本机离线）";

const DET_MODEL: &[u8] = include_bytes!("../models/PP-OCRv6_det_small.onnx");
const REC_MODEL: &[u8] = include_bytes!("../models/PP-OCRv6_rec_small.onnx");
const REC_DICT: &[u8] = include_bytes!("../models/ppocrv6_dict.txt");
const MODEL_SET_NAME: &str = "ppocrv6-small";

/// 懒加载的推理引擎。模型与 ONNX Runtime 会话只初始化一次，随后所有选区/重识别复用。
static ENGINE: Mutex<Option<RapidOcr>> = Mutex::new(None);

fn models_dir() -> PathBuf {
    crate::data_dir().join("ocr-models")
}

fn extract_one(dir: &Path, name: &str, data: &[u8]) -> Result<(), String> {
    let path = dir.join(name);
    // 已存在且内容逐字节一致时不重写；损坏/旧版本则由后续 SHA-256 校验发现或直接覆盖。
    if let Ok(existing) = std::fs::read(&path) {
        if existing.as_slice() == data {
            return Ok(());
        }
    }
    let tmp = dir.join(format!("{name}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, data).map_err(|e| format!("释放内嵌模型 {name} 失败: {e}"))?;
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("安装内嵌模型 {name} 失败: {e}")
    })
}

/// 释放内嵌的三份 PP-OCRv6 small 资产（检测 / 识别 / 字表）；联网下载不是必需步骤。
fn prepare_models(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("创建 OCR 模型目录失败: {e}"))?;
    extract_one(dir, "PP-OCRv6_det_small.onnx", DET_MODEL)?;
    extract_one(dir, "PP-OCRv6_rec_small.onnx", REC_MODEL)?;
    extract_one(dir, "ppocrv6_dict.txt", REC_DICT)?;
    let model_set = model_set_by_name(MODEL_SET_NAME).ok_or_else(|| "内置 OCR 模型清单缺少 ppocrv6-small".to_string())?;
    // 按官方钉死的 SHA-256 校验实际读取的文件；校验失败会给出明确模型名/路径。
    ModelCache::new(dir)
        .ensure_model_set_for_pipeline(model_set, PipelineConfig::without_cls(), ModelDownloadMode::Never)
        .map_err(|e| format!("校验 PP-OCRv6 small 模型失败: {e}"))
}

fn create_engine(dir: &Path) -> Result<RapidOcr, String> {
    let model_set = model_set_by_name(MODEL_SET_NAME).ok_or_else(|| "内置 OCR 模型清单缺少 ppocrv6-small".to_string())?;
    let pipeline = PipelineConfig::without_cls();
    let cache = ModelCache::new(dir);
    let config = cache.config_for(model_set).with_pipeline(pipeline);
    RapidOcr::new(config).map_err(|e| format!("初始化 PP-OCRv6 small 失败: {e}"))
}

fn recognize_ppocr(png: &[u8], mode: &str) -> Result<String, String> {
    if png.is_empty() {
        return Err("没有可识别的图像数据".into());
    }
    let image = image::load_from_memory(png)
        .map_err(|e| format!("PP-OCR 解码 PNG 失败: {e}"))?
        .to_rgb8();
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return Err("待识别图像尺寸为 0".into());
    }
    let mut guard = ENGINE
        .lock()
        .map_err(|_| "PP-OCR 引擎锁已损坏，请重启 SnapCard".to_string())?;
    if guard.is_none() {
        let started = Instant::now();
        let dir = models_dir();
        prepare_models(&dir)?;
        let engine = create_engine(&dir)?;
        *guard = Some(engine);
        crate::debug_log(format!(
            "ocr: PP-OCRv6 small ready in {} ms (dir={})",
            started.elapsed().as_millis(),
            dir.display()
        ));
    }
    let started = Instant::now();
    let output = guard
        .as_mut()
        .ok_or_else(|| "PP-OCR 引擎未初始化".to_string())?
        .run_image(&image)
        .map_err(|e| format!("PP-OCRv6 识别失败: {e}"))?;
    let mut lines: Vec<RecognizedLine> = Vec::new();
    for line in output.lines {
        let text = clean_text(line.text.trim());
        if !text.is_empty() {
            let xs = line.bbox.points.iter().map(|p| p[0]);
            let ys = line.bbox.points.iter().map(|p| p[1]);
            let (min_x, max_x) = xs.fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
            let (min_y, max_y) = ys.fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
            lines.push(RecognizedLine { text, score: line.score, x: min_x, y: min_y, w: (max_x - min_x).max(1.0), h: (max_y - min_y).max(1.0) });
        }
    }
    let min_score = lines.iter().map(|x| x.score).fold(f32::INFINITY, f32::min);
    let avg_score = if lines.is_empty() {
        0.0
    } else {
        lines.iter().map(|x| x.score).sum::<f32>() / lines.len() as f32
    };
    crate::debug_log(format!(
        "ocr: PP-OCRv6 lines={} chars={} score avg={:.3} min={:.3} elapsed={} ms",
        lines.len(),
        lines.iter().map(|x| x.text.chars().count()).sum::<usize>(),
        avg_score,
        min_score,
        started.elapsed().as_millis()
    ));
    Ok(format_lines(&lines, mode))
}

/// 用随程序分发的 PP-OCRv6 small ONNX 模型在本机识别 PNG。
pub fn recognize_png(png: &[u8]) -> Result<String, String> {
    recognize_ppocr(png, "text")
}

/// 按 OCR 排版模式输出：普通文本 / 代码（缩进估算）/ 表格（TSV）。
pub fn recognize_png_formatted(png: &[u8], mode: &str) -> Result<String, String> {
    recognize_ppocr(png, mode)
}

#[derive(Clone, Debug)]
struct RecognizedLine { text: String, score: f32, x: f32, y: f32, w: f32, h: f32 }

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() { return 0.0; }
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn format_lines(lines: &[RecognizedLine], mode: &str) -> String {
    if lines.is_empty() { return String::new(); }
    match mode {
        "code" => {
            // 用各文本行的左边界相对最小左边界估算前导空格；字符宽取中位数，避免逐行宽度波动。
            let min_x = lines.iter().map(|l| l.x).fold(f32::INFINITY, f32::min);
            let char_w = median(lines.iter().filter(|l| l.text.chars().count() >= 2)
                .map(|l| l.w / l.text.chars().count() as f32).collect()).max(3.0);
            let mut ordered = lines.to_vec();
            ordered.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
            ordered.iter().map(|l| {
                let cols = ((l.x - min_x) / char_w).round().clamp(0.0, 16.0) as usize;
                format!("{}{}", " ".repeat(cols), l.text)
            }).collect::<Vec<_>>().join("\n")
        }
        "table" => {
            let line_h = median(lines.iter().map(|l| l.h).collect()).max(8.0);
            // 行：按垂直中心聚类。
            let mut rows: Vec<Vec<&RecognizedLine>> = Vec::new();
            let mut ordered: Vec<&RecognizedLine> = lines.iter().collect();
            ordered.sort_by(|a, b| (a.y + a.h / 2.0).total_cmp(&(b.y + b.h / 2.0)).then(a.x.total_cmp(&b.x)));
            for l in ordered {
                let cy = l.y + l.h / 2.0;
                if let Some(row) = rows.last_mut() {
                    let prev = &row[0];
                    if (cy - (prev.y + prev.h / 2.0)).abs() <= line_h * 0.62 {
                        row.push(l);
                        continue;
                    }
                }
                rows.push(vec![l]);
            }
            // 列：按水平中心聚类，阈值随文字高度缩放。
            let mut centers: Vec<f32> = lines.iter().map(|l| l.x + l.w / 2.0).collect();
            centers.sort_by(|a, b| a.total_cmp(b));
            let mut cols: Vec<f32> = Vec::new();
            for c in centers {
                if cols.last().map(|last| (c - *last).abs() > line_h * 1.6).unwrap_or(true) {
                    cols.push(c);
                } else if let Some(last) = cols.last_mut() {
                    *last = (*last + c) / 2.0;
                }
            }
            if cols.len() <= 1 {
                return rows.iter().map(|r| {
                    let mut rr = r.clone();
                    rr.sort_by(|a, b| a.x.total_cmp(&b.x));
                    rr.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ")
                }).collect::<Vec<_>>().join("\n");
            }
            rows.iter().map(|row| {
                let mut cells = vec![String::new(); cols.len()];
                for l in row {
                    let cx = l.x + l.w / 2.0;
                    let idx = cols.iter().enumerate().min_by(|(_, a), (_, b)| (cx - **a).abs().total_cmp(&(cx - **b).abs())).map(|(i, _)| i).unwrap_or(0);
                    if !cells[idx].is_empty() { cells[idx].push(' '); }
                    cells[idx].push_str(&l.text);
                }
                cells.join("\t")
            }).collect::<Vec<_>>().join("\n")
        }
        _ => lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
    }
}

/// 某些 OCR 输出会在汉字之间插空格；合并相邻汉字间的空白，保留英文单词间隔。
/// 与早期前端 compactOcr 规则一致，统一在 Rust 侧清洗，OCR 窗口与其它 OCR 入口共享结果。
pub fn clean_text(input: &str) -> String {
    fn is_cjk(c: char) -> bool {
        matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF)
    }
    fn is_punct(c: char) -> bool {
        matches!(c, '，' | '。' | '！' | '？' | '；' | '：' | '、' | '）' | '】' | '》' | '」' | '』' | '（' | '【' | '《' | '「' | '『')
    }
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == ' ' || ch == '\t' {
            let mut j = i;
            while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            let prev = out.chars().last();
            let next = chars.get(j).copied();
            let drop = match (prev, next) {
                (Some(p), Some(n)) => {
                    (is_cjk(p) && (is_cjk(n) || is_punct(n))) || (is_punct(p) && is_cjk(n))
                }
                _ => false,
            };
            if !drop {
                for c in &chars[i..j] {
                    out.push(*c);
                }
            }
            i = j;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

#[cfg(target_os = "windows")]
#[allow(dead_code)]
fn recognize_png_windows(png: &[u8]) -> Result<String, String> {
    use windows::Graphics::Imaging::BitmapDecoder;
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};

    if png.is_empty() {
        return Err("没有可识别的图像数据".into());
    }
    {
        let stream = InMemoryRandomAccessStream::new().map_err(|e| format!("创建内存流失败: {e}"))?;
        let writer = DataWriter::CreateDataWriter(&stream).map_err(|e| format!("创建 DataWriter 失败: {e}"))?;
        let buffer = CryptographicBuffer::CreateFromByteArray(png).map_err(|e| format!("封装图像缓冲区失败: {e}"))?;
        writer.WriteBuffer(&buffer).map_err(|e| format!("写入图像缓冲区失败: {e}"))?;
        writer.StoreAsync().map_err(|e| format!("提交内存流失败: {e}"))?.get().map_err(|e| format!("写入内存流异步失败: {e}"))?;
        let _ = writer.FlushAsync().map_err(|e| format!("刷新内存流失败: {e}"))?.get();
        let _ = writer.DetachStream();
        stream.Seek(0).map_err(|e| format!("重置内存流位置失败: {e}"))?;

        let decoder = BitmapDecoder::CreateAsync(&stream)
            .map_err(|e| format!("创建 PNG 解码器失败: {e}"))?
            .get()
            .map_err(|e| format!("解码 PNG 失败: {e}"))?;
        let bitmap = decoder
            .GetSoftwareBitmapAsync()
            .map_err(|e| format!("读取 SoftwareBitmap 失败: {e}"))?
            .get()
            .map_err(|e| format!("转换图像位图失败: {e}"))?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()
            .map_err(|e| format!("无法创建 OCR 引擎（请确认 Windows 已安装识别语言包）: {e}"))?;
        let result = engine
            .RecognizeAsync(&bitmap)
            .map_err(|e| format!("启动 OCR 失败: {e}"))?
            .get()
            .map_err(|e| format!("OCR 识别失败: {e}"))?;

        let mut out = String::new();
        let lines = result.Lines().map_err(|e| format!("读取 OCR 行失败: {e}"))?;
        for (i, line) in lines.into_iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            let text = line.Text().map_err(|e| format!("读取 OCR 文本失败: {e}"))?;
            out.push_str(&text.to_string());
        }
        if out.trim().is_empty() {
            let whole = result.Text().map(|t| t.to_string()).unwrap_or_default();
            out = whole;
        }
        Ok(out)
    }
}

#[cfg(not(target_os = "windows"))]
#[allow(dead_code)]
fn recognize_png_windows(_png: &[u8]) -> Result<String, String> {
    Err("OCR 仅支持 Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_chinese_spacing_but_keeps_english_words() {
        assert_eq!(clean_text("你 好 ， 世 界 ！ Hello world"), "你好，世界！ Hello world");
        assert_eq!(clean_text("中 文 OCR 识 别"), "中文 OCR 识别");
    }

    #[test]
    fn formats_code_indent_and_table_cells() {
        let line = |text: &str, x: f32, y: f32, w: f32| RecognizedLine { text: text.into(), score: 0.99, x, y, w, h: 24.0 };
        let code = vec![line("def f():", 10.0, 10.0, 108.0), line("return 1", 58.0, 50.0, 96.0)];
        assert_eq!(format_lines(&code, "code"), "def f():\n    return 1");
        let table = vec![line("Name", 10.0, 10.0, 60.0), line("Qty", 260.0, 10.0, 48.0), line("Apple", 10.0, 60.0, 72.0), line("12", 260.0, 60.0, 24.0)];
        assert_eq!(format_lines(&table, "table"), "Name\tQty\nApple\t12");
    }
}
