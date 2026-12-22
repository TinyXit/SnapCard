//! 本机截图历史：原图 + 缩略图 + index.json；只管理自有索引中的文件，不碰目录里的其它文件。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::data_dir;

static HISTORY_SEQ: AtomicU32 = AtomicU32::new(1);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: String,
    pub file: String,
    pub thumb: String,
    pub created_at: u64,
    pub width: u32,
    pub height: u32,
}

pub fn root_for(custom: &str) -> PathBuf {
    let trimmed = custom.trim().trim_matches('"');
    if trimmed.is_empty() {
        data_dir().join("history")
    } else {
        PathBuf::from(trimmed)
    }
}

fn index_path(root: &Path) -> PathBuf {
    root.join("index.json")
}

fn load_index(root: &Path) -> Vec<HistoryItem> {
    let raw = match std::fs::read_to_string(index_path(root)) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let mut items: Vec<HistoryItem> = serde_json::from_str(&raw).unwrap_or_default();
    // 只保留索引记录且原图仍在的项目，避免文件被手动清理后出现空白卡片。
    items.retain(|it| root.join(&it.file).is_file() && !it.id.is_empty() && !it.file.contains('/') && !it.file.contains('\\'));
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    items
}

fn save_index(root: &Path, items: &[HistoryItem]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(items).map_err(|e| format!("序列化历史索引失败: {e}"))?;
    std::fs::write(index_path(root), text).map_err(|e| format!("写入历史索引失败: {e}"))
}

fn remove_item_files(root: &Path, it: &HistoryItem) {
    if !it.file.contains('/') && !it.file.contains('\\') {
        let _ = std::fs::remove_file(root.join(&it.file));
    }
    if !it.thumb.contains('/') && !it.thumb.contains('\\') {
        let _ = std::fs::remove_file(root.join(&it.thumb));
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 追加一张历史截图；超过上限后自动删除最旧的条目（原图 + 缩略图）。
pub fn record(root: &Path, png: &[u8], limit: usize) -> Result<HistoryItem, String> {
    if png.is_empty() {
        return Err("历史图片为空".into());
    }
    let img = image::load_from_memory(png).map_err(|e| format!("历史图片解码失败: {e}"))?;
    let width = img.width();
    let height = img.height();
    if width == 0 || height == 0 {
        return Err("历史图片尺寸为 0".into());
    }
    std::fs::create_dir_all(root).map_err(|e| format!("创建历史目录失败 ({}): {e}", root.display()))?;
    let ms = now_ms();
    let seq = HISTORY_SEQ.fetch_add(1, Ordering::SeqCst);
    let id = format!("{ms}_{seq:04x}");
    let file = format!("shot_{id}.png");
    let thumb = format!("shot_{id}.thumb.png");
    std::fs::write(root.join(&file), png).map_err(|e| format!("写入历史原图失败: {e}"))?;

    let thumb_img = img.thumbnail(320, 200);
    let mut thumb_bytes = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut thumb_bytes);
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut cursor,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    );
    image::ImageEncoder::write_image(
        encoder,
        thumb_img.to_rgba8().as_raw(),
        thumb_img.width(),
        thumb_img.height(),
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("生成历史缩略图失败: {e}"))?;
    if let Err(e) = std::fs::write(root.join(&thumb), &thumb_bytes) {
        let _ = std::fs::remove_file(root.join(&file));
        return Err(format!("写入历史缩略图失败: {e}"));
    }

    let item = HistoryItem {
        id: id.clone(),
        file,
        thumb,
        created_at: ms,
        width,
        height,
    };
    let mut items = load_index(root);
    items.insert(0, item.clone());
    let keep = limit.max(1);
    let removed: Vec<HistoryItem> = if items.len() > keep {
        items.split_off(keep)
    } else {
        Vec::new()
    };
    save_index(root, &items)?;
    for old in removed {
        remove_item_files(root, &old);
    }
    Ok(item)
}

pub fn list(root: &Path) -> Vec<HistoryItem> {
    load_index(root)
}

pub fn prune(root: &Path, limit: usize) -> Result<usize, String> {
    let mut items = load_index(root);
    let keep = limit.max(1);
    if items.len() <= keep {
        return Ok(0);
    }
    let removed: Vec<HistoryItem> = items.split_off(keep);
    save_index(root, &items)?;
    let n = removed.len();
    for old in removed {
        remove_item_files(root, &old);
    }
    Ok(n)
}

fn find_item(root: &Path, id: &str) -> Result<(Vec<HistoryItem>, HistoryItem), String> {
    let items = load_index(root);
    let found = items
        .iter()
        .find(|it| it.id == id)
        .cloned()
        .ok_or_else(|| "历史记录不存在或已被删除".to_string())?;
    Ok((items, found))
}

pub fn read_image(root: &Path, id: &str, thumb: bool) -> Result<Vec<u8>, String> {
    let (_, it) = find_item(root, id)?;
    let name = if thumb { &it.thumb } else { &it.file };
    if name.contains('/') || name.contains('\\') {
        return Err("历史文件名非法".into());
    }
    std::fs::read(root.join(name)).map_err(|e| format!("读取历史图片失败: {e}"))
}

pub fn delete(root: &Path, id: &str) -> Result<(), String> {
    let (mut items, found) = find_item(root, id)?;
    items.retain(|it| it.id != id);
    save_index(root, &items)?;
    remove_item_files(root, &found);
    Ok(())
}

pub fn clear(root: &Path) -> Result<usize, String> {
    let items = load_index(root);
    let n = items.len();
    save_index(root, &[])?;
    for it in &items {
        remove_item_files(root, it);
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        let img = image::RgbaImage::from_pixel(8, 6, image::Rgba([10, 120, 240, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn record_list_prune_delete_roundtrip() {
        let dir = std::env::temp_dir().join(format!("snapcard_history_test_{}", now_ms()));
        let png = tiny_png();
        let a = record(&dir, &png, 2).unwrap();
        let b = record(&dir, &png, 2).unwrap();
        let c = record(&dir, &png, 2).unwrap();
        let items = list(&dir);
        assert_eq!(items.len(), 2);
        assert!(items.iter().any(|it| it.id == c.id));
        assert!(items.iter().any(|it| it.id == b.id));
        assert!(!dir.join(&a.file).exists(), "oldest image pruned");
        assert!(!dir.join(&a.thumb).exists(), "oldest thumb pruned");
        let bytes = read_image(&dir, &c.id, false).unwrap();
        assert_eq!(bytes, png);
        assert!(!read_image(&dir, &c.id, true).unwrap().is_empty());
        delete(&dir, &c.id).unwrap();
        assert_eq!(list(&dir).len(), 1);
        clear(&dir).unwrap();
        assert!(list(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
