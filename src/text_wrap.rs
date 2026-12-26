//! Readable text wrapping for mixed Chinese/English UI copy and audio device names.
//! Avoids splitting ASCII words, numbers, trademark suffixes, or parenthetical phrases awkwardly.

/// Wrap `text` into display lines using `measure(&str) -> f32` so each line fits `max_width`
/// whenever possible, preferring readable break points (before parentheses, at whitespace,
/// or after natural punctuation/particles) instead of splitting words or brackets in half.
pub fn wrap_text<F>(text: &str, max_width: f32, mut measure: F) -> Vec<String>
where
    F: FnMut(&str) -> f32,
{
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let max_width = max_width.max(1.0);
    let mut result = Vec::new();
    for raw_para in trimmed.split('\n') {
        let para = raw_para.trim();
        if para.is_empty() {
            continue;
        }
        if measure(para) <= max_width {
            result.push(para.to_string());
            continue;
        }
        wrap_paragraph(para, max_width, &mut measure, &mut result);
    }
    result
}

/// Wrap multi-sentence Chinese/mixed copy so each sentence ending in `。` starts on its own line
/// instead of gluing the start of the next sentence onto the previous line. If a single sentence
/// still exceeds `max_width`, it wraps at natural clause boundaries (such as `，`).
pub fn wrap_sentences<F>(text: &str, max_width: f32, mut measure: F) -> Vec<String>
where
    F: FnMut(&str) -> f32,
{
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let max_width = max_width.max(1.0);
    let mut sentences = Vec::new();
    for raw_para in trimmed.split('\n') {
        let mut current = String::new();
        for ch in raw_para.trim().chars() {
            current.push(ch);
            if ch == '。' {
                let s = current.trim();
                if !s.is_empty() {
                    sentences.push(s.to_string());
                }
                current.clear();
            }
        }
        let tail = current.trim();
        if !tail.is_empty() {
            sentences.push(tail.to_string());
        }
    }
    let mut result = Vec::new();
    for sentence in sentences {
        if measure(&sentence) <= max_width {
            result.push(sentence);
        } else {
            wrap_paragraph(&sentence, max_width, &mut measure, &mut result);
        }
    }
    result
}

fn wrap_paragraph<F>(para: &str, max_width: f32, measure: &mut F, out: &mut Vec<String>)
where
    F: FnMut(&str) -> f32,
{
    // First, prefer breaking cleanly before a parenthetical qualifier like
    // "麦克风阵列 (3- 适用于数字麦克风的英特尔® 智音技术)" or "CABLE Output (VB-Audio Virtual Cable)"
    // so the main device name stays intact on line 1 and the parenthetical starts cleanly on line 2.
    if let Some((head, tail)) = split_before_parenthetical(para) {
        if !head.is_empty() && !tail.is_empty() && measure(head) <= max_width {
            if measure(tail) <= max_width {
                out.push(head.to_string());
                out.push(tail.to_string());
                return;
            }
            // Even when the parenthetical itself wraps, starting it cleanly on its own line
            // avoids stranding "(3-" at the end of line 1 and splitting the bracketed clause.
            out.push(head.to_string());
            wrap_tokens(tail, max_width, measure, out);
            return;
        }
    }
    wrap_tokens(para, max_width, measure, out);
}

