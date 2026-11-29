/// How well `query` fits `text`, higher is better: its letters all appear in `text` in order, and letters that
/// start a word or follow the letter before them count for more. `None` when a letter is missing.
pub fn score(query: &str, text: &str) -> Option<u32> {
    let text: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
    let (mut from, mut last, mut score) = (0, None, 0);
    for wanted in query.chars().filter(|letter| !letter.is_whitespace()).flat_map(char::to_lowercase) {
        let at = (from..text.len()).find(|at| text[*at] == wanted)?;
        let starts_word = at == 0 || !text[at - 1].is_alphanumeric();
        let follows = last.is_some_and(|last| last + 1 == at);
        score += 1 + if starts_word { 8 } else { 0 } + if follows { 4 } else { 0 };
        (from, last) = (at + 1, Some(at));
    }
    Some(score)
}
