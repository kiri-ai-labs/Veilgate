use std::{collections::HashMap, env, fs, path::Path};

const OVERRIDES: &[(&str, &str)] = &[
    ("#fff", "#161616"),
    ("#ffffff", "#161616"),
    ("#f3f7f5", "#0a0a0a"),
    ("#fafcfb", "#121212"),
    ("#f6faf8", "#121212"),
    ("#eef2ef", "#0f0f0f"),
    ("#1f5c4e", "#9fd6c2"),
    ("#7cc4a7", "#3f8f74"),
    ("#163b37", "#ececec"),
];

fn parse(hex: &str) -> [f64; 4] {
    let mut digits: Vec<char> = hex[1..].chars().collect();
    if digits.len() <= 4 {
        digits = digits.iter().flat_map(|d| [*d, *d]).collect();
    }
    let value = |i: usize| {
        let pair: String = digits[i..i + 2].iter().collect();
        f64::from(u8::from_str_radix(&pair, 16).unwrap_or(0)) / 255.0
    };
    [
        value(0),
        value(2),
        value(4),
        if digits.len() == 8 { value(6) } else { 1.0 },
    ]
}

fn to_hsl([r, g, b, _]: [f64; 4]) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> [f64; 3] {
    if s == 0.0 {
        return [l, l, l];
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |t: f64| {
        let t = (t + 1.0) % 1.0;
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0)]
}

fn hex2(value: f64) -> String {
    format!("{:02x}", (value.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn dark_color(hex: &str) -> String {
    if let Some((_, dark)) = OVERRIDES.iter().find(|(light, _)| *light == hex) {
        return (*dark).to_string();
    }
    let rgba = parse(hex);
    let (h, s, l) = to_hsl(rgba);
    let alpha = rgba[3];
    if alpha < 1.0 && l < 0.45 {
        return format!("#000000{}", hex2((alpha * 1.8).min(1.0)));
    }
    let next_l = 0.09 + (1.0 - l) * 0.81;
    let next_s = if !(0.3..=0.8).contains(&l) || s < 0.25 {
        0.0
    } else {
        s
    };
    let [r, g, b] = from_hsl(h, next_s, next_l);
    let suffix = if alpha < 1.0 {
        hex2(alpha)
    } else {
        String::new()
    };
    format!("#{}{}{}{suffix}", hex2(r), hex2(g), hex2(b))
}

fn replace_colors(body: &str, name: &mut impl FnMut(&str) -> String) -> String {
    let bytes = body.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let len = bytes[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_hexdigit())
                .count();
            let boundary = bytes
                .get(i + 1 + len)
                .is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'_');
            if matches!(len, 3 | 4 | 6 | 8) && boundary {
                out.push_str(&format!("var({})", name(&body[i..=i + len])));
                i += len + 1;
                continue;
            }
        }
        out.push(body[i..].chars().next().unwrap_or(' '));
        i += body[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

fn theme_css(css: &str) -> String {
    let mut names: Vec<String> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut name = |hex: &str| {
        let key = hex.to_lowercase();
        let next = names.len();
        let id = *index.entry(key.clone()).or_insert(next);
        if id == next {
            names.push(key);
        }
        format!("--c{id}")
    };
    let mut themed = String::new();
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open + 1..].find(['{', '}']).map(|p| p + open + 1) else {
            break;
        };
        if rest.as_bytes()[close] == b'{' {
            themed.push_str(&rest[..=open]);
            rest = &rest[open + 1..];
            continue;
        }
        themed.push_str(&rest[..=open]);
        themed.push_str(&replace_colors(&rest[open + 1..close], &mut name));
        themed.push('}');
        rest = &rest[close + 1..];
    }
    themed.push_str(rest);
    let light: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, hex)| format!("--c{i}:{hex}"))
        .collect();
    let dark: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(i, hex)| format!("--c{i}:{}", dark_color(hex)))
        .collect();
    let (light, dark) = (light.join(";"), dark.join(";"));
    format!(
        ":root{{{light};color-scheme:light}}\n@media (prefers-color-scheme:dark){{:root:not([data-theme=light]){{{dark};color-scheme:dark}}}}\n:root[data-theme=dark]{{{dark};color-scheme:dark}}\n{themed}"
    )
}

fn main() {
    println!("cargo:rerun-if-changed=style.css");
    let css = fs::read_to_string("style.css").expect("style.css");
    let out = Path::new(&env::var("OUT_DIR").expect("OUT_DIR")).join("style.css");
    fs::write(out, theme_css(&css)).expect("write themed css");
}
