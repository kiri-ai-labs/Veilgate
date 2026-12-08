const TAGS: [(&str, &str); 4] = [
    ("<think>", "</think>"),
    ("<thinking>", "</thinking>"),
    ("<reasoning>", "</reasoning>"),
    ("[think]", "[/think]"),
];

fn all_tags() -> impl Iterator<Item = &'static str> {
    TAGS.iter().flat_map(|(open, close)| [*open, *close])
}

fn closer_of(opener: &str) -> Option<&'static str> {
    TAGS.iter()
        .find(|(open, _)| *open == opener)
        .map(|(_, close)| *close)
}
pub fn split_thinking(text: &str) -> (String, String) {
    let mut filtered = ThinkingFilter::new(false);
    let mut answer = filtered.feed(text);
    answer.push_str(&filtered.flush());
    let mut thinking = filtered.take_thinking();
    if filtered.retracted {
        thinking = format!("{}{thinking}", filtered.retracted_text);
    }
    (thinking.trim().to_string(), answer.trim().to_string())
}
pub fn strip_thinking(text: &str) -> String {
    split_thinking(text).1
}
#[derive(Debug, Default)]
pub struct ThinkingFilter {
    close: Option<&'static str>,
    buffer: String,
    trim: bool,
    emitted: bool,
    shown: Vec<String>,
    thinking: Vec<String>,
    pub retracted: bool,
    pub retracted_text: String,
}

impl ThinkingFilter {
    pub fn new(start_inside: bool) -> Self {
        Self {
            close: start_inside.then_some("</think>"),
            trim: start_inside,
            ..Self::default()
        }
    }
    pub fn take_thinking(&mut self) -> String {
        std::mem::take(&mut self.thinking).concat()
    }

    pub fn feed(&mut self, chunk: &str) -> String {
        self.buffer.push_str(chunk);
        self.drain(false)
    }

    pub fn flush(&mut self) -> String {
        self.drain(true)
    }

    fn drain(&mut self, last: bool) -> String {
        let mut out: Vec<String> = Vec::new();
        loop {
            let lowered = self.buffer.to_ascii_lowercase();
            if let Some(close) = self.close {
                let Some(end) = lowered.find(close) else {
                    let keep = if last {
                        0
                    } else {
                        partial_tail(&lowered, &[close])
                    };
                    let cut = self.buffer.len() - keep;
                    self.thinking.push(self.buffer[..cut].to_string());
                    self.buffer = self.buffer[cut..].to_string();
                    break;
                };
                self.thinking.push(self.buffer[..end].to_string());
                self.buffer = self.buffer[end + close.len()..].to_string();
                self.close = None;
                self.trim = !self.emitted;
                continue;
            }
            let mut hit: Option<(usize, &'static str)> = None;
            for tag in all_tags() {
                if let Some(index) = lowered.find(tag)
                    && hit.is_none_or(|(best, _)| index < best)
                {
                    hit = Some((index, tag));
                }
            }
            let Some((index, tag)) = hit else {
                let keep = if last {
                    0
                } else {
                    partial_tail(&lowered, &all_tags().collect::<Vec<_>>())
                };
                let cut = self.buffer.len() - keep;
                let text = self.buffer[..cut].to_string();
                self.buffer = self.buffer[cut..].to_string();
                out.push(self.emit(&text));
                break;
            };
            let before = self.buffer[..index].to_string();
            out.push(self.emit(&before));
            self.buffer = self.buffer[index + tag.len()..].to_string();
            if let Some(close) = closer_of(tag) {
                self.close = Some(close);
            } else if self.emitted {
                out.clear();
                self.retracted_text = self.shown.concat();
                self.shown.clear();
                self.retracted = true;
                self.emitted = false;
                self.trim = true;
            }
        }
        out.concat()
    }

    fn emit(&mut self, text: &str) -> String {
        let mut text = text;
        if self.trim {
            text = text.trim_start();
            if !text.is_empty() {
                self.trim = false;
            }
        }
        if !text.is_empty() {
            self.emitted = true;
            self.shown.push(text.to_string());
        }
        text.to_string()
    }
}
fn partial_tail(lowered: &str, tags: &[&str]) -> usize {
    let mut longest = 0;
    for tag in tags {
        for size in (1..=(tag.len() - 1).min(lowered.len())).rev() {
            if lowered.as_bytes().ends_with(&tag.as_bytes()[..size]) {
                longest = longest.max(size);
                break;
            }
        }
    }
    longest
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thinking_is_told_apart_from_the_answer() {
        let cases = [
            ("<think>hmm</think>\n\nHello", "hmm", "Hello"),
            ("<THINK>hmm</THINK>Hello", "hmm", "Hello"),
            ("<think>a</think>one<think>b</think> two", "ab", "one two"),
            ("<thinking>a</thinking>Hi", "a", "Hi"),
            ("[THINK]a[/THINK]Hi", "a", "Hi"),
            (
                "let me think...\n</think>\n\nThe answer",
                "let me think...",
                "The answer",
            ),
            ("<think>never finished", "never finished", ""),
            ("no thinking here", "", "no thinking here"),
            ("a < b and b > c", "", "a < b and b > c"),
        ];
        for (text, thinking, answer) in cases {
            assert_eq!(
                split_thinking(text),
                (thinking.to_string(), answer.to_string()),
                "{text:?}"
            );
            assert_eq!(strip_thinking(text), answer, "{text:?}");
        }
    }

    fn stream(chunks: &[&str], start_inside: bool) -> (String, String) {
        let mut filtered = ThinkingFilter::new(start_inside);
        let mut answer: String = chunks.iter().map(|c| filtered.feed(c)).collect();
        answer.push_str(&filtered.flush());
        (answer, filtered.take_thinking())
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_string(), b.to_string())
    }
    #[test]
    fn streamed_thinking_is_separated_wherever_the_tags_are_split() {
        let text = "<think>plan the answer</think>\n\nHello <b>world</b>";
        let chars: Vec<char> = text.chars().collect();
        for size in [1, 2, 3, 5, 7, chars.len()] {
            let owned: Vec<String> = chars.chunks(size).map(|c| c.iter().collect()).collect();
            let chunks: Vec<&str> = owned.iter().map(String::as_str).collect();
            assert_eq!(
                stream(&chunks, false),
                pair("Hello <b>world</b>", "plan the answer"),
                "{size}"
            );
        }
    }
    #[test]
    fn a_model_whose_template_opens_the_thinking_ends_it_with_a_lone_tag() {
        let chunks = [
            "Okay, the user wants",
            " a greeting.</th",
            "ink>\n\nHi there",
        ];

        assert_eq!(
            stream(&chunks, true),
            pair("Hi there", "Okay, the user wants a greeting.")
        );
        let mut unknowing = ThinkingFilter::new(false);
        let shown: Vec<String> = chunks.iter().map(|c| unknowing.feed(c)).collect();
        assert!(!shown[0].is_empty() && unknowing.retracted && shown[2] == "Hi there");
        assert_eq!(unknowing.retracted_text, "Okay, the user wants a greeting.");
    }
    #[test]
    fn text_that_only_looks_like_a_tag_is_kept() {
        assert_eq!(
            stream(&["x <thi", "s is fine"], false),
            pair("x <this is fine", "")
        );
        assert_eq!(stream(&["1 <", "2"], false), pair("1 <2", ""));
    }
    #[test]
    fn thinking_is_kept_when_the_stream_ends_inside_it() {
        assert_eq!(
            stream(&["<think>still going"], false),
            pair("", "still going")
        );
    }
}
