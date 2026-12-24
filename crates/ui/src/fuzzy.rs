//! Search ranking for the command palette and settings.

/// Scores `text` against a query of space-separated words, all of which must match. Higher is better.
///
/// A word matches as a word prefix, a substring, or (three letters and up) scattered letters that start at a word.
/// `query` and `text` are compared case-insensitively.
pub fn score(query: &str, text: &str) -> Option<i32> {
    let text = text.to_lowercase();
    query.split_whitespace().map(|word| word_score(&word.to_lowercase(), &text)).sum()
}

/// Scores a title plus weaker secondary text. A hit in the title always beats one in the secondary text.
pub fn score_with(query: &str, title: &str, secondary: &str) -> Option<i32> {
    if let Some(score) = score(query, title) {
        return Some(score + 1000);
    }
    let both = format!("{title} {secondary}").to_lowercase();
    query
        .split_whitespace()
        .map(|word| {
            let word = word.to_lowercase();
            both.find(&word).map(|at| if starts_word(&both, at) { 60 } else { 20 })
        })
        .sum()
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
    let mut points = 30 - length_penalty;
    let mut previous: Option<usize> = None;
    let mut chars = text.char_indices();
    for wanted in word.chars() {
        let (at, _) = chars.find(|(at, c)| *c == wanted && (previous.is_some() || starts_word(text, *at)))?;
        points -= match previous {
            Some(p) if at == p + 1 || starts_word(text, at) => 0,
            Some(_) => 6,
            None => 0,
        };
        previous = Some(at);
    }
    (points > 0).then_some(points)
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
    }

    #[test]
    fn title_beats_secondary() {
        let title = score_with("seam", "Seam position", "");
        let secondary = score_with("seam", "Wipe", "hides the seam");
        assert!(title > secondary && secondary.is_some());
    }
}
