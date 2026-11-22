use crate::Format;
use serde::Serialize;
use std::io::{self, Write};

#[derive(Serialize)]
struct Record<'a, T> {
    schema: u8,
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scenario: Option<&'static str>,
    data: T,
}

pub struct Output<'a> {
    format: Format,
    writer: &'a mut dyn Write,
    pub sample: Option<u64>,
    pub scenario: Option<&'static str>,
}

impl<'a> Output<'a> {
    pub fn new(format: Format, writer: &'a mut dyn Write) -> Self {
        Self {
            format,
            writer,
            sample: None,
            scenario: None,
        }
    }
    pub fn row<T: Serialize>(&mut self, kind: &str, data: T, human: impl FnOnce() -> String) -> io::Result<()> {
        match self.format {
            Format::Human => writeln!(self.writer, "{}", human()),
            Format::Jsonl => {
                let record = Record {
                    schema: 1,
                    kind,
                    sample: self.sample,
                    scenario: self.scenario,
                    data,
                };
                serde_json::to_writer(&mut self.writer, &record)?;
                writeln!(self.writer)
            }
        }
    }
    pub fn heading(&mut self, text: &str) -> io::Result<()> {
        if self.format == Format::Human {
            writeln!(self.writer, "{text}")?;
        }
        Ok(())
    }
    pub fn warning(&mut self, msg: &str) -> io::Result<()> {
        self.row("warning", msg, || format!("warning: {}", literal(msg)))
    }
    pub fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

/// Keep USB string descriptors and diagnostics from injecting terminal controls.
pub fn literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}
