//! The terminal emulator core of the ai-tools desktop app.
//!
//! A [`Terminal`] takes the bytes a program writes to its PTY and keeps what they describe: a grid
//! of cells with scrollback, a cursor and modes. It hands back the bytes the terminal must write to
//! the program in reply to its queries. It does not draw, and it does not talk to a PTY.
//!
//! The emulator underneath is libghostty-vt. No type of its binding appears in this interface, so
//! that the core can be replaced without changing callers: cells are text and a width, styles and
//! colours are our own types, and positions are columns and rows of the screen.
//!
//! # Threading
//!
//! A [`Terminal`] is neither `Send` nor `Sync`. It stays on the thread that created it, and a PTY
//! reader on another thread hands its bytes to that thread, for example over a channel. The
//! compiler holds callers to this:
//!
//! ```compile_fail,E0277
//! fn send<T: Send>(_: T) {}
//! let terminal = terminal_core::Terminal::new(
//!     terminal_core::Size::cells(80, 24),
//!     &terminal_core::Options::default(),
//! )
//! .unwrap();
//! send(terminal);
//! ```

use std::{fmt, marker::PhantomData};

use libghostty_vt as vt;
use vt::{
    effect,
    mode::{Kind, Mode},
    point::{Coordinate, Point},
    render::{CellIterator, RowIterator},
    screen::CellWide,
};

#[cfg(test)]
mod version;

/// The size of the screen in cells, and of one cell in pixels.
///
/// The pixel size is only reported to programs that ask for it (`CSI 14 t`, `CSI 16 t`). Zero
/// means unknown, and then the terminal does not answer those queries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    /// Columns.
    pub cols: u16,
    /// Rows.
    pub rows: u16,
    /// Width of one cell in pixels, or zero.
    pub cell_width_px: u32,
    /// Height of one cell in pixels, or zero.
    pub cell_height_px: u32,
}

impl Size {
    /// A size in cells, with the cell's pixel size unknown.
    pub const fn cells(cols: u16, rows: u16) -> Self {
        Self {
            cols,
            rows,
            cell_width_px: 0,
            cell_height_px: 0,
        }
    }
}

/// How a new terminal is set up.
#[derive(Clone, Debug)]
pub struct Options {
    /// The most rows kept above the screen. The core drops history a page at a time, so it can
    /// hold up to one page fewer: about 570 rows at 80 columns, fewer for wider or styled rows.
    pub scrollback_lines: usize,
    /// The default foreground, reported to programs that ask (`OSC 10`).
    pub foreground: Rgb,
    /// The default background, reported to programs that ask (`OSC 11`).
    pub background: Rgb,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            scrollback_lines: 10_000,
            foreground: Rgb::new(0xdd, 0xdd, 0xdd),
            background: Rgb::new(0x11, 0x11, 0x11),
        }
    }
}

/// What the terminal answers to `XTVERSION` (`CSI > q`).
const NAME: &[u8] = b"ai-tools";

/// A terminal emulator: a grid, a cursor and modes, kept from the bytes a program writes.
///
/// See the [crate documentation](crate#threading) for the threading rule.
pub struct Terminal {
    // The render state and its iterators are declared before the terminal, so they drop first.
    render: vt::RenderState<'static>,
    row_iter: RowIterator<'static>,
    cell_iter: CellIterator<'static>,
    vt: vt::Terminal<'static>,
    /// Keeps `Terminal` `!Send` and `!Sync` whatever the core underneath is.
    _one_thread: PhantomData<*const ()>,
}

impl fmt::Debug for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Terminal")
            .field("size", &self.size())
            .finish_non_exhaustive()
    }
}

/// The callbacks libghostty-vt calls while it processes bytes, synchronously and in stream order.
struct Effects {
    replies: Vec<u8>,
    cell_width_px: u32,
    cell_height_px: u32,
}

