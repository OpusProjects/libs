use std::fmt;
use std::time::Duration;

// How long the database has to answer something small. Without a limit, a
// network that swallows everything would stop the caller for many minutes.
pub(crate) const ANSWER: Duration = Duration::from_secs(5);

// Why there is no database. None of the texts has the password in it.
#[derive(Debug)]
pub enum DatabaseError {
    // The credential lacks this field, or it is empty.
    NoField(&'static str),
    // PostgreSQL, or the way to it, said no.
    Database(sqlx::Error),
    // Nothing came back in time.
    NoAnswer,
    // The major versions: the one it has, and the oldest that will do.
    TooOld { found: u32, oldest: u32 },
    Migrations(sqlx::migrate::MigrateError),
}

impl fmt::Display for DatabaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DatabaseError::NoField(name) => write!(f, "the database credential has no {name}"),
            DatabaseError::Database(e) => write!(f, "{e}"),
            DatabaseError::NoAnswer => f.write_str("the database does not answer"),
            DatabaseError::TooOld { found, oldest } => {
                write!(
                    f,
                    "PostgreSQL {oldest} or later is needed, and this is {found}"
                )
            }
            DatabaseError::Migrations(e) => write!(f, "migrations: {e}"),
        }
    }
}

impl std::error::Error for DatabaseError {}

// With this, `?` turns an error of sqlx into one of ours.
impl From<sqlx::Error> for DatabaseError {
    fn from(error: sqlx::Error) -> Self {
        DatabaseError::Database(error)
    }
}

// What the database says to this, if it says it in time.
pub(crate) async fn answer<T>(
    asked: impl Future<Output = Result<T, sqlx::Error>>,
) -> Result<T, DatabaseError> {
    match tokio::time::timeout(ANSWER, asked).await {
        Ok(answered) => Ok(answered?),
        Err(_) => Err(DatabaseError::NoAnswer),
    }
}
