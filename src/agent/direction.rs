//! 设计方向：每次新设计由应用随机指定构图、造型手法、分量和色彩倾向。
//!
//! 模型凭自己发挥时总是落到最惯常的居中对称徽标和深蓝配色上，同样的需求每次
//! 得到几乎一样的结果。由应用指定方向，既让每次的方案不同，也把创作推向模型
//! 不会主动选择的构图与手法。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// 设计方向在对话历史里的消息前缀。
pub const MARK: &str = "【设计方向】";

/// 一次设计的方向：四个维度各取一种，组合起来就是一个与众不同的起点。
#[derive(Clone, Debug, PartialEq)]
pub struct CreativeDirection {
    /// 构图：主体怎样安排在画面里。
    pub composition: &'static str,
    /// 造型手法：靠什么动作让形变得独特。
    pub action: &'static str,
    /// 分量：厚重、适中还是轻盈。
    pub weight: &'static str,
    /// 色彩倾向：主色所在的色系。
    pub palette: &'static str,
}

/// SplitMix64：足够均匀，又不必引入随机数依赖。
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

impl CreativeDirection {
    /// 随机取一个方向。
    pub fn random() -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        Self::from_seed(nanos ^ splitmix64(&mut COUNT.fetch_add(1, Ordering::Relaxed)))
    }

    pub fn from_seed(seed: u64) -> Self {
        let mut state = seed;
        let mut pick = |list: &[(&'static str, &'static str)]| list[(splitmix64(&mut state) % list.len() as u64) as usize].0;
        CreativeDirection {
            composition: pick(COMPOSITIONS),
            action: pick(ACTIONS),
            weight: pick(WEIGHTS),
            palette: pick(PALETTES),
        }
    }

    fn detail(list: &[(&'static str, &'static str)], name: &str) -> &'static str {
        list.iter().find(|(n, _)| *n == name).map(|(_, d)| *d).unwrap_or_default()
    }

    /// 写进系统提示词的说明。`has_art` 为真表示画板上已有内容，这次是重新设计。
    pub fn prompt_section(&self, has_art: bool) -> String {
        let mut s = format!(
            "\n\n# 本次设计方向\n\n为了不落俗套，也为了让同样的需求每次得到不同的方案，这一次的设计方向由应用指定。请把它当作需求的组成部分严格遵循，先用一两句话想清楚怎样用几何图形实现它，再动手；只有与用户明确写出的要求冲突时，才以用户的要求为准。\n\n- 构图：{}。{}\n- 造型手法：{}。{}\n- 分量：{}。{}\n- 色彩倾向：{}。{}\n",
            self.composition,
            Self::detail(COMPOSITIONS, self.composition),
            self.action,
            Self::detail(ACTIONS, self.action),
            self.weight,
            Self::detail(WEIGHTS, self.weight),
            self.palette,
            Self::detail(PALETTES, self.palette),
        );
        if has_art {
            s.push_str("\n画板上已经有内容：这是一次重新设计。除非用户只是要在现有方案上做局部修改，否则先调用 clear 清空，再按新的方向作画。\n");
        }
        s
    }

    /// 聊天面板里显示的一行。
    pub fn label(&self) -> String {
        format!(
            "本次设计方向：构图 {} · 造型手法 {} · 分量 {} · 色彩 {}",
            self.composition, self.action, self.weight, self.palette
        )
    }

    /// 写进对话历史的一条消息，之后各轮都能看到这次的方向。
    pub fn message(&self) -> String {
        format!(
            "{MARK}{}（由应用为这次设计指定，视为需求的一部分，后续的修改沿用这一方向）",
            self.label()
        )
    }
}

/// 用户这句话是不是在要一个不同的方案（而不是修改现有方案）。
pub fn asks_for_new_design(text: &str) -> bool {
    const KEYS: [&str; 24] = [
        "换一个方案", "换个方案", "换一个方向", "换个方向", "换方向", "换一版", "换一个版本", "再来一版", "再来一个方案",
        "再来一个设计", "再出一版", "另一版", "另一个方案", "其它方案", "其他方案", "别的方案", "新方案", "几个方案",
        "几个方向", "重新设计", "重新做", "重做", "重画", "不一样的",
    ];
    KEYS.iter().any(|k| text.contains(k))
}

/// 构图：名称与做法。
const COMPOSITIONS: &[(&str, &str)] = &[
    ("偏置配重", "主体形放在画面一侧，另一个小一些的元素放在对侧形成配重，整体仍然居中"),
    ("大切形", "一个很大的圆或弧占据主体，它的一部分越出关键线被裁掉，形成饱满的弧形切面"),
    ("横向分层", "几条水平的弧线或横条上下叠放，宽窄不一，合成一个整体"),
    ("旋转阵列", "同一个元素绕一个中心旋转重复 4 到 8 份，份与份之间留出均匀的间隙"),
    ("网格取形", "先铺方格或菱形网格，再选取其中的格子填色，拼出图形，带像素感"),
    ("两形交叠", "两个或三个大形部分重叠，重叠的部分换一种颜色或留空"),
    ("嵌套层次", "大形套着小形，层层递进，相邻两层之间留出均匀的间隙"),
    ("首字母构成", "用弧线、竖条、斜线拼出名称的首字母，再把一个与品牌相关的形藏进字母的空隙里"),
    ("实形负空间", "一个饱满的实心大形，内部镂空出一个能认出来的小形，虚实相互依存"),
    ("斜向动势", "以 30°、45° 或 60° 的斜线作为骨架，元素沿这个方向排列，形成前进感"),
    ("弧线交织", "几条粗弧线互相穿插缠绕，像缎带一样，交叠处交替换色"),
    ("断开节奏", "一个连续的形（圆环、波浪、条纹）被切成几段，段与段之间的间隙由宽到窄或由窄到宽"),
    ("放射发散", "线或形从一个点向四周发散，内密外疏或内疏外密"),
    ("上下呼应", "上半部与下半部用同一个元素的两种状态呼应：实与虚、正与倒、粗与细"),
];

