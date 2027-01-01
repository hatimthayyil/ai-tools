//! The protocol's lines on their way to the agent and from it, and the record of them.

use std::{
    fs::File,
    io::{self, Write},
    sync::{Arc, Mutex, PoisonError},
};

use agent_client_protocol::{Client, ConnectTo, Lines};
use futures_util::{sink, stream};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    sync::oneshot,
};

/// The method of a notification that never goes to the agent: it closes the agent's input in its
/// place, after all that was sent before it. The library closes an input only together with the
/// connection, and then hears no more of what the agent still says.
pub const CLOSE_INPUT: &str = "_ai/close_input";

/// Where the lines are written down, if anywhere: each as it went over the pipe, after `> ` when it went
/// to the agent and after `< ` when it came from there.
#[derive(Clone)]
pub struct Record(Arc<Mutex<Book>>);

struct Book {
    file: Option<File>,
    failure: Option<Arc<io::Error>>,
}

impl Record {
    pub fn new(file: Option<File>) -> Record {
        Record(Arc::new(Mutex::new(Book {
            file,
            failure: None,
        })))
    }

    /// Writes `line` down. An error ends the connection: who asked for a record is not left with half
    /// of one unawares.
    fn line(&self, mark: &str, line: &str) -> io::Result<()> {
        let mut book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(file) = &mut book.file else {
            return Ok(());
        };
        let written = file.write_all(format!("{mark} {line}\n").as_bytes());
        written.map_err(|e| {
            let told = io::Error::new(e.kind(), "the record cannot be written");
            book.failure = Some(Arc::new(e));
            told
        })
    }

    /// Why it could not be written, if it could not.
    pub fn failure(&self) -> Option<Arc<io::Error>> {
        let book = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        book.failure.clone()
    }
}

/// The agent's input.
struct Input {
    /// None once it is closed. What is sent after that goes nowhere.
    pipe: Option<ChildStdin>,
    record: Record,
    /// Told when the agent takes no more.
    broken: Option<oneshot::Sender<io::Error>>,
}

impl Input {
    async fn write(&mut self, line: &str) -> io::Result<()> {
        // No other line has this: in a text, the quotes are escaped.
        if line.contains(&format!(r#""method":"{CLOSE_INPUT}""#)) {
            self.pipe = None;
        }
        let Some(pipe) = &mut self.pipe else {
            return Ok(());
        };
        self.record.line(">", line)?;
        if let Err(e) = pipe.write_all(format!("{line}\n").as_bytes()).await {
            // As an error here it would end the connection, and with it the reading of what the agent
            // has said already.
            self.pipe = None;
            if let Some(broken) = self.broken.take() {
                let _ = broken.send(e);
            }
        }
        Ok(())
    }
}

/// The connection over the agent's `input` and `output`. Dropping it closes both. That the agent takes
/// no more is told to `broken`, and what it says is read on.
pub fn transport(
    input: ChildStdin,
    output: ChildStdout,
    record: &Record,
    broken: oneshot::Sender<io::Error>,
) -> impl ConnectTo<Client> + 'static {
    let input = Input {
        pipe: Some(input),
        record: record.clone(),
        broken: Some(broken),
    };
    let to = sink::unfold(input, async |mut input, line: String| {
        input.write(&line).await?;
        Ok::<_, io::Error>(input)
    });
    let from = stream::try_unfold(
        (BufReader::new(output), record.clone()),
        async |(mut output, record)| {
            let mut line = Vec::new();
            if output.read_until(b'\n', &mut line).await? == 0 {
                return Ok::<_, io::Error>(None);
            }
            // The protocol is UTF-8. One line that is not should not end the whole connection.
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\r', '\n']).to_owned();
            record.line("<", &line)?;
            Ok(Some((line, (output, record))))
        },
    );
    Lines::new(Box::pin(to), Box::pin(from))
}
