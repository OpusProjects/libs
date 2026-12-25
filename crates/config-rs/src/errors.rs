// Loading fails in two shapes — a file that does not parse (one error, and
// nothing after it is knowable) and a directory that parses but does not hang
// together (as many errors as there are broken references). Both arrive here,
// so a caller that wants the list gets the list and a caller that wants a
// message gets a message.
#[derive(Debug)]
pub struct ConfigErrors {
    pub errors: Vec<String>,
}

impl ConfigErrors {
    pub fn new(errors: Vec<String>) -> Self {
        Self { errors }
    }

    pub fn single(message: String) -> Self {
        Self {
            errors: vec![message],
        }
    }

    // The end of a check that collects problems as it goes: fine when the list
    // is empty, all of them at once otherwise. `?` on the result stops a
    // loader there with everything it found.
    pub fn check(errors: Vec<String>) -> Result<(), Self> {
        if errors.is_empty() {
            Ok(())
        } else {
            Err(Self::new(errors))
        }
    }
}

impl std::fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.errors.as_slice() {
            [one] => write!(f, "{}", one),
            many => write!(f, "Configuration errors:\n  - {}", many.join("\n  - ")),
        }
    }
}

impl std::error::Error for ConfigErrors {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_error_is_its_own_message_and_several_are_a_list() {
        assert_eq!(ConfigErrors::single("a: bad".into()).to_string(), "a: bad");
        assert_eq!(
            ConfigErrors::new(vec!["a: bad".into(), "b: bad".into()]).to_string(),
            "Configuration errors:\n  - a: bad\n  - b: bad"
        );
    }

    #[test]
    fn a_check_passes_only_with_nothing_found() {
        assert!(ConfigErrors::check(Vec::new()).is_ok());
        let err = ConfigErrors::check(vec!["a".into()]).unwrap_err();
        assert_eq!(err.errors, ["a"]);
    }
}
