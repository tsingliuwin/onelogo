//! 设计方向：一次新的设计开始时，由模型根据用户的需求提出几个设计方向，
//! 应用从中选定一个。方向不是预设的清单，而是针对这个品牌临时构思的；
//! 选定带有随机性，同样的需求每次才会得到不同的方案。
//!
//! 提出方向走工具调用（`propose_design_directions`）：模型用 JSON 参数提交，
//! 应用在这里校验、选定，并把结果写进对话。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::agent::llm::Message;
use serde_json::Value;

/// 设计方向在对话历史里的消息前缀。
pub const MARK: &str = "【设计方向】";

/// 一次至少提出几个设计方向。
pub const MIN_DIRECTIONS: usize = 3;

/// 一个设计方向。
#[derive(Clone, Debug, PartialEq)]
pub struct CreativeDirection {
    /// 一句话概念：用〈几何手法〉表达〈品牌含义〉，并点出它的巧思。
    pub concept: String,
    /// 构图：主体形与次级元素怎样安排在画面里。
    pub composition: String,
    /// 三个层次：主体形、次级元素、细节，各一句。
    pub layers: String,
    /// 造型手法。
    pub action: String,
    /// 分量：厚重、适中或轻盈。
    pub weight: String,
    /// 色彩倾向。
    pub palette: String,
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
    /// 读出模型提交的设计方向；数量或内容不合格时说明原因，模型可以修正后重试。
    pub fn parse_all(args: &Value) -> Result<Vec<CreativeDirection>, String> {
        let list = args
            .get("directions")
            .and_then(Value::as_array)
            .ok_or("参数 `directions` 应当是设计方向组成的数组")?;
        let mut out: Vec<CreativeDirection> = Vec::new();
        for d in list {
            let text = |k: &str| d.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
            let pick = |k: &str| text(k).map(str::to_string).ok_or_else(|| format!("设计方向的 `{k}` 不能为空"));
            let weight = text("weight").unwrap_or_default();
            let weight = if weight.contains('厚') || weight.contains('重') {
                "厚重"
            } else if weight.contains('轻') || weight.contains('细') {
                "轻盈"
            } else {
                "适中"
            };
            let dir = CreativeDirection {
                concept: pick("concept")?,
                composition: pick("composition")?,
                layers: pick("layers")?,
                action: pick("action")?,
                weight: weight.to_string(),
                palette: pick("palette")?,
            };
            // 概念重复的方向只算一个
            if !out.iter().any(|o| o.concept == dir.concept) {
                out.push(dir);
            }
        }
        if out.len() < MIN_DIRECTIONS {
            return Err(format!(
                "请提出 {MIN_DIRECTIONS} 个互不相同的设计方向（寓意和构图都要不同），现在只有 {} 个",
                out.len()
            ));
        }
        Ok(out)
    }

    /// 从工具结果里的 `selected` 对象读回。
    pub fn from_value(v: &Value) -> Option<CreativeDirection> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        Some(CreativeDirection {
            concept: text("concept")?,
            composition: text("composition")?,
            layers: text("layers")?,
            action: text("action")?,
            weight: text("weight")?,
            palette: text("palette")?,
        })
    }

    /// 从提出的方向中选定一个。
    pub fn choose<'a>(list: &'a [CreativeDirection]) -> &'a CreativeDirection {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let mut state = nanos ^ splitmix64(&mut COUNT.fetch_add(1, Ordering::Relaxed));
        let _ = splitmix64(&mut state);
        &list[(splitmix64(&mut state) % list.len() as u64) as usize]
    }

    /// 写进系统提示词：之后的设计按选定的方向进行。
    pub fn section(&self) -> String {
        format!(
            "\n\n# 选定的设计方向\n\n系统已经从你提出的方向中选定了一个，接下来的设计严格按它进行：三个层次都要画出来，巧思要读得出来；只有与用户明确写出的要求冲突时，才以用户的要求为准。\n\n- 概念：{}\n- 构图：{}\n- 层次：{}\n- 造型手法：{}\n- 分量：{}\n- 色彩倾向：{}\n",
            self.concept, self.composition, self.layers, self.action, self.weight, self.palette
        )
    }

    /// 聊天面板里显示的卡片：第一行是概念，后面每项一行。
    pub fn label(&self) -> String {
        format!(
            "设计方向：{}\n构图：{}\n层次：{}\n手法：{} · 分量：{} · 色彩：{}",
            self.concept, self.composition, self.layers, self.action, self.weight, self.palette
        )
    }

    /// 写进对话历史的一条消息（卡片显示的就是这段文字），之后各轮都能看到这次的方向。
    pub fn message(&self) -> String {
        format!("{MARK}{}", self.label())
    }
}

