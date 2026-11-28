//! Детерминированное разбиение текста на фрагменты (чанки) с перекрытием.
//!
//! Длины считаются в символах Unicode, не в байтах.
//! Граница фрагмента ищется во второй половине окна `max_chars` в порядке
//! приоритета: абзац (`\n\n`) → конец предложения → пробел → жёсткий разрез.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub text: String,
    pub index: usize,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ChunkError {
    #[error(
        "invalid chunk params: max_chars={max_chars} must be > 0 and overlap={overlap} < max_chars"
    )]
    InvalidParams { max_chars: usize, overlap: usize },
}

/// Режет `text` на фрагменты не длиннее `max_chars` символов.
/// Соседние фрагменты перекрываются примерно на `overlap` символов;
/// перекрытие начинается с начала слова.
pub fn chunk(text: &str, max_chars: usize, overlap: usize) -> Result<Vec<Chunk>, ChunkError> {
    if max_chars == 0 || overlap >= max_chars {
        return Err(ChunkError::InvalidParams { max_chars, overlap });
    }
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = Vec::new();
    let mut start = skip_ws(&chars, 0);

    while start < n {
        let end = (start + max_chars).min(n);
        let brk = if end == n {
            n
        } else {
            find_break(&chars, start, end, max_chars)
        };
        let piece: String = chars[start..brk].iter().collect();
        let trimmed = piece.trim();
        if !trimmed.is_empty() {
            out.push(Chunk {
                text: trimmed.to_string(),
                index: out.len(),
            });
        }
        if brk >= n {
            break;
        }
        let back = brk.saturating_sub(overlap);
        let next = if overlap == 0 || back <= start {
            brk
        } else {
            snap_to_word_start(&chars, back, brk)
        };
        start = skip_ws(&chars, next);
    }
    Ok(out)
}

/// Позиция конца фрагмента в `(start, end]`. Требует `end < chars.len()`.
fn find_break(chars: &[char], start: usize, end: usize, max_chars: usize) -> usize {
    let lo = (start + max_chars / 2).max(start + 1);
    let candidates = || (lo..=end).rev();

    if let Some(p) =
        candidates().find(|&p| p >= start + 2 && chars[p - 1] == '\n' && chars[p - 2] == '\n')
    {
        return p;
    }
    if let Some(p) = candidates()
        .find(|&p| matches!(chars[p - 1], '.' | '!' | '?' | '…') && chars[p].is_whitespace())
    {
        return p;
    }
    if let Some(p) = candidates().find(|&p| chars[p].is_whitespace()) {
        return p;
    }
    end
}

/// Если `pos` посреди слова — сдвигает вперёд до конца слова (не дальше `limit`).
fn snap_to_word_start(chars: &[char], mut pos: usize, limit: usize) -> usize {
    if pos > 0 && !chars[pos - 1].is_whitespace() {
        while pos < limit && !chars[pos].is_whitespace() {
            pos += 1;
        }
    }
    pos
}

fn skip_ws(chars: &[char], mut pos: usize) -> usize {
    while pos < chars.len() && chars[pos].is_whitespace() {
        pos += 1;
    }
    pos
}
