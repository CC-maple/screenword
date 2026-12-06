use super::{closing_punctuation, is_han, read_fragments, render_fragments, upscale_for_ocr, Bounds, LineFragment, WordBox};
use crate::capture::{Capture, Crop};
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Win32::Foundation::RECT;

pub(super) fn supplement(
    crop: Crop, bitmap: &SoftwareBitmap, lines: &mut Vec<LineFragment>,
    protected_prefix: Option<Bounds>,
) -> Option<String> {
    let language = Language::CreateLanguage(&HSTRING::from("zh-Hans-CN")).ok()?;
    let engine = OcrEngine::TryCreateFromLanguage(&language).ok()?;
    let mut candidates = recognize_han(&engine, bitmap).unwrap_or_default();
    if !lines.is_empty() {
        let regions = suspicious_regions(lines);
        let uncovered: Vec<Bounds> = regions
            .into_iter()
            .filter(|&area| !candidates.iter().any(|word| covers_word(area, word.bounds)))
            .take(6)
            .collect();
        if !uncovered.is_empty() {
            let frame = Capture { x: 0, y: 0, width: crop.width, height: crop.height, pixels: crop.pixels };
            for area in uncovered {
                if let Some(extra) = recognize_region(&engine, &frame, area) {
                    candidates.extend(extra);
                }
            }
        }
    }
    if lines.is_empty() {
        return (!candidates.is_empty()).then(|| join_words(&candidates));
    }
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by_key(|word| std::cmp::Reverse(word.text.chars().filter(|&ch| is_han(ch)).count()));
    let mut applied = false;
    for candidate in candidates {
        if protected_prefix.is_some_and(|prefix| {
            same_row(prefix, candidate.bounds) && candidate.bounds.right <= prefix.right + 1.0
        }) {
            continue;
        }
        applied |= merge_han(lines, candidate);
    }
    applied.then(|| render_fragments(lines, true)).flatten()
}

fn same_row(a: Bounds, b: Bounds) -> bool {
    let common = a.bottom.min(b.bottom) - a.top.max(b.top);
    common >= a.height().min(b.height()) * 0.6
}

fn overlap(a: Bounds, b: Bounds) -> f32 {
    (a.right.min(b.right) - a.left.max(b.left)).max(0.0)
}

fn covers_word(a: Bounds, b: Bounds) -> bool {
    same_row(a, b) && overlap(a, b) >= b.width() * 0.55
}

fn suspicious(text: &str) -> bool {
    let token = text.trim_matches(closing_punctuation);
    !protected_token(token)
        && (token.contains('�') || token.chars().any(char::is_alphanumeric))
        && (token.contains(['{', '}', '\\', '�', '¦'])
            || (token.chars().any(|ch| ch.is_ascii_digit())
                && token.chars().any(|ch| !ch.is_ascii() && ch.is_alphabetic() && !is_han(ch))))
}

fn opening_bracket(ch: char) -> bool {
    matches!(ch, '(' | '[' | '「' | '（')
}

fn protected_token(text: &str) -> bool {
    let text = text.trim_start_matches(opening_bracket).trim_end_matches(closing_punctuation);
    let shortcut = text.split_once('+').is_some_and(|(modifier, key)| {
        matches!(modifier.to_ascii_lowercase().as_str(), "ctrl" | "control" | "alt" | "shift" | "win")
            && !key.is_empty()
    });
    let code = text.split_once('-').is_some_and(|(prefix, digits)| {
        prefix.len() <= 3 && !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_alphabetic())
            && !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    });
    let percentage = text.strip_suffix('%').is_some_and(|value| value.parse::<f64>().is_ok());
    shortcut || code || percentage
}

