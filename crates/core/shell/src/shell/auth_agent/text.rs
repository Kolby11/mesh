//! Cleaning of text that other programs supplied and the dialog shows.

pub(super) const PROMPT_CHARS: usize = 200;
pub(super) const MESSAGE_CHARS: usize = 600;
pub(super) const NAME_CHARS: usize = 120;
pub(super) const DETAIL_CHARS: usize = 400;

/// `text` on one line, at most `max_chars` long, without characters that
/// could reorder or hide part of it: an attacker who words a request must not
/// be able to make it read as another one.
pub(super) fn clean(text: &str, max_chars: usize) -> String {
    let mut cleaned = String::new();
    let mut kept = 0;
    let mut pending_space = false;
    for character in text.chars() {
        if character.is_whitespace() || character.is_control() {
            pending_space = !cleaned.is_empty();
            continue;
        }
        if is_invisible(character) {
            continue;
        }
        if kept + usize::from(pending_space) >= max_chars {
            cleaned.push('…');
            return cleaned;
        }
        if std::mem::take(&mut pending_space) {
            cleaned.push(' ');
            kept += 1;
        }
        cleaned.push(character);
        kept += 1;
    }
    cleaned
}

/// Bidirectional controls, zero-width marks and tag characters. The zero-width
/// joiners stay: some scripts need them.
fn is_invisible(character: char) -> bool {
    matches!(
        character,
        '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn hostile_text_cannot_hide_reorder_or_break_lines() {
        assert_eq!(
            clean("  Install\n\tthe\u{0} update ", 100),
            "Install the update"
        );
        assert_eq!(clean("safe\u{202e}gnp.exe\u{200b}", 100), "safegnp.exe");
        assert_eq!(clean("abcdef", 3), "abc…");
        assert_eq!(clean("Zmeniť heslo", 100), "Zmeniť heslo");
    }
}
