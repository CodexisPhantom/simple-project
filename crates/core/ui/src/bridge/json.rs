//! Looks at JSON without reading it into anything: whether it is JSON, how deep it goes, and what its
//! outermost object says of itself. Nothing is allocated, so that saying no costs nothing.

/// How deep arrays and objects may be inside each other.
pub const MAX_DEPTH: u32 = 32;

/// What a page must not say, or only truthfully: SixM knows it already.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Claims<'a> {
    /// The `resource` of the outermost object, as it is written.
    pub resource: Option<&'a [u8]>,
    /// Whether it has a `seq`.
    pub has_seq: bool,
}

/// Checks that `text` is one JSON value and nothing else. The error says why not.
pub(super) fn check(text: &[u8]) -> Result<Claims<'_>, &'static str> {
    if std::str::from_utf8(text).is_err() {
        return Err("not UTF-8");
    }
    Scanner::default().scan(text)
}

/// What may come next.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    Value,
    /// A value, or the end of the array that just began.
    FirstValue,
    Key,
    /// A key, or the end of the object that just began.
    FirstKey,
    /// A comma or the end of what is open.
    After,
    /// Nothing but space.
    End,
}

#[derive(Default)]
struct Scanner {
    depth: u32,
    /// One bit for each open level, the innermost last: set for an object.
    objects: u32,
}

impl Scanner {
    fn scan(mut self, text: &[u8]) -> Result<Claims<'_>, &'static str> {
        let mut claims = Claims::default();
        // What the value that comes next is of the outermost object.
        let mut key: &[u8] = b"";
        let mut next = Next::Value;
        let mut at = 0;
        while let Some(&byte) = text.get(at) {
            if matches!(byte, b' ' | b'\n' | b'\r' | b'\t') {
                at += 1;
                continue;
            }
            let start = at;
            next = match (next, byte) {
                (Next::Value | Next::FirstValue, b'{') => {
                    at += 1;
                    self.open(true)?;
                    Next::FirstKey
                }
                (Next::Value | Next::FirstValue, b'[') => {
                    at += 1;
                    self.open(false)?;
                    Next::FirstValue
                }
                (Next::FirstKey, b'}') | (Next::FirstValue, b']') => {
                    at += 1;
                    self.close()
                }
                (Next::Value | Next::FirstValue, _) => {
                    at = value(text, at)?;
                    if key == b"\"resource\"" {
                        claims.resource = Some(&text[start..at]);
                    }
                    self.after()
                }
                (Next::Key | Next::FirstKey, b'"') => {
                    at = string(text, at)?;
                    let name = &text[start..at];
                    at = space(text, at);
                    if text.get(at) != Some(&b':') {
                        return Err("a key without a value");
                    }
                    at += 1;
                    if self.depth == 1 {
                        // An escape can write any letter, and no honest page writes these so.
                        if name.contains(&b'\\') {
                            return Err("an escape in a key of the outermost object");
                        }
                        key = name;
                        claims.has_seq |= name == b"\"seq\"";
                        // An object or an array there is no name of a resource.
                        if name == b"\"resource\"" {
                            claims.resource = Some(b"");
                        }
                    }
                    Next::Value
                }
                (Next::After, b',') => {
                    at += 1;
                    key = b"";
                    if self.is_object() {
                        Next::Key
                    } else {
                        Next::Value
                    }
                }
                (Next::After, b'}') if self.is_object() => {
                    at += 1;
                    self.close()
                }
                (Next::After, b']') if !self.is_object() => {
                    at += 1;
                    self.close()
                }
                _ => return Err("not JSON"),
            };
            if self.depth > 1 {
                key = b"";
            }
        }
        if next == Next::End {
            Ok(claims)
        } else {
            Err("cut off")
        }
    }

    fn is_object(&self) -> bool {
        self.objects & 1 == 1
    }

    fn open(&mut self, is_object: bool) -> Result<(), &'static str> {
        if self.depth == MAX_DEPTH {
            return Err("deeper than 32 levels");
        }
        self.depth += 1;
        self.objects = self.objects << 1 | u32::from(is_object);
        Ok(())
    }

    fn close(&mut self) -> Next {
        self.depth -= 1;
        self.objects >>= 1;
        self.after()
    }

    fn after(&self) -> Next {
        if self.depth == 0 {
            Next::End
        } else {
            Next::After
        }
    }
}

fn space(text: &[u8], mut at: usize) -> usize {
    while matches!(text.get(at), Some(b' ' | b'\n' | b'\r' | b'\t')) {
        at += 1;
    }
    at
}

/// The end of the string, number or word that begins at `at`.
fn value(text: &[u8], at: usize) -> Result<usize, &'static str> {
    match text[at] {
        b'"' => string(text, at),
        b'-' | b'0'..=b'9' => number(text, at),
        _ => {
            let words: [&[u8]; 3] = [b"true", b"false", b"null"];
            let word = words.iter().find(|word| text[at..].starts_with(word));
            // `NaN` and `Infinity` end here, too.
            word.map(|word| at + word.len()).ok_or("not JSON")
        }
    }
}

