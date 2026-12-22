//! The words of a Luau script with their lines, as far as [`lint`](super::lint) needs them.
//!
//! It is no parser. Comments are gone, strings keep their text, and what is inside the braces of an
//! interpolated string is code like any other. A script that Luau cannot read gives some tokens too:
//! saying what is wrong with it is up to Luau.

/// One word, string or sign.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Token<'a> {
    /// A name or a keyword.
    Name(&'a str),
    /// The text of a string that has no escapes in it.
    Text(&'a str),
    /// A string whose text is not known here.
    Unclear,
    /// Any other character. A number is one or more of them.
    Sign(u8),
}

/// The tokens of `source`, each with its line, the first of which is 1.
pub(super) fn tokens(source: &str) -> Vec<(u32, Token<'_>)> {
    let mut reader = Reader {
        source,
        at: 0,
        line: 1,
        found: Vec::new(),
        interpolated: Vec::new(),
    };
    while reader.step() {}
    reader.found
}

struct Reader<'a> {
    source: &'a str,
    at: usize,
    line: u32,
    found: Vec<(u32, Token<'a>)>,
    /// The open braces of each interpolated string that is around the code here.
    interpolated: Vec<u32>,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a [u8] {
        &self.source.as_bytes()[self.at..]
    }

    /// Goes on by `bytes`, and counts the lines in them.
    fn skip(&mut self, bytes: usize) {
        let skipped = &self.rest()[..bytes];
        let lines = skipped.iter().filter(|&&byte| byte == b'\n').count();
        self.line = self
            .line
            .saturating_add(u32::try_from(lines).unwrap_or(u32::MAX));
        self.at += bytes;
    }

    /// The next `bytes` as text. A string ends at an ASCII character, so they always are.
    fn text(&self, from: usize, bytes: usize) -> &'a str {
        self.source.get(from..from + bytes).unwrap_or_default()
    }

    /// Reads one token or some space. False at the end.
    fn step(&mut self) -> bool {
        let rest = self.rest();
        let Some(&first) = rest.first() else {
            return false;
        };
        let line = self.line;
        match first {
            b'-' if rest.starts_with(b"--") => {
                self.skip(2);
                if self.long_text().is_none() {
                    let rest = self.rest();
                    let end = rest.iter().position(|&byte| byte == b'\n');
                    self.skip(end.unwrap_or(rest.len()));
                }
            }
            b'[' => {
                let token = self.long_text().map(Token::Text);
                if token.is_none() {
                    self.skip(1);
                }
                self.found.push((line, token.unwrap_or(Token::Sign(first))));
            }
            b'"' | b'\'' => {
                self.skip(1);
                let token = self.quoted(first);
                self.found.push((line, token));
            }
            b'`' => {
                self.skip(1);
                self.found.push((line, Token::Unclear));
                self.interpolation();
            }
            b'}' if self.interpolated.last() == Some(&0) => {
                self.interpolated.pop();
                self.skip(1);
                self.interpolation();
            }
            b'_' | b'a'..=b'z' | b'A'..=b'Z' => {
                let is_part = |byte: &u8| *byte == b'_' || byte.is_ascii_alphanumeric();
                let end = rest.iter().position(|byte| !is_part(byte));
                let bytes = end.unwrap_or(rest.len());
                let name = Token::Name(self.text(self.at, bytes));
                self.found.push((line, name));
                self.skip(bytes);
            }
            _ => {
                if let Some(open) = self.interpolated.last_mut() {
                    match first {
                        b'{' => *open += 1,
                        b'}' => *open -= 1,
                        _ => {}
                    }
                }
                // Digits go in one step, so that `0xDELETE` or `1e5` has no name in it.
                let is_number = |byte: &u8| *byte == b'_' || byte.is_ascii_alphanumeric();
                let bytes = if first.is_ascii_digit() {
                    let end = rest.iter().position(|byte| !is_number(byte));
                    end.unwrap_or(rest.len())
                } else {
                    1
                };
                if !first.is_ascii_whitespace() {
                    self.found.push((line, Token::Sign(first)));
                }
                self.skip(bytes);
            }
        }
        true
    }

    /// Reads `[[…]]` or `[==[…]==]`, if one starts here.
    fn long_text(&mut self) -> Option<&'a str> {
        let rest = self.rest();
        let level = rest.strip_prefix(b"[")?;
        let level = level.iter().take_while(|&&byte| byte == b'=').count();
        if rest.get(level + 1) != Some(&b'[') {
            return None;
        }
        let from = level + 2;
        let end = [b"]", "=".repeat(level).as_bytes(), b"]"].concat();
        let mut windows = rest[from..].windows(end.len());
        let bytes = windows.position(|it| it == end);
        let bytes = bytes.unwrap_or(rest.len() - from);
        let text = self.text(self.at + from, bytes);
        self.skip((from + bytes + end.len()).min(rest.len()));
        Some(text)
    }

    /// Reads up to the `quote` that ends a string, or to the end of the line.
    fn quoted(&mut self, quote: u8) -> Token<'a> {
        let rest = self.rest();
        let from = self.at;
        let mut bytes = 0;
        let mut is_plain = true;
        while let Some(&byte) = rest.get(bytes) {
            match byte {
                b'\\' => {
                    is_plain = false;
                    bytes += 1;
                }
                b'\n' => break,
                _ if byte == quote => break,
                _ => {}
            }
            bytes += 1;
        }
        let bytes = bytes.min(rest.len());
        self.skip((bytes + 1).min(rest.len()));
        if is_plain {
            Token::Text(self.text(from, bytes))
        } else {
            Token::Unclear
        }
    }

    /// Reads on in an interpolated string, to its end or to the next brace in it.
    fn interpolation(&mut self) {
        let rest = self.rest();
        let mut bytes = 0;
        while let Some(&byte) = rest.get(bytes) {
            bytes += 1;
            match byte {
                b'\\' => bytes += 1,
                b'`' => break,
                b'{' => {
                    self.interpolated.push(0);
                    break;
                }
                _ => {}
            }
        }
        self.skip(bytes.min(rest.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::Token::{self, Name, Sign, Text, Unclear};
    use super::tokens;

    fn words(source: &str) -> Vec<Token<'_>> {
        tokens(source).into_iter().map(|(_, token)| token).collect()
    }

    #[test]
    fn comments_are_not_code() {
        let source = "a -- Stop()\n--[[ Stop()\n]] b --[==[ ]] Stop() ]==] c";
        assert_eq!(
            tokens(source),
            [(1, Name("a")), (3, Name("b")), (3, Name("c"))]
        );
    }

    #[test]
    fn strings_keep_their_text() {
        assert_eq!(
            words(r#"f("a:b") g'c' h[[d]] "e\n""#),
            [
                Name("f"),
                Sign(b'('),
                Text("a:b"),
                Sign(b')'),
                Name("g"),
                Text("c"),
                Name("h"),
                Text("d"),
                Unclear
            ]
        );
        assert_eq!(
            words("t[1]"),
            [Name("t"), Sign(b'['), Sign(b'1'), Sign(b']')]
        );
    }

    #[test]
    fn an_interpolated_string_has_code_in_it() {
        assert_eq!(
            words("`a {f({ 1 })} Stop() {`{b}`}` c"),
            [
                Unclear,
                Name("f"),
                Sign(b'('),
                Sign(b'{'),
                Sign(b'1'),
                Sign(b'}'),
                Sign(b')'),
                Unclear,
                Name("b"),
                Name("c")
            ]
        );
    }

    #[test]
    fn numbers_have_no_names_in_them() {
        assert_eq!(words("0xDEAD 1e5"), [Sign(b'0'), Sign(b'1')]);
    }

    #[test]
    fn a_broken_script_ends() {
        for source in [
            "\"", "'\\", "`", "`{", "`\\", "[[", "--[[", "[=", "é\"é", "}",
        ] {
            let _ = tokens(source);
        }
    }
}
