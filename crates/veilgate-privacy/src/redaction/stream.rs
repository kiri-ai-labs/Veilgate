use super::RedactionVault;
use super::placeholder::{MAX_PLACEHOLDER_LENGTH, PARTIAL_PLACEHOLDER};

#[derive(Debug, Default)]
pub struct StreamRestorer {
    pending: String,
}

impl StreamRestorer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, vault: &RedactionVault, text: &str) -> String {
        let mut buffer = std::mem::take(&mut self.pending);
        buffer.push_str(text);
        if let Some(start) = buffer.rfind('[') {
            let tail = &buffer[start..];
            if tail.chars().count() <= MAX_PLACEHOLDER_LENGTH && PARTIAL_PLACEHOLDER.is_match(tail)
            {
                self.pending = tail.to_string();
                buffer.truncate(start);
            }
        }
        vault.restore(&buffer)
    }

    pub fn flush(&mut self, vault: &RedactionVault) -> String {
        vault.restore(&std::mem::take(&mut self.pending))
    }
}
