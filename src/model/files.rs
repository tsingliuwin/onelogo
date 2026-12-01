//! logo 文件目录：扫描文件夹里的项目文件并生成缩略图。纯逻辑，不依赖 UI。

use crate::export::png::{render, RenderOptions};
use crate::model::Document;
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const PROJECT_EXT: &str = ".easylogo.json";
/// 缩略图边长（像素）。
pub const THUMB_SIZE: u32 = 96;

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub path: PathBuf,
    /// 去掉扩展名后的文件名。
    pub name: String,
    pub modified: Option<SystemTime>,
    /// 缩略图像素（RGBA，不透明背景）。
    pub thumb: Option<RgbaImage>,
}

/// 默认的 logo 文件夹：系统「文档」目录下的 easylogo（不存在则创建）。
pub fn default_dir() -> PathBuf {
    let dir = dirs::document_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("easylogo");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// 列出文件夹里的项目文件（不递归），按修改时间从新到旧；损坏的文件也会列出但没有缩略图。
pub fn list(dir: &Path, thumb_size: u32) -> Vec<FileEntry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<FileEntry> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().map(|e| e == "json").unwrap_or(false) && p.to_string_lossy().ends_with(PROJECT_EXT))
        .filter_map(|path| {
            let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().trim_end_matches(PROJECT_EXT).to_string())
                .unwrap_or_default();
            let thumb = crate::export::project::load(&path)
                .ok()
                .and_then(|doc| thumbnail(&doc, thumb_size));
            Some(FileEntry {
                path,
                name,
                modified,
                thumb,
            })
        })
        .collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
    out
}

/// 把文档渲染成不透明背景的方形缩略图。
pub fn thumbnail(doc: &Document, size: u32) -> Option<RgbaImage> {
    // 没有任何填色时画辅助线，否则缩略图是一片空白
    let opts = RenderOptions {
        width: size,
        height: size,
        background: Some(doc.artboard.background.unwrap_or(crate::color::Rgb::WHITE)),
        guides: doc.filled_face_count() == 0,
        guide_color: crate::color::Rgb::new(0x9A_A0_A6),
        guide_width: 1.0,
    };
    let pixmap = render(&doc.arrangement, |i| doc.fill_color_of_face(i), &opts);
    // 不透明背景下预乘 alpha 与直通 alpha 相同
    RgbaImage::from_raw(size, size, pixmap.data().to_vec())
}

/// 文件夹的显示名：路径末段，根目录则显示完整路径。
pub fn dir_label(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| dir.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Command, ShapeGeom};
    use crate::geometry::Pt;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("easylogo-files-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lists_project_files_newest_first_with_thumbnails() {
        let dir = tmp_dir("list");
        let mut a = Document::new(Default::default());
        a.execute(Command::AddShape(ShapeGeom::circle(Pt::new(512.0, 512.0), 300.0))).unwrap();
        let mut b = Document::new(Default::default());
        b.execute(Command::AddShape(ShapeGeom::rect(Pt::new(512.0, 512.0), 400.0, 200.0, 0.0))).unwrap();
        std::fs::write(dir.join("broken.easylogo.json"), "{ not json").unwrap();
        std::fs::write(dir.join("notes.txt"), "ignore me").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        crate::export::project::save(&a, &dir.join("a.easylogo.json")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        crate::export::project::save(&b, &dir.join("b.easylogo.json")).unwrap();

        let files = list(&dir, 32);
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["b", "a", "broken"], "newest first, only project files");
        assert_eq!(files[0].thumb.as_ref().map(|t| t.dimensions()), Some((32, 32)));
        assert!(files[1].thumb.is_some());
        assert!(files[2].thumb.is_none(), "broken file has no thumbnail");
        // 两个缩略图内容应不同
        assert_ne!(files[0].thumb.as_ref().unwrap(), files[1].thumb.as_ref().unwrap());
        assert_eq!(dir_label(&dir), dir.file_name().unwrap().to_string_lossy());
    }
}
