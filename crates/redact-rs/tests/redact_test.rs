use redact_rs::{MASK, Redactor, TooShort};

// What a service sees of the crate: secrets given, text and pieces of output
// put through, and what comes out compared with a slow search that is easy to
// believe.

fn redactor(values: &[&str]) -> Redactor {
    Redactor::new(values).unwrap()
}

#[test]
fn values_are_hidden_and_the_rest_stays() {
    let r = redactor(&["s3cret", "s3cret-longer", ""]);
    assert_eq!(
        r.text("about s3cret-longer and s3cret"),
        "about *** and ***"
    );
    assert_eq!(r.text("nothing here: s3cre"), "nothing here: s3cre");
    assert_eq!(r.text(""), "");
    // With nothing to hide, everything stays.
    assert_eq!(redactor(&[]).text("s3cret"), "s3cret");
    // The values of a resolved credential, as they are.
    let fields = std::collections::HashMap::from([("token".to_string(), "t0ken".to_string())]);
    let r = Redactor::new(fields.values()).unwrap();
    assert_eq!(r.text("Bearer t0ken"), "Bearer ***");
}

#[test]
fn a_value_that_is_too_short_is_an_error_that_does_not_say_it() {
    // Characters, not bytes: "ñññ" has six of the latter. And whitespace hides
    // nothing.
    for short in ["abc", "ñññ", " abc \n", "\n", "     "] {
        let error = Redactor::new(["long enough", short]).unwrap_err();
        assert_eq!(error, TooShort);
        assert_eq!(
            error.to_string(),
            "a secret value is too short to be hidden: it needs at least 4 characters"
        );
    }
    assert_eq!(redactor(&["ññññ"]).text("<ññññ>"), "<***>");
}

#[test]
fn a_key_is_hidden_line_by_line_too() {
    let r = redactor(&["-----BEGIN-----\r\n  abcdef  \nxy\n-----END-----\n"]);
    assert_eq!(r.text("bad line: abcdef"), "bad line: ***");
    assert_eq!(r.text("1 -----BEGIN-----\n2 abcdef"), "1 ***\n2 ***");
    // A short line is too common to hide on its own, but goes with the whole.
    assert_eq!(r.text("xy"), "xy");
    let whole = "<-----BEGIN-----\r\n  abcdef  \nxy\n-----END----->";
    assert_eq!(r.text(whole), "<***>");
}

#[test]
fn whitespace_around_a_value_is_hidden_when_it_is_printed() {
    let r = redactor(&[" pass word\n"]);
    assert_eq!(r.text("[pass word]"), "[***]");
    assert_eq!(r.text("[ pass word\n]"), "[***]");
}

#[test]
fn values_that_touch_or_overlap_leave_nothing_between_them() {
    let r = redactor(&["abcdef", "defghi", "word", "passwords"]);
    assert_eq!(r.text("-abcdefghi-"), "-***-");
    assert_eq!(r.text("-abcdefabcdef-"), "-***-");
    assert_eq!(r.text("-password-"), "-pass***-");
    assert_eq!(r.text("-passwords-"), "-***-");
    // A value that overlaps itself.
    assert_eq!(redactor(&["abab"]).text("-ababab-"), "-***-");
}

#[test]
fn only_what_may_be_the_start_of_a_value_waits() {
    let mut stream = redactor(&["s3cret"]).stream();
    assert_eq!(stream.push(b"Password: "), b"Password: ");
    assert_eq!(stream.push(b"it is s3"), b"it is ");
    assert_eq!(stream.push(b""), b"");
    // Not a value after all: what waited comes out, up to a new start.
    assert_eq!(stream.push(b"s"), b"s3");
    // The mask does not wait for what comes after the value.
    assert_eq!(stream.push(b"3cret"), b"***");
    assert_eq!(stream.push(b"s3cret"), b"", "the same *** covers it");
    assert_eq!(stream.push(b", s3cre"), b", ");
    assert_eq!(stream.finish(), b"s3cre", "it ended before it was a value");
}

#[test]
fn bytes_that_are_no_text_pass_unchanged() {
    let mut stream = redactor(&["ñandú"]).stream();
    let mut shown = stream.push(b"\xff\xfe \xc3");
    shown.extend(stream.push(b"\xb1and\xc3"));
    shown.extend(stream.push(b"\xba \xc3\x28 \xc3"));
    shown.extend(stream.finish());
    assert_eq!(shown, b"\xff\xfe *** \xc3\x28 \xc3");
}

#[test]
fn debug_never_shows_a_value() {
    let r = redactor(&["s3cret"]);
    let mut stream = r.stream();
    stream.push(b"s3cre");
    assert_eq!(format!("{r:?} {stream:?}"), "Redactor { .. } Stream { .. }");
}

// A random number below `limit` (xorshift). Written here so that the test needs
// no crate, and a failure happens again the same way.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    // Few letters, so that values repeat, overlap and contain each other.
    fn word(&mut self, length: usize) -> String {
        (0..length)
            .map(|_| ['a', 'b', 'ñ'][self.below(3)])
            .collect()
    }
}

// What has to come out, in the plainest way: mark the bytes of every value at
// every place, then write one mask for each run of marked ones.
fn slow(text: &str, values: &[String]) -> String {
    let bytes = text.as_bytes();
    let mut secret = vec![false; bytes.len()];
    for value in values {
        for start in 0..bytes.len() {
            if bytes[start..].starts_with(value.as_bytes()) {
                secret[start..start + value.len()].fill(true);
            }
        }
    }
    let mut out = Vec::new();
    for (n, byte) in bytes.iter().enumerate() {
        if !secret[n] {
            out.push(*byte);
        } else if n == 0 || !secret[n - 1] {
            out.extend_from_slice(MASK.as_bytes());
        }
    }
    String::from_utf8(out).unwrap()
}

#[test]
fn any_split_gives_the_same_as_the_whole_text() {
    let mut random = Random(0x5eed);
    for _ in 0..5000 {
        let values: Vec<String> = (0..1 + random.below(4))
            .map(|_| {
                let length = 4 + random.below(5);
                random.word(length)
            })
            .collect();
        let length = random.below(60);
        let text = random.word(length);
        let r = Redactor::new(&values).unwrap();
        let expected = slow(&text, &values);
        assert_eq!(r.text(&text), expected, "{values:?} in {text}");

        let mut stream = r.stream();
        let mut shown = Vec::new();
        let mut rest = text.as_bytes();
        while !rest.is_empty() {
            let (piece, after) = rest.split_at(1 + random.below(rest.len().min(7)));
            shown.extend(stream.push(piece));
            // At every moment, what is out is the start of the right answer: no
            // part of a value was shown and then regretted.
            assert!(expected.as_bytes().starts_with(&shown), "{values:?} {text}");
            rest = after;
        }
        shown.extend(stream.finish());
        assert_eq!(shown, expected.as_bytes(), "{values:?} in {text}");
    }
}
