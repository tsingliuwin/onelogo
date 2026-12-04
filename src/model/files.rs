//! logo 文件目录：扫描文件夹里的项目文件并生成缩略图。纯逻辑，不依赖 UI。

use crate::export::png::{render, RenderOptions};
use crate::model::Document;
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const PROJECT_EXT: &str = ".onelogo.json";
/// 缩略图边长（像素）。
pub const THUMB_SIZE: u32 = 96;
/// 分组只允许一层（工作区 → 分组 → logo 文件），不再向下扫描。
pub const MAX_DEPTH: usize = 1;

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub path: PathBuf,
    /// 去掉扩展名后的文件名。
    pub name: String,
    pub modified: Option<SystemTime>,
    /// 缩略图像素（RGBA，不透明背景）。
    pub thumb: Option<RgbaImage>,
}

/// 目录树节点：文件夹（带子树）或项目文件。
#[derive(Clone, Debug)]
pub struct FileNode {
    pub path: PathBuf,
    /// 文件夹去掉扩展名后的文件名。
    pub name: String,
    pub is_dir: bool,
    pub modified: Option<SystemTime>,
    /// 缩略图像素（仅文件）。
    pub thumb: Option<RgbaImage>,
    /// 子节点（仅文件夹）。
    pub children: Vec<FileNode>,
}

/// 默认的 logo 工作区：`~/.onelogo/logos`（不存在则创建）。
pub fn default_dir() -> PathBuf {
    let dir = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".onelogo")
        .join("logos");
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

/// 扫描工作区 `root`：根下的项目文件 + 根下一级的文件夹（**分组**，分组里只有项目文件，不再嵌套）。
/// 返回 root 直接子级的节点：分组在前（按名称），文件在后（新→旧）。
/// 隐藏 / 系统目录（`.` `$` 开头）与 `node_modules` / `target` 跳过；空分组也会显示。
pub fn list_tree(root: &Path, thumb_size: u32) -> Vec<FileNode> {
    scan_dir(root, thumb_size, 0)
}

const SKIP_DIRS: [&str; 2] = ["node_modules", "target"];

/// `depth` 为 0 时扫描工作区根（会进入一级分组）；为 1 时只收文件，不再深入。
fn scan_dir(dir: &Path, thumb_size: u32, depth: usize) -> Vec<FileNode> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<FileNode> = Vec::new();
    let mut files: Vec<FileNode> = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.starts_with('$') {
            continue;
        }
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            if depth >= MAX_DEPTH || SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            let children = scan_dir(&path, thumb_size, depth + 1);
            dirs.push(FileNode {
                path,
                name,
                is_dir: true,
                modified: None,
                thumb: None,
                children,
            });
        } else if name.ends_with(PROJECT_EXT) {
            let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let thumb = crate::export::project::load(&path)
                .ok()
                .and_then(|doc| thumbnail(&doc, thumb_size));
            files.push(FileNode {
                name: name.trim_end_matches(PROJECT_EXT).to_string(),
                path,
                is_dir: false,
                modified,
                thumb,
                children: Vec::new(),
            });
        }
    }
    dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    files.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
    let mut out = dirs;
    out.extend(files);
    out
}

/// 从用户发出的第一句话给草稿文件起名：去掉文件系统非法字符、压缩空白、
/// 最多 12 个字；同名文件已存在时追加序号。
pub fn draft_file_name(text: &str, dir: &Path) -> String {
    let mut cleaned = String::new();
    let mut pending_space = false;
    for c in text.trim().chars() {
        if c.is_whitespace() || c.is_control() || "\\/:*?\"<>|".contains(c) {
            if !cleaned.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                cleaned.push(' ');
                pending_space = false;
            }
            cleaned.push(c);
        }
    }
    // 截断后去掉尾部空白（截断可能正好停在一个词间空格上）
    let mut base: String = cleaned.chars().take(12).collect::<String>().trim_end().to_string();
    if base.is_empty() {
        base = "logo".to_string();
    }
    let mut candidate = base.clone();
    let mut n = 1;
    while dir.join(format!("{candidate}{PROJECT_EXT}")).exists() {
        n += 1;
        candidate = format!("{base} {n}");
    }
    candidate
}

/// 在 `dir` 下给新建分组起一个不重复的名字：`base`、`base 2`、`base 3`…
pub fn unique_subdir_name(dir: &Path, base: &str) -> PathBuf {
    let mut candidate = dir.join(base);
    let mut n = 1;
    while candidate.exists() {
        n += 1;
        candidate = dir.join(format!("{base} {n}"));
    }
    candidate
}

