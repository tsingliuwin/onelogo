//! 动作与快捷键。工具快捷键绑定在"Canvas"上下文（画布聚焦时才生效），
//! 其余绑定在"Workspace"上下文（整个窗口）。

use gpui_kit::{KeyBinding, *};

actions!(
    easylogo,
    [
        Undo,
        Redo,
        Escape,
        DeleteSelected,
        NewDocument,
        OpenDocument,
        SaveDocument,
        ExportSvg,
        ExportPng,
        CopySvg,
        ToggleGuides,
        FitView,
        ZoomIn,
        ZoomOut,
        ToggleTheme,
        ToggleFiles,
        SelectTool,
        CircleTool,
        LineTool,
        PolygonTool,
        RectTool,
        PanTool,
        MirrorHorizontal,
        MirrorVertical,
        FillSimilar,
    ]
);

pub fn key_bindings() -> Vec<KeyBinding> {
    let ws = Some("Workspace");
    let canvas = Some("Canvas");
    vec![
        KeyBinding::new("ctrl-z", Undo, ws),
        KeyBinding::new("ctrl-shift-z", Redo, ws),
        KeyBinding::new("ctrl-y", Redo, ws),
        KeyBinding::new("ctrl-n", NewDocument, ws),
        KeyBinding::new("ctrl-o", OpenDocument, ws),
        KeyBinding::new("ctrl-s", SaveDocument, ws),
        KeyBinding::new("ctrl-shift-e", ExportSvg, ws),
        KeyBinding::new("ctrl-shift-p", ExportPng, ws),
        KeyBinding::new("ctrl-shift-c", CopySvg, ws),
        KeyBinding::new("ctrl-shift-g", ToggleGuides, ws),
        KeyBinding::new("ctrl-0", FitView, ws),
        KeyBinding::new("ctrl-=", ZoomIn, ws),
        KeyBinding::new("ctrl--", ZoomOut, ws),
        KeyBinding::new("ctrl-shift-m", ToggleTheme, ws),
        KeyBinding::new("ctrl-shift-f", ToggleFiles, ws),
        KeyBinding::new("v", SelectTool, canvas),
        KeyBinding::new("c", CircleTool, canvas),
        KeyBinding::new("l", LineTool, canvas),
        KeyBinding::new("p", PolygonTool, canvas),
        KeyBinding::new("r", RectTool, canvas),
        KeyBinding::new("h", PanTool, canvas),
        KeyBinding::new("delete", DeleteSelected, canvas),
        KeyBinding::new("backspace", DeleteSelected, canvas),
        KeyBinding::new("escape", Escape, canvas),
        KeyBinding::new("shift-h", MirrorHorizontal, canvas),
        KeyBinding::new("shift-v", MirrorVertical, canvas),
        KeyBinding::new("s", FillSimilar, canvas),
    ]
}
