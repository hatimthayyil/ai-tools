//! Text in, cells out: what the terminal-core comparison found to matter for the harnesses and for
//! Arabic.

use terminal_core::{Cell, Color, CursorShape, Options, Size, Style, Terminal};

fn terminal(cols: u16, rows: u16) -> Terminal {
    Terminal::new(Size::cells(cols, rows), &Options::default()).unwrap()
}

/// The non-blank cells of a row, in logical order.
fn cells(t: &mut Terminal, row: usize) -> Vec<Cell> {
    let screen = t.screen().unwrap();
    screen.rows[row]
        .cells
        .iter()
        .filter(|c| !c.text.is_empty())
        .cloned()
        .collect()
}

fn row_text(t: &mut Terminal, row: usize) -> String {
    t.screen().unwrap().rows[row].text().trim_end().to_owned()
}

/// Arabic combining marks (harakat, superscript alef, Quranic annotation marks): none of them
/// may start a cell of its own.
fn is_arabic_mark(c: char) -> bool {
    matches!(c, '\u{0610}'..='\u{061A}' | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{06D6}'..='\u{06DC}' | '\u{06DF}'..='\u{06E4}' | '\u{06E7}' | '\u{06E8}' | '\u{06EA}'..='\u{06ED}')
}

#[test]
fn latin_and_arabic_round_trip() {
    let mut t = terminal(40, 4);
    t.feed("Hello, world!\r\nمرحبا".as_bytes());
    assert_eq!(row_text(&mut t, 0), "Hello, world!");
    assert_eq!(row_text(&mut t, 1), "مرحبا");
    // Logical order: the first cell holds the first letter written, not the rightmost.
    assert_eq!(cells(&mut t, 1)[0].text, "م");
}

#[test]
fn arabic_marks_stay_in_their_base_cell() {
    // The basmala, and a Quranic phrase with U+0670 and U+06E2 small high meem.
    let text = "بِسْمِ ٱللَّهِ ٱلرَّحْمَٰنِ ٱلرَّحِيمِ مِنۢ بَعْدِ";
    let mut t = terminal(80, 4);
    t.feed(text.as_bytes());

    assert_eq!(row_text(&mut t, 0), text);
    let row = &t.screen().unwrap().rows[0];
    let used: Vec<&Cell> = row.cells.iter().filter(|c| !c.text.is_empty()).collect();
    for cell in &used {
        let first = cell.text.chars().next().unwrap();
        assert!(
            !is_arabic_mark(first),
            "a cell starts with mark U+{:04X}: {cell:?}",
            first as u32
        );
        assert_eq!(cell.width, 1, "{cell:?}");
    }
    let bases = text.chars().filter(|&c| !is_arabic_mark(c)).count();
    assert_eq!(used.len(), bases);
    assert_eq!(used[0].text, "بِ");
    assert_eq!(used[2].text, "مِ");
    let meem = used.iter().find(|c| c.text.contains('\u{06E2}')).unwrap();
    assert_eq!(meem.text, "نۢ");
}

#[test]
fn end_of_ayah_is_kept() {
    // U+06DD ARABIC END OF AYAH encloses the digits after it. One core dropped it from the grid.
    // libghostty-vt clusters it with the first digit, in one wide cell.
    let mut t = terminal(20, 2);
    t.feed("۝١٢".as_bytes());
    assert_eq!(row_text(&mut t, 0), "۝١٢");
    let c = cells(&mut t, 0);
    assert_eq!((c[0].text.as_str(), c[0].width), ("\u{06DD}١", 2));
    assert_eq!((c[1].text.as_str(), c[1].width), ("٢", 1));
}

#[test]
fn zwj_emoji_takes_two_columns_as_the_harnesses_count() {
    // Claude Code, Codex and Pi all count a ZWJ family as 2 columns; without grapheme
    // clustering libghostty-vt would give it 6.
    let mut t = terminal(20, 2);
    t.feed("a👨‍👩‍👧b".as_bytes());
    let c = cells(&mut t, 0);
    assert_eq!(c.len(), 3, "{c:?}");
    assert_eq!((c[1].text.as_str(), c[1].width), ("👨‍👩‍👧", 2));
    assert_eq!(t.screen().unwrap().cursor.unwrap().col, 4);

    // VS16 and a skin tone, also 2 each.
    t.feed("\r\n❤️👋🏽".as_bytes());
    let c = cells(&mut t, 1);
    assert_eq!(
        c.iter().map(|c| c.width).collect::<Vec<_>>(),
        [2, 2],
        "{c:?}"
    );
}

#[test]
fn grapheme_clustering_survives_a_full_reset() {
    let mut t = terminal(20, 2);
    t.feed("\x1bc👨‍👩‍👧".as_bytes());
    assert_eq!(t.screen().unwrap().cursor.unwrap().col, 2);
}

#[test]
fn widths_add_up_to_the_columns() {
    let mut t = terminal(9, 3);
    // A wide character that does not fit at the end of row 0 moves to row 1.
    t.feed("abcdefgh漢字".as_bytes());
    let screen = t.screen().unwrap();
    for row in &screen.rows {
        let width: usize = row.cells.iter().map(|c| usize::from(c.width)).sum();
        assert_eq!(width, 9, "{row:?}");
    }
    assert!(screen.rows[0].wrapped);
    assert_eq!(t.lines().unwrap(), ["abcdefgh漢字"]);
}

#[test]
fn reflow_keeps_the_text() {
    let lines = [
        "إِنَّا أَنزَلْنَٰهُ فِى لَيْلَةِ ٱلْقَدْرِ وَمَآ أَدْرَىٰكَ مَا لَيْلَةُ ٱلْقَدْرِ",
        "mixed: سلام 你好世界 👨‍👩‍👧 and ❤️ then plain ASCII to the end",
        "漢字漢字漢字漢字漢字漢字漢字漢字漢字漢字漢字漢字漢字",
        "short",
    ];
    let mut t = Terminal::new(
        Size::cells(40, 6),
        &Options {
            scrollback_lines: 1000,
            ..Options::default()
        },
    )
    .unwrap();
    // Twenty lines more than the screen holds, so the first ones are in scrollback.
    let mut expected: Vec<String> = Vec::new();
    for i in 0..5 {
        for line in lines {
            expected.push(format!("{i} {line}"));
        }
    }
    for line in &expected {
        t.feed(line.as_bytes());
        t.feed(b"\r\n");
    }
    assert!(t.scrollback_rows() > 0);
    assert_eq!(t.lines().unwrap(), expected);

    for cols in [17, 23, 7, 80, 40] {
        t.resize(Size::cells(cols, 6)).unwrap();
        assert_eq!(
            t.lines().unwrap(),
            expected,
            "after resizing to {cols} columns"
        );
    }
}

#[test]
fn styles_and_cursor() {
    let mut t = terminal(20, 3);
    t.feed(b"\x1b[1;31mA\x1b[0m\x1b[38;2;1;2;3;4:3mB\x1b[0m C\x1b[5 q");
    let c = cells(&mut t, 0);
    assert_eq!(
        c[0].style,
        Style {
            foreground: Color::Indexed(1),
            bold: true,
            ..Style::default()
        }
    );
    assert_eq!(
        c[1].style.foreground,
        Color::Rgb(terminal_core::Rgb::new(1, 2, 3))
    );
    assert_eq!(c[1].style.underline, terminal_core::Underline::Curly);
    assert_eq!(c[2].style, Style::default());

    let cursor = t.screen().unwrap().cursor.unwrap();
    assert_eq!((cursor.col, cursor.row, cursor.visible), (4, 0, true));
    assert_eq!(cursor.shape, CursorShape::Bar);
}