/// 把文档渲染成方形缩略图。文档自带的背景色如实显示（它影响导出）；
/// 透明背景保持真透明（面板行底透出来，不再铺棋盘格）。
pub fn thumbnail(doc: &Document, size: u32) -> Option<RgbaImage> {
    // 没有任何填色时画辅助线，否则缩略图是一片空白
    let opts = RenderOptions {
        width: size,
        height: size,
        background: doc.artboard.background,
        guides: doc.filled_face_count() == 0,
        guide_color: crate::color::Rgb::new(0x9A_A0_A6),
        guide_width: 1.0,
    };
    let pixmap = render(&doc.arrangement, |i| doc.fill_color_of_face(i), &opts);
    let mut data = pixmap.data().to_vec();
    if doc.artboard.background.is_none() {
        // tiny-skia 输出预乘 alpha；RenderImage 按直通 alpha 解释——
        // 透明底时填色边缘是半透明像素，还原成直通避免边缘发暗
        for px in data.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a == 0 || a == 255 {
                continue;
            }
            for c in px.iter_mut().take(3) {
                *c = ((*c as u32 * 255 / a).min(255)) as u8;
            }
        }
    }
    RgbaImage::from_raw(size, size, data)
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
        let dir = std::env::temp_dir().join(format!("onelogo-files-{}-{}", std::process::id(), tag));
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
        std::fs::write(dir.join("broken.onelogo.json"), "{ not json").unwrap();
        std::fs::write(dir.join("notes.txt"), "ignore me").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        crate::export::project::save(&a, &dir.join("a.onelogo.json")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        crate::export::project::save(&b, &dir.join("b.onelogo.json")).unwrap();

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

    #[test]
    fn tree_shows_groups_one_level_then_files() {
        let dir = tmp_dir("tree");
        let mut doc = Document::new(Default::default());
        doc.execute(Command::AddShape(ShapeGeom::circle(Pt::new(512.0, 512.0), 300.0))).unwrap();
        // sub 是分组；sub/inner 不再显示（分组不嵌套）；empty 空分组也显示；.hidden 不显示
        std::fs::create_dir_all(dir.join("sub/inner")).unwrap();
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        std::fs::create_dir_all(dir.join(".hidden")).unwrap();
        crate::export::project::save(&doc, &dir.join("sub/inner/x.onelogo.json")).unwrap();
        std::fs::write(dir.join(".hidden/y.onelogo.json"), "{}").unwrap();
        crate::export::project::save(&doc, &dir.join("root.onelogo.json")).unwrap();
        std::fs::write(dir.join("notes.txt"), "ignore").unwrap();

        let tree = list_tree(&dir, 32);
        let names: Vec<(&str, bool)> = tree.iter().map(|n| (n.name.as_str(), n.is_dir)).collect();
        assert_eq!(names, vec![("empty", true), ("sub", true), ("root", false)], "groups first (incl. empty), hidden skipped, txt ignored");
        assert!(tree[1].children.is_empty(), "分组里的子文件夹不显示（分组不嵌套）");
        assert!(tree[0].children.is_empty(), "空分组也显示");

        // 分组里直接放的 logo 文件正常显示并带缩略图
        crate::export::project::save(&doc, &dir.join("sub/g.onelogo.json")).unwrap();
        let tree = list_tree(&dir, 32);
        assert_eq!(tree[1].children.len(), 1);
        assert_eq!(tree[1].children[0].name, "g");
        assert!(tree[1].children[0].thumb.is_some());
    }

    #[test]
    fn new_group_name_dedupes() {
        let dir = tmp_dir("group");
        assert_eq!(unique_subdir_name(&dir, "新分组"), dir.join("新分组"));
        std::fs::create_dir_all(dir.join("新分组")).unwrap();
        assert_eq!(unique_subdir_name(&dir, "新分组"), dir.join("新分组 2"));
    }

    #[test]
    fn draft_names_clean_and_dedupe() {
        let dir = tmp_dir("names");
        assert_eq!(draft_file_name("  设计一个咖啡品牌的极简 logo ", &dir), "设计一个咖啡品牌的极简");
        assert_eq!(draft_file_name("a/b:c*d", &dir), "a b c d");
        assert_eq!(draft_file_name("   ", &dir), "logo");
        // 12 个字截断
        let long = "一二三四五六七八九十一二三四五六";
        assert_eq!(draft_file_name(long, &dir), "一二三四五六七八九十一二");
        // 重名时追加序号
        std::fs::write(dir.join("logo.onelogo.json"), "{}").unwrap();
        assert_eq!(draft_file_name("??", &dir), "logo 2");
        std::fs::write(dir.join("logo 2.onelogo.json"), "{}").unwrap();
        assert_eq!(draft_file_name("", &dir), "logo 3");
    }
}
