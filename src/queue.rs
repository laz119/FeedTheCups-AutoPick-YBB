//! 选卡队列解析。
//!
//! 与 MBB v1.1.4 的 `parse_queue_text` / `_split_plus` 行为对齐，但**分隔符的判定反过来做**：
//! 原版枚举了一串箭头（`[→⇒➡»＞>，,、;；|｜\s]+`），漏掉 `👉` 就整行变成一个假卡名；
//! 这里改成「任何不是卡名字符的字符都算分隔符」，以后新增什么表情都不会再出问题。
//!
//! 卡名末尾可以直接写数字，表示「第几次在画面上出现才选」（v1.4 起）。
//! `完美一天2` = 第 1 次出现跳过并重抽，第 2 次出现才选；不写（或写 1）就是见到就选。
//! 升级版写 `气球+2`（先 `+` 后数字）；`气球2+` 这种数字夹在中间的写法不合法。

/// 队列里的一轮：卡名 + 「第几次在画面上出现才选」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueItem {
    /// 卡名本体（不含末尾的出现次数数字）
    pub name: String,
    /// 第几次出现才选。1 = 见到就选；0 = 输入有误（写了 0，或数字大到溢出）
    pub pick_on: u32,
}

impl QueueItem {
    pub fn new(name: impl Into<String>, pick_on: u32) -> Self {
        Self {
            name: name.into(),
            pick_on,
        }
    }

    /// 队列里怎么显示（写回 cards.txt 用）：次数不等于 1 时把数字带回去，免得丢信息
    pub fn label(&self) -> String {
        if self.pick_on != 1 {
            format!("{}{}", self.name, self.pick_on)
        } else {
            self.name.clone()
        }
    }
}

/// 卡名字符：汉字 / 字母 / 数字 / `+`（`+` 是「升级版」后缀，属于卡名的一部分；
/// 数字既可以出现在卡名里，也可以写在末尾表示出现次数）。
fn is_name_char(c: char) -> bool {
    matches!(c,
        '\u{4e00}'..='\u{9fff}'   // CJK 统一表意文字
        | '0'..='9'
        | 'a'..='z'
        | 'A'..='Z'
        | '+'
    )
}

/// 把用户贴进来的一坨文本切成有序卡名列表（只取卡名，丢掉出现次数）。
///
/// 先做 NFKC 归一化：中文输入法的全角 `＋`（U+FF0B）会转成半角 `+`（U+002B），
/// 否则 `is_name_char` 不认识全角加号，`气球＋` 会被拆成 `气球`，丢失升级标记。
/// 全角数字（`２`）也会顺便归一成半角，写法不用区分。
pub fn parse_queue(text: &str) -> Vec<String> {
    parse_queue_items(text)
        .into_iter()
        .map(|it| it.name)
        .collect()
}

/// 同 [`parse_queue`]，但带上每轮的「第几次出现才选」。
pub fn parse_queue_items(text: &str) -> Vec<QueueItem> {
    use unicode_normalization::UnicodeNormalization;
    let text: String = text.nfkc().collect();
    let mut out = Vec::new();
    let mut cur = String::new();

    for ch in text.chars() {
        if is_name_char(ch) {
            cur.push(ch);
        } else if !cur.is_empty() {
            push_chunk(&mut out, &cur);
            cur.clear();
        }
    }
    if !cur.is_empty() {
        push_chunk(&mut out, &cur);
    }
    out
}

/// 把末尾连续的一串阿拉伯数字剥下来当「第几次出现才选」。
///
/// - 只认**末尾**的数字：`完美一天2` → (完美一天, 2)；`2倍速` 末尾不是数字，原样保留
/// - 整段全是数字（比如用户手滑单独打了个 `2`）不当次数，仍按名字处理
/// - 数字溢出 u32 时返回 0，让界面提示输入有误
fn split_trailing_count(chunk: &str) -> (&str, u32) {
    let body = chunk.trim_end_matches(|c: char| c.is_ascii_digit());
    if body.len() == chunk.len() || body.is_empty() {
        return (chunk, 1);
    }
    let digits = &chunk[body.len()..];
    match digits.parse::<u32>() {
        Ok(n) => (body, n),
        Err(_) => (body, 0),
    }
}

