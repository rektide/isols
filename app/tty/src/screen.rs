use bombshurs_tty::{Direction, Element, Layout, RenderMode, RenderOptions, Sizing, Term, Text, Wrap, close, open, text};
use rustix::termios::Winsize;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dimensions {
    pub width: usize,
    pub rows: usize,
}

impl Dimensions {
    pub fn new(mut width: u16, mut rows: u16, window: Option<Winsize>) -> Self {
        if let Some(window) = window {
            if window.ws_col != 0 {
                // Leave the right margin untouched so a newline doesn't wrap twice.
                width = width.min(window.ws_col.saturating_sub(1).max(1));
            }
            if window.ws_row != 0 {
                // Header, footer, then room for the cursor below the frame.
                rows = rows.min(window.ws_row.saturating_sub(3).max(1));
            }
        }
        Self {
            width: usize::from(width),
            rows: usize::from(rows),
        }
    }
}

#[derive(Default)]
pub struct Screen {
    term: Option<Term>,
    previous: Option<(Dimensions, Vec<String>)>,
}

impl Screen {
    pub fn draw(&mut self, size: Dimensions, lines: Vec<String>, dest: &mut impl Write) -> io::Result<bool> {
        let frame = (size, lines);
        if self.previous.as_ref() == Some(&frame) {
            return Ok(false);
        }

        let (width, height) = (size.width as u32, size.rows as u32 + 2);
        let term = match &mut self.term {
            Some(term) => {
                term.update(width, height).map_err(io::Error::other)?;
                term
            }
            None => self.term.insert(Term::new(width, height).map_err(io::Error::other)?),
        };

        let mut ops = vec![open(
            "",
            Element {
                layout: Some(Layout {
                    width: Sizing::grow(),
                    height: Sizing::grow(),
                    direction: Direction::TopToBottom,
                    ..Layout::default()
                }),
                ..Element::default()
            },
        )];
        let style = Text {
            wrap: Wrap::None,
            ..Text::default()
        };
        ops.extend(frame.1.iter().map(|line| text(line, style)));
        ops.push(close());
        let rendered = term
            .render_with(
                &ops,
                RenderOptions {
                    mode: RenderMode::Line,
                    ..RenderOptions::default()
                },
            )
            .map_err(io::Error::other)?;
        if let Some(err) = rendered.errors.first() {
            return Err(io::Error::other(format!("native layout error {}: {}", err.code, err.message.escape_debug())));
        }

        // Line mode emits an SGR reset even with default styling. Reject any
        // other non-printing bytes before writing, whether stdout is a TTY or not.
        let native = rendered.output.as_slice();
        let native = native.strip_prefix(b"\x1b[0m").unwrap_or(native);
        if !native.iter().all(|&b| matches!(b, b'\n' | b' '..=b'~')) {
            return Err(io::Error::other("unexpected control or non-ASCII byte in native frame"));
        }

        let mut output = Vec::new();
        if self.previous.is_some() {
            output.push(b'\n');
        }
        for row in native.split(|&b| b == b'\n').take(frame.1.len()) {
            output.extend_from_slice(row.trim_ascii_end());
            output.push(b'\n');
        }
        dest.write_all(&output)?;
        self.previous = Some(frame);
        Ok(true)
    }
}

/// One byte, one cell. USB paths are ASCII; replace any unexpected character.
pub fn fit(line: &str, width: usize) -> String {
    let mut chars = line.chars();
    let mut cropped: String = chars.by_ref().take(width).map(|c| if matches!(c, ' '..='~') { c } else { '?' }).collect();
    if chars.next().is_some() {
        cropped.pop();
        cropped.push('~');
    }
    cropped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_native_lines_once_per_visible_change() -> io::Result<()> {
        let mut screen = Screen::default();
        let mut bytes = Vec::new();
        let size = Dimensions::new(24, 3, None);
        let original = vec!["Header".into(), "12.3%  1-2".into()];
        assert!(screen.draw(size, original.clone(), &mut bytes)?);
        assert!(!screen.draw(size, original, &mut bytes)?);
        assert_eq!(bytes, b"Header\n12.3%  1-2\n");

        let changed = vec!["Header".into(), "unknown  1-2".into()];
        assert!(screen.draw(size, changed.clone(), &mut bytes)?);
        assert!(screen.draw(Dimensions::new(22, 2, None), changed, &mut bytes)?);
        assert_eq!(bytes, b"Header\n12.3%  1-2\n\nHeader\nunknown  1-2\n\nHeader\nunknown  1-2\n");
        Ok(())
    }

    #[test]
    fn caps_terminal_dimensions_and_keeps_control_bytes_out() {
        let mut window = Winsize {
            ws_col: 18,
            ws_row: 6,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        assert_eq!(Dimensions::new(80, 20, Some(window)), Dimensions { width: 17, rows: 3 });
        window.ws_col = 1;
        window.ws_row = 1;
        assert_eq!(Dimensions::new(80, 20, Some(window)), Dimensions { width: 1, rows: 1 });
        assert_eq!(fit("1-2\u{1b}\né\tX", 12), "1-2????X");
        assert_eq!(fit("12345", 4), "123~");
    }

    #[test]
    fn maximum_row_count_also_renders_in_a_narrow_pipe() -> io::Result<()> {
        let mut screen = Screen::default();
        let size = Dimensions::new(16, 32, None);
        let mut bytes = Vec::new();
        let lines = (0..size.rows + 2).map(|row| format!("   0.0%  1-{row}")).collect::<Vec<_>>();
        assert!(screen.draw(size, lines.clone(), &mut bytes)?);
        assert_eq!(bytes, (lines.join("\n") + "\n").as_bytes());
        Ok(())
    }
}
