use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::Dimensions,
    term::{Config, TermMode, cell::Flags},
    vte::ansi::{CursorShape, Processor},
};
use protocol::{Direction, Input, Screen, Size};
use tokio::sync::mpsc;

struct GridSize(Size);
impl Dimensions for GridSize {
    fn columns(&self) -> usize {
        self.0.cols.into()
    }
    fn screen_lines(&self) -> usize {
        self.0.rows.into()
    }
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
}

struct Replies(mpsc::Sender<Input>);
impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        // Respond to terminal queries, but never expose the local clipboard.
        if let Event::PtyWrite(reply) = event {
            let _ = self.0.try_send(Input::Text(reply));
        }
    }
}

pub struct Terminal {
    term: Term<Replies>,
    parser: Processor,
    size: Size,
    dirty: bool,
    demo: bool,
}

impl Terminal {
    pub fn new(demo: bool, input: mpsc::Sender<Input>) -> Self {
        let size = Size::INITIAL;
        Self {
            term: Term::new(Config::default(), &GridSize(size), Replies(input)),
            parser: Processor::new(),
            size,
            dirty: true,
            demo,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
        self.dirty = true;
    }

    pub fn resize(&mut self, size: Size) {
        self.size = size.bounded();
        self.term.resize(GridSize(self.size));
        self.dirty = true;
    }

    pub fn arrow(&self, dir: Direction) -> String {
        let prefix = if self.term.mode().contains(TermMode::APP_CURSOR) {
            'O'
        } else {
            '['
        };
        let code = match dir {
            Direction::Up => 'A',
            Direction::Down => 'B',
            Direction::Right => 'C',
            Direction::Left => 'D',
        };
        format!("\x1b{prefix}{code}")
    }

    // Only the host parses ANSI. A newly attached client always gets a full viewport.
    pub fn snapshot(&mut self, force: bool) -> Option<Screen> {
        if !force && !self.dirty {
            return None;
        }
        self.dirty = false;
        let view = self.term.renderable_content();
        let mut lines = vec![String::new(); self.size.rows as usize];
        for cell in view.display_iter {
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let line = &mut lines[cell.point.line.0 as usize];
            if cell.flags.contains(Flags::HIDDEN) || cell.c.is_control() {
                line.push(' ');
            } else {
                line.push(cell.c);
                if let Some(extra) = cell.zerowidth() {
                    line.extend(extra.iter().copied().take(8));
                }
            }
        }
        for line in &mut lines {
            line.truncate(line.trim_end_matches(' ').len());
        }
        let pos = view.cursor.point;
        let cursor = (view.cursor.shape != CursorShape::Hidden)
            .then_some((pos.column.0 as u16, pos.line.0 as u16));
        Some(Screen {
            lines,
            cursor,
            size: self.size,
            demo: self.demo,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term() -> Terminal {
        Terminal::new(true, mpsc::channel(8).0)
    }

    #[test]
    fn reattach_keeps_parser_and_latest_grid() {
        let mut t = term();
        t.feed(b"first");
        assert_eq!(t.snapshot(true).unwrap().lines[0], "first");
        assert!(t.snapshot(false).is_none());
        t.feed(b"\r\x1b[2");
        t.feed("K最新".as_bytes());
        assert_eq!(t.snapshot(true).unwrap().lines[0], "最新");
        assert_eq!(t.snapshot(true).unwrap().lines[0], "最新");
    }

    #[test]
    fn cursor_keys_follow_remote_mode() {
        let mut t = term();
        assert_eq!(t.arrow(Direction::Left), "\x1b[D");
        t.feed(b"\x1b[?1h");
        assert_eq!(t.arrow(Direction::Left), "\x1bOD");
    }

    #[test]
    fn enforce_grid_limits() {
        let mut t = term();
        t.resize(Size {
            cols: 0,
            rows: u16::MAX,
        });
        assert_eq!(
            t.snapshot(true).unwrap().size,
            Size {
                cols: 12,
                rows: 120
            }
        );
    }
}
