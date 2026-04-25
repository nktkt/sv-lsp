//! Conversions between byte offsets, LSP positions, and our symbol kinds.

use sv_syntax::{Symbol, SymbolKind};
use tower_lsp::lsp_types::{Position, Range, SymbolKind as LspSymbolKind};

pub fn offset_to_position(text: &str, offset: usize) -> Position {
    let mut line: u32 = 0;
    let mut col: u32 = 0;
    let bytes = text.as_bytes();
    let limit = offset.min(bytes.len());
    let mut i = 0;
    while i < limit {
        match bytes[i] {
            b'\n' => {
                line += 1;
                col = 0;
                i += 1;
            }
            b'\r' => {
                line += 1;
                col = 0;
                i += 1;
                if i < limit && bytes[i] == b'\n' {
                    i += 1;
                }
            }
            // Count UTF-16 code units to match the LSP default position encoding.
            c if c < 0x80 => {
                col += 1;
                i += 1;
            }
            c => {
                let char_len = utf8_char_len(c);
                let end = (i + char_len).min(bytes.len());
                let chunk = std::str::from_utf8(&bytes[i..end]).unwrap_or("");
                if let Some(ch) = chunk.chars().next() {
                    col += ch.len_utf16() as u32;
                }
                i = end;
            }
        }
    }
    Position { line, character: col }
}

fn utf8_char_len(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b < 0xC0 {
        1 // continuation byte; shouldn't start here, but guard against it
    } else if b < 0xE0 {
        2
    } else if b < 0xF0 {
        3
    } else {
        4
    }
}

pub fn range_for(text: &str, start: usize, end: usize) -> Range {
    Range {
        start: offset_to_position(text, start),
        end: offset_to_position(text, end),
    }
}

pub fn symbol_range(text: &str, sym: &Symbol) -> Range {
    range_for(text, sym.name_offset, sym.name_offset + sym.name_len)
}

pub fn lsp_symbol_kind(kind: SymbolKind) -> LspSymbolKind {
    match kind {
        SymbolKind::Module => LspSymbolKind::CLASS,
        SymbolKind::Interface => LspSymbolKind::INTERFACE,
        SymbolKind::Package => LspSymbolKind::PACKAGE,
        SymbolKind::Class => LspSymbolKind::CLASS,
        SymbolKind::Function => LspSymbolKind::FUNCTION,
        SymbolKind::Task => LspSymbolKind::METHOD,
        SymbolKind::Typedef => LspSymbolKind::TYPE_PARAMETER,
        SymbolKind::Port => LspSymbolKind::PROPERTY,
        SymbolKind::Parameter => LspSymbolKind::CONSTANT,
        SymbolKind::Variable => LspSymbolKind::VARIABLE,
        SymbolKind::Net => LspSymbolKind::VARIABLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_for_ascii() {
        let text = "abc\ndef\nghi";
        let p = offset_to_position(text, 5);
        assert_eq!(p, Position { line: 1, character: 1 });
    }

    #[test]
    fn position_for_crlf() {
        // bytes: a(0) b(1) \r(2) \n(3) c(4) d(5)
        // offset 5 sits between 'c' and 'd' on line 1 → character 1.
        let text = "ab\r\ncd";
        let p = offset_to_position(text, 5);
        assert_eq!(p, Position { line: 1, character: 1 });
    }

    #[test]
    fn position_for_utf16_surrogate_pair() {
        // "🦀" is U+1F980, encoded as 4 UTF-8 bytes and 2 UTF-16 code units.
        let text = "🦀x";
        let p = offset_to_position(text, "🦀".len());
        assert_eq!(p, Position { line: 0, character: 2 });
    }
}
