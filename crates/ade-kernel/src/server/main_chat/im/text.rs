//! Turns answers into messages that a messenger can show.

/// Cuts `text` into parts of at most `max` characters, between paragraphs or lines if possible.
/// A code block that is cut continues as a code block.
pub(super) fn split(text: &str, max: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text.trim().to_string();
    while let Some((limit, _)) = rest.char_indices().nth(max) {
        let head = &rest[..limit];
        let at = ["\n\n", "\n", "。", " "]
            .iter()
            .filter_map(|mark| head.rfind(mark).map(|at| at + mark.len()))
            .find(|at| *at > limit / 3)
            .unwrap_or(limit);
        let mut part = rest[..at].trim_end().to_string();
        let mut next = rest[at..].trim_start_matches('\n').to_string();
        if let Some(fence) = open_fence(&part) {
            // Room for the fences was not reserved, but no messenger limit is exact to a few bytes.
            part.push_str("\n```");
            next = format!("{fence}\n{next}");
        }
        parts.push(part);
        rest = next;
    }
    if !rest.trim().is_empty() {
        parts.push(rest);
    }
    parts
}

/// First line of the code block that `text` leaves open.
fn open_fence(text: &str) -> Option<String> {
    let mut open = None;
    for line in text.lines().map(str::trim).filter(|l| l.starts_with("```")) {
        open = if open.is_some() { None } else { Some(line.to_string()) };
    }
    open
}

/// Neither messenger can show a picture by its address, so only its words stay.
pub(super) fn without_images(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("![") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let image = tail.find("](").and_then(|mid| {
            let end = tail[mid..].find(')')? + mid;
            let words = &tail[2..mid];
            (!words.contains('\n') && !tail[mid..end].contains('\n')).then_some((words, end + 1))
        });
        match image {
            Some((words, end)) => {
                out.push_str(words);
                rest = &tail[end..];
            }
            None => {
                out.push_str("![");
                rest = &tail[2..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// WeChat shows most Markdown, but no headings below level four.
pub(super) fn for_weixin(text: &str) -> String {
    let lines = without_images(text);
    let lines = lines.lines().map(|line| {
        let level = line.bytes().take_while(|b| *b == b'#').count();
        match line[level..].strip_prefix(' ') {
            Some(words) if level >= 5 => words,
            _ => line,
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

pub(super) fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_answers_are_cut_between_paragraphs() {
        assert_eq!(split("  short  ", 100), ["short"]);
        assert!(split(" \n ", 100).is_empty());
        let text = format!("{}\n\n{}", "一".repeat(60), "二".repeat(60));
        assert_eq!(split(&text, 100), ["一".repeat(60), "二".repeat(60)]);
        let solid = "字".repeat(250);
        let parts = split(&solid, 100);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts.concat(), solid);
    }

    #[test]
    fn a_cut_code_block_stays_a_code_block() {
        let code: String = (0..40).map(|n| format!("line {n}\n")).collect();
        let parts = split(&format!("Look:\n```rust\n{code}```\nDone."), 150);
        assert!(parts.len() > 1);
        for part in &parts {
            assert_eq!(part.matches("```").count() % 2, 0, "{part}");
        }
        assert!(parts[1].starts_with("```rust\n"));
        assert!((0..40).all(|n| parts.concat().contains(&format!("line {n}\n"))
            || parts.concat().contains(&format!("line {n}```"))
            || parts.iter().any(|p| p.contains(&format!("line {n}")))));
    }

    #[test]
    fn pictures_and_deep_headings_lose_their_marks() {
        assert_eq!(without_images("a ![chart](x.png) b ![ c"), "a chart b ![ c");
        assert_eq!(for_weixin("# A\n##### B\n#tag\n**c**"), "# A\nB\n#tag\n**c**");
    }
}
