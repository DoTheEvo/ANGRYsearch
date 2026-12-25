//! Folding makes search ignore case and accents: `Ôko` and `oko` fold to the
//! same bytes. Names and queries must both go through here.

use std::ops::Range;
use unicode_normalization::UnicodeNormalization;

/// Append the folded form of `name` to `out`. Bytes that are not valid UTF-8
/// are legal in Linux file names and are kept as they are.
pub fn fold_into(name: &[u8], out: &mut Vec<u8>) {
    if name.is_ascii() {
        out.extend(name.iter().map(u8::to_ascii_lowercase));
        return;
    }
    let mut buf = [0u8; 4];
    for chunk in name.utf8_chunks() {
        for c in chunk.valid().nfd() {
            // Only the general accent block. Marks in other scripts carry meaning.
            if ('\u{300}'..='\u{36f}').contains(&c) {
                continue;
            }
            for l in c.to_lowercase() {
                out.extend_from_slice(l.encode_utf8(&mut buf).as_bytes());
            }
        }
        out.extend_from_slice(chunk.invalid());
    }
}

pub fn fold(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    fold_into(name, &mut out);
    out
}

/// Folded `name`, and for each folded byte the range of `name` it came from.
pub fn fold_with_origin(name: &[u8]) -> (Vec<u8>, Vec<Range<usize>>) {
    let (mut out, mut origin) = (Vec::new(), Vec::new());
    let mut at = 0;
    for chunk in name.utf8_chunks() {
        for c in chunk.valid().chars() {
            let end = at + c.len_utf8();
            fold_into(&name[at..end], &mut out);
            origin.resize(out.len(), at..end);
            at = end;
        }
        for b in chunk.invalid() {
            out.push(*b);
            origin.push(at..at + 1);
            at += 1;
        }
    }
    (out, origin)
}