impl effect::OnPtyWrite for Effects {
    fn on_pty_write<'t>(&mut self, _terminal: &'t vt::Terminal<'_>, data: &'t [u8]) {
        self.replies.extend_from_slice(data);
    }
}

impl effect::OnXtversion for Effects {
    fn on_xtversion<'t>(&mut self, _terminal: &'t vt::Terminal<'_>) -> Option<&'t [u8]> {
        Some(NAME)
    }
}

impl effect::OnSize for Effects {
    fn on_size(&mut self, terminal: &vt::Terminal<'_>) -> Option<vt::report::SizeReportSize> {
        if self.cell_width_px == 0 || self.cell_height_px == 0 {
            return None;
        }
        Some(vt::report::SizeReportSize {
            rows: terminal.rows().ok()?,
            columns: terminal.cols().ok()?,
            cell_width: self.cell_width_px,
            cell_height: self.cell_height_px,
        })
    }
}

impl Terminal {
    /// A terminal of `size`, with an empty screen.
    ///
    /// libghostty-vt's own defaults are overridden: scrollback is limited by `scrollback_lines`
    /// alone (by default the library also caps it at about one page of rows), and grapheme
    /// clustering (mode 2027) is on, also after a full reset, because no harness turns it on and
    /// without it a ZWJ emoji takes six cells.
    pub fn new(size: Size, options: &Options) -> Result<Self, Error> {
        let mut vt = vt::Terminal::new(size.cols, size.rows).map_err(Error::from_vt("create"))?;
        vt.set_scrollback_max_bytes(Some(usize::MAX))
            .and_then(|t| t.set_scrollback_max_lines(Some(options.scrollback_lines)))
            .and_then(|t| t.set_default_mode(Mode::GRAPHEME_CLUSTER, true))
            .and_then(|t| t.set_default_fg_color(Some(options.foreground.into())))
            .and_then(|t| t.set_default_bg_color(Some(options.background.into())))
            .map_err(Error::from_vt("configure"))?;
        vt.register_effects(Effects {
            replies: Vec::new(),
            cell_width_px: size.cell_width_px,
            cell_height_px: size.cell_height_px,
        })
        .and_then(|e| e.with_on_pty_write())
        .and_then(|e| e.with_on_xtversion())
        .and_then(|e| e.with_on_size())
        .map_err(Error::from_vt("register effects"))?;
        if size.cell_width_px != 0 || size.cell_height_px != 0 {
            vt.resize(
                size.cols,
                size.rows,
                size.cell_width_px,
                size.cell_height_px,
            )
            .map_err(Error::from_vt("resize"))?;
        }
        Ok(Self {
            render: vt::RenderState::new().map_err(Error::from_vt("create render state"))?,
            row_iter: RowIterator::new().map_err(Error::from_vt("create row iterator"))?,
            cell_iter: CellIterator::new().map_err(Error::from_vt("create cell iterator"))?,
            vt,
            _one_thread: PhantomData,
        })
    }