fn suspicious_regions(lines: &[LineFragment]) -> Vec<Bounds> {
    let words: Vec<_> = lines.iter().flat_map(|line| &line.words).collect();
    let mut regions: Vec<_> = words.iter().filter(|word| suspicious(&word.text)).map(|word| word.bounds).collect();
    for line in lines {
        let mut row: Vec<_> = line.words.iter().map(|word| word.bounds).collect();
        row.sort_by(|a, b| a.left.total_cmp(&b.left));
        for pair in row.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            let height = line.bounds.height();
            let gap = b.left - a.right;
            if same_row(a, b) && gap >= height && gap <= height * 5.0 {
                let area = Bounds { left: a.right, right: b.left, top: line.bounds.top, bottom: line.bounds.bottom };
                if !words.iter().any(|word| covers_word(area, word.bounds)) {
                    regions.push(area);
                }
            }
        }
    }
    regions
}

fn recognize_region(engine: &OcrEngine, frame: &Capture, area: Bounds) -> Option<Vec<WordBox>> {
    let padding = (area.height() * 0.32).max(4.0);
    let rect = RECT {
        left: ((area.left - padding).floor() as i32).max(0),
        top: ((area.top - padding).floor() as i32).max(0),
        right: ((area.right + padding).ceil() as i32).min(frame.width),
        bottom: ((area.bottom + padding).ceil() as i32).min(frame.height),
    };
    let crop = frame.crop(rect)?;
    let image = if crop.height < 55 { upscale_for_ocr(&crop) } else { crop };
    let scale = image.width as f32 / (rect.right - rect.left) as f32;
    let buffer = CryptographicBuffer::CreateFromByteArray(&image.pixels).ok()?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Bgra8, image.width, image.height).ok()?;
    let mut words = recognize_han(engine, &bitmap)?;
    for word in &mut words {
        let b = &mut word.bounds;
        b.left = b.left / scale + rect.left as f32;
        b.right = b.right / scale + rect.left as f32;
        b.top = b.top / scale + rect.top as f32;
        b.bottom = b.bottom / scale + rect.top as f32;
    }
    words.retain(|word| covers_word(area, word.bounds));
    Some(words)
}

fn recognize_han(engine: &OcrEngine, bitmap: &SoftwareBitmap) -> Option<Vec<WordBox>> {
    let result = engine.RecognizeAsync(bitmap).ok()?.get().ok()?;
    let mut candidates: Vec<WordBox> = Vec::new();
    for line in read_fragments(&result)? {
        let row_start = candidates.len();
        let mut words = line.words;
        words.sort_by(|a, b| a.bounds.left.total_cmp(&b.bounds.left));
        for word in words {
            let text: String = word.text.chars().filter(|ch| !ch.is_whitespace()).collect();
            let core = text.trim_end_matches(closing_punctuation);
            if core.is_empty() || !core.chars().all(is_han) {
                continue;
            }
            let last = if candidates.len() > row_start { candidates.last_mut() } else { None };
            if let Some(last) = last.filter(|last| {
                last.text.chars().next_back().is_some_and(is_han)
                    && same_row(last.bounds, word.bounds)
                    && word.bounds.left - last.bounds.right <= last.bounds.height() * 0.45
            }) {
                last.text.push_str(&text);
                last.bounds = last.bounds.union(word.bounds);
            } else {
                candidates.push(WordBox { text, bounds: word.bounds });
            }
        }
    }
    Some(candidates)
}

