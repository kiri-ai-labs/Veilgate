#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some((end, width)) = self.line_end() {
            let line = String::from_utf8_lossy(&self.buffer[..end]).into_owned();
            self.buffer.drain(..end + width);
            if let Some(event) = self.line(&line) {
                events.push(event);
            }
        }
        events
    }
    fn line_end(&self) -> Option<(usize, usize)> {
        self.buffer.iter().enumerate().find_map(|(i, b)| match b {
            b'\n' => Some((i, 1)),
            b'\r' if i + 1 < self.buffer.len() => {
                Some((i, if self.buffer[i + 1] == b'\n' { 2 } else { 1 }))
            }
            _ => None,
        })
    }

    fn line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            if self.event.is_none() && self.data.is_empty() {
                return None;
            }
            return Some(SseEvent {
                event: self.event.take(),
                data: std::mem::take(&mut self.data).join("\n"),
            });
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(chunks: &[&[u8]]) -> Vec<SseEvent> {
        let mut decoder = SseDecoder::new();
        chunks.iter().flat_map(|c| decoder.feed(c)).collect()
    }

    fn data(text: &str) -> SseEvent {
        SseEvent {
            event: None,
            data: text.into(),
        }
    }

    #[test]
    fn events_are_found_wherever_the_body_is_cut() {
        let body = "data: {\"a\": 1}\n\ndata: {\"b\": 2}\n\ndata: [DONE]\n\n".as_bytes();
        for size in [1, 2, 3, 7, body.len()] {
            let chunks: Vec<&[u8]> = body.chunks(size).collect();
            assert_eq!(
                decode(&chunks),
                vec![data("{\"a\": 1}"), data("{\"b\": 2}"), data("[DONE]")],
                "{size}"
            );
        }
    }

    #[test]
    fn comments_crlf_event_names_and_multi_line_data() {
        let events = decode(&[b": keep-alive\r\n\r\nevent: ping\r\ndata: x\r\ndata: y\r\n\r\n"]);
        assert_eq!(
            events,
            vec![SseEvent {
                event: Some("ping".into()),
                data: "x\ny".into()
            }]
        );
    }

    #[test]
    fn multibyte_characters_split_across_chunks_survive() {
        let body = "data: 你好\n\n".as_bytes();
        let chunks: Vec<&[u8]> = body.chunks(1).collect();
        assert_eq!(decode(&chunks), vec![data("你好")]);
    }

    #[test]
    fn an_unfinished_event_is_not_dispatched() {
        assert!(decode(&[b"data: partial\n"]).is_empty());
    }
}
