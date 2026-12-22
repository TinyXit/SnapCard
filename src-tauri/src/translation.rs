//! 截屏翻译：调用 MyMemory 公共免费接口（无需 API Key，需要联网）。
//! OCR 仍在本机完成；只有用户主动翻译时才发送识别出的文本。

use serde::Serialize;
use std::time::Duration;

pub const PROVIDER: &str = "MyMemory 免费在线翻译";
const MAX_CHUNK_BYTES: usize = 450;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationResult {
    pub text: String,
    pub source_lang: String,
    pub target_lang: String,
    pub provider: String,
}

pub fn normalize_target(input: &str) -> String {
    match input.trim() {
        "zh-CN" | "zh-TW" | "en" | "ja" | "ko" => input.trim().to_string(),
        _ => "zh-CN".to_string(),
    }
}

/// 轻量语言判断（只用于选择 MyMemory 的 langpair，不宣称是严谨语种识别）。
pub fn detect_language(text: &str) -> &'static str {
    let mut kana = 0usize;
    let mut hangul = 0usize;
    let mut cjk = 0usize;
    let mut latin = 0usize;
    for ch in text.chars() {
        let c = ch as u32;
        if (0x3040..=0x30FF).contains(&c) || (0x31F0..=0x31FF).contains(&c) {
            kana += 1;
        } else if (0xAC00..=0xD7AF).contains(&c) || (0x1100..=0x11FF).contains(&c) {
            hangul += 1;
        } else if (0x4E00..=0x9FFF).contains(&c) || (0x3400..=0x4DBF).contains(&c) {
            cjk += 1;
        } else if ch.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    if kana > 0 {
        "ja"
    } else if hangul > 0 {
        "ko"
    } else if cjk > 0 {
        "zh-CN"
    } else if latin > 0 {
        "en"
    } else {
        "en"
    }
}

