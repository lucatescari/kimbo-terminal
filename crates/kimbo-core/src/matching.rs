//! Which things a search finds, and in which order.

/// What a thing can be found by.
#[derive(Clone, Copy, Debug)]
pub struct Findable<'a> {
    pub title: &'a str,
    /// Words people use for it that it does not show.
    pub words: &'a [&'a str],
    /// The names of what it is in.
    pub path: &'a [&'a str],
    pub about: &'a str,
}

/// How well `query` fits `thing`; 0 when it does not. Each word of the
/// query must start a word of the thing. The title counts most, then the
/// extra words, the path and the description. A title that is the query
/// comes before all others.
pub fn relevance(query: &str, thing: &Findable) -> u32 {
    let wanted = words_of(query);
    if wanted.is_empty() {
        return 0;
    }
    let title = words_of(thing.title);
    let places = [
        (8, title.clone()),
        (6, thing.words.iter().flat_map(|w| words_of(w)).collect()),
        (3, thing.path.iter().flat_map(|p| words_of(p)).collect()),
        (1, words_of(thing.about)),
    ];
    let mut total = 0;
    for word in &wanted {
        let best = places
            .iter()
            .find(|(_, words)| words.iter().any(|w| w.starts_with(word)));
        match best {
            Some((weight, _)) => total += weight,
            None => return 0,
        }
    }
    if title == wanted {
        total + 100
    } else {
        total
    }
}

fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The indices of `scores` above 0, best first; equal scores keep their
/// input order.
pub fn rank(scores: &[u32]) -> Vec<usize> {
    let mut hits: Vec<usize> = (0..scores.len()).filter(|&i| scores[i] > 0).collect();
    hits.sort_by(|&a, &b| scores[b].cmp(&scores[a]));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOUND: Findable = Findable {
        title: "Play sound on bell",
        words: &["mute", "beep"],
        path: &["General", "Notifications"],
        about: "When a character is received.",
    };

    #[test]
    fn every_word_has_to_start_a_word() {
        for query in [
            "sound",
            "BELL sound",
            "so be",
            "mute",
            "general bell",
            "receiv",
        ] {
            assert!(relevance(query, &SOUND) > 0, "{query}");
        }
        for query in ["", "  ", "⌘", "ound", "sound off", "belle"] {
            assert_eq!(relevance(query, &SOUND), 0, "{query}");
        }
    }

    #[test]
    fn the_title_counts_most() {
        let of = |query| relevance(query, &SOUND);
        assert!(of("play sound on bell") > of("play sound on"));
        assert!(of("sound") > of("mute"));
        assert!(of("mute") > of("general"));
        assert!(of("general") > of("character"));
    }

    #[test]
    fn the_best_come_first_and_ties_keep_their_order() {
        assert_eq!(rank(&[0, 20, 80, 0, 20, 80]), [2, 5, 1, 4]);
        assert_eq!(rank(&[0, 0]), [0usize; 0]);
    }
}
