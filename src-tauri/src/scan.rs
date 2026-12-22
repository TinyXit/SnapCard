//! 本机二维码 / 条形码识别（rxing：纯 Rust ZXing 移植，覆盖 QR、Data Matrix、EAN/UPC、Code128/39 等）。

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanCode {
    pub format: String,
    pub text: String,
}

pub fn scan_png(png: &[u8]) -> Result<Vec<ScanCode>, String> {
    let img = image::load_from_memory(png).map_err(|e| format!("解码待识别图片失败: {e}"))?;
    let found = rxing::helpers::detect_multiple_in_image(img).unwrap_or_default();
    let mut out: Vec<ScanCode> = Vec::new();
    for r in found {
        let text = r.getText().to_string();
        if text.is_empty() || out.iter().any(|x| x.text == text && x.format == format!("{:?}", r.getBarcodeFormat())) { continue; }
        out.push(ScanCode { format: format!("{:?}", r.getBarcodeFormat()), text });
    }
    Ok(out)
}