fn merge_han(lines: &mut Vec<LineFragment>, mut candidate: WordBox) -> bool {
    let bounds = candidate.bounds;
    let mut suffix = "";
    let mut suffix_right = f32::NEG_INFINITY;
    let han_count = candidate.text.chars().filter(|&ch| is_han(ch)).count();
    for word in lines.iter().flat_map(|line| &line.words).filter(|word| same_row(bounds, word.bounds)) {
        if !covers_word(bounds, word.bounds) {
            if overlap(bounds, word.bounds) >= bounds.width().min(word.bounds.width()) * 0.3 {
                return false;
            }
            continue;
        }
        let at_end = word.bounds.left >= (bounds.left + bounds.right) * 0.5;
        let punctuation = at_end && word.text.chars().all(closing_punctuation);
        if !punctuation && (protected_token(&word.text) || word.text.chars().any(is_han)
            || (han_count < 2 && !suspicious(&word.text)))
        {
            return false;
        }
        if word.bounds.right > suffix_right {
            let end = word.text.trim_end_matches(closing_punctuation).len();
            suffix = &word.text[end..];
            suffix_right = word.bounds.right;
        }
    }
    let host = lines.iter().enumerate().filter(|(_, line)| same_row(line.bounds, bounds))
        .filter_map(|(index, line)| {
            let context = line.words.iter().filter(|word| !covers_word(bounds, word.bounds))
                .map(|word| word.bounds).reduce(Bounds::union);
            let nearby = context.unwrap_or(line.bounds);
            let gap = (nearby.left.max(bounds.left) - nearby.right.min(bounds.right)).max(0.0);
            let spans = nearby.left < bounds.left && nearby.right > bounds.right;
            (gap <= line.bounds.height() * 2.0).then_some((index, context.is_none(), !spans, gap))
        })
        .min_by(|a, b| (a.1, a.2).cmp(&(b.1, b.2)).then_with(|| a.3.total_cmp(&b.3)))
        .map(|(index, _, _, _)| index);
    let Some(host) = host else { return false };
    if !suffix.is_empty() {
        candidate.text.truncate(candidate.text.trim_end_matches(closing_punctuation).len());
        candidate.text.push_str(suffix);
    }
    for (index, line) in lines.iter_mut().enumerate() {
        let before = line.words.len();
        line.words.retain(|word| !covers_word(bounds, word.bounds));
        if index == host {
            line.words.push(candidate.clone());
        }
        if index == host || line.words.len() != before {
            line.words.sort_by(|a, b| a.bounds.left.total_cmp(&b.bounds.left));
            line.text = join_words(&line.words);
            if let Some(bounds) = line.words.iter().map(|word| word.bounds).reduce(Bounds::union) {
                line.bounds = bounds;
            }
        }
    }
    lines.retain(|line| !line.words.is_empty());
    true
}

fn join_words(words: &[WordBox]) -> String {
    let mut text = String::new();
    for word in words {
        let value = word.text.trim();
        if !text.is_empty() && !value.starts_with(closing_punctuation) {
            text.push(' ');
        }
        text.push_str(value);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, left: f32, right: f32) -> WordBox {
        WordBox { text: text.into(), bounds: Bounds { left, top: 20.0, right, bottom: 58.0 } }
    }

    fn line(words: Vec<WordBox>) -> LineFragment {
        LineFragment {
            text: join_words(&words),
            bounds: words.iter().map(|word| word.bounds).reduce(Bounds::union).unwrap(),
            words,
        }
    }

    #[test]
    fn replaces_garble_in_a_separate_fragment_or_inserts_into_the_gap() {
        let main = || line(vec![word("hopes.", 30.0, 120.0), word("as", 260.0, 285.0)]);
        let mut garbled = vec![line(vec![word("7ä{2,", 143.0, 230.0)]), main()];
        assert_eq!(suspicious_regions(&garbled).len(), 1);
        assert!(merge_han(&mut garbled, word("玩家id", 145.0, 219.0)));
        assert_eq!(garbled[0].text, "hopes. 玩家id, as");
        assert_eq!(garbled.len(), 1);

        let mut missing = vec![main()];
        assert_eq!(suspicious_regions(&missing).len(), 1);
        assert!(merge_han(&mut missing, word("玩家id", 145.0, 219.0)));
        assert_eq!(missing[0].text, "hopes. 玩家id as");
    }

    #[test]
    fn unified_ocr_requires_han_evidence_and_protects_game_tokens() {
        for token in ["A-7", "(A-7)", "+10%", "Ctrl+J", "[Ctrl+J]"] {
            let mut lines = vec![line(vec![word(token, 30.0, 100.0)])];
            assert!(suspicious_regions(&lines).is_empty());
            assert!(!merge_han(&mut lines, word("玩家id", 30.0, 100.0)));
            assert_eq!(lines[0].text, token);
        }
        let mut lines = vec![line(vec![word("Player", 30.0, 100.0)])];
        assert!(!merge_han(&mut lines, word("玩", 30.0, 100.0)));
        assert!(merge_han(&mut lines, word("玩家id", 30.0, 100.0)));
        assert_eq!(lines[0].text, "玩家id");
    }
}