    /// Processes bytes the program wrote. Malformed input is dropped; it never fails.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.vt.vt_write(bytes);
    }

    /// The bytes to write back to the program, such as replies to its queries, in the order its
    /// queries arrived. Each call returns what has gathered since the last.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.effects_mut().replies)
    }

    /// Changes the size. Text reflows to the new width, soft-wrapped lines are joined or split
    /// again, and nothing is lost.
    pub fn resize(&mut self, size: Size) -> Result<(), Error> {
        self.vt
            .resize(
                size.cols,
                size.rows,
                size.cell_width_px,
                size.cell_height_px,
            )
            .map_err(Error::from_vt("resize"))?;
        let effects = self.effects_mut();
        effects.cell_width_px = size.cell_width_px;
        effects.cell_height_px = size.cell_height_px;
        Ok(())
    }

    /// The current size.
    pub fn size(&self) -> Size {
        let effects = self.vt.effect_handler::<Effects>().expect(EFFECTS);
        Size {
            cols: self.vt.cols().unwrap_or(0),
            rows: self.vt.rows().unwrap_or(0),
            cell_width_px: effects.cell_width_px,
            cell_height_px: effects.cell_height_px,
        }
    }

    /// The number of rows of history above the screen.
    pub fn scrollback_rows(&self) -> usize {
        self.vt.scrollback_rows().unwrap_or(0)
    }

    /// The modes a renderer and an input encoder need.
    pub fn modes(&self) -> Modes {
        let dec = |n| self.vt.mode(Mode::new(n, Kind::Dec)).unwrap_or(false);
        Modes {
            alternate_screen: self.vt.active_screen().ok() == Some(vt::screen::Screen::Alternate),
            synchronized_output: dec(2026),
            reverse_video: dec(5),
            cursor_visible: dec(25),
            application_cursor_keys: dec(1),
            bracketed_paste: dec(2004),
            focus_events: dec(1004),
            mouse_tracking: if dec(1003) {
                MouseTracking::AnyMotion
            } else if dec(1002) {
                MouseTracking::ButtonMotion
            } else if dec(1000) {
                MouseTracking::Click
            } else if dec(9) {
                MouseTracking::Press
            } else {
                MouseTracking::Off
            },
            mouse_sgr: dec(1006),
            kitty_keyboard_flags: self.vt.kitty_keyboard_flags().map_or(0, |f| f.bits()),
        }
    }

    /// The visible rows, top to bottom, and the cursor.
    pub fn screen(&mut self) -> Result<Screen, Error> {
        let err = Error::from_vt("read the screen");
        let snapshot = self.render.update(&self.vt).map_err(err)?;
        let cursor = match snapshot.cursor_viewport().map_err(err)? {
            Some(at) => Some(Cursor {
                col: at.x,
                row: at.y,
                visible: snapshot.cursor_visible().map_err(err)?,
                blinking: snapshot.cursor_blinking().map_err(err)?,
                shape: match snapshot.cursor_visual_style().map_err(err)? {
                    vt::terminal::CursorStyle::Bar => CursorShape::Bar,
                    vt::terminal::CursorStyle::Underline => CursorShape::Underline,
                    vt::terminal::CursorStyle::BlockHollow => CursorShape::HollowBlock,
                    _ => CursorShape::Block,
                },
            }),
            None => None,
        };
        let mut rows = Vec::new();
        let mut row_iteration = self.row_iter.update(&snapshot).map_err(err)?;
        while let Some(row) = row_iteration.next() {
            let mut cells = Vec::new();
            let mut cell_iteration = self.cell_iter.update(row).map_err(err)?;
            while let Some(cell) = cell_iteration.next() {
                let width = match cell.raw_cell().and_then(|c| c.wide()).map_err(err)? {
                    // The second column of a wide cell, which the cell before covers.
                    CellWide::SpacerTail => continue,
                    CellWide::Wide => 2,
                    CellWide::Narrow | CellWide::SpacerHead => 1,
                };
                let mut text = String::new();
                cell.graphemes_utf8(&mut text).map_err(err)?;
                let style = cell.style().map_err(err)?.into();
                cells.push(Cell { text, width, style });
            }
            let wrapped = row.raw_row().and_then(|r| r.is_wrapped()).map_err(err)?;
            rows.push(Row { cells, wrapped });
        }
        Ok(Screen { rows, cursor })
    }

    /// The text of every line, from the oldest row of scrollback to the last row of the screen.
    /// Rows that soft-wrap are joined into one line, and trailing blanks are dropped.
    ///
    /// It reads cell by cell, for copying, search and tests, not for drawing.
    pub fn lines(&self) -> Result<Vec<String>, Error> {
        let err = Error::from_vt("read the lines");
        let total = u32::try_from(self.vt.total_rows().map_err(err)?).unwrap_or(u32::MAX);
        let cols = self.vt.cols().map_err(err)?;
        let mut lines = Vec::new();
        let mut line = String::new();
        let mut buf = Vec::new();
        for y in 0..total {
            let mut wrapped = false;
            for x in 0..cols {
                let cell = self
                    .vt
                    .grid_ref(Point::Screen(Coordinate { x, y }))
                    .map_err(err)?;
                if x == 0 {
                    wrapped = cell.row().and_then(|r| r.is_wrapped()).map_err(err)?;
                }
                match cell.cell().and_then(|c| c.wide()).map_err(err)? {
                    CellWide::SpacerTail | CellWide::SpacerHead => continue,
                    CellWide::Narrow | CellWide::Wide => {}
                }
                buf.resize(16, '\0');
                let n = match cell.graphemes(&mut buf) {
                    Ok(n) => n,
                    Err(vt::Error::OutOfSpace { required }) => {
                        buf.resize(required, '\0');
                        cell.graphemes(&mut buf).map_err(err)?
                    }
                    Err(e) => return Err(err(e)),
                };
                if n == 0 {
                    line.push(' ');
                } else {
                    line.extend(&buf[..n]);
                }
            }
            if !wrapped {
                lines.push(line.trim_end_matches(' ').to_owned());
                line.clear();
            }
        }
        if !line.is_empty() {
            lines.push(line.trim_end_matches(' ').to_owned());
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        Ok(lines)
    }

    fn effects_mut(&mut self) -> &mut Effects {
        self.vt.effect_handler_mut::<Effects>().expect(EFFECTS)
    }
}