/// Split at the first top-level opening parenthesis `(` or `（` that has non-empty prefix text
/// and a matching closing parenthesis later in the string.
fn split_before_parenthetical(text: &str) -> Option<(&str, &str)> {
    for (idx, ch) in text.char_indices() {
        if (ch == '(' || ch == '（') && idx > 0 {
            let head = text[..idx].trim_end();
            let tail = text[idx..].trim();
            let close = if ch == '(' { ')' } else { '）' };
            if !head.is_empty() && tail.contains(close) {
                return Some((head, tail));
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
struct Atom {
    text: String,
    space_before: bool,
    prefer_break_after: bool,
}

fn is_opening(ch: char) -> bool {
    matches!(ch, '(' | '（' | '[' | '【' | '「' | '《' | '“' | '‘')
}

fn is_closing_or_no_start(ch: char) -> bool {
    matches!(
        ch,
        ')' | '）'
            | ']'
            | '】'
            | '」'
            | '》'
            | '”'
            | '’'
            | '，'
            | '。'
            | '、'
            | '：'
            | '；'
            | '！'
            | '？'
            | ','
            | '.'
            | ':'
            | ';'
            | '!'
            | '?'
            | '®'
            | '™'
            | '©'
            | '%'
            | '·'
    )
}

fn is_word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '+' | '#')
}

fn is_break_after_char(ch: char) -> bool {
    matches!(
        ch,
        '-' | '/'
            | '，'
            | '。'
            | '、'
            | '：'
            | '；'
            | '！'
            | '？'
            | ','
            | '.'
            | ':'
            | ';'
            | '!'
            | '?'
            | '·'
            | ')'
            | '）'
            | '」'
            | '》'
    )
}

fn tokenize(text: &str) -> Vec<Atom> {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut atoms: Vec<Atom> = Vec::new();
    let mut i = 0;
    let mut pending_space = false;

    while i < len {
        let ch = chars[i];
        if ch.is_whitespace() {
            pending_space = !atoms.is_empty();
            i += 1;
            continue;
        }

        let mut buf = String::new();

        // Keep leading opening brackets attached to the token that follows them
        // so "(" never sits alone at the end of a line.
        while i < len && is_opening(chars[i]) {
            buf.push(chars[i]);
            i += 1;
        }

        if i < len {
            if is_word_char(chars[i]) {
                while i < len && is_word_char(chars[i]) {
                    buf.push(chars[i]);
                    i += 1;
                }
                // Keep short hyphenated connectors like "3-" or "VB-Audio" attached cleanly:
                // attach trailing '-' to the preceding token so it doesn't start the next line.
                if i < len && matches!(chars[i], '-' | '/') {
                    buf.push(chars[i]);
                    i += 1;
                }
            } else if !chars[i].is_whitespace() {
                buf.push(chars[i]);
                i += 1;
            }
        }

        // Attach trailing closing brackets, trademark signs, and sentence punctuation
        // so they never start a new line on their own.
        while i < len && is_closing_or_no_start(chars[i]) {
            buf.push(chars[i]);
            i += 1;
        }

        // If the previous atom ended with an opening bracket alone, merge with current.
        if !buf.is_empty() {
            let prefer_break_after = buf
                .chars()
                .last()
                .map(|c| is_break_after_char(c) || c == '的')
                .unwrap_or(false);
            atoms.push(Atom {
                text: buf,
                space_before: pending_space,
                prefer_break_after,
            });
            pending_space = false;
        }
    }

    atoms
}

fn join_atoms(atoms: &[Atom]) -> String {
    let mut s = String::new();
    for (idx, atom) in atoms.iter().enumerate() {
        if idx > 0 && atom.space_before {
            s.push(' ');
        }
        s.push_str(&atom.text);
    }
    s
}

fn wrap_tokens<F>(text: &str, max_width: f32, measure: &mut F, out: &mut Vec<String>)
where
    F: FnMut(&str) -> f32,
{
    let atoms = tokenize(text);
    if atoms.is_empty() {
        return;
    }

    let mut start = 0;
    while start < atoms.len() {
        // Find the furthest atom index `end` (exclusive) that fits within `max_width`.
        let mut end = start;
        let mut candidate = String::new();
        while end < atoms.len() {
            let prev_len = candidate.len();
            if end > start && atoms[end].space_before {
                candidate.push(' ');
            }
            candidate.push_str(&atoms[end].text);
            if end > start && measure(&candidate) > max_width {
                candidate.truncate(prev_len);
                break;
            }
            end += 1;
        }

        if end == start {
            // Single atom wider than max_width: split by characters as last resort.
            split_oversized_atom(&atoms[start].text, max_width, measure, out);
            start += 1;
            continue;
        }

        if end == atoms.len() {
            out.push(candidate);
            break;
        }

        // Look back for a nicer semantic break point (space boundary or natural punctuation/particle)
        // within the latter half of the line so we don't split a CJK word awkwardly.
        let line_width = measure(&candidate);
        let min_preferred_width = max_width * 0.45;
        let mut chosen_end = end;
        for split in (start + 1..end).rev() {
            let is_space_break = atoms[split].space_before;
            let is_punct_break = atoms[split - 1].prefer_break_after;
            if is_space_break || is_punct_break {
                let prefix = join_atoms(&atoms[start..split]);
                if measure(&prefix) >= min_preferred_width {
                    chosen_end = split;
                    break;
                }
            }
        }

        // Avoid leaving a tiny orphan tail (e.g. a single CJK char + ")") on the final line
        // when pulling one extra token back keeps both lines balanced.
        if chosen_end == end && atoms.len() - end == 1 && end - start >= 3 {
            let tail_chars = atoms[end].text.chars().count();
            if tail_chars <= 2 && line_width > max_width * 0.65 {
                let balanced = join_atoms(&atoms[start..end - 1]);
                if measure(&balanced) >= min_preferred_width {
                    chosen_end = end - 1;
                }
            }
        }

        out.push(join_atoms(&atoms[start..chosen_end]));
        start = chosen_end;
    }
}

fn split_oversized_atom<F>(atom: &str, max_width: f32, measure: &mut F, out: &mut Vec<String>)
where
    F: FnMut(&str) -> f32,
{
    let mut current = String::new();
    for ch in atom.chars() {
        let mut next = current.clone();
        next.push(ch);
        if !current.is_empty() && measure(&next) > max_width {
            out.push(current);
            current = ch.to_string();
        } else {
            current = next;
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
}