/// 这段对话里已经用过的设计方向（概念那一句话），重新设计时不要再提相似的。
pub fn used(history: &[Message]) -> Vec<String> {
    history
        .iter()
        .filter(|m| m.role == "user")
        .filter_map(|m| m.content.strip_prefix(MARK))
        .filter_map(|rest| rest.strip_prefix("设计方向："))
        // 概念之后是换行或左括号
        .map(|rest| rest.split(['（', '\n']).next().unwrap_or(rest).trim().to_string())
        .collect()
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

/// 用户这句话是不是在请模型做设计（而不是画一个指定的图形、或修改现有方案）。
/// 空画布上的第一句话只有在是设计请求时，才需要先提出设计方向。
pub fn is_design_request(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["设计", "logo", "标志", "标识", "商标", "品牌", "徽标", "会徽", "队徽", "校徽", "图标", "icon"]
        .iter()
        .any(|k| lower.contains(k))
}

/// 写进系统提示词的说明：这是一次新的设计，先提出设计方向再作画。
/// `has_art` 为真表示画板上已有内容；`used` 是这段对话里已经用过的方向。
pub fn briefing(used: &[String], has_art: bool) -> String {
    let mut s = String::from(
        "\n\n# 本次是新的设计\n\n这是一次新的设计。设计方向要由你根据用户的需求来确定，而不是随手画一个惯常的构图：\n\n1. 先调用 propose_design_directions。从这家品牌本身出发——它是什么、想让人产生什么感受、名称或首字母里有什么可用——提出 3 个互不相同的设计方向。每个方向都要具体到这个品牌，换成别的品牌就不成立，并且说得出它的巧思（一形两读、负空间藏形、共用边、出人意料的比例）和三个层次（主体形、次级元素、细节）。只有一个主体形加一个配角的构思是草图，不要提。几个方向在寓意和构图上都要明显不同；避开靶心式同心圆、圆或六边形里放三角形或字母、三个交叠的圆、圆环开缺口、绕中心排列的花瓣或圆点这些用滥的构图。用户在需求里明确提出的构图、颜色、风格，每个方向都要遵守。\n2. 系统会从你提出的方向中选定一个并返回。之后严格按选定的方向设计：构图、三个层次、造型手法、分量、色彩倾向都要落实；只有与用户明确写出的要求冲突时，才以用户的要求为准。\n",
    );
    if !used.is_empty() {
        s.push_str("\n这段对话里已经用过的设计方向，不要再提与之相似的方向：\n");
        for u in used {
            s.push_str(&format!("- {u}\n"));
        }
    }
    if has_art {
        s.push_str("\n画板上已经有内容：除非用户只是要在现有方案上做局部修改，否则选定方向后先调用 clear 清空，再按新的方向作画。\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(n: usize) -> Value {
        let dirs: Vec<Value> = (0..n)
            .map(|i| {
                serde_json::json!({
                    "concept": format!("概念 {i}"),
                    "composition": "构图",
                    "layers": "主体 / 次级 / 细节",
                    "action": "切割",
                    "weight": if i % 2 == 0 { "厚重" } else { "轻盈" },
                    "palette": "墨绿"
                })
            })
            .collect();
        serde_json::json!({ "directions": dirs })
    }

    #[test]
    fn directions_are_parsed_and_validated() {
        let list = CreativeDirection::parse_all(&args(3)).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].weight, "厚重");
        assert_eq!(list[1].weight, "轻盈");
        assert!(CreativeDirection::parse_all(&args(2)).unwrap_err().contains("3 个"));
        // 概念重复的只算一个
        let mut dup = args(3);
        dup["directions"][2]["concept"] = serde_json::json!("概念 0");
        assert!(CreativeDirection::parse_all(&dup).is_err());
        // 缺字段时指明是哪个字段
        let mut bad = args(3);
        bad["directions"][1]["palette"] = serde_json::json!(" ");
        assert!(CreativeDirection::parse_all(&bad).unwrap_err().contains("palette"));
        assert!(CreativeDirection::parse_all(&serde_json::json!({})).is_err());
    }

    #[test]
    fn one_direction_is_chosen_at_random() {
        let list = CreativeDirection::parse_all(&args(4)).unwrap();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            seen.insert(CreativeDirection::choose(&list).concept.clone());
        }
        assert_eq!(seen.len(), 4, "每个方向都会被选到");
        let d = CreativeDirection::choose(&list);
        assert!(d.label().starts_with(&format!("设计方向：{}\n构图：", d.concept)));
        assert!(d.label().contains("\n层次：主体 / 次级 / 细节\n"));
        // 写进对话的消息就是卡片上的文字
        assert_eq!(d.message(), format!("{MARK}{}", d.label()));
        assert!(d.section().contains("选定的设计方向") && d.section().contains("- 层次：主体 / 次级 / 细节"));
    }

    #[test]
    fn redesign_requests_and_used_directions_are_recognized() {
        assert!(asks_for_new_design("换个方向再来一个"));
        assert!(asks_for_new_design("不喜欢，重新设计"));
        assert!(!asks_for_new_design("把颜色改成红色"));
        let history = vec![
            Message::user("为咖啡馆设计 logo"),
            Message::user(&format!("{MARK}设计方向：一杯唤醒的晨光\n构图：…")),
            Message::user(&format!("{MARK}设计方向：香气的涟漪（构图：…）。")),
            Message::user("换一个方向"),
        ];
        assert_eq!(used(&history), vec!["一杯唤醒的晨光", "香气的涟漪"]);
        let b = briefing(&used(&history), true);
        assert!(b.contains("propose_design_directions") && b.contains("一杯唤醒的晨光") && b.contains("先调用 clear"));
        assert!(b.contains("巧思") && b.contains("三个层次"));
        assert!(!briefing(&[], false).contains("clear"));
    }

    #[test]
    fn only_design_requests_need_a_direction() {
        assert!(is_design_request("帮我给一家咖啡馆设计 logo"));
        assert!(is_design_request("做一个少儿编程的品牌标志"));
        assert!(is_design_request("Design a LOGO for a bakery"));
        assert!(!is_design_request("画一个红色的圆"));
        assert!(!is_design_request("在左上角加一条竖线"));
    }
}
