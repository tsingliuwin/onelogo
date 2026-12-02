# OneLogo

用「古法构图」设计 logo 的桌面工具：在画板上画圆、直线、正多边形、矩形等**构建图形**，
它们的交错自动把画板切分成许多**区域**，点选区域填色就得到一个几何 logo。
内置 Agent 对话面板：说出需求，模型通过工具调用在画布上构图、填色，你能看到它每一步在做什么。

Rust + [GPUI Kit](https://gpui-kit.com)（gpui-kit 0.12 / gpui-pre 0.3.15），目前面向 Windows。

## 环境要求

- Rust **1.100.0**（仓库里的 `rust-toolchain.toml` 已固定；gpui-pre-macros 0.3.15 用到了 1.99 之后才稳定的库特性）
- Visual Studio 2022 Build Tools（Desktop development with C++）、Windows SDK、CMake（gpui-kit 官方要求 Rust ≥ 1.92 + MSVC + CMake）
- 首次编译约 5 分钟（依赖树约 800 个包）

```bash
cargo run        # 启动应用
cargo test       # 38 个测试：几何性质、文档模型、文件扫描、Agent 循环与限流重试、导出
```

## 使用

### 界面

- **顶部悬浮工具栏**（Excalidraw 式）：画布顶部正中，按竖线分组：
  文件面板开关 ·|· 选择 / 圆 / 直线 / 正多边形 / 矩形 / 平移 ·|· 保存 / 导出（SVG / PNG / 复制 SVG）/ 撤销 / 重做 / 辅助线开关。
- **右下角缩放条**：画布右下角悬浮，缩小 / 缩放比例（点击回到 100%）/ 放大 / 适配画板。
- **左侧文件面板（多工作区 → 分组 → logo）**：并排展示多个工作区，每个工作区是一个可折叠的顶级节点；
  工作区下一级的文件夹统一叫**分组**（只有一层，分组里不再建分组），分组里放 logo 文件。
  文件带缩略图和修改时间，点击即打开；正在编辑的文件会自动展开到可见。
  **右击工作区**弹出菜单：新建工作区 / 刷新 / 删除工作区（删除只从面板移除，不动文件）。
  **鼠标悬停**工作区行或分组行时，右侧才显示操作按钮：工作区行是「新建分组」「新建 logo」，
  分组行只有「新建 logo」；文件夹图标本身表示展开/折叠（点击整行切换）。
  **右键 logo**：重命名 / 删除（删除有确认框）；**右键分组**：新建 logo / 重命名分组 / 删除分组（确认框）。
  重命名是行内编辑：Enter 提交，Esc 或点别处取消。
  「新建 logo」直接开一张空白草稿画布，不落盘，同时在该分组下显示一行**「新Logo」占位**，
  让你看清它会落在哪里——没发对话就切换走，草稿自动消失（不进撤销栈）；在聊天里发出第一句话时
  才落成文件，文件名取自你的描述（如「设计一个茶饮品牌标志」→ `设计一个茶饮品牌标志.onelogo.json`），
  之后 Agent 每改完一回自动写回。
  打开/保存不在任何工作区里的文件时，所在文件夹自动加为新工作区。全部记忆在本地。
  工具栏最左侧的面板按钮或 `Ctrl+Shift+F` 开关。默认工作区是 `~/.onelogo/logos`，
  与模型接口一起记忆在 `~/.onelogo/settings.json`。
- **悬浮属性面板**（Excalidraw 式，画布左上角）：选择工具后显示当前工具的属性——
  当前填色调色板；多边形工具还有边数（3–12，± 步进）。点击选中构建图形后，
  下方追加「选中图形」操作卡：左右镜像 / 上下镜像 / 删除（Esc 取消选中）。
  平移工具下不显示。构图模板在顶部工具栏的「模板」下拉里。
- **标题栏**：只有应用名；主题切换按钮在最右侧（最小化图标前面）。
  快捷键 `Ctrl+N` / `Ctrl+O` 仍然可用。
- **右侧 Agent 对话面板**（可拖动分隔条调宽，默认 280px）。

### 画布

| 操作 | 说明 |
| --- | --- |
| 滚轮 | 以光标为锚缩放（触控板双指拖动 = 平移） |
| 中键拖动 / 按住空格拖动 / `H` 工具 | 平移 |
| `V` 选择工具：点击区域 | 用当前颜色填充；再点一次取消；右键取消 |
| `V` 选择工具：点击辅助线 / 拖动 | 选中 / 移动构建图形（图形内部的填色会跟着走） |
| `C` / `L` / `P` / `R` | 画圆（圆心拖出半径）/ 直线 / 正多边形 / 矩形；`Shift` 吸附角度或正方形 |
| `S` | 填充所有与光标所在区域几何相似的对称副本 |
| `Shift+H` / `Shift+V` | 选中图形关于画板中心左右 / 上下镜像 |
| `Ctrl+Z` / `Ctrl+Shift+Z` | 撤销 / 重做 |
| `Ctrl+0` / `Ctrl+=` / `Ctrl+-` | 适配画板 / 放大 / 缩小 |
| `Ctrl+Shift+G` | 显示或隐藏构建辅助线 |
| `Ctrl+Shift+M` | 明暗主题 |

顶部工具栏「模板」下拉：重叠圆阵、同心圆、方格线、黄金圆螺线、旋转多边形，一键插入。

### 导出

工具栏「导出」按钮或快捷键：`Ctrl+Shift+E` 导出 **SVG**（圆弧是精确的 `A` 命令，不是贝塞尔近似；
同色区域合并为一条 `path`）、`Ctrl+Shift+P` 导出 **PNG**（2048 px）、`Ctrl+Shift+C` 复制 SVG 到剪贴板。
`Ctrl+S` / `Ctrl+O` 保存 / 打开项目文件 `*.onelogo.json`。

命令行（无界面导出）：

```bash
onelogo --svg 项目.onelogo.json logo.svg
onelogo --png 项目.onelogo.json logo.png 1024
```

### Agent 对话

点击标题栏的**设置图标**（最小化按钮左边）打开设置弹窗：「模型」页填好模型地址、模型和 `api_key`，点「保存」立即生效，无需重启；「通用」页可选择浅色 / 深色 / 跟随系统外观。也可以手动编辑 `~/.onelogo/settings.json`：

```json
{
  "base_url": "https://open.bigmodel.cn/api/paas/v4",
  "model": "glm-5.3",
  "api_key": "...",
  "max_tool_rounds": 16,
  "temperature": 0.6,
  "workspaces": ["~/.onelogo/logos"],
  "show_files": true
}
```

- 任何 **OpenAI 兼容**的 function calling 接口都可以：改 `base_url` 与 `model`。
- 智谱 Coding Plan 用户请改用套餐端点 `https://open.bigmodel.cn/api/coding/paas/v4`（是否允许用于非编程场景请自行确认套餐条款）。
- 环境变量 `ONELOGO_API_KEY` / `ONELOGO_BASE_URL` / `ONELOGO_MODEL` 优先于文件。
- 模型返回 **429 限流**时自动重试 3 次：等待时间优先取响应头 `Retry-After`（上限 30 秒），否则按 1s / 2s / 4s 退避；
  重试进度在对话面板显示为灰字一行，重试耗尽才报错。

在右侧对话面板输入需求（Enter 发送，Shift+Enter 换行；输入框随内容自动增高）。如果当前画布是文件夹里「新建 logo」开的草稿，
发出第一句话时会自动落成文件并用你的描述命名，Agent 每改完一回自动写回。
**会话历史单独保存**：每个 logo 的对话存在 `~/.onelogo/sessions/<路径哈希>.jsonl`（一行一条消息，追加写，永不重写），与文档数据分离；
重新打开 logo 时完整恢复到聊天面板，后续对话继续以它为上下文。logo 重命名/删除时会话文件同步改名/删除；
旧版本写进 `.onelogo.json` 的 `chat` 键会自动迁移。
历史超过 40 条时自动把早期消息压缩成一条摘要：**展示不受影响**（聊天面板仍显示每一次对话，只在压缩点插一条「以上早期对话已压缩为摘要」分隔线），
发给模型的上下文变为「摘要 + 最近对话」；摘要请求失败则回退为截断，完整历史仍留在会话文件里。
Agent 的工具：`add_circle / add_rect / add_polygon / add_line / add_pattern`
（构图模板）、`list_shapes / list_regions`（每个区域给出内部代表点）、`fill_region / fill_similar / unfill_region /
set_fill_color / set_background`、`move_shape / rotate_shape / scale_shape / remove_shape / mirror_shapes`、
`preview`（ASCII 预览自检）、`clear`。所有工具走与手动操作相同的命令层：整个回合是一步撤销，可随时「停止」。

没有 API key 也想联调面板：`python scripts/fake_llm.py` 起一个按脚本返回工具调用的本地假模型服务，
然后 `ONELOGO_BASE_URL=http://127.0.0.1:18765/v4 ONELOGO_API_KEY=x cargo run`。

## 架构

```
src/geometry   纯几何核心（无 UI 依赖）：圆弧/线段曲线 → 解析求交 → 平面细分 → 区域（面）
               面的提取：半边结构，按 (方向角, 曲率) 排序取"左侧最近出边"；支持带洞的区域、相切、重合边
src/model      文档（画板 + 构建图形 + 填充）、命令、快照撤销、构图模板
               填充用"种子点"跟随区域：图形移动/切分后填色自动跟随
src/export     PathSink 抽象：同一套轮廓发射逻辑驱动 GPUI 画布 / SVG / tiny-skia（PNG 与测试目检）
src/agent      配置、OpenAI 兼容 SSE 客户端（ureq，无异步运行时）、工具 schema 与分发、对话循环、提示词
src/ui         工作区（画布、工具条、检查器、聊天面板）
tests/         partition.rs：面积守恒 + 随机采样每点恰属一个面；visual.rs：把构图渲成 PNG 供目检
```

## 已知限制

- 首期图形只支持圆 / 直线 / 正多边形 / 矩形（两两求交有解析解）；椭圆、贝塞尔留待后续用数值求交扩展。
- 画板固定 1024×1024；数值属性（半径、旋转角）暂不能在面板里直接编辑，可拖动、镜像或让 Agent 改。
- Agent 运行期间画布编辑会暂时被拒绝，避免与它的文档更新冲突。