/// 造型手法：名称与做法。
const ACTIONS: &[(&str, &str)] = &[
    ("切割", "用一条或几条直线切开一个基本形，去掉其中一块，或把切下来的块平移一段距离"),
    ("错位", "把一个形切成两到三块，相邻的块沿切口方向错开，错开的距离等于一个模数"),
    ("负空间", "在实形里留出一个能被认出来的镂空形：缺口本身就是一个符号"),
    ("共用形", "两个形共用中间的同一块区域，这一块同时属于两边"),
    ("条纹分割", "用等宽的平行条纹切开一个实形，条纹交替留空；条纹可以斜向，也可以是同心弧"),
    ("渐变节奏", "一组重复元素的大小或间距按规律递进，形成由大到小、由疏到密的节奏"),
    ("断开留白", "在圆环、弧线或轮廓的一到三处留出缺口，让形有开口"),
    ("交叠换色", "两个形交叠的部分单独填第三种颜色或留空，让交叠本身成为图案"),
    ("尖圆对比", "同一个形里既有锐利的尖角，又有饱满的圆弧，两种质感互相衬托"),
    ("旋转重复", "把一个简单的元素旋转复制，每一份比上一份小一些，形成螺旋般的动势"),
    ("弧线延伸", "一段粗弧线从主体延伸出去，像一道轨迹，带出运动的方向"),
    ("环抱", "一个开口的弧线或半环把另一个小形拥在怀里，形成守护、承载的含义"),
];

/// 分量：名称与做法。
const WEIGHTS: &[(&str, &str)] = &[
    ("厚重", "以大面积的实心块面为主，线条与环的粗细不小于主体尺寸的六分之一，远看有力"),
    ("适中", "块面与线条并用，笔画粗细约为主体的八分之一到六分之一"),
    ("轻盈", "以线条、细环和弧线为主，笔画纤细，约为主体的十分之一，留白多，显得精致"),
];

/// 色彩倾向：名称与做法。用户指定了颜色时以用户为准。
const PALETTES: &[(&str, &str)] = &[
    ("墨蓝", "深海军蓝或墨蓝为主，点缀一个明亮的暖色"),
    ("墨绿", "墨绿、森林绿或深青绿为主"),
    ("赭陶", "赭石、陶土色、暖棕这一类的暖色为主"),
    ("酒红", "酒红或深红为主"),
    ("深紫", "深紫或绛紫为主"),
    ("炭黑加强调色", "以炭黑为主，配一个高饱和的强调色：亮黄、橙红或青色"),
    ("青蓝", "青色、蓝绿或湖水绿为主"),
    ("朱橙", "朱红、橙红或橘色为主"),
    ("蓝灰", "石板蓝或青灰这一类低饱和的冷色为主"),
    ("靛青", "靛蓝或深青为主"),
    ("单色", "只用一种颜色，靠形状本身立住"),
    ("同色深浅", "一个深色配同一色相的浅色，靠深浅区分层次"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_has_a_description() {
        for (n, d) in COMPOSITIONS.iter().chain(ACTIONS).chain(WEIGHTS).chain(PALETTES) {
            assert!(!d.is_empty(), "{n}");
        }
        // 四个维度的名称互不重复，查找做法时不会歧义
        for (n, _) in COMPOSITIONS {
            assert_eq!(COMPOSITIONS.iter().filter(|(m, _)| m == n).count(), 1);
        }
        for (n, _) in ACTIONS {
            assert_eq!(ACTIONS.iter().filter(|(m, _)| m == n).count(), 1);
        }
    }

    #[test]
    fn seeds_reach_every_combination_axis() {
        let first = CreativeDirection::from_seed(1);
        let mut compositions = std::collections::HashSet::new();
        let mut palettes = std::collections::HashSet::new();
        for seed in 0..400 {
            let d = CreativeDirection::from_seed(seed);
            assert!(COMPOSITIONS.iter().any(|(n, _)| *n == d.composition));
            assert!(ACTIONS.iter().any(|(n, _)| *n == d.action));
            assert!(WEIGHTS.iter().any(|(n, _)| *n == d.weight));
            assert!(PALETTES.iter().any(|(n, _)| *n == d.palette));
            compositions.insert(d.composition);
            palettes.insert(d.palette);
        }
        assert_eq!(compositions.len(), COMPOSITIONS.len(), "每个构图都会被取到");
        assert_eq!(palettes.len(), PALETTES.len(), "每种色彩倾向都会被取到");
        assert!(CreativeDirection::from_seed(2) != first);
        assert!(CreativeDirection::random().prompt_section(false).contains("本次设计方向"));
    }

    #[test]
    fn redesign_requests_are_recognized() {
        assert!(asks_for_new_design("换个方向再来一个"));
        assert!(asks_for_new_design("不喜欢，重新设计"));
        assert!(!asks_for_new_design("把颜色改成红色"));
        assert!(!asks_for_new_design("为一家咖啡馆设计 logo"));
        let d = CreativeDirection::from_seed(7);
        assert!(d.message().starts_with(MARK));
        assert!(d.prompt_section(true).contains("先调用 clear"));
        assert!(!d.prompt_section(false).contains("clear"));
    }
}
