//! Search ranking for the command palette and settings.

/// Scores `text` against a query of space-separated words, all of which must match. Higher is better.
///
/// A word matches as a word prefix, a substring, or (three letters and up) scattered letters that start at a word.
/// `query` and `text` are compared case-insensitively.
pub fn score(query: &str, text: &str) -> Option<i32> {
    let text = text.to_lowercase();
    query.split_whitespace().map(|word| word_score(&word.to_lowercase(), &text)).sum()
}

/// Scores a title plus weaker secondary text. A hit in the title beats one in the secondary text, and scattered letters
/// in the title count least.
pub fn score_with(query: &str, title: &str, secondary: &str) -> Option<i32> {
    let in_title = score(query, title);
    let lower = title.to_lowercase();
    if query.split_whitespace().all(|word| lower.contains(&word.to_lowercase())) {
        return in_title.map(|score| score + 1000);
    }
    let both = format!("{title} {secondary}").to_lowercase();
    query
        .split_whitespace()
        .map(|word| {
            let word = word.to_lowercase();
            both.find(&word).map(|at| if starts_word(&both, at) { 60 } else { 20 })
        })
        .sum::<Option<i32>>()
        .or(in_title.map(|score| score - 100))
}

/// Which bytes of `text` a query found, for showing why something is in a list. In order, and apart from each other.
pub fn matches(query: &str, text: &str) -> Vec<std::ops::Range<usize>> {
    let lower = text.to_lowercase();
    // A few letters take another number of bytes as capitals, and then places in one are none in the other.
    if lower.len() != text.len()
        || !lower.char_indices().map(|(at, _)| at).eq(text.char_indices().map(|(at, _)| at))
    {
        return Vec::new();
    }
    let mut hit = vec![false; text.len()];
    for word in query.split_whitespace().map(str::to_lowercase) {
        let places = lower.match_indices(&word).map(|(at, _)| at);
        // The same place as `word_score` prefers.
        match places.min_by_key(|at| (*at != 0 && !starts_word(&lower, *at), *at)) {
            Some(at) => hit[at..at + word.len()].fill(true),
            None => {
                let mut chars = lower.char_indices();
                let mut has_begun = false;
                for wanted in word.chars() {
                    let found = chars.find(|(at, c)| *c == wanted && (has_begun || starts_word(&lower, *at)));
                    let Some((at, c)) = found else { break };
                    hit[at..at + c.len_utf8()].fill(true);
                    has_begun = true;
                }
            }
        }
    }
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for at in (0..hit.len()).filter(|at| hit[*at]) {
        match ranges.last_mut() {
            Some(last) if last.end == at => last.end += 1,
            _ => ranges.push(at..at + 1),
        }
    }
    ranges
}

fn starts_word(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric())
}

fn word_score(word: &str, text: &str) -> Option<i32> {
    let length_penalty = (text.len() / 8).min(20) as i32;
    if text == word {
        return Some(200);
    }
    let mut best = None;
    for (at, _) in text.match_indices(word) {
        let points = match (at, starts_word(text, at)) {
            (0, _) => 120,
            (_, true) => 100,
            _ => 50,
        };
        best = best.max(Some(points - length_penalty));
    }
    if best.is_some() || word.chars().count() < 3 {
        return best;
    }
    // With more gaps than this, any long text has the letters somewhere.
    const GAPS: u32 = 2;
    let mut gaps = 0;
    let mut points = 30 - length_penalty;
    let mut previous: Option<usize> = None;
    let mut chars = text.char_indices();
    for wanted in word.chars() {
        let (at, _) = chars.find(|(at, c)| *c == wanted && (previous.is_some() || starts_word(text, *at)))?;
        points -= match previous {
            Some(p) if at == p + 1 || starts_word(text, at) => 0,
            Some(_) => {
                gaps += 1;
                6
            }
            None => 0,
        };
        previous = Some(at);
    }
    (points > 0 && gaps <= GAPS).then_some(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_prefixes_over_substrings_over_scattered() {
        let rank = |q, t| score(q, t).unwrap_or(i32::MIN);
        assert!(rank("lay", "Layer height") > rank("lay", "First layer height"));
        assert!(rank("lay", "First layer height") > rank("lay", "Display"));
        assert!(rank("inf den", "Sparse infill density") > 0);
        assert!(score("sih", "Sparse infill hollow").is_some());
        assert_eq!(score("xyz", "Layer height"), None);
        assert_eq!(score("layer foo", "Layer height"), None);
        assert_eq!(score("arrange", "Ramming and flushing: Extruder change"), None);
    }

    #[test]
    fn matches_are_where_the_words_are() {
        let found = |q, t: &str| matches(q, t).into_iter().map(|r| t[r].to_owned()).collect::<Vec<_>>();
        assert_eq!(found("inf den", "Sparse infill density"), ["inf", "den"]);
        assert_eq!(found("lay", "Display layers"), ["lay"]);
        assert_eq!(matches("lay", "Display layers").first(), Some(&(8..11)), "words are preferred");
        assert_eq!(found("sih", "Sparse infill hollow"), ["S", "i", "h"]);
        assert_eq!(found("größe", "Größe"), ["Größe"]);
        assert!(found("", "Layer").is_empty() && matches("i", "İx").is_empty());
    }

    #[test]
    fn title_beats_secondary() {
        let title = score_with("seam", "Seam position", "");
        let secondary = score_with("seam", "Wipe", "hides the seam");
        assert!(title > secondary && secondary.is_some());
        let scattered = score_with("place on face", "Use filament PLA Bronce", "Polymaker");
        assert!(secondary > scattered && scattered.is_some());
    }
}