const EFFECTS: &str = "Terminal::new registers the effect handler";

/// The visible rows and the cursor at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    /// Rows from the top of the screen.
    pub rows: Vec<Row>,
    /// The cursor, or `None` when it is outside the visible rows.
    pub cursor: Option<Cursor>,
}

/// One row of cells, in logical order: the order the program wrote them, left to right, also for
/// right-to-left scripts. Reordering for display is the renderer's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The cells. Their widths add up to the number of columns.
    pub cells: Vec<Cell>,
    /// Whether the line continues on the next row (a soft wrap).
    pub wrapped: bool,
}

impl Row {
    /// The row's text, a blank cell as a space.
    pub fn text(&self) -> String {
        self.cells
            .iter()
            .map(|c| if c.text.is_empty() { " " } else { &c.text })
            .collect()
    }
}

/// One cell: a grapheme cluster, its marks included, and the columns it takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// The grapheme cluster, or empty for a blank cell.
    pub text: String,
    /// The columns the cell takes: 1, or 2 for a wide cell.
    pub width: u8,
    /// How the cell is drawn.
    pub style: Style,
}

/// How a cell is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    /// The text colour.
    pub foreground: Color,
    /// The background colour.
    pub background: Color,
    /// The underline colour; `Default` means the text colour.
    pub underline_color: Color,
    /// Bold (SGR 1).
    pub bold: bool,
    /// Faint (SGR 2).
    pub faint: bool,
    /// Italic (SGR 3).
    pub italic: bool,
    /// Blinking (SGR 5).
    pub blink: bool,
    /// Foreground and background swapped (SGR 7).
    pub inverse: bool,
    /// Hidden (SGR 8).
    pub invisible: bool,
    /// Struck through (SGR 9).
    pub strikethrough: bool,
    /// Overlined (SGR 53).
    pub overline: bool,
    /// The underline.
    pub underline: Underline,
}

impl From<vt::style::Style> for Style {
    fn from(s: vt::style::Style) -> Self {
        Self {
            foreground: s.fg_color.into(),
            background: s.bg_color.into(),
            underline_color: s.underline_color.into(),
            bold: s.bold,
            faint: s.faint,
            italic: s.italic,
            blink: s.blink,
            inverse: s.inverse,
            invisible: s.invisible,
            strikethrough: s.strikethrough,
            overline: s.overline,
            underline: match s.underline {
                vt::style::Underline::None => Underline::None,
                vt::style::Underline::Double => Underline::Double,
                vt::style::Underline::Curly => Underline::Curly,
                vt::style::Underline::Dotted => Underline::Dotted,
                vt::style::Underline::Dashed => Underline::Dashed,
                _ => Underline::Single,
            },
        }
    }
}

