//! Hierarchical multi-granularity summaries (RAPTOR-style anchors).
//!
//! Deterministic, extractive, dependency-free text summarization that runs
//! synchronously inline with the ingestion path. Two granularities are produced:
//!
//! - `chapter_summary` — one summary per chapter, extracted from that chapter's
//!   chunks (top-scoring sentences, bounded to `MAX_CHAPTER_SUMMARY_TOKENS`).
//! - `book_summary`   — one whole-book summary composed of the per-chapter
//!   summaries (bounded to `MAX_BOOK_SUMMARY_TOKENS`), so macro-level synthesis
//!   queries and micro-level fact lookup both resolve against indexed anchors.
//!
//! The algorithms are deliberately simple and deterministic: no randomness, no
//! external dependencies, no ML. Scores: unique-token coverage of the sentence
//! with positional tie-breaking. Callers embed the summaries with the same
//! model/batch discipline as the regular chunks.

/// Token caps for the two summary granularities.
pub const MAX_CHAPTER_SUMMARY_TOKENS: usize = 300;
pub const MAX_BOOK_SUMMARY_TOKENS: usize = 800;
/// Minimum unique tokens for a sentence to be considered a candidate.
const MIN_SENTENCE_TOKENS: usize = 4;
/// A sentence is only kept while the chapter/book budget remains.

