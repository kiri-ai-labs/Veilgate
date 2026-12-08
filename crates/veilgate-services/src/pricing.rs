use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Value, json};
use veilgate_store::Store;

pub const CUSTOM_SETTING: &str = "model_prices";
const CATALOG_JSON: &str = include_str!("../data/model_prices.json");
const WORD_FUZZ: f64 = 0.8;
const NOISE: [&str; 10] = [
    "preview",
    "latest",
    "exp",
    "experimental",
    "beta",
    "instruct",
    "high",
    "low",
    "medium",
    "minimal",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub source: String,
    pub matched: Option<String>,
    pub method: Option<String>,
    pub confidence: f64,
    pub status: Option<String>,
}

impl Default for Price {
    fn default() -> Self {
        Self::of(0.0, 0.0, "unknown")
    }
}

impl Price {
    pub fn of(input: f64, output: f64, source: &str) -> Self {
        Self {
            input,
            output,
            source: source.into(),
            matched: None,
            method: None,
            confidence: 0.0,
            status: None,
        }
    }

    pub fn known(&self) -> bool {
        self.source != "unknown"
    }

    pub fn label(&self) -> String {
        if self.method.as_deref() == Some("fuzzy") {
            format!("{}-fuzzy", self.source)
        } else {
            self.source.clone()
        }
    }

    pub fn view(&self) -> Value {
        json!({
            "input": self.input,
            "output": self.output,
            "source": self.source,
            "matched": self.matched,
            "method": self.method,
            "confidence": self.confidence,
            "status": self.status,
        })
    }
}

fn route_prefix() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:(?:us|eu|apac|global|jp|au)\.)?(?:anthropic|meta|mistral|amazon|cohere|deepseek|openai|google|xai)\.",
        )
        .unwrap()
    })
}

fn suffixes() -> &'static [Regex] {
    static R: OnceLock<Vec<Regex>> = OnceLock::new();
    R.get_or_init(|| {
        [
            r"@[\w-]+$",
            r"-v\d+(?::\d+)?$",
            r":[\w.-]+$",
            r"-\d{4}-\d{2}-\d{2}$",
            r"-\d{2}-\d{2}$",
            r"-\d{8}$",
            r"-\d{4}$",
        ]
        .iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
    })
}

pub fn normalize(name: &str) -> String {
    let lowered = name.trim().to_lowercase();
    let last = lowered.rsplit('/').next().unwrap_or("");
    let mut text = route_prefix().replace(last, "").into_owned();
    let mut changed = true;
    while changed {
        changed = false;
        for pattern in suffixes() {
            let stripped = pattern.replace(&text, "").into_owned();
            if stripped != text && !stripped.is_empty() {
                text = stripped;
                changed = true;
            }
        }
    }
    static SEP: OnceLock<Regex> = OnceLock::new();
    static DASHES: OnceLock<Regex> = OnceLock::new();
    let sep = SEP.get_or_init(|| Regex::new(r"[\s._]+").unwrap());
    let dashes = DASHES.get_or_init(|| Regex::new(r"-+").unwrap());
    let text = sep.replace_all(&text, "-");
    dashes.replace_all(&text, "-").trim_matches('-').to_string()
}

fn is_digits(token: &str) -> bool {
    !token.is_empty() && token.chars().all(|c| c.is_numeric())
}

fn parts(name: &str) -> (Vec<String>, Vec<String>) {
    let normalized = normalize(name);
    let tokens: Vec<&str> = normalized.split('-').filter(|t| !t.is_empty()).collect();
    let numbers = tokens
        .iter()
        .filter(|t| is_digits(t))
        .map(|t| t.to_string())
        .collect();
    let words = tokens
        .iter()
        .filter(|t| !is_digits(t) && !NOISE.contains(t))
        .map(|t| t.to_string())
        .collect();
    (numbers, words)
}

fn longest_match(
    a: &[char],
    b: &[char],
    alo: usize,
    ahi: usize,
    blo: usize,
    bhi: usize,
) -> (usize, usize, usize) {
    let (mut best_i, mut best_j, mut best_size) = (alo, blo, 0usize);
    let mut j2len: std::collections::HashMap<usize, usize> = Default::default();
    for (i, ai) in a.iter().enumerate().take(ahi).skip(alo) {
        let mut new: std::collections::HashMap<usize, usize> = Default::default();
        for (j, bj) in b.iter().enumerate().take(bhi).skip(blo) {
            if ai != bj {
                continue;
            }
            let k = j2len.get(&j.wrapping_sub(1)).copied().unwrap_or(0) + 1;
            new.insert(j, k);
            if k > best_size {
                best_i = i + 1 - k;
                best_j = j + 1 - k;
                best_size = k;
            }
        }
        j2len = new;
    }
    (best_i, best_j, best_size)
}

fn matching(a: &[char], b: &[char], alo: usize, ahi: usize, blo: usize, bhi: usize) -> usize {
    let (i, j, k) = longest_match(a, b, alo, ahi, blo, bhi);
    if k == 0 {
        return 0;
    }
    let mut total = k;
    if alo < i && blo < j {
        total += matching(a, b, alo, i, blo, j);
    }
    if i + k < ahi && j + k < bhi {
        total += matching(a, b, i + k, ahi, j + k, bhi);
    }
    total
}

pub fn ratio(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    2.0 * matching(&a, &b, 0, a.len(), 0, b.len()) as f64 / total as f64
}

