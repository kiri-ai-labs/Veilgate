use std::sync::LazyLock;

use fancy_regex::Regex;
use veilgate_core::model::Complexity;

use crate::pii::compile;
pub const CASES_JSON: &str = include_str!("../data/complexity_cases.json");

macro_rules! lazy_re {
    ($($name:ident => $pattern:expr),* $(,)?) => {
        $(static $name: LazyLock<Regex> = LazyLock::new(|| compile($pattern));)*
    };
}

lazy_re! {
    HARD => r#"(?i)architect(?:ure|ural)|system design|trade[ -]?offs?|step[ -]?by[ -]?step|comprehensive|in[ -]depth|thorough|multi[ -]?step|refactor|debug|distributed|scalab|high[ -]availability|concurren|race condition|deadlock|memory leak|time complexity|big[ -]o\b|\bprove\b|\bproof\b|theorem|derive|\bcrdts?\b|\braft\b|\bpaxos\b|consensus algorithm|\bp ?(?:=|vs\.?|versus) ?np\b|\b(?:design|build|implement|architect|write|create|develop) (?:a|an|the|my|our) (?:[\w-]+ ){0,3}(?:system|service|api|backend|database|schema|architecture|pipeline|protocol|limiter|cache|queue|platform|compiler|interpreter|engine|scheduler|parser|framework|microservices?|app|application)\b|\bimplement(?:ing)? (?:an? |the )?(?:[\w-]+ ){0,3}(?:tree|graph|heap|trie|cache|queue|algorithm|sort|search|hash ?map|linked list|lru|lfu|parser)\b|\b(?:lru|lfu) cache\b|re-?render|stack ?trace|traceback|segfault|business plan|go-to-market|financial model|due diligence|架構(?!是什麼|是甚麼|的意思)|取捨|權衡|逐步|一步一步|多步驟|重構|除錯|偵錯|完整方案|全面分析|深入分析|詳細分析|分散式|高可用|高併發|併發|競態|死結|記憶體洩漏|時間複雜度|證明|推導|演算法|資料結構|商業計畫|營運計畫|可行性(?:分析|評估)|風險評估|預算(?:規劃|編列)|時程(?:規劃|安排)|(?:設計|建置|規劃|開發|實作|架設)[^，。、；：！？,.;:!?\n]{0,40}?(?:系統|資料庫|API|後端|架構|演算法|平台|服務|網站|App|應用程式|微服務|流程)"#,
    TASK_WORDS => r#"(?i)\b(?:designs?|designed|designing|compar(?:e|es|ed|ing|isons?)|evaluat(?:e|es|ed|ing|ions?)|analy(?:[sz]e|[sz]es|[sz]ed|[sz]ing|sis|ses)|implement(?:s|ed|ing|ations?)?|optimi[sz](?:e|es|ed|ing|ations?)|strateg(?:y|ies)|plan(?:s|ning)?|explain|why|how (?:does|do|can|should|would)|pros and cons|difference between|recommend)\b|設計|比較|評估|規劃|策略|整合|優化|分析|解釋|說明|為什麼|為何|怎麼做|如何|優缺點|差別|差異|建議|計畫|計劃"#,
    LIGHT_TASK => r#"(?i)\btranslat|\bin (?:english|chinese|japanese)\b|翻譯|譯成|翻成|換成(?:英文|中文|日文)|\b(?:rewrite|rephrase|paraphrase|polish|proofread|shorten|simplify)\b|\bfix (?:the |my )?(?:typos?|grammar|spelling)|\bmake it (?:shorter|more formal|friendlier|polite)|潤飾|潤稿|改寫|換句話說|修飾|錯字|文法|縮短|精簡|\b(?:summari[sz]e|tl;?dr)\b|摘要|總結|重點整理|祝福|賀詞|生日|卡片|標語|slogan|caption|hashtag|取名|起名|暱稱|\bname (?:ideas|suggestions)|\bbirthday|\bwish(?:es)?\b|\bjoke\b|笑話"#,
    COMPOSITION => r#"(?i)\b(?:e-?mail|letter|cover letter|report|essay|article|proposal|speech|announcement|press release|blog post|resume|cv)\b|一封|信件|求職信|自傳|履歷|報告|文章|企劃|提案|講稿|演講稿|公告|新聞稿|心得|讀書心得|文案|貼文|廣告|宣傳|介紹|簡介|\b(?:post|copy|ad|ads|product description|bio)\b"#,
    MORE_ASKED => r#"(?i)\b(?:explain|compare|difference|versus|vs\.?|why|how|examples?|pros|cons|trade-?offs?|in detail|detailed|walk me through|step)\b|說明|解釋|比較|差別|差異|舉例|例子|為什麼|為何|怎麼|如何|優缺點|取捨|詳細|步驟|原理"#,
    DEFINITION => r#"(?i)^\s*(?:what(?:'s| is| are| does)|who (?:is|was)|define|meaning of)\b(?!.*\b(?:difference|between|compare|versus|vs\.?)\b)|^\s*(?:什麼是|甚麼是|何謂|請問什麼是)|(?:由來|起源|典故|怎麼來的|字源|縮寫)|\b(?:origin|etymology|stands? for|abbreviation)\b|(?:是什麼|是甚麼|是誰|的意思|什麼意思|甚麼意思|的定義)\s*[?？。!！]*\s*$"#,
    CHITCHAT => r#"(?i)^\s*(?:hi|hello|hey|yo|good (?:morning|afternoon|evening|night)|thanks?(?: you)?|thx|ok(?:ay)?|cool|great|nice|got it|bye|你好|您好|哈囉|嗨|早安|午安|晚安|謝謝|感謝|好的|好|了解|收到|沒問題|掰掰|再見|讚)[\s!！.。~～?？,，]*$|^\s*(?:你是誰|你叫什麼|who are you|what can you do|你會什麼|你能做什麼)[\s?？!！。]*$"#,
    FOLLOW_UP => r#"(?i)^\s*(?:繼續|接著|然後呢|還有呢|再來|下一步|go on|continue|keep going|and then|next)[\s!！.。?？]*$|詳細|展開|再.{0,6}(?:說明|解釋|一點|一些|多一點)|第[一二三四五六七八九十\d]+(?:點|步|項|部分|段|個)|那如果|如果改|改用|改成|換用|那(?:要|該)?怎麼|為什麼要這樣|這(?:個|樣|段)|上面|剛剛|剛才|\bmore detail|\belaborate|\bexpand\b|\bstep \d|\bwhat about\b|\bhow about\b|\band if\b|\bwhat if\b|\binstead\b|\bthat\b|\bthis one\b|\babove\b|\bpart \d"#,
    ACKNOWLEDGEMENT => r#"(?i)^\s*(?:thanks?(?: you| a lot| so much)?|thx|ty|ok(?:ay)?|great|perfect|got it|cool|nice|awesome|謝謝|謝啦|謝囉|感謝|感恩|好的|好喔|好|了解了?|收到|讚|太好了|沒問題|懂了|很清楚|清楚了|明白了?|很棒|很有幫助|helpful|makes sense|OK)(?:[\s,，!！.。~～]*(?:thanks?(?: you| a lot| so much)?|thx|ty|ok(?:ay)?|great|perfect|got it|cool|nice|awesome|謝謝|謝啦|謝囉|感謝|感恩|好的|好喔|好|了解了?|收到|讚|太好了|沒問題|懂了|很清楚|清楚了|明白了?|很棒|很有幫助|helpful|makes sense|OK))*[\s!！.。~～,，]*$"#,
    BRIEF => r#"(?i)\b(?:briefly|in short|keep it short|short answer|in one sentence|eli5|simply)\b|簡單說|簡單講|簡短|一句話|國小程度|小學生|白話"#,
    SUBSTANTIAL => r#"(?i)\b(?:write|create|build|make) (?:a|an|me a) (?:[\w-]+ ){0,3}(?:function|script|component|class|program|scraper|bot|query|regex|game|cover letter)\b|\bfix (?:this|my|the) (?:code|regex|query|bug)|\bshow (?:the |your )?(?:work|steps)|\b(?:doctor|prescri|medication|dose|diagnos|symptom|lawyer|legal|contract|enforceable|lawsuit|sue|tax|equity|vest|mortgage|invest)\w*|寫(?:一個|個|一支|支)[^，。\n]{0,20}(?:函式|函數|程式|腳本|爬蟲|元件|組件|遊戲|API|SQL|類別)|算式|計算過程|列式|步驟|流程|時間表|醫生|醫師|藥|劑量|症狀|病|診斷|律師|法律|合約|契約|違法|告|勞基法|押金|稅|保險|投資|股票|貸款|房貸|退休金"#,
    CODE => r#"(?m)```|^\s{4,}\S|\b(?:def|class|function|import|return)\b|[{};]\s*$"#,
    BUILD => r#"(?i)實作|寫(?:一個|個|一支)?程式|撰寫程式|程式碼|函式|單元測試|測試案例|\bimplement|\bwrite (?:the |a |some )?(?:code|function|class|module|tests?)\b|\bunit tests?\b|\bpytest\b"#,
    LIST_ITEM => r#"(?:^|\n)\s*(?:\d+[.)、]|[-*•])\s*\S"#,
}