/// A colour as the program set it. The renderer resolves `Default` and `Indexed` with its theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    /// The default foreground or background.
    #[default]
    Default,
    /// An entry of the 256-colour palette.
    Indexed(u8),
    /// A direct colour.
    Rgb(Rgb),
}

impl From<vt::style::StyleColor> for Color {
    fn from(c: vt::style::StyleColor) -> Self {
        match c {
            vt::style::StyleColor::None => Self::Default,
            vt::style::StyleColor::Palette(i) => Self::Indexed(i.0),
            vt::style::StyleColor::Rgb(c) => Self::Rgb(Rgb::new(c.r, c.g, c.b)),
        }
    }
}

/// A colour by its red, green and blue components.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// A colour from its components.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

impl From<Rgb> for vt::color::Rgb {
    fn from(c: Rgb) -> Self {
        Self {
            r: c.r,
            g: c.g,
            b: c.b,
        }
    }
}

/// The kind of underline (SGR 4 and its `4:n` forms).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Underline {
    /// No underline.
    #[default]
    None,
    /// A single line.
    Single,
    /// Two lines.
    Double,
    /// A wavy line.
    Curly,
    /// A dotted line.
    Dotted,
    /// A dashed line.
    Dashed,
}

/// The cursor, as the renderer draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// Column, from 0.
    pub col: u16,
    /// Row of the screen, from 0.
    pub row: u16,
    /// Whether the program shows it (mode 25).
    pub visible: bool,
    /// Whether it blinks.
    pub blinking: bool,
    /// Its shape (DECSCUSR).
    pub shape: CursorShape,
}

/// The shape of the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    /// A filled block.
    Block,
    /// An outlined block.
    HollowBlock,
    /// A vertical bar.
    Bar,
    /// A line under the cell.
    Underline,
}

/// The modes a renderer and an input encoder need.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modes {
    /// The alternate screen is shown (mode 1049 or 47): it has no scrollback.
    pub alternate_screen: bool,
    /// The program is drawing a frame (mode 2026). The grid already holds the partial frame; the
    /// renderer keeps showing the last frame until this is off.
    pub synchronized_output: bool,
    /// The whole screen is drawn in reverse video (mode 5).
    pub reverse_video: bool,
    /// The cursor is shown (mode 25).
    pub cursor_visible: bool,
    /// Arrow keys send application sequences (mode 1).
    pub application_cursor_keys: bool,
    /// Pastes are wrapped in bracketed-paste markers (mode 2004).
    pub bracketed_paste: bool,
    /// Focus changes are reported (mode 1004).
    pub focus_events: bool,
    /// Which mouse events are reported.
    pub mouse_tracking: MouseTracking,
    /// Mouse reports use the SGR encoding (mode 1006).
    pub mouse_sgr: bool,
    /// The kitty keyboard protocol flags in effect, 0 when it is off.
    pub kitty_keyboard_flags: u8,
}

/// Which mouse events the program asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseTracking {
    /// None.
    Off,
    /// Button presses only (mode 9).
    Press,
    /// Presses and releases (mode 1000).
    Click,
    /// Also motion while a button is held (mode 1002).
    ButtonMotion,
    /// Also all motion (mode 1003).
    AnyMotion,
}

/// A failure of the core underneath.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    operation: &'static str,
    detail: String,
}

impl Error {
    fn from_vt(operation: &'static str) -> impl Fn(vt::Error) -> Self + Copy {
        move |e| Self {
            operation,
            detail: e.to_string(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "terminal: cannot {}: {}", self.operation, self.detail)
    }
}

impl std::error::Error for Error {}