fn word_match(a: &[String], b: &[String]) -> Option<f64> {
    if a.len() != b.len() {
        return None;
    }
    let mut unused: Vec<&String> = b.iter().collect();
    let mut ratios = Vec::new();
    for word in a {
        let mut best: Option<(usize, f64)> = None;
        for (index, other) in unused.iter().enumerate() {
            let r = ratio(word, other);
            if best.is_none_or(|(_, top)| r > top) {
                best = Some((index, r));
            }
        }
        let (index, r) = best?;
        if r < WORD_FUZZ {
            return None;
        }
        unused.remove(index);
        ratios.push(r);
    }
    Some(ratios.iter().sum::<f64>() / ratios.len() as f64)
}

fn round2(x: f64) -> f64 {
    let scaled = x * 100.0;
    let floor = scaled.floor();
    let diff = scaled - floor;
    let rounded = if (diff - 0.5).abs() < 1e-9 {
        if (floor as i64) % 2 == 0 {
            floor
        } else {
            floor + 1.0
        }
    } else {
        scaled.round()
    };
    rounded / 100.0
}

pub fn match_score(name: &str, entry_id: &str) -> Option<(&'static str, f64)> {
    if name.trim().to_lowercase() == entry_id.to_lowercase() {
        return Some(("exact", 1.0));
    }
    if normalize(name) == normalize(entry_id) {
        return Some(("normalized", 0.98));
    }
    let (numbers, mut words) = parts(name);
    let (entry_numbers, mut entry_words) = parts(entry_id);
    if numbers != entry_numbers {
        return None;
    }
    let (original_words, original_entry) = (words.clone(), entry_words.clone());
    words.sort();
    entry_words.sort();
    if words == entry_words {
        return Some(("normalized", 0.95));
    }
    let r = word_match(&original_words, &original_entry)?;
    Some(("fuzzy", round2(0.9 * r)))
}

pub fn catalog_document() -> &'static Value {
    static DOC: OnceLock<Value> = OnceLock::new();
    DOC.get_or_init(|| serde_json::from_str(CATALOG_JSON).expect("model_prices.json is valid"))
}

pub fn catalog() -> &'static [Value] {
    catalog_document()["models"]
        .as_array()
        .map_or(&[], |v| v.as_slice())
}

fn entry_names(entry: &Value) -> Vec<String> {
    let mut names = vec![entry["id"].as_str().unwrap_or("").to_string()];
    if let Some(aliases) = entry.get("aliases").and_then(Value::as_array) {
        names.extend(
            aliases
                .iter()
                .filter_map(|a| a.as_str().map(str::to_string)),
        );
    }
    names
}

fn best<'a>(name: &str, entries: &'a [Value]) -> Option<(&'a Value, &'static str, f64)> {
    let mut found: Option<(&Value, &'static str, f64)> = None;
    for entry in entries {
        for candidate in entry_names(entry) {
            if let Some((method, confidence)) = match_score(name, &candidate)
                && found.is_none_or(|(_, _, top)| confidence > top)
            {
                found = Some((entry, method, confidence));
            }
        }
    }
    found
}

fn number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

pub fn clean_custom(entries: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| {
            let id = match &entry["id"] {
                Value::String(s) => s.trim().to_string(),
                other => other.to_string(),
            };
            let mut out = serde_json::Map::new();
            out.insert("id".into(), json!(id));
            out.insert("input".into(), json!(number(&entry["input"])));
            out.insert("output".into(), json!(number(&entry["output"])));
            if let Some(note) = entry["note"]
                .as_str()
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
                out.insert("note".into(), json!(note));
            }
            Value::Object(out)
        })
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct PriceBook {
    custom: Vec<Value>,
}

impl PriceBook {
    pub fn new(custom: Vec<Value>) -> Self {
        Self { custom }
    }

    pub async fn load(store: Option<&Store>) -> Self {
        let saved = match store {
            Some(store) => store.load_setting(CUSTOM_SETTING).await.ok().flatten(),
            None => None,
        };
        let custom = saved
            .as_ref()
            .and_then(|v| v.get("custom"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Self { custom }
    }

    pub fn custom(&self) -> Vec<Value> {
        self.custom.clone()
    }

    pub fn lookup(&self, name: &str) -> Price {
        for (source, entries) in [("custom", self.custom.as_slice()), ("catalog", catalog())] {
            if let Some((entry, method, confidence)) = best(name, entries) {
                return Price {
                    input: number(&entry["input"]),
                    output: number(&entry["output"]),
                    source: source.into(),
                    matched: entry["id"].as_str().map(str::to_string),
                    method: Some(method.into()),
                    confidence,
                    status: entry["status"].as_str().map(str::to_string),
                };
            }
        }
        Price::default()
    }

    pub fn resolve(
        &self,
        names: &[&str],
        local: bool,
        configured_input: f64,
        configured_output: f64,
    ) -> Price {
        if configured_input != 0.0 || configured_output != 0.0 {
            return Price::of(configured_input, configured_output, "configured");
        }
        if local {
            return Price::of(0.0, 0.0, "local");
        }
        let mut best = Price::default();
        for name in names.iter().filter(|n| !n.is_empty()) {
            let found = self.lookup(name);
            if found.known() && found.confidence > best.confidence {
                best = found;
            }
        }
        best
    }
}
