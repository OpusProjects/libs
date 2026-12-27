// logs-rs — the log of a service, started the same way in every one.
//
// A service calls `init` first thing in `main`. Two environment variables say
// what comes out on the standard output:
//
// - `RUST_LOG`: how much, in the syntax of EnvFilter ("info" without it)
// - `LOG_FORMAT`: "text" (the default), for people, or "json", one object on
//   each line, for a log collector such as Grafana Alloy or Fluent Bit
//
// They are variables and not keys of the configuration because the log starts
// before the configuration is read: a mistake in a file has to come out in the
// format the collector expects too.

use std::io::IsTerminal;

use tracing::Subscriber;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::util::SubscriberInitExt;

/// The variable that chooses the format.
pub const FORMAT_VARIABLE: &str = "LOG_FORMAT";

/// How each line is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    /// For people: the time, the level, the message and its fields.
    #[default]
    Text,
    /// For a log collector: one JSON object on each line.
    Json,
}

impl Format {
    /// The format a value of `LOG_FORMAT` names. An empty one counts as not
    /// set, which is what a compose file makes of a variable nobody gave.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "" | "text" => Ok(Format::Text),
            "json" => Ok(Format::Json),
            other => Err(format!(
                "{FORMAT_VARIABLE} is '{other}': it must be text or json"
            )),
        }
    }
}

/// Starts the log of this process, as the environment says.
///
/// Call it once, before anything is logged. The error is for the person who
/// starts the service: print it and end, since there is no log to write it to.
pub fn init() -> Result<(), String> {
    // var_os and not var: a value that is not UTF-8 is a mistake to report,
    // where var().ok() would take it for a variable that is not set.
    let value = std::env::var_os(FORMAT_VARIABLE).unwrap_or_default();
    let format = Format::parse(&value.to_string_lossy())?;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // Colors are for a terminal. In a container the output goes to a file or
    // to a collector, where their codes get in the way of every search.
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
    let colors = std::io::stdout().is_terminal() && !no_color;
    subscriber(format, filter, colors, std::io::stdout)
        .try_init()
        .map_err(|e| format!("the log could not start: {e}"))
}

/// What `init` installs, writing wherever it is told to.
///
/// Box<dyn ...> because the two formats are two different types: the caller
/// gets "something that takes log events" and need not know which.
pub fn subscriber<W>(
    format: Format,
    filter: EnvFilter,
    colors: bool,
    writer: W,
) -> Box<dyn Subscriber + Send + Sync>
where
    // for<'a>: a writer that can be borrowed for any lifetime, once per line
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let lines = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer);
    match format {
        Format::Text => Box::new(lines.with_ansi(colors).finish()),
        Format::Json => Box::new(
            lines
                .json()
                // The fields of an event beside its message, not one level
                // down: a search says host="web01", not fields.host="web01".
                .flatten_event(true)
                // The request an event belongs to is its span. The list of all
                // the spans around it would only say the same twice.
                .with_span_list(false)
                .finish(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_unless_json_is_asked_for() {
        assert_eq!(Format::parse(""), Ok(Format::Text));
        assert_eq!(Format::parse("text"), Ok(Format::Text));
        assert_eq!(Format::parse("json"), Ok(Format::Json));
        assert_eq!(Format::default(), Format::Text);
    }

    #[test]
    fn any_other_format_is_refused_by_name() {
        assert_eq!(
            Format::parse("JSON"),
            Err("LOG_FORMAT is 'JSON': it must be text or json".to_string())
        );
    }
}
