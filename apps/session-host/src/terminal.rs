use alacritty_terminal::{
    Term,
    event::{Event, EventListener},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point},
    term::{
        Config, TermMode,
        cell::{Cell, Flags},
        color::Colors,
    },
    vte::ansi::{ClearMode, Color, CursorShape, Handler, NamedColor, Processor, Rgb},
};
use protocol::{BACKGROUND, Direction, Input, Screen, Size, Span, Style, View};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;

fn color(color: Color, overrides: &Colors) -> u32 {
    const ANSI: [u32; 16] = [
        0x172231, 0xf07886, 0x5edbb1, 0xecc176, 0x7bacff, 0xc8a1ff, 0x5ecbe1, 0xdce6f1, 0x8295ad,
        0xff99a2, 0x92ecc2, 0xffdf9a, 0x9fc4ff, 0xd8baff, 0x88e6f1, 0xffffff,
    ];
    let pack = |Rgb { r, g, b }| u32::from_be_bytes([0, r, g, b]);
    let index = match color {
        Color::Spec(rgb) => return pack(rgb),
        Color::Named(n) => n as usize,
        Color::Indexed(i) => i as usize,
    };
    if let Some(rgb) = overrides[index] {
        return pack(rgb);
    }
    match index {
        0..=15 => ANSI[index],
        16..=231 => {
            let cube = [0u8, 95, 135, 175, 215, 255];
            let i = index - 16;
            u32::from_be_bytes([0, cube[i / 36], cube[i / 6 % 6], cube[i % 6]])
        }
        232..=255 => (8 + (index as u32 - 232) * 10) * 0x010101,
        i if i == NamedColor::Background as usize => BACKGROUND,
        _ => ANSI[7],
    }
}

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
    hit: Option<i32>,
    found: Option<bool>,
    logger: Option<SessionLogger>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnsiState {
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
}

fn strip_ansi(state: &mut AnsiState, bytes: &[u8], out: &mut Vec<u8>) {
    for &b in bytes {
        match *state {
            AnsiState::Normal => match b {
                0x1b => *state = AnsiState::Esc,
                b'\r' => {}
                0x00..=0x08 | 0x0b..=0x0c | 0x0e..=0x1a | 0x1c..=0x1f | 0x7f => {}
                _ => out.push(b),
            },
            AnsiState::Esc => match b {
                b'[' => *state = AnsiState::Csi,
                b']' => *state = AnsiState::Osc,
                b'(' | b')' | b'*' | b'+' => *state = AnsiState::Csi,
                _ => *state = AnsiState::Normal,
            },
            AnsiState::Csi => {
                if (0x40..=0x7e).contains(&b) {
                    *state = AnsiState::Normal;
                }
            }
            AnsiState::Osc => match b {
                0x07 => *state = AnsiState::Normal,
                0x1b => *state = AnsiState::OscEsc,
                _ => {}
            },
            AnsiState::OscEsc => {
                *state = AnsiState::Normal;
            }
        }
    }
}

struct SessionLogger {
    filename: String,
    writer: BufWriter<File>,
    state: AnsiState,
    scratch: Vec<u8>,
}

impl SessionLogger {
    fn start(session_id: u64, label: &str) -> io::Result<Self> {
        let root = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = root.join("EasyCatty").join("logs");
        fs::create_dir_all(&dir)?;
        let safe: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(32)
            .collect();
        let safe = if safe.trim_matches('_').is_empty() {
            "session".to_owned()
        } else {
            safe
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let filename = format!("session-{session_id}-{safe}-{ts}.log");
        let file = File::create(dir.join(&filename))?;
        Ok(Self {
            filename,
            writer: BufWriter::new(file),
            state: AnsiState::Normal,
            scratch: Vec::with_capacity(512),
        })
    }

    fn write_raw(&mut self, bytes: &[u8]) {
        self.scratch.clear();
        strip_ansi(&mut self.state, bytes, &mut self.scratch);
        if !self.scratch.is_empty() {
            let _ = self.writer.write_all(&self.scratch);
            if self.scratch.contains(&b'\n') {
                let _ = self.writer.flush();
            }
        }
    }
}

impl Drop for SessionLogger {
    fn drop(&mut self) {
        let _ = self.writer.flush();
    }
}

fn visible(line: &mut String, cell: &Cell) {
    if cell.flags.contains(Flags::HIDDEN) || cell.c.is_control() {
        line.push(' ');
        if cell.flags.contains(Flags::WIDE_CHAR) {
            line.push(' ')
        }
    } else {
        line.push(cell.c);
        if let Some(extra) = cell.zerowidth() {
            line.extend(extra.iter().copied().take(8));
        }
    }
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
            hit: None,
            found: None,
            logger: None,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if let Some(logger) = &mut self.logger {
            logger.write_raw(bytes);
        }
        self.parser.advance(&mut self.term, bytes);
        self.dirty = true;
    }