fn split_long_line(line: &str, max_bytes: usize, out: &mut Vec<String>) {
    let mut cur = String::new();
    let mut last_break: Option<usize> = None;
    for ch in line.chars() {
        let next_len = cur.len() + ch.len_utf8();
        if next_len > max_bytes && !cur.is_empty() {
            if let Some(cut) = last_break {
                if cut > 0 && cut < cur.len() && cur.is_char_boundary(cut) {
                    let rest = cur.split_off(cut);
                    let left = cur.trim_end().to_string();
                    if !left.is_empty() {
                        out.push(left);
                    }
                    cur = rest.trim_start().to_string();
                } else {
                    out.push(std::mem::take(&mut cur));
                }
            } else {
                out.push(std::mem::take(&mut cur));
            }
            last_break = None;
        }
        cur.push(ch);
        if ch.is_whitespace() || matches!(ch, ',' | '.' | ';' | ':' | '，' | '。' | '；' | '：') {
            last_break = Some(cur.len());
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
}

/// 按 450 字节以内的块拆分；尽量在换行/空白处断开，保留段落换行。
fn split_chunks(text: &str) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, chunks: &mut Vec<String>| {
        if !cur.trim().is_empty() {
            chunks.push(cur.trim().to_string());
        }
        cur.clear();
    };
    for line in text.lines() {
        if line.trim().is_empty() {
            flush(&mut cur, &mut chunks);
            if !chunks.is_empty() && chunks.last().map(|s| !s.is_empty()).unwrap_or(false) {
                chunks.push(String::new());
            }
            continue;
        }
        let trimmed = line.trim_end();
        if trimmed.len() > MAX_CHUNK_BYTES {
            flush(&mut cur, &mut chunks);
            let mut parts = Vec::new();
            split_long_line(trimmed, MAX_CHUNK_BYTES, &mut parts);
            for p in parts {
                if !p.is_empty() {
                    chunks.push(p);
                }
            }
            continue;
        }
        let extra = if cur.is_empty() { 0 } else { 1 };
        if cur.len() + extra + trimmed.len() > MAX_CHUNK_BYTES {
            flush(&mut cur, &mut chunks);
        }
        if !cur.is_empty() {
            cur.push('\n');
        }
        cur.push_str(trimmed);
    }
    flush(&mut cur, &mut chunks);
    while chunks.last().map(|s| s.is_empty()).unwrap_or(false) {
        chunks.pop();
    }
    if chunks.is_empty() && !text.trim().is_empty() {
        chunks.push(text.trim().to_string());
    }
    chunks
}

fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        if let Some(end) = rest.find(';').filter(|end| *end <= 12) {
            let ent = &rest[1..end];
            let decoded = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &rest[end + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

fn api_status(value: &serde_json::Value) -> Option<i64> {
    let s = value.get("responseStatus")?;
    s.as_i64()
        .or_else(|| s.as_u64().map(|n| n as i64))
        .or_else(|| s.as_str().and_then(|t| t.trim().parse().ok()))
}

/// 翻译一段文本：自动检测原文语种；若与目标相同则翻成另一种语言（中文→英文，其他→简体中文）。
pub async fn translate_text(text: &str, target: &str) -> Result<TranslationResult, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("没有可翻译的文字".into());
    }
    let source = detect_language(trimmed).to_string();
    let requested = normalize_target(target);
    let effective_target = if requested == source {
        if source == "zh-CN" || source == "zh-TW" || source == "ja" || source == "ko" {
            "en".to_string()
        } else {
            "zh-CN".to_string()
        }
    } else {
        requested
    };
    let chunks = split_chunks(trimmed);
    if chunks.is_empty() {
        return Err("没有可翻译的文字".into());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(18))
        .user_agent("SnapCard/0.5 (+Windows screenshot tool; MyMemory public API)")
        .build()
        .map_err(|e| format!("初始化翻译网络客户端失败：{e}"))?;
    let langpair = format!("{source}|{effective_target}");
    let mut translated_lines: Vec<String> = Vec::new();
    for chunk in chunks {
        if chunk.trim().is_empty() {
            translated_lines.push(String::new());
            continue;
        }
        let resp = client
            .get("https://api.mymemory.translated.net/get")
            .query(&[("q", chunk.as_str()), ("langpair", langpair.as_str())])
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    "MyMemory 请求超时，请检查网络后重试".to_string()
                } else {
                    format!("无法连接 MyMemory（需要联网）：{e}")
                }
            })?;
        let http_status = resp.status();
        let body: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("翻译服务返回了无法解析的响应：{e}"))?;
        let status = api_status(&body).unwrap_or(http_status.as_u16() as i64);
        let translated = body
            .pointer("/responseData/translatedText")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let quota = body
            .get("quotaFinished")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if quota || translated.to_ascii_uppercase().contains("MYMEMORY WARNING") {
            return Err("MyMemory 今日免费翻译额度已用完，请稍后再试".into());
        }
        if !http_status.is_success() || status != 200 || translated.is_empty() {
            let detail = body
                .get("responseDetails")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("翻译服务未返回译文");
            return Err(format!("MyMemory 返回错误（{status}）：{detail}"));
        }
        translated_lines.push(decode_entities(&translated));
    }
    let text_out = translated_lines.join("\n").trim().to_string();
    if text_out.is_empty() {
        return Err("翻译服务返回了空译文".into());
    }
    Ok(TranslationResult {
        text: text_out,
        source_lang: source,
        target_lang: effective_target,
        provider: PROVIDER.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_and_target_selection() {
        assert_eq!(detect_language("Hello world"), "en");
        assert_eq!(detect_language("你好，世界"), "zh-CN");
        assert_eq!(detect_language("こんにちは世界"), "ja");
        assert_eq!(detect_language("안녕하세요"), "ko");
        assert_eq!(normalize_target("fr"), "zh-CN");
        assert_eq!(normalize_target("en"), "en");
    }

    #[test]
    fn chunks_respect_utf8_limit_and_blank_lines() {
        let text = "Hello world.\n\n第二段文字。\n".to_string() + &"a".repeat(1000);
        let chunks = split_chunks(&text);
        assert!(chunks.len() >= 3);
        assert!(chunks.iter().all(|c| c.len() <= MAX_CHUNK_BYTES));
        assert_eq!(chunks[1], "");
    }

    #[test]
    fn decodes_basic_entities() {
        assert_eq!(decode_entities("Tom &amp; Jerry &#39;x&#x27;"), "Tom & Jerry 'x'");
    }
}
