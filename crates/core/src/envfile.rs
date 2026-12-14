use std::collections::HashMap;

use crate::validate_env;

pub const REFERENCE_PREFIX: &str = "keyp://";

#[derive(Debug, PartialEq, Eq)]
pub struct Var {
    pub key: String,
    pub value: String,
    pub first_line: usize,
    pub last_line: usize,
}

pub fn reference(value: &str) -> Option<&str> {
    value.strip_prefix(REFERENCE_PREFIX)
}

const BOM: char = '\u{feff}';

struct Found {
    var: Var,
    /// Byte offset of the value in its first line.
    start: usize,
    /// What follows the value on its last line: spacing and a comment.
    rest: String,
}

pub fn parse(text: &str) -> Vec<Var> {
    let text = text.strip_prefix(BOM).unwrap_or(text);
    scan(text).into_iter().map(|found| found.var).collect()
}

fn content(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

fn scan(text: &str) -> Vec<Found> {
    let lines: Vec<&str> = text.split_inclusive('\n').map(content).collect();
    let mut found = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let first_line = index;
        index += 1;
        let line = lines[first_line];
        let assignment = line.trim_start();
        if assignment.starts_with('#') {
            continue;
        }
        let assignment = match assignment.strip_prefix("export") {
            Some(exported) if exported.starts_with([' ', '\t']) => exported,
            _ => assignment,
        };
        let Some((key, raw)) = assignment.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if validate_env(key).is_err() {
            continue;
        }
        let after_equals = line.len() - raw.len();
        let (value, start, rest, extra_lines) = match quoted(raw.trim_start(), &lines[index..]) {
            Some((value, rest, extra_lines)) => (
                value,
                line.len() - raw.trim_start().len(),
                rest,
                extra_lines,
            ),
            None => {
                let comment = raw
                    .match_indices('#')
                    .map(|(at, _)| at)
                    .find(|&at| raw[..at].ends_with(char::is_whitespace));
                let value = raw[..comment.unwrap_or(raw.len())].trim();
                let skipped = if value.is_empty() {
                    0
                } else {
                    raw.len() - raw.trim_start().len()
                };
                let rest = raw[skipped + value.len()..].to_owned();
                (value.to_owned(), after_equals + skipped, rest, 0)
            }
        };
        index += extra_lines;
        found.push(Found {
            var: Var {
                key: key.to_owned(),
                value,
                first_line,
                last_line: first_line + extra_lines,
            },
            start,
            rest,
        });
    }
    found
}

/// Reads a quoted value that starts at `raw` and may continue on the `following` lines, returning
/// it with what follows the closing quote and the number of extra lines used. `None` means the
/// text is to be taken literally: no quote, no closing quote, or more than a comment after it.
fn quoted(raw: &str, following: &[&str]) -> Option<(String, String, usize)> {
    let quote = raw.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let mut body = raw[1..].to_owned();
    let mut following = following.iter();
    let mut extra_lines = 0;
    loop {
        if let Some((value, rest)) = unquote(&body, quote) {
            let comment = rest.trim_start();
            return (comment.is_empty() || comment.starts_with('#'))
                .then(|| (value, rest.to_owned(), extra_lines));
        }
        body.push('\n');
        body.push_str(following.next()?);
        extra_lines += 1;
    }
}

/// The value up to the closing quote, and the text after that quote.
fn unquote(body: &str, quote: char) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == quote {
            return Some((value, chars.as_str()));
        }
        if c == '\\' && quote == '"' {
            match chars.next()? {
                'n' => value.push('\n'),
                escaped @ ('"' | '\\') => value.push(escaped),
                other => value.extend(['\\', other]),
            }
        } else {
            value.push(c);
        }
    }
    None
}

/// Replaces the values of the variables that start on the given lines. Every other byte, including
/// comments, line endings and a byte order mark, stays as it was.
pub fn rewrite(text: &str, replacements: &HashMap<usize, String>) -> String {
    let body = text.strip_prefix(BOM).unwrap_or(text);
    let mut output = text[..text.len() - body.len()].to_owned();
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let found = scan(body);
    let mut index = 0;
    while index < lines.len() {
        let replaced = found
            .iter()
            .find(|found| found.var.first_line == index)
            .and_then(|found| Some((found, replacements.get(&index)?)));
        match replaced {
            Some((found, value)) => {
                let last = lines[found.var.last_line];
                let ending = &last[content(last).len()..];
                output.push_str(&lines[index][..found.start]);
                output.push_str(value);
                output.push_str(&found.rest);
                output.push_str(ending);
                index = found.var.last_line + 1;
            }
            None => {
                output.push_str(lines[index]);
                index += 1;
            }
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(text: &str) -> Vec<(String, String)> {
        parse(text).into_iter().map(|v| (v.key, v.value)).collect()
    }

    #[test]
    fn parses_quotes_exports_comments_and_multiline_values() {
        let text = "# c\nexport A=1 # note\nB=\"x\\ny\"\nC='a # b'\nD=\"l1\nl2\"\nnot a var\nE=\n";
        let expected = [
            ("A", "1"),
            ("B", "x\ny"),
            ("C", "a # b"),
            ("D", "l1\nl2"),
            ("E", ""),
        ];
        assert_eq!(
            pairs(text),
            expected.map(|(k, v)| (k.to_owned(), v.to_owned()))
        );
    }

    fn vars(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn a_stray_quote_does_not_swallow_other_variables() {
        assert_eq!(
            pairs("A=\"oops\nB=2\n"),
            vars(&[("A", "\"oops"), ("B", "2")])
        );
        assert_eq!(
            pairs("A=\"oops\nB=\"x\"\n"),
            vars(&[("A", "\"oops"), ("B", "x")])
        );
        assert_eq!(pairs("A=\"a\"b\n"), vars(&[("A", "\"a\"b")]));
    }

    #[test]
    fn comments_need_whitespace_before_the_hash() {
        let text = "A= # none\nB=#x\nC=a#b\t# c\nexport\tD=\"d\"# e\n";
        assert_eq!(
            pairs(text),
            vars(&[("A", ""), ("B", "#x"), ("C", "a#b"), ("D", "d")])
        );
    }

    #[test]
    fn a_byte_order_mark_does_not_hide_the_first_variable() {
        assert_eq!(pairs("\u{feff}A=1\r\nB=2"), vars(&[("A", "1"), ("B", "2")]));
    }

    #[test]
    fn rewrites_only_the_requested_values() {
        let text = "# keys\nexport A=\"l1\nl2\"\nB=2\n";
        let replacements = HashMap::from([(1, "keyp://a".to_owned())]);
        assert_eq!(
            rewrite(text, &replacements),
            "# keys\nexport A=keyp://a\nB=2\n"
        );
        assert_eq!(reference("keyp://a"), Some("a"));
    }

    #[test]
    fn rewriting_keeps_line_endings_comments_and_the_byte_order_mark() {
        let text = "\u{feff}A = 'x' # first\r\n\r\n  B=\"l1\r\nl2\"\r\nC=3\n D=4 # last";
        let replacements = HashMap::from([
            (0, "keyp://a".to_owned()),
            (2, "keyp://b".to_owned()),
            (5, "keyp://d".to_owned()),
        ]);
        assert_eq!(
            rewrite(text, &replacements),
            "\u{feff}A = keyp://a # first\r\n\r\n  B=keyp://b\r\nC=3\n D=keyp://d # last"
        );
        assert_eq!(rewrite(text, &HashMap::new()), text);
    }
}
