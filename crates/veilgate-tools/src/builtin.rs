use std::cmp::Ordering;

use chrono::{TimeZone, Utc};
use chrono_tz::Tz;
use fancy_regex::Regex;
use futures_util::StreamExt;
use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{Pow, Signed, ToPrimitive, Zero};
use serde_json::{Map, Value, json};

use crate::netguard::{ToolSettings, blocked_in, check_url, guarded_client};
use crate::{ToolError, http_tool};

pub const MAX_FETCH_BYTES: usize = 1_000_000;
pub const MAX_REDIRECTS: usize = 3;
const MAX_EXPONENT: u64 = 10_000;

#[derive(Debug, Clone, PartialEq)]
enum Num {
    Int(BigInt),
    Float(f64),
}

impl Num {
    fn to_f64(&self) -> Result<f64, String> {
        match self {
            Self::Float(f) => Ok(*f),
            Self::Int(i) => i
                .to_f64()
                .filter(|f| f.is_finite())
                .ok_or_else(|| "int too large to convert to float".to_string()),
        }
    }

    fn is_negative(&self) -> bool {
        match self {
            Self::Int(i) => i.is_negative(),
            Self::Float(f) => *f < 0.0,
        }
    }

    fn render(&self) -> String {
        match self {
            Self::Int(i) => i.to_string(),
            Self::Float(f) if f.is_nan() => "nan".into(),
            Self::Float(f) if f.is_infinite() => (if *f > 0.0 { "inf" } else { "-inf" }).into(),
            Self::Float(f) => format!("{f:?}"),
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => a.cmp(b),
            _ => self
                .to_f64()
                .unwrap_or(f64::NAN)
                .partial_cmp(&other.to_f64().unwrap_or(f64::NAN))
                .unwrap_or(Ordering::Equal),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(Num),
    Name(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
}

const SYNTAX: &str = "invalid syntax";
const ARITHMETIC_ONLY: &str = "Only arithmetic is allowed";

fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let (mut i, mut depth) = (0, 0usize);
    while i < chars.len() {
        let c = chars[i];
        match c {
            ' ' | '\t' | '\r' | '\u{c}' => i += 1,
            '\n' => {
                if depth == 0 {
                    return Err(SYNTAX.into());
                }
                i += 1;
            }
            '(' => {
                depth += 1;
                tokens.push(Token::LParen);
                i += 1;
            }
            ')' => {
                depth = depth.checked_sub(1).ok_or(SYNTAX)?;
                tokens.push(Token::RParen);
                i += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            '+' => {
                tokens.push(Token::Op("+"));
                i += 1;
            }
            '-' => {
                tokens.push(Token::Op("-"));
                i += 1;
            }
            '%' => {
                tokens.push(Token::Op("%"));
                i += 1;
            }
            '*' => {
                if chars.get(i + 1) == Some(&'*') {
                    tokens.push(Token::Op("**"));
                    i += 2;
                } else {
                    tokens.push(Token::Op("*"));
                    i += 1;
                }
            }
            '/' => {
                if chars.get(i + 1) == Some(&'/') {
                    tokens.push(Token::Op("//"));
                    i += 2;
                } else {
                    tokens.push(Token::Op("/"));
                    i += 1;
                }
            }
            c if c.is_ascii_digit()
                || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) =>
            {
                let (number, next) = number(&chars, i)?;
                tokens.push(Token::Num(number));
                i = next;
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                tokens.push(Token::Name(chars[start..i].iter().collect()));
            }
            _ => return Err(ARITHMETIC_ONLY.into()),
        }
    }
    if depth != 0 {
        return Err(SYNTAX.into());
    }
    Ok(tokens)
}

fn number(chars: &[char], start: usize) -> Result<(Num, usize), String> {
    let mut i = start;
    if chars[i] == '0'
        && let Some(radix) = chars.get(i + 1).and_then(|c| match c.to_ascii_lowercase() {
            'x' => Some(16),
            'o' => Some(8),
            'b' => Some(2),
            _ => None,
        })
    {
        i += 2;
        let begin = i;
        while i < chars.len() && (chars[i].is_digit(radix) || chars[i] == '_') {
            i += 1;
        }
        let digits: String = chars[begin..i].iter().filter(|c| **c != '_').collect();
        let value = BigInt::parse_bytes(digits.as_bytes(), radix).ok_or(SYNTAX)?;
        return Ok((Num::Int(value), i));
    }
    let digits = |i: &mut usize| {
        let begin = *i;
        while *i < chars.len() && (chars[*i].is_ascii_digit() || chars[*i] == '_') {
            *i += 1;
        }
        chars[begin..*i].iter().collect::<String>()
    };
    let mut text = digits(&mut i);
    let mut is_float = false;
    if chars.get(i) == Some(&'.') {
        is_float = true;
        i += 1;
        text.push('.');
        text.push_str(&digits(&mut i));
    }
    if matches!(chars.get(i), Some('e' | 'E')) {
        let mut j = i + 1;
        if matches!(chars.get(j), Some('+' | '-')) {
            j += 1;
        }
        if chars.get(j).is_some_and(char::is_ascii_digit) {
            is_float = true;
            text.push('e');
            text.extend(&chars[i + 1..j]);
            i = j;
            text.push_str(&digits(&mut i));
        }
    }
    if text.contains("__") || text.starts_with('_') || text.ends_with('_') {
        return Err(SYNTAX.into());
    }
    if matches!(chars.get(i), Some('j' | 'J')) {
        return Err(ARITHMETIC_ONLY.into());
    }
    if chars
        .get(i)
        .is_some_and(|c| c.is_alphanumeric() || *c == '_')
    {
        return Err(SYNTAX.into());
    }
    let text = text.replace('_', "");
    if is_float {
        let value: f64 = text.parse().map_err(|_| SYNTAX.to_string())?;
        Ok((Num::Float(value), i))
    } else {
        if text.len() > 1 && text.starts_with('0') && text.chars().any(|c| c != '0') {
            return Err(SYNTAX.into());
        }
        let value: BigInt = text.parse().map_err(|_| SYNTAX.to_string())?;
        Ok((Num::Int(value), i))
    }
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        token
    }

    fn op(&mut self, ops: &[&'static str]) -> Option<&'static str> {
        if let Some(Token::Op(op)) = self.peek()
            && ops.contains(op)
        {
            let op = *op;
            self.at += 1;
            return Some(op);
        }
        None
    }

    fn expr(&mut self) -> Result<Num, String> {
        let mut left = self.term()?;
        while let Some(op) = self.op(&["+", "-"]) {
            let right = self.term()?;
            left = binary(op, left, right)?;
        }
        Ok(left)
    }

    fn term(&mut self) -> Result<Num, String> {
        let mut left = self.factor()?;
        while let Some(op) = self.op(&["*", "/", "//", "%"]) {
            let right = self.factor()?;
            left = binary(op, left, right)?;
        }
        Ok(left)
    }

    fn factor(&mut self) -> Result<Num, String> {
        if let Some(op) = self.op(&["+", "-"]) {
            let value = self.factor()?;
            return Ok(if op == "-" { negate(value) } else { value });
        }
        self.power()
    }

    fn power(&mut self) -> Result<Num, String> {
        let base = self.primary()?;
        if self.op(&["**"]).is_some() {
            let exponent = self.factor()?;
            return binary("**", base, exponent);
        }
        Ok(base)
    }

    fn primary(&mut self) -> Result<Num, String> {
        match self.next() {
            Some(Token::Num(n)) => Ok(n),
            Some(Token::LParen) => {
                let value = self.expr()?;
                match self.next() {
                    Some(Token::RParen) => Ok(value),
                    Some(Token::Comma) => Err(ARITHMETIC_ONLY.into()),
                    _ => Err(SYNTAX.into()),
                }
            }
            Some(Token::Name(name)) => {
                if self.peek() == Some(&Token::LParen) {
                    if !FUNCTIONS.contains(&name.as_str()) {
                        return Err(ARITHMETIC_ONLY.into());
                    }
                    self.at += 1;
                    let mut args = Vec::new();
                    if self.peek() == Some(&Token::RParen) {
                        self.at += 1;
                    } else {
                        loop {
                            args.push(self.expr()?);
                            match self.next() {
                                Some(Token::Comma) => {
                                    if self.peek() == Some(&Token::RParen) {
                                        self.at += 1;
                                        break;
                                    }
                                }
                                Some(Token::RParen) => break,
                                _ => return Err(SYNTAX.into()),
                            }
                        }
                    }
                    return call(&name, args);
                }
                match name.as_str() {
                    "pi" => Ok(Num::Float(std::f64::consts::PI)),
                    "e" => Ok(Num::Float(std::f64::consts::E)),
                    _ => Err(ARITHMETIC_ONLY.into()),
                }
            }
            _ => Err(SYNTAX.into()),
        }
    }
}

const FUNCTIONS: &[&str] = &[
    "sqrt", "log", "log10", "sin", "cos", "tan", "abs", "round", "min", "max",
];

fn negate(value: Num) -> Num {
    match value {
        Num::Int(i) => Num::Int(-i),
        Num::Float(f) => Num::Float(-f),
    }
}

fn binary(op: &str, left: Num, right: Num) -> Result<Num, String> {
    if op == "**" && right.to_f64().map(f64::abs).unwrap_or(f64::INFINITY) > MAX_EXPONENT as f64 {
        return Err("The exponent is too large".into());
    }
    if let (Num::Int(a), Num::Int(b)) = (&left, &right) {
        return Ok(match op {
            "+" => Num::Int(a + b),
            "-" => Num::Int(a - b),
            "*" => Num::Int(a * b),
            "/" => {
                if b.is_zero() {
                    return Err("division by zero".into());
                }
                Num::Float(left.to_f64()? / right.to_f64()?)
            }
            "//" => {
                if b.is_zero() {
                    return Err("integer division or modulo by zero".into());
                }
                Num::Int(a.div_floor(b))
            }
            "%" => {
                if b.is_zero() {
                    return Err("integer modulo by zero".into());
                }
                Num::Int(a.mod_floor(b))
            }
            _ => {
                if b.is_negative() {
                    if a.is_zero() {
                        return Err("zero to a negative power".into());
                    }
                    Num::Float(left.to_f64()?.powf(right.to_f64()?))
                } else {
                    let exp = b.to_u32().ok_or("The exponent is too large")?;
                    Num::Int(Pow::pow(a, exp))
                }
            }
        });
    }
    let (a, b) = (left.to_f64()?, right.to_f64()?);
    Ok(Num::Float(match op {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        "/" => {
            if b == 0.0 {
                return Err("division by zero".into());
            }
            a / b
        }
        "//" => {
            if b == 0.0 {
                return Err("float floor division by zero".into());
            }
            (a / b).floor()
        }
        "%" => {
            if b == 0.0 {
                return Err("float modulo by zero".into());
            }
            let r = a % b;
            if r != 0.0 && (r < 0.0) != (b < 0.0) {
                r + b
            } else {
                r
            }
        }
        _ => {
            if a == 0.0 && b < 0.0 {
                return Err("0.0 cannot be raised to a negative power".into());
            }
            if a < 0.0 && b.fract() != 0.0 {
                return Err("Complex results are not supported".into());
            }
            let r = a.powf(b);
            if r.is_infinite() && a.is_finite() && b.is_finite() {
                return Err("(34, 'Numerical result out of range')".into());
            }
            r
        }
    }))
}

fn float_arg(name: &str, args: &[Num], max: usize) -> Result<f64, String> {
    if args.is_empty() || args.len() > max {
        return Err(format!("{name}() takes the wrong number of arguments"));
    }
    args[0].to_f64()
}

fn call(name: &str, args: Vec<Num>) -> Result<Num, String> {
    let domain = || "math domain error".to_string();
    match name {
        "sqrt" => {
            let x = float_arg(name, &args, 1)?;
            if x < 0.0 {
                return Err(domain());
            }
            Ok(Num::Float(x.sqrt()))
        }
        "log" => {
            let x = float_arg(name, &args, 2)?;
            if x <= 0.0 {
                return Err(domain());
            }
            match args.get(1) {
                Some(base) => {
                    let base = base.to_f64()?;
                    if base <= 0.0 {
                        return Err(domain());
                    }
                    if base == 1.0 {
                        return Err("division by zero".into());
                    }
                    Ok(Num::Float(x.ln() / base.ln()))
                }
                None => Ok(Num::Float(x.ln())),
            }
        }
        "log10" => {
            let x = float_arg(name, &args, 1)?;
            if x <= 0.0 {
                return Err(domain());
            }
            Ok(Num::Float(x.log10()))
        }
        "sin" | "cos" | "tan" => {
            let x = float_arg(name, &args, 1)?;
            if x.is_infinite() {
                return Err(domain());
            }
            Ok(Num::Float(match name {
                "sin" => x.sin(),
                "cos" => x.cos(),
                _ => x.tan(),
            }))
        }
        "abs" => {
            if args.len() != 1 {
                return Err("abs() takes exactly one argument".into());
            }
            Ok(match &args[0] {
                Num::Int(i) => Num::Int(i.abs()),
                Num::Float(f) => Num::Float(f.abs()),
            })
        }
        "round" => round(&args),
        _ => {
            if args.len() < 2 {
                return Err(if args.is_empty() {
                    format!("{name} expected at least 1 argument, got 0")
                } else {
                    "'int' object is not iterable".into()
                });
            }
            let mut best = args[0].clone();
            for item in &args[1..] {
                let better = match name {
                    "min" => item.compare(&best) == Ordering::Less,
                    _ => item.compare(&best) == Ordering::Greater,
                };
                if better {
                    best = item.clone();
                }
            }
            Ok(best)
        }
    }
}

fn round_half_even(x: f64) -> f64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 && r % 2.0 != 0.0 {
        r - x.signum()
    } else {
        r
    }
}

fn round(args: &[Num]) -> Result<Num, String> {
    let digits = match args.get(1) {
        None => None,
        Some(Num::Int(n)) => Some(n.to_i64().unwrap_or(0)),
        Some(Num::Float(_)) => {
            return Err("'float' object cannot be interpreted as an integer".into());
        }
    };
    if args.is_empty() || args.len() > 2 {
        return Err("round() takes the wrong number of arguments".into());
    }
    match (&args[0], digits) {
        (Num::Int(i), None) => Ok(Num::Int(i.clone())),
        (Num::Int(i), Some(n)) if n >= 0 => Ok(Num::Int(i.clone())),
        (Num::Int(i), Some(n)) => {
            let unit = BigInt::from(10).pow((-n) as u32);
            let (q, r) = i.div_mod_floor(&unit);
            let twice: BigInt = &r * 2;
            let up = match twice.cmp(&unit) {
                Ordering::Greater => true,
                Ordering::Less => false,
                Ordering::Equal => q.is_odd(),
            };
            Ok(Num::Int((if up { q + 1 } else { q }) * unit))
        }
        (Num::Float(f), None) => {
            if f.is_nan() {
                return Err("cannot convert float NaN to integer".into());
            }
            if f.is_infinite() {
                return Err("cannot convert float infinity to integer".into());
            }
            let r = round_half_even(*f);
            let text = format!("{r:.0}");
            Ok(Num::Int(text.parse().map_err(|_| SYNTAX.to_string())?))
        }
        (Num::Float(f), Some(n)) => {
            if !f.is_finite() {
                return Ok(Num::Float(*f));
            }
            if n >= 0 {
                let text = format!("{f:.prec$}", prec = n.min(340) as usize);
                Ok(Num::Float(text.parse().unwrap_or(*f)))
            } else {
                let scale = 10f64.powi((-n).min(308) as i32);
                Ok(Num::Float(round_half_even(f / scale) * scale))
            }
        }
    }
}

pub fn calculate(expression: &str) -> Result<String, String> {
    if expression.chars().count() > 500 {
        return Err("The expression is too long".into());
    }
    let tokens = tokenize(expression.trim())?;
    if tokens.is_empty() {
        return Err(SYNTAX.into());
    }
    let mut parser = Parser { tokens, at: 0 };
    let value = parser.expr()?;
    if parser.at < parser.tokens.len() {
        return Err(if parser.peek() == Some(&Token::Comma) {
            ARITHMETIC_ONLY.into()
        } else {
            SYNTAX.into()
        });
    }
    let _ = value.is_negative();
    Ok(value.render())
}

pub fn current_time(timezone: Option<&str>) -> Result<String, String> {
    let name = timezone.filter(|n| !n.is_empty()).unwrap_or("UTC");
    let zone: Tz = name
        .parse()
        .map_err(|_| format!("Unknown time zone: {name}"))?;
    let now = Utc
        .timestamp_opt(Utc::now().timestamp(), 0)
        .single()
        .unwrap_or_default();
    let local = now.with_timezone(&zone);
    Ok(format!(
        "{} ({name}, UTC{})",
        local.format("%Y-%m-%d %H:%M:%S %A"),
        local.format("%z")
    ))
}

pub fn text_of(page: &str, content_type: &str) -> String {
    if !content_type.to_lowercase().contains("html") {
        return page.to_string();
    }
    let sub = |pattern: &str, with: &str, text: &str| -> String {
        Regex::new(pattern).map_or_else(
            |_| text.to_string(),
            |re| re.replace_all(text, with).into_owned(),
        )
    };
    let page = sub(r"(?is)<(script|style|noscript|svg).*?</\1>", " ", page);
    let page = sub(r"(?s)<!--.*?-->", " ", &page);
    let page = sub(r"(?i)<br\s*/?>|</(p|div|li|h[1-6]|tr)>", "\n", &page);
    let page = sub(r"<[^>]+>", " ", &page);
    let page = html_escape::decode_html_entities(&page).into_owned();
    let squash = Regex::new(r"[ \t\r\x0c\x0b]+").ok();
    page.split('\n')
        .map(|line| match &squash {
            Some(re) => re.replace_all(line, " ").trim().to_string(),
            None => line.trim().to_string(),
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn charset_of(content_type: &str) -> Option<String> {
    content_type.split(';').skip(1).find_map(|part| {
        let (key, value) = part.split_once('=')?;
        (key.trim().eq_ignore_ascii_case("charset"))
            .then(|| value.trim().trim_matches('"').to_string())
    })
}

pub async fn fetch_url(
    args: &Map<String, Value>,
    settings: &ToolSettings,
) -> Result<String, ToolError> {
    let mut url = args
        .get("url")
        .map(http_tool::value_text)
        .unwrap_or_default()
        .trim()
        .to_string();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::USER_AGENT,
        reqwest::header::HeaderValue::from_static("VeilgateGateway-Tool/1.0"),
    );
    let client = guarded_client(settings, headers).map_err(|e| ToolError::failed(e.to_string()))?;
    for _ in 0..=MAX_REDIRECTS {
        check_url(&url, settings).await?;
        let response = client
            .get(&url)
            .send()
            .await
            .map_err(|e| match blocked_in(&e) {
                Some(blocked) => ToolError::from(blocked),
                None if e.is_timeout() => ToolError::Timeout,
                None => ToolError::failed(http_tool::describe(&e)),
            })?;
        let status = response.status();
        if status.is_redirection()
            && let Some(location) = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
        {
            url = url::Url::parse(&url)
                .and_then(|base| base.join(location))
                .map(|u| u.to_string())
                .map_err(|e| ToolError::failed(e.to_string()))?;
            continue;
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let mut body: Vec<u8> = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| match blocked_in(&e) {
                Some(blocked) => ToolError::from(blocked),
                None if e.is_timeout() => ToolError::Timeout,
                None => ToolError::failed(http_tool::describe(&e)),
            })?;
            body.extend_from_slice(&chunk);
            if body.len() >= MAX_FETCH_BYTES {
                break;
            }
        }
        let encoding = charset_of(&content_type)
            .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()))
            .unwrap_or(encoding_rs::UTF_8);
        let (text, _, _) = encoding.decode(&body);
        if status.as_u16() >= 400 {
            return Err(ToolError::failed(format!(
                "HTTP {} from {url}",
                status.as_u16()
            )));
        }
        return Ok(text_of(&text, &content_type));
    }
    Err(ToolError::failed("Too many redirects"))
}

pub fn builtin_tools() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "current_time",
            "The current date and time, optionally in an IANA time zone.",
            json!({"type": "object",
                   "properties": {"timezone": {"type": "string", "description": "For example Asia/Taipei"}},
                   "required": []}),
        ),
        (
            "calculator",
            "Calculate an arithmetic expression exactly, such as (12.5 * 3) / 4.",
            json!({"type": "object",
                   "properties": {"expression": {"type": "string", "description": "The expression"}},
                   "required": ["expression"]}),
        ),
        (
            "fetch_url",
            "Download a web page or text file and return its text.",
            json!({"type": "object",
                   "properties": {"url": {"type": "string", "description": "http(s) address"}},
                   "required": ["url"]}),
        ),
    ]
}

pub fn is_builtin(name: &str) -> bool {
    builtin_tools().iter().any(|(n, _, _)| *n == name)
}

pub async fn run_builtin(
    name: &str,
    args: &Map<String, Value>,
    settings: &ToolSettings,
) -> Result<String, ToolError> {
    match name {
        "calculator" => calculate(
            &args
                .get("expression")
                .map(http_tool::value_text)
                .unwrap_or_default(),
        )
        .map_err(ToolError::Failed),
        "current_time" => {
            let zone = args
                .get("timezone")
                .filter(|v| !v.is_null())
                .map(http_tool::value_text);
            current_time(zone.as_deref()).map_err(ToolError::Failed)
        }
        "fetch_url" => fetch_url(args, settings).await,
        other => Err(ToolError::failed(format!(
            "There is no tool named {other}."
        ))),
    }
}