/// 单个片段入队。与原版 `_split_plus` 等价：
/// 以 `+` 结尾的不拆（那是卡名的一部分）；中间含 `+` 的按**第一个** `+` 拆成 `X+` 与 `Y`。
/// 出现次数数字写在整段最后，拆出来的两轮里数字归最后那一轮（`永生花+猪猪罐2` → 永生花+ / 猪猪罐第2次）。
fn push_chunk(out: &mut Vec<QueueItem>, chunk: &str) {
    if chunk.is_empty() {
        return;
    }
    let (body, count) = split_trailing_count(chunk);
    match split_plus(body) {
        Some((left, right)) => {
            out.push(QueueItem::new(left, 1));
            out.push(QueueItem::new(right, count));
        }
        None => out.push(QueueItem::new(body, count)),
    }
}

fn split_plus(s: &str) -> Option<(String, String)> {
    if s.ends_with('+') || !s.contains('+') {
        return None;
    }
    let i = s.find('+')?;
    let left = s[..i].trim();
    let right = s[i + 1..].trim();
    if left.is_empty() || right.is_empty() {
        return None;
    }
    Some((format!("{left}+"), right.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用户实际给的那一条（用 👉 分隔，原版无法识别）
    const USER_INPUT: &str = "内卷饭碗👉零花钱👉零花钱+ 👉延时抹布👉准时达👉永生花👉气球👉争分夺秒👉气球+ \
                              👉透心凉👉冰点连击👉快乐心情👉永生花+ 👉透心凉+ 👉飞来横财👉若有若无👉若有若无+ \
                              👉延时抹布+ 👉完美一天👉连击达人";

    const EXPECTED: [&str; 20] = [
        "内卷饭碗", "零花钱", "零花钱+", "延时抹布", "准时达",
        "永生花", "气球", "争分夺秒", "气球+", "透心凉",
        "冰点连击", "快乐心情", "永生花+", "透心凉+", "飞来横财",
        "若有若无", "若有若无+", "延时抹布+", "完美一天", "连击达人",
    ];

    /// 用户那条 👉 串必须切成 20 轮，顺序不能错
    #[test]
    fn user_arrow_input_splits_into_20() {
        assert_eq!(parse_queue(USER_INPUT), EXPECTED);
    }

    /// 各种箭头/标点都当分隔符
    #[test]
    fn any_symbol_is_separator() {
        for sep in ["→", "->", "=>", "－>", "👉", "＞", ">", "、", ";", "|", "  ", "\n", "，"] {
            let text = format!("气球{sep}永生花");
            assert_eq!(parse_queue(&text), vec!["气球", "永生花"], "分隔符 {sep:?} 失效");
        }
    }

    /// 结尾的 + 属于卡名，不拆
    #[test]
    fn trailing_plus_stays() {
        assert_eq!(parse_queue("零花钱+"), vec!["零花钱+"]);
        assert_eq!(parse_queue("气球+👉永生花+"), vec!["气球+", "永生花+"]);
    }

    /// 紧挨着的 + 按第一个拆分（对齐原版 _split_plus）
    #[test]
    fn glued_plus_splits_on_first() {
        assert_eq!(parse_queue("永生花+猪猪罐"), vec!["永生花+", "猪猪罐"]);
        assert_eq!(parse_queue("a+b+c"), vec!["a+", "b+c"]);
    }

    /// 引号/方括号在切分时就已丢弃
    #[test]
    fn quotes_are_dropped() {
        assert_eq!(parse_queue("「气球」【永生花+】"), vec!["气球", "永生花+"]);
        assert_eq!(parse_queue("\"零花钱\",'准时达'"), vec!["零花钱", "准时达"]);
    }

    #[test]
    fn empty_input_gives_empty() {
        assert!(parse_queue("").is_empty());
        assert!(parse_queue("👉👉👉 ，， ").is_empty());
    }

    /// 全角加号要归一化成半角，不能丢掉升级标记
    #[test]
    fn fullwidth_plus_normalized() {
        assert_eq!(parse_queue("气球＋👉永生花＋"), vec!["气球+", "永生花+"]);
    }

    #[test]
    fn digits_and_latin_allowed() {
        assert_eq!(parse_queue("2倍速👉AAA"), vec!["2倍速", "AAA"]);
    }

    /// 末尾数字 = 第几次出现才选；解析出的卡名要剥掉数字
    #[test]
    fn trailing_digits_are_pick_count() {
        assert_eq!(
            parse_queue_items("完美一天2👉气球"),
            vec![QueueItem::new("完美一天", 2), QueueItem::new("气球", 1)]
        );
        // 升级版：数字在 + 后面
        assert_eq!(
            parse_queue_items("气球+2👉永生花"),
            vec![QueueItem::new("气球+", 2), QueueItem::new("永生花", 1)]
        );
        // 多位数
        assert_eq!(
            parse_queue_items("快乐心情12"),
            vec![QueueItem::new("快乐心情", 12)]
        );
        // 写 1 等于不写
        assert_eq!(parse_queue_items("气球1"), vec![QueueItem::new("气球", 1)]);
        // 写 0 是输入有误：卡名照常剥出，次数记 0 让界面提示
        assert_eq!(parse_queue_items("气球0"), vec![QueueItem::new("气球", 0)]);
    }

    /// 数字在开头/中间不算次数（只是卡名的一部分）
    #[test]
    fn digits_inside_name_untouched() {
        assert_eq!(parse_queue_items("2倍速"), vec![QueueItem::new("2倍速", 1)]);
        assert_eq!(parse_queue_items("2倍速2"), vec![QueueItem::new("2倍速", 2)]);
        // 纯数字片段不当次数，原样当名字
        assert_eq!(parse_queue_items("2"), vec![QueueItem::new("2", 1)]);
    }

    /// 数字夹在 + 前面不合法：整段当一个名字，交给界面提示错字
    #[test]
    fn digits_before_plus_is_not_count() {
        assert_eq!(parse_queue_items("气球2+"), vec![QueueItem::new("气球2+", 1)]);
    }

    /// 数字夹在粘连的 + 之后：次数归最后那一轮
    #[test]
    fn glued_plus_count_belongs_to_last() {
        assert_eq!(
            parse_queue_items("永生花+猪猪罐2"),
            vec![QueueItem::new("永生花+", 1), QueueItem::new("猪猪罐", 2)]
        );
    }

    /// 全角数字经 NFKC 归一化后同样认得出
    #[test]
    fn fullwidth_digits_normalized() {
        assert_eq!(
            parse_queue_items("完美一天２"),
            vec![QueueItem::new("完美一天", 2)]
        );
    }

    /// 只有次数差别的两轮都算不同轮，不算重复
    #[test]
    fn same_name_different_count_not_dup() {
        assert_eq!(
            parse_queue_items("完美一天👉完美一天2"),
            vec![QueueItem::new("完美一天", 1), QueueItem::new("完美一天", 2)]
        );
        assert_eq!(QueueItem::new("完美一天", 2).label(), "完美一天2");
        assert_eq!(QueueItem::new("完美一天", 1).label(), "完美一天");
    }
}

/// 从队列文件内容里解析（会跳过 `#` 开头的注释行，原版 cards.txt 第一行就是注释）
pub fn parse_queue_file(text: &str) -> Vec<String> {
    parse_queue_items_file(text)
        .into_iter()
        .map(|it| it.name)
        .collect()
}

/// 同 [`parse_queue_file`]，保留「第几次出现才选」。
pub fn parse_queue_items_file(text: &str) -> Vec<QueueItem> {
    let body: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    parse_queue_items(&body)
}

#[cfg(test)]
mod file_tests {
    use super::*;

    #[test]
    fn comment_lines_are_skipped() {
        let t = "# 由界面自动保存\n气球→永生花\n# 备注\n零花钱+";
        assert_eq!(parse_queue_file(t), vec!["气球", "永生花", "零花钱+"]);
    }

    /// cards.txt 往返：写了 `完美一天2` 再读回来，次数不能丢
    #[test]
    fn counts_survive_file_roundtrip() {
        let items = parse_queue_items("气球👉完美一天2👉永生花");
        let saved = format!("# 由 YBB 自动保存\n{}\n", items.iter().map(|i| i.label()).collect::<Vec<_>>().join("→"));
        assert_eq!(parse_queue_items_file(&saved), items);
        assert_eq!(parse_queue_items_file(&saved)[1].pick_on, 2, "第 2 次出现才选");
    }
}