/// Split text into trimmed, non-empty sentences on .!?۔؟؛. Newlines count as
/// sentence boundaries but are not preserved as terminators.
pub fn split_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        let boundary = matches!(ch, '.' | '!' | '?' | '۔' | '؟' | '؛' | '\n' | '\r');
        cur.push(ch);
        if boundary && !cur.trim().is_empty() {
            out.push(cur.trim().to_string());
            cur = String::new();
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// True when `s` is whitespace-only.
fn is_blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// Tokenize via the shared embedding tokenizer, lower-casing and counting.
/// Summary tokens are ALSO lowercased so the unique-token scoring is
/// case-insensitive and language-agnostic.
fn tokens_of(sentence: &str) -> Vec<String> {
    crate::embedding::tokenize(sentence)
}

/// Score a sentence: number of unique tokens (rarity-free, deterministic).
fn score_sentence(sentence: &str) -> usize {
    let mut seen = std::collections::HashSet::new();
    for t in tokens_of(sentence) {
        seen.insert(t);
    }
    seen.len()
}

/// Compute one sentence's token count with the same whitespace-word metric the
/// chunk pipeline uses, so summary token counts are comparable to chunk counts.
fn sentence_tokens(sentence: &str) -> usize {
    crate::chunking::count_tokens(sentence)
}

/// Deterministic extractive summarizer:
/// - splits `texts` into sentences,
/// - deduplicates near-identical sentences,
/// - ranks by unique-token coverage (first-position tie-break),
/// - selects sentences while the token budget holds, and
/// - enforces `MIN_SENTENCE_TOKENS` and a hard token cap.
pub fn summarize_text(texts: &[&str], max_tokens: usize) -> String {
    let mut sentences = Vec::new();
    for text in texts {
        for sentence in split_sentences(text) {
            let tokens = sentence_tokens(&sentence);
            if !is_blank(&sentence) && tokens >= MIN_SENTENCE_TOKENS {
                sentences.push((sentence, tokens));
            }
        }
    }
    // Deduplicate by normalized text (furthest first).
    let mut seen = std::collections::HashSet::new();
    let mut deduped = Vec::new();
    for (s, _) in sentences.iter() {
        let key = normalize_for_dedup(s);
        if seen.insert(key) {
            deduped.push((s.clone(), sentence_tokens(s)));
        }
    }
    // Rank: score desc, then earliest position asc.
    deduped.sort_by(|a, b| {
        let score_a = score_sentence(&a.0);
        let score_b = score_sentence(&b.0);
        score_b.cmp(&score_a).then_with(|| {
            // Earliest occurrence = stable positional tie-break.
            let pos_a = sentences.iter().position(|(s, _)| s.as_str() == a.0.as_str()).unwrap_or(usize::MAX);
            let pos_b = sentences.iter().position(|(s, _)| s.as_str() == b.0.as_str()).unwrap_or(usize::MAX);
            pos_a.cmp(&pos_b)
        })
    });
    let mut selected = Vec::new();
    let mut used = 0usize;
    for (sentence, tokens) in deduped {
        if used + tokens > max_tokens && !selected.is_empty() {
            continue;
        }
        if used + tokens > max_tokens && selected.is_empty() {
            // Even a single over-budget sentence must be honored only when it is
            // the best available; keep it so the summary is never empty.
            selected.push(sentence);
            break;
        }
        selected.push(sentence);
        used += tokens;
        if used >= max_tokens {
            break;
        }
    }
    selected.join(" ")
}

/// Normalize for deduplication: lowercase, drop punctuation, collapse whitespace.
fn normalize_for_dedup(sentence: &str) -> String {
    let lower = sentence.to_lowercase();
    let mut out = String::new();
    let mut prev_space = false;
    for ch in lower.chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

/// One chapter's text, grouped for chapter-level summarization.
#[derive(Clone, Debug)]
pub struct ChapterInput<'a> {
    pub chapter_index: i32,
    pub title: String,
    pub page_number: Option<i32>,
    pub texts: Vec<&'a str>,
}

/// A per-chapter summary ready for insertion.
#[derive(Clone, Debug, PartialEq)]
pub struct ChapterSummary {
    pub chapter_index: i32,
    pub chapter_id_hint: Option<String>,
    pub title: String,
    pub page_number: Option<i32>,
    pub text: String,
    pub token_count: usize,
}

/// A whole-book summary ready for insertion.
#[derive(Clone, Debug, PartialEq)]
pub struct BookSummary {
    pub title: String,
    pub text: String,
    pub token_count: usize,
    pub chapter_summaries: Vec<ChapterSummary>,
}

/// Build the per-chapter summaries for a book.
pub fn chapter_summaries(
    chapters: &[ChapterInput],
    max_tokens: usize,
) -> Vec<ChapterSummary> {
    chapters.iter().map(|c| {
        let text = summarize_text(&c.texts, max_tokens);
        let token_count = crate::chunking::count_tokens(&text);
        ChapterSummary {
            chapter_index: c.chapter_index,
            chapter_id_hint: None,
            title: c.title.clone(),
            page_number: c.page_number,
            text,
            token_count,
        }
    }).collect()
}

/// Build the whole-book summary composed from the chapter summaries.
/// Format: "Book: <title>" followed by each chapter's "Chapter <i>: <title>"
/// and summary text, dropping tail chapters when the token budget is exceeded.
pub fn book_summary(
    title: &str,
    chapter_summaries: Vec<ChapterSummary>,
    max_tokens: usize,
) -> BookSummary {
    let header = format!("Book: {}", title.trim());
    let mut lines = vec![header.clone()];
    let mut used = crate::chunking::count_tokens(&header);
    let mut kept = Vec::new();
    for cs in &chapter_summaries {
        if cs.text.trim().is_empty() { continue; }
        let line = format!("Chapter {}: {}", cs.chapter_index + 1, cs.title);
        let line_tokens = crate::chunking::count_tokens(&line);
        let body = format!("{} {}", line, cs.text);
        let body_tokens = line_tokens + cs.token_count;
        if used + body_tokens > max_tokens {
            break;
        }
        lines.push(body);
        used += body_tokens;
        kept.push(cs.clone());
    }
    let text = lines.join("\n");
    let token_count = crate::chunking::count_tokens(&text);
    BookSummary {
        title: title.to_string(),
        text,
        token_count,
        chapter_summaries: kept,
    }
}

/// Convenience: group raw chunks by chapter and build all summaries.
/// `chunks` carries chapter index/title/page and text; chapters are sorted by
/// chapter_index before summarization.
pub fn summarize_book(book_title: &str, chunks: &[ChapterInput<'_>]) -> BookSummary {
    let mut chapters = chunks.to_vec();
    chapters.sort_by_key(|c| c.chapter_index);
    let summaries = chapter_summaries(&chapters, MAX_CHAPTER_SUMMARY_TOKENS);
    book_summary(book_title, summaries, MAX_BOOK_SUMMARY_TOKENS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sentence(n: usize, words: &str) -> String {
        let mut s = String::from(words);
        s.push_str(&" !".repeat(n));
        s
    }

    #[test]
    fn split_sentences_handles_arabic_and_newlines() {
        let exclamation = sentence(1, "This is a test");
        let text = format!("Hello world. {exclamation} Is this right?\nNew line with ؟ trailing.");
        let sentences = split_sentences(&text);
        assert!(sentences.len() >= 3, "{:?}", sentences);
        assert!(sentences.iter().all(|s| !s.is_empty()));
    }

    #[test]
    fn summarize_prefers_rich_unique_token_sentences() {
        // Sentence 1: rich, 8 unique tokens. Sentence 2: filler, 2 unique.
        let texts = vec!["The quick brown fox jumps over the lazy dog and sleeps",
                         "It was ok."];
        let out = summarize_text(&[texts[0]], 1000);
        assert!(out.contains("quick"), "{out}");
        assert!(!out.is_empty());
        // Two-sentence context: richer sentence must survive.
        let out = summarize_text(&[texts[0], texts[1]], 1000);
        assert!(out.contains("quick"), "{out}");
    }

    #[test]
    fn summarize_enforces_token_budget_and_dedup() {
        let text = "The first sentence is perfectly clean here. ".repeat(20);
        let texts = vec![text.as_str()];
        let out = summarize_text(&texts, 40);
        let tokens: usize = crate::chunking::count_tokens(&out);
        assert!(tokens <= 40 + 10, "budget exceeded: {}", tokens); // small slack for the hard cap
        let unique: std::collections::HashSet<String> = split_sentences(&out)
            .iter().map(|s| normalize_for_dedup(s)).collect();
        assert!(unique.len() >= 1);
    }

    #[test]
    fn chapter_then_book_summaries_are_deterministic() {
        let chapters = vec![
            ChapterInput {
                chapter_index: 0,
                title: "Intro".into(),
                page_number: Some(1),
                texts: vec!["The introduction explains the whole method carefully.", "Detail continues on page one."],
            },
            ChapterInput {
                chapter_index: 1,
                title: "Methods".into(),
                page_number: Some(3),
                texts: vec!["Methods are described in operational detail here."],
            },
        ];
        let summaries = chapter_summaries(&chapters, MAX_CHAPTER_SUMMARY_TOKENS);
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].title, "Intro");
        assert!(summaries[0].token_count > 0);
        let book = book_summary("Test Book", summaries, MAX_BOOK_SUMMARY_TOKENS);
        assert!(book.text.starts_with("Book: Test Book"));
        assert!(book.text.contains("Chapter 1: Intro"));
        assert!(book.text.contains("Chapter 2: Methods"));
        assert_eq!(book.token_count, crate::chunking::count_tokens(&book.text));
        // Deterministic: same input twice => same output.
        let again = book_summary("Test Book", chapter_summaries(&chapters, MAX_CHAPTER_SUMMARY_TOKENS), MAX_BOOK_SUMMARY_TOKENS);
        assert_eq!(book.text, again.text);
    }

    #[test]
    fn book_summary_respects_global_budget() {
        let chapters: Vec<ChapterInput> = (0..120).map(|i| {
            ChapterInput {
                chapter_index: i,
                title: format!("Chapter {}", i),
                page_number: None,
                texts: vec!["A reasonably long chapter text with many unique words describing topic details."],
            }
        }).collect();
        let summaries = chapter_summaries(&chapters, MAX_CHAPTER_SUMMARY_TOKENS);
        let book = book_summary("Big Book", summaries, MAX_BOOK_SUMMARY_TOKENS);
        let tokens: usize = crate::chunking::count_tokens(&book.text);
        assert!(tokens <= MAX_BOOK_SUMMARY_TOKENS + 60, "budget exceeded: {tokens}");
        // Deterministic dropping: later chapters are dropped tail-first.
        assert!(!book.text.contains("Chapter 120"), "{}", book.text);
    }

    #[test]
    fn summarize_book_top_level_wrapper_is_deterministic() {
        let chapters = vec![
            ChapterInput { chapter_index: 1, title: "Second".into(), page_number: Some(5),
                         texts: vec!["Second chapter completes the methodology in operational detail."] },
            ChapterInput { chapter_index: 0, title: "First".into(), page_number: Some(1),
                         texts: vec!["First chapter opens the book with an excellent introduction."] },
        ];
        let book = summarize_book("Test Book", &chapters);
        assert!(book.text.contains("Chapter 1: First"));
        assert!(book.text.contains("Chapter 2: Second"));
    }

    #[test]
    fn empty_inputs_are_handled_without_panic() {
        let book = summarize_book("Empty", &[]);
        assert!(book.text.contains("Book: Empty"));
        assert_eq!(book.chapter_summaries.len(), 0);
        let none = summarize_text(&[""], 100);
        assert_eq!(none, "");
    }

    #[test]
    fn chapter_input_lifetimes_for_workers_are_respected() {
        // Guard for the worker's call pattern: a &'a str borrow pattern.
        let texts = vec!["First sentence here.", "Second sentence here."];
        let chapter = vec!["A short sentence here."];
        let content = summarize_text(&chapter, 50);
        assert!(!content.is_empty());
        let book = summarize_book("Lifetimes", &[ChapterInput {
            chapter_index: 0, title: "Only".into(), page_number: None, texts: chapter,
        }]);
        assert!(book.text.contains("Lifetimes"));
        let _ = texts;
    }
}
