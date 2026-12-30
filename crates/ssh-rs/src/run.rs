use std::fmt;

use bytes::Bytes;
use russh::{ChannelMsg, ChannelReadHalf};
use tokio::task::JoinSet;

use crate::connect::Session;

// The command was never sent, so nothing ran. After this point a failure is
// an `End`, because the host may be running it.
#[derive(Debug, Clone, PartialEq)]
pub struct NotSent(pub String);

impl fmt::Display for NotSent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotSent {}

// What a running command says, as it arrives.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Stdout(Bytes),
    Stderr(Bytes),
    End(End),
}

// How a command ended.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    Code(u32),
    // A signal ended it, by its name without SIG (TERM, KILL).
    Signal(String),
    // The host refused to run commands at all: nothing ran.
    Refused,
    // The host closed the command without saying how it ended. Some old
    // servers never say it.
    NoStatus,
    // The connection was lost: the command may still be running, or its
    // output may lack its end.
    Lost,
}

// A whole command, once it ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub end: End,
}

// A command that was sent.
pub struct Running {
    reader: ChannelReadHalf,
    // Sends the input while the output is read: a command that answers before
    // it has read everything would otherwise wait for us, and we for it. A
    // JoinSet because dropping it stops the task.
    _input: JoinSet<()>,
    // What the host said about the end, given out when the channel closes.
    end: Option<End>,
    over: bool,
    // The host said that no more output follows.
    whole: bool,
}

impl Session {
    // Runs a command line, which the login shell of the account reads. The
    // input is written to it and then closed; without one it reads nothing.
    pub async fn start(&self, command: &str, input: Option<Vec<u8>>) -> Result<Running, NotSent> {
        let sent = async {
            let channel = self.handle.channel_open_session().await?;
            channel.exec(true, command).await?;
            Ok::<_, russh::Error>(channel)
        };
        let channel = sent
            .await
            .map_err(|e| NotSent(format!("the command could not be sent: {e}")))?;
        let (reader, writer) = channel.split();
        let mut sending = JoinSet::new();
        sending.spawn(async move {
            // A failure here shows in how the command ends: the script it
            // was to read is incomplete, or the connection is lost.
            if let Some(input) = input {
                let _ = writer.data_bytes(input).await;
            }
            let _ = writer.eof().await;
        });
        Ok(Running {
            reader,
            _input: sending,
            end: None,
            over: false,
            whole: false,
        })
    }
}

impl Running {
    // The next piece; the last one is always an End, and None comes after it.
    //
    // It reads until the channel closes, not until the output does. The exit
    // status is a message of its own, in no fixed order with the end of the
    // output, so stopping at that would now and then lose the status of a
    // command that failed. It can be called inside a timeout or a select:
    // nothing is lost when it is dropped.
    pub async fn next(&mut self) -> Option<Piece> {
        while !self.over {
            match self.reader.wait().await {
                Some(ChannelMsg::Data { data }) => return Some(Piece::Stdout(data)),
                Some(ChannelMsg::ExtendedData { data, .. }) => return Some(Piece::Stderr(data)),
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    self.end = Some(End::Code(exit_status));
                }
                Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                    self.end = Some(End::Signal(signal(&signal_name)));
                }
                Some(ChannelMsg::Failure) => {
                    self.over = true;
                    return Some(Piece::End(End::Refused));
                }
                Some(ChannelMsg::Close) => {
                    self.over = true;
                    return Some(Piece::End(self.end.take().unwrap_or(End::NoStatus)));
                }
                Some(ChannelMsg::Eof) => self.whole = true,
                Some(_) => {}
                // Cut before the host closed it. The status may come before
                // the last of the output, so it counts only when the host
                // also said that no more output follows.
                None => {
                    self.over = true;
                    let end = self.end.take().filter(|_| self.whole);
                    return Some(Piece::End(end.unwrap_or(End::Lost)));
                }
            }
        }
        None
    }

    // Reads it to its end, keeping the last `max` bytes of each output: that
    // is where the error usually is. usize::MAX keeps everything.
    pub async fn finish(mut self, max: usize) -> Finished {
        let mut finished = Finished {
            stdout: Vec::new(),
            stderr: Vec::new(),
            end: End::Lost,
        };
        while let Some(piece) = self.next().await {
            match piece {
                Piece::Stdout(data) => keep_end(&mut finished.stdout, &data, max),
                Piece::Stderr(data) => keep_end(&mut finished.stderr, &data, max),
                Piece::End(end) => finished.end = end,
            }
        }
        finished
    }
}

fn keep_end(kept: &mut Vec<u8>, more: &[u8], max: usize) {
    kept.extend_from_slice(more);
    let excess = kept.len().saturating_sub(max);
    kept.drain(..excess);
}

// TERM, KILL… as the protocol writes them.
fn signal(signal: &russh::Sig) -> String {
    match signal {
        russh::Sig::Custom(name) => name.clone(),
        known => format!("{known:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_are_named_as_people_know_them() {
        assert_eq!(signal(&russh::Sig::TERM), "TERM");
        assert_eq!(signal(&russh::Sig::Custom("RTMIN".to_string())), "RTMIN");
    }

    #[test]
    fn only_the_end_of_a_long_output_is_kept() {
        let mut kept = b"abc".to_vec();
        keep_end(&mut kept, b"defg", 5);
        assert_eq!(kept, b"cdefg");
    }
}
