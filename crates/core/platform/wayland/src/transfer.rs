//! Copy-only desktop transfers. File references convey no filesystem access.

/// Maximum UTF-8 bytes per transfer, including URI list separators.
pub const MAX_TRANSFER_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferKind {
    Text,
    Files,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Transfer {
    Text(String),
    Files(Vec<String>),
}

impl Transfer {
    pub fn kind(&self) -> TransferKind {
        match self {
            Self::Text(_) => TransferKind::Text,
            Self::Files(_) => TransferKind::Files,
        }
    }

    /// Reject malformed or oversized offers in their entirety.
    pub fn decode(kind: TransferKind, data: &str) -> Option<Self> {
        if data.is_empty() || data.len() > MAX_TRANSFER_BYTES || data.contains('\0') {
            return None;
        }
        match kind {
            TransferKind::Text => Some(Self::Text(data.to_owned())),
            TransferKind::Files => {
                let mut uris = Vec::new();
                for line in data
                    .lines()
                    .filter(|line| !line.is_empty() && !line.starts_with('#'))
                {
                    if uris.len() == 256 || !local_file_uri(line) {
                        return None;
                    }
                    uris.push(line.to_owned());
                }
                (!uris.is_empty()).then_some(Self::Files(uris))
            }
        }
    }

    /// Return a bounded, canonical wire representation for an outgoing drag.
    pub fn encode(&self) -> Option<String> {
        match self {
            Self::Text(text) => {
                (!text.is_empty() && text.len() <= MAX_TRANSFER_BYTES && !text.contains('\0'))
                    .then(|| text.clone())
            }
            Self::Files(uris) => {
                if uris.is_empty() || uris.len() > 256 {
                    return None;
                }
                let mut data = String::new();
                for uri in uris {
                    if uri.len() + 2 > MAX_TRANSFER_BYTES - data.len() || !local_file_uri(uri) {
                        return None;
                    }
                    data.push_str(uri);
                    data.push_str("\r\n");
                }
                Some(data)
            }
        }
    }
}

fn local_file_uri(uri: &str) -> bool {
    let Some(path) = uri.strip_prefix("file:///") else {
        return false;
    };
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        match b {
            b'%' => match (bytes.next(), bytes.next()) {
                (Some(b'0'), Some(b'0')) => return false,
                (Some(a), Some(b)) if a.is_ascii_hexdigit() && b.is_ascii_hexdigit() => {}
                _ => return false,
            },
            b'?' | b'#' | b'\\' => return false,
            b if b.is_ascii_graphic() => {}
            _ => return false,
        }
    }
    true
}

/// A module-scoped icon request for a drag preview.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DragIcon {
    pub module_id: String,
    pub name: String,
    pub tint: [u8; 4],
}

/// Contents and optional preview captured at the initiating pointer press.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DragSource {
    pub data: Transfer,
    pub icon: Option<DragIcon>,
}

/// Identity of the author and element that accepted an offer at pointer time.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DropTarget {
    pub module: String,
    pub key: String,
    pub node: u64,
    pub generation: u64,
    pub kind: TransferKind,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_transfers_preserve_uri_escaping_and_normalize_line_ends() {
        let data = "#comment\r\nfile:///one%20two\n\nfile:///three\r\n";
        let value = Transfer::decode(TransferKind::Files, data).unwrap();
        assert_eq!(
            value.encode().as_deref(),
            Some("file:///one%20two\r\nfile:///three\r\n")
        );
        assert_eq!(
            Transfer::decode(value.kind(), &value.encode().unwrap()),
            Some(value)
        );
    }

    #[test]
    fn invalid_offers_never_deliver_partial_lists() {
        for bad in [
            "https://example.test",
            "file://evil/one",
            "file:///a\rb",
            "file:///a%00",
            "file:///a%",
            "file:///a?x",
            "file:///a b",
        ] {
            assert!(Transfer::decode(TransferKind::Files, &format!("file:///ok\n{bad}")).is_none());
        }
        assert!(Transfer::decode(TransferKind::Files, &"file:///f\n".repeat(257)).is_none());
        assert!(Transfer::decode(TransferKind::Text, "a\0b").is_none());
        let limit = "x".repeat(MAX_TRANSFER_BYTES);
        assert!(Transfer::decode(TransferKind::Text, &limit).is_some());
        assert!(Transfer::decode(TransferKind::Text, &(limit + "x")).is_none());
    }
}