fn string(text: &[u8], start: usize) -> Result<usize, &'static str> {
    let mut at = start + 1;
    loop {
        match text.get(at) {
            Some(b'"') => return Ok(at + 1),
            Some(b'\\') => match text.get(at + 1) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => at += 2,
                Some(b'u') => {
                    let digits = text.get(at + 2..at + 6);
                    if !digits.is_some_and(|it| it.iter().all(u8::is_ascii_hexdigit)) {
                        return Err("an escape that is none");
                    }
                    at += 6;
                }
                _ => return Err("an escape that is none"),
            },
            Some(0..0x20) => return Err("a control character in a string"),
            Some(_) => at += 1,
            None => return Err("cut off"),
        }
    }
}

fn number(text: &[u8], start: usize) -> Result<usize, &'static str> {
    let digits = |from: usize| {
        let count = text[from..].iter().take_while(|it| it.is_ascii_digit());
        let count = count.count();
        if count == 0 {
            Err("a number that is none")
        } else {
            Ok(from + count)
        }
    };
    let whole = start + usize::from(text[start] == b'-');
    let mut at = digits(whole)?;
    if text[whole] == b'0' && at > whole + 1 {
        return Err("a number that is none");
    }
    if text.get(at) == Some(&b'.') {
        at = digits(at + 1)?;
    }
    if let Some(b'e' | b'E') = text.get(at) {
        let sign = usize::from(matches!(text.get(at + 1), Some(b'+' | b'-')));
        at = digits(at + 1 + sign)?;
    }
    Ok(at)
}

#[cfg(test)]
mod tests {
    use super::{Claims, check};

    #[test]
    fn takes_what_json_is() {
        let deep = "[".repeat(32) + &"]".repeat(32);
        for text in [
            "null",
            " true ",
            "-0.5e+10",
            "0",
            "\"\"",
            "\"\\u00e9 \\n \\\"\"",
            "[]",
            "{}",
            "[1, 2, [3], {\"a\": {}}]",
            "{\"a\": 1, \"b\": [true, false]}",
            "\"é\"",
            &deep,
        ] {
            assert_eq!(check(text.as_bytes()), Ok(Claims::default()), "{text}");
            assert!(
                serde_json::from_str::<serde_json::Value>(text).is_ok(),
                "{text}"
            );
        }
    }

    #[test]
    fn refuses_what_it_is_not() {
        let deep = "[".repeat(33) + &"]".repeat(33);
        for text in [
            "",
            " ",
            "NaN",
            "Infinity",
            "-Infinity",
            "[NaN]",
            "{\"a\": NaN}",
            "01",
            "1.",
            "-",
            "1e",
            ".5",
            "+1",
            "tru",
            "truefalse",
            "1 2",
            "[1,]",
            "[,1]",
            "{\"a\"}",
            "{\"a\":}",
            "{a: 1}",
            "{\"a\": 1,}",
            "[1}",
            "{\"a\": 1]",
            "[",
            "{\"a\": 1",
            "\"",
            "\"\\x\"",
            "\"\\u12g4\"",
            "\"\n\"",
            "]",
            "[] []",
            "'a'",
            &deep,
        ] {
            assert!(check(text.as_bytes()).is_err(), "{text}");
        }
        assert!(check(b"\"\xff\"").is_err());
        assert_eq!(check(deep.as_bytes()), Err("deeper than 32 levels"));
    }

    #[test]
    fn finds_what_the_outermost_object_says_of_itself() {
        let claims = |text: &'static str| check(text.as_bytes()).expect(text);
        let resource = |text| claims(text).resource;
        assert_eq!(resource("{\"resource\": \"hud\"}"), Some(&b"\"hud\""[..]));
        assert_eq!(resource("{\"resource\": 5, \"b\": 1}"), Some(&b"5"[..]));
        assert_eq!(resource("{\"resource\": [\"hud\"]}"), Some(&b""[..]));
        assert_eq!(resource("{\"a\": {\"resource\": 5}}"), None);
        assert_eq!(resource("{\"a\": \"resource\", \"b\": 5}"), None);
        assert_eq!(resource("[\"resource\", 5]"), None);
        assert!(claims("{\"a\": [], \"seq\": 1}").has_seq);
        assert!(!claims("{\"a\": {\"seq\": 1}}").has_seq);
        assert!(check(b"{\"\\u0073eq\": 1}").is_err());
    }

    /// What this takes, a parser takes, and the other way round.
    #[test]
    fn agrees_with_a_parser() {
        let pieces = [
            "{", "}", "[", "]", ",", ":", "\"a\"", "1", "-", "0", ".", "e", "null", " ",
        ];
        let mut state = 7_u32;
        let mut taken = 0;
        for _ in 0..200_000 {
            let mut text = String::new();
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            for index in 0..state >> 29 {
                state = state
                    .wrapping_mul(1_664_525)
                    .wrapping_add(1_013_904_223 + index);
                text.push_str(pieces[(state >> 16) as usize % pieces.len()]);
            }
            let parsed = serde_json::from_str::<serde::de::IgnoredAny>(&text).is_ok();
            assert_eq!(check(text.as_bytes()).is_ok(), parsed, "{text}");
            taken += u32::from(parsed);
        }
        assert!(taken > 1_000, "{taken}");
    }
}