fn hit(pattern: &Regex, text: &str) -> bool {
    pattern.is_match(text).unwrap_or(false)
}

fn count(pattern: &Regex, text: &str) -> usize {
    pattern.find_iter(text).flatten().count()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assessment {
    pub complexity: Complexity,
    pub certain: bool,
    pub reason: String,
    pub follow_up: bool,
}

impl Assessment {
    fn new(complexity: Complexity, certain: bool, reason: &str, follow_up: bool) -> Self {
        Self {
            complexity,
            certain,
            reason: reason.into(),
            follow_up,
        }
    }
}

fn is_cjk(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c) || ('\u{f900}'..='\u{faff}').contains(&c)
}
fn size(text: &str) -> usize {
    text.chars().count() + text.chars().filter(|c| is_cjk(*c)).count()
}
fn instruction_lines(text: &str) -> Option<Vec<String>> {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() < 2 || size(text) < 200 {
        return None;
    }
    let mut edges: Vec<String> = Vec::new();
    for line in [lines[0], lines[lines.len() - 1]] {
        if !edges.iter().any(|e| e == line) && size(line) <= 160 {
            edges.push(line.to_string());
        }
    }
    Some(edges)
}

fn rank(c: Complexity) -> u8 {
    match c {
        Complexity::Simple => 0,
        Complexity::Moderate => 1,
        Complexity::Complex => 2,
    }
}
pub fn assess_complexity(text: &str, previous: Option<&str>) -> Assessment {
    let stripped = text.trim();
    let size = size(stripped);
    let previous = previous.filter(|p| !p.is_empty());

    if previous.is_some() && size <= 60 {
        if hit(&ACKNOWLEDGEMENT, stripped) {
            return Assessment::new(Complexity::Simple, true, "An acknowledgement.", false);
        }
        if hit(&FOLLOW_UP, stripped) && !hit(&LIGHT_TASK, stripped) {
            let earlier = assess_complexity(previous.unwrap_or_default(), None);
            return Assessment::new(
                earlier.complexity,
                earlier.certain,
                "A follow-up to the previous request, judged with it.",
                true,
            );
        }
    }

    if hit(&CHITCHAT, stripped) || hit(&ACKNOWLEDGEMENT, stripped) {
        return Assessment::new(Complexity::Simple, true, "Small talk.", false);
    }
    let edges = instruction_lines(stripped);
    let transform = edges.as_ref().is_some_and(|lines| {
        lines
            .iter()
            .any(|line| hit(&LIGHT_TASK, line) && !hit(&HARD, line))
    });
    let hard = match &edges {
        None => hit(&HARD, stripped),
        Some(_) if transform => false,
        Some(lines) => hit(&HARD, &lines.join("\n")),
    };
    let has_code = hit(&CODE, stripped);
    let definition = hit(&DEFINITION, stripped)
        && size <= 80
        && !hit(&MORE_ASKED, stripped)
        && stripped.chars().filter(|c| matches!(c, '?' | '？')).count() <= 1;

    if definition && !has_code {
        return Assessment::new(Complexity::Simple, true, "Asks what something is.", false);
    }
    if hard && !(hit(&LIGHT_TASK, stripped) && size <= 120) {
        return Assessment::new(
            Complexity::Complex,
            true,
            "Design, proof, algorithm or debugging work.",
            false,
        );
    }
    if size >= 400 && count(&LIST_ITEM, stripped) >= 3 && hit(&BUILD, stripped) && !transform {
        return Assessment::new(
            Complexity::Complex,
            true,
            "A multi-part brief to implement.",
            false,
        );
    }

    let light = hit(&LIGHT_TASK, stripped);
    let task_words: std::collections::HashSet<String> = TASK_WORDS
        .find_iter(stripped)
        .flatten()
        .map(|m| m.as_str().to_lowercase())
        .collect();
    let list_items = count(&LIST_ITEM, stripped);

    let composing = hit(&COMPOSITION, stripped);
    if light && !composing && !has_code && size <= 600 && task_words.len() <= 1 {
        return Assessment::new(
            Complexity::Simple,
            true,
            "A short rewrite, translation or summary.",
            false,
        );
    }
    let substantial = hit(&SUBSTANTIAL, stripped);
    let mut guess =
        if size >= 1400 || list_items >= 4 || task_words.len() >= 3 || (substantial && size >= 120)
        {
            Complexity::Complex
        } else if (hit(&BRIEF, stripped) && !has_code && size < 160)
            || (light && !composing && !has_code)
        {
            Complexity::Simple
        } else if has_code || substantial || composing || size >= 160 || !task_words.is_empty() {
            Complexity::Moderate
        } else {
            Complexity::Simple
        };
    if let Some(previous) = previous.filter(|_| size <= 80) {
        let earlier = assess_complexity(previous, None);
        if rank(earlier.complexity) > rank(guess) {
            guess = earlier.complexity;
        }
        return Assessment::new(guess, false, "A follow-up to the previous request.", true);
    }
    Assessment::new(
        guess,
        false,
        "No clear signal; judged by the analysis model.",
        false,
    )
}

#[cfg(test)]
mod tests;