    pub fn toggle_log(&mut self, session_id: u64, label: &str) -> io::Result<Option<String>> {
        if self.logger.take().is_some() {
            return Ok(None);
        }
        let logger = SessionLogger::start(session_id, label)?;
        let name = logger.filename.clone();
        self.logger = Some(logger);
        Ok(Some(name))
    }

    pub fn resize(&mut self, size: Size) {
        self.size = size.bounded();
        self.term.resize(GridSize(self.size));
        self.dirty = true;
    }

    pub fn follow(&mut self) {
        if self.term.grid().display_offset() != 0 {
            self.view(View::Bottom);
        }
    }

    pub fn view(&mut self, action: View) {
        self.dirty = true;
        self.found = None;
        match action {
            View::Find { text, older } if !text.trim().is_empty() && text.len() <= 256 => {
                let grid = self.term.grid();
                let start = grid.topmost_line().0;
                let end = grid.bottommost_line().0;
                let origin = self.hit.unwrap_or(if older { end + 1 } else { start - 1 });
                let count = end - start + 1;
                let mut line = String::new();
                self.hit = (1..=count)
                    .map(|i| {
                        start + (origin - start + if older { -i } else { i }).rem_euclid(count)
                    })
                    .find(|&y| {
                        line.clear();
                        for cell in &grid[Line(y)][..] {
                            if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                                visible(&mut line, cell);
                            }
                        }
                        line.trim_end_matches(' ').contains(&text)
                    });
                self.found = Some(self.hit.is_some());
                if let Some(y) = self.hit {
                    self.term.scroll_to_point(Point::new(Line(y), Column(0)));
                }
                return;
            }
            View::Find { .. } => self.found = Some(false),
            View::Scroll(lines) => self.term.scroll_display(Scroll::Delta(lines.into())),
            View::Bottom => self.term.scroll_display(Scroll::Bottom),
            View::Clear => {
                self.term.scroll_display(Scroll::Bottom);
                if !self.term.mode().contains(TermMode::ALT_SCREEN) {
                    self.term.clear_screen(ClearMode::All);
                    self.term.goto(0, 0);
                }
            }
        }
        self.hit = None;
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
        let mut spans: Vec<Vec<Span>> = (0..self.size.rows).map(|_| Vec::new()).collect();
        let mut merge = false;
        for cell in view.display_iter {
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let row = (cell.point.line.0 + view.display_offset as i32) as usize;
            if row >= lines.len() {
                continue;
            }
            let col = cell.point.column.0 as u16;
            let line = &mut lines[row];
            let start = line.len() as u16;
            let cells = if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            visible(line, &cell);
            let end = line.len() as u16;
            let mut fg = color(cell.fg, view.colors);
            let mut bg = color(cell.bg, view.colors);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let style = Style {
                fg,
                bg,
                bold: cell.flags.contains(Flags::BOLD),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
            };
            // GPUI's forced width counts glyphs. Isolate wide and combining cells so
            // subsequent text always starts at the grid's true column.
            let ascii = end == start + 1 && cells == 1;
            if ascii
                && merge
                && let Some(last) = spans[row].last_mut()
                && last.style == style
            {
                last.end = end;
                last.cells += 1;
            } else {
                spans[row].push(Span {
                    start,
                    end,
                    col,
                    cells,
                    style,
                });
            }
            merge = ascii;
        }
        for (line, row) in lines.iter_mut().zip(&mut spans) {
            line.truncate(line.trim_end_matches(' ').len());
            for span in row.iter_mut() {
                span.end = span.end.min(line.len() as u16);
                span.start = span.start.min(span.end);
            }
            row.retain(|s| s.start != s.end || s.style.bg != BACKGROUND || s.style.underline);
        }
        let pos = view.cursor.point;
        let y = pos.line.0 + view.display_offset as i32;
        let cursor = (view.cursor.shape != CursorShape::Hidden
            && (0..i32::from(self.size.rows)).contains(&y))
        .then_some((pos.column.0 as u16, y as u16));
        Some(Screen {
            lines,
            spans,
            cursor,
            size: self.size,
            demo: self.demo,
            offset: view.display_offset as u32,
            history: self.term.grid().history_size() as u32,
            found: self.found,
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
    fn colored_wide_and_combining_cells_keep_alignment() {
        let mut t = term();
        t.feed("ab\x1b[1;4;38;2;17;34;51;48;5;196m中\x1b[0me\u{301}Z".as_bytes());
        let frame = t.snapshot(true).unwrap();
        let row = &frame.spans[0];
        assert_eq!(&frame.lines[0], "ab中e\u{301}Z");
        assert_eq!(
            (row[1].col, row[1].cells, row[2].col, row[3].col),
            (2, 2, 4, 5)
        );
        assert_eq!((row[1].style.fg, row[1].style.bg), (0x112233, 0xff0000));
        assert!(row[1].style.bold && row[1].style.underline);
        assert_eq!(frame.cursor, Some((6, 0)));
    }

    #[test]
    fn alternate_screen_resize_inverse_and_restore() {
        let mut t = term();
        t.feed(b"shell\x1b[?1049h\x1b[H\x1b[?25l\x1b[7;38;5;240mTUI\x1b[0m\x1b[8msecret");
        let frame = t.snapshot(true).unwrap();
        assert_eq!(frame.lines[0], "TUI");
        assert_eq!(frame.spans[0][0].style.bg, 0x585858);
        assert!(frame.cursor.is_none());
        t.resize(Size { cols: 90, rows: 28 });
        t.feed(b"\x1b[?1049l\x1b[?25h");
        let frame = t.snapshot(true).unwrap();
        assert_eq!(frame.lines[0], "shell");
        assert!(frame.cursor.is_some());
    }

    #[test]
    fn local_history_search_wrap_clear_and_live_cursor() {
        let (tx, mut rx) = mpsc::channel(8);
        let mut t = Terminal::new(false, tx);
        t.resize(Size { cols: 24, rows: 4 });
        t.feed(
            "开头 标记\r\n\x1b[8mprivate\x1b[0m\r\n行3\r\n行4\r\n行5\r\n末尾 标记\r\n行7"
                .as_bytes(),
        );
        t.view(View::Scroll(300));
        let f = t.snapshot(false).unwrap();
        assert_eq!((f.offset, f.history), (3, 3));
        assert!(f.cursor.is_none());
        assert_eq!(f.lines[0], "开头 标记");
        t.view(View::Find {
            text: "private".into(),
            older: true,
        });
        assert_eq!(t.snapshot(false).unwrap().found, Some(false));
        for (older, expected) in [
            (true, "末尾 标记"),
            (true, "开头 标记"),
            (false, "末尾 标记"),
        ] {
            t.view(View::Find {
                text: "标记".into(),
                older,
            });
            let f = t.snapshot(false).unwrap();
            assert_eq!(f.found, Some(true));
            assert!(f.lines.iter().any(|line| line == expected));
        }
        t.follow();
        let f = t.snapshot(true).unwrap();
        assert_eq!(f.offset, 0);
        assert_eq!(f.cursor, Some((3, 3)));
        t.view(View::Clear);
        let f = t.snapshot(false).unwrap();
        assert!(f.lines.iter().all(String::is_empty));
        assert_eq!(f.cursor, Some((0, 0)));
        assert!(f.history >= 7);
        t.feed(b"\x1b[?1049h\x1b[Hvim");
        t.view(View::Clear);
        assert_eq!(t.snapshot(false).unwrap().lines[0], "vim");
        assert!(rx.try_recv().is_err());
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

    #[test]
    fn session_logger_strips_ansi_and_preserves_utf8() {
        let mut state = AnsiState::Normal;
        let mut out = Vec::new();
        strip_ansi(
            &mut state,
            "\x1b[31mERROR\x1b[0m: 磁盘已满\r\n\x1b]0;window-title\x07OK\r\n".as_bytes(),
            &mut out,
        );
        assert_eq!(String::from_utf8(out).unwrap(), "ERROR: 磁盘已满\nOK\n");
    }
}
