use std::collections::HashMap;

// A value this short is found in ordinary words, and hiding it would make the
// text unreadable without protecting anything.
const SHORTEST: usize = 4;

// The text without the values of these credentials, each replaced by `***`.
//
// A script prints what a library told it, and that can be a header or an
// address with the secret in it. A value of several lines, such as a key, is
// also looked for line by line. A value the script changed first (encoded in
// Base64, for example) can't be recognized.
pub fn redact_values(text: &str, credentials: &HashMap<String, String>) -> String {
    let mut values: Vec<&str> = credentials
        .values()
        .flat_map(|value| std::iter::once(value.trim()).chain(value.lines().map(str::trim)))
        .filter(|value| value.len() >= SHORTEST)
        .collect();
    // The longest first: one value can be the start of another.
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    values
        .iter()
        .fold(text.to_string(), |text, value| text.replace(value, "***"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn credentials(values: &[&str]) -> HashMap<String, String> {
        (values.iter().enumerate())
            .map(|(n, value)| (n.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn values_are_hidden_and_the_rest_stays() {
        let c = credentials(&["s3cret", "s3cret-longer", "ab"]);
        assert_eq!(
            redact_values("about s3cret-longer and s3cret", &c),
            "about *** and ***"
        );
    }

    #[test]
    fn a_key_is_hidden_line_by_line_too() {
        let c = credentials(&["-----BEGIN-----\nabcdef\n-----END-----\n"]);
        assert_eq!(redact_values("bad line: abcdef", &c), "bad line: ***");
    }
}
