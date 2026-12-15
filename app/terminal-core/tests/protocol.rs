//! Replies, modes and limits: what Claude Code, Codex and Pi ask of a terminal at startup and
//! while they run.

use terminal_core::{MouseTracking, Options, Size, Terminal};

const SIZE: Size = Size {
    cols: 80,
    rows: 24,
    cell_width_px: 9,
    cell_height_px: 18,
};

fn terminal() -> Terminal {
    Terminal::new(SIZE, &Options::default()).unwrap()
}

fn replies(t: &mut Terminal, bytes: &[u8]) -> String {
    t.feed(bytes);
    String::from_utf8(t.take_replies()).unwrap()
}

/// Codex's startup probe (codex-rs/tui terminal_probe.rs): every query answered, in order, with
/// DA1 before the last because Codex reads DA1 as the end of the replies to the queries before it.
const CODEX: &[u8] = b"\x1b[?u\x1b[8$p\x1b[?1007$p\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c\x1b[6n\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[>c";
const CODEX_REPLIES: &str = "\x1b[?0u\x1b[8;0$y\x1b[?1007;1$y\x1b_Gi=31;OK\x1b\\\x1b[?62;22c\x1b[1;1R\x1b]10;rgb:dddd/dddd/dddd\x1b\\\x1b]11;rgb:1111/1111/1111\x1b\\\x1b[>1;0;0c";

#[test]
fn codex_startup_queries_are_answered_in_order() {
    let mut t = terminal();
    assert_eq!(replies(&mut t, CODEX), CODEX_REPLIES);
}

#[test]
fn queries_split_across_reads_are_answered_the_same() {
    let mut t = terminal();
    for byte in CODEX {
        t.feed(std::slice::from_ref(byte));
    }
    assert_eq!(String::from_utf8(t.take_replies()).unwrap(), CODEX_REPLIES);
}

#[test]
fn pi_startup_queries_are_answered_in_order() {
    // pi/packages/tui: the kitty keyboard push and query, then colours, then the cell size.
    let mut t = terminal();
    assert_eq!(
        replies(&mut t, b"\x1b[>7u\x1b[?u\x1b[c"),
        "\x1b[?7u\x1b[?62;22c"
    );
    t.feed(b"\x1b[<u");

    let mut colours = b"\x1b]10;?\x07\x1b]11;?\x07".to_vec();
    for i in 0..16 {
        colours.extend_from_slice(format!("\x1b]4;{i};?\x07").as_bytes());
    }
    colours.extend_from_slice(b"\x1b[c");
    let answer = replies(&mut t, &colours);
    let parts: Vec<&str> = answer.split('\x1b').skip(1).collect();
    assert_eq!(parts.len(), 19, "{answer:?}");
    assert_eq!(parts[0], "]10;rgb:dddd/dddd/dddd\x07");
    assert_eq!(parts[1], "]11;rgb:1111/1111/1111\x07");
    for i in 0..16 {
        let prefix = format!("]4;{i};rgb:");
        assert!(
            parts[2 + i].starts_with(&prefix) && parts[2 + i].ends_with('\x07'),
            "{answer:?}"
        );
    }
    assert_eq!(parts[18], "[?62;22c");

    assert_eq!(replies(&mut t, b"\x1b[16t"), "\x1b[6;18;9t");
}

#[test]
fn claude_code_startup_queries_are_answered_in_order() {
    // The batch the harness survey lists for Claude Code (its source is closed).
    let mut t = terminal();
    assert_eq!(
        replies(&mut t, b"\x1b[>q\x1b[>c\x1b[?u\x1b]11;?\x07\x1b[c"),
        "\x1bP>|ai-tools\x1b\\\x1b[>1;0;0c\x1b[?0u\x1b]11;rgb:1111/1111/1111\x07\x1b[?62;22c"
    );
}

#[test]
fn replies_keep_their_order_among_text() {
    let mut t = terminal();
    let answer = replies(
        &mut t,
        b"abc\x1b[6n\x1b]11;?\x07def\x1b[>c\x1b[?2026$p\x1b[c",
    );
    assert_eq!(
        answer,
        "\x1b[1;4R\x1b]11;rgb:1111/1111/1111\x07\x1b[>1;0;0c\x1b[?2026;2$y\x1b[?62;22c"
    );
    assert_eq!(t.lines().unwrap(), ["abcdef"]);
}

#[test]
fn thousands_of_kitty_keyboard_pushes_do_not_crash() {
    // alacritty_terminal 0.26 panics past 4096 pushes; any child process could send them.
    let mut t = terminal();
    t.feed(&b"\x1b[>1u".repeat(5000));
    assert_eq!(replies(&mut t, b"\x1b[?u"), "\x1b[?1u");
    assert_eq!(t.modes().kitty_keyboard_flags, 1);
    t.feed(b"\x1b[<9999u");
    assert_eq!(t.modes().kitty_keyboard_flags, 0);
}

#[test]
fn modes_the_renderer_and_input_need() {
    let mut t = terminal();
    let m = t.modes();
    assert!(!m.alternate_screen && !m.synchronized_output && m.cursor_visible);
    assert_eq!(m.mouse_tracking, MouseTracking::Off);

    t.feed(b"\x1b[?1049h\x1b[?2026h\x1b[?2004h\x1b[?1004h\x1b[?1002h\x1b[?1006h\x1b[?1h\x1b[?25l\x1b[?5h");
    let m = t.modes();
    assert!(m.alternate_screen && m.synchronized_output && m.bracketed_paste && m.focus_events);
    assert!(m.mouse_sgr && m.application_cursor_keys && m.reverse_video && !m.cursor_visible);
    assert_eq!(m.mouse_tracking, MouseTracking::ButtonMotion);
    // While a frame is held, the program can still ask, and is told the mode is set.
    assert_eq!(replies(&mut t, b"\x1b[?2026$p"), "\x1b[?2026;1$y");

    t.feed(b"\x1b[?2026l\x1b[?1049l");
    let m = t.modes();
    assert!(!m.alternate_screen && !m.synchronized_output);
}

#[test]
fn scrollback_is_limited_by_lines_not_by_the_library_default() {
    // libghostty-vt's default byte cap keeps about one page of rows.
    let mut t = Terminal::new(
        Size::cells(80, 10),
        &Options {
            scrollback_lines: 50_000,
            ..Options::default()
        },
    )
    .unwrap();
    for i in 0..20_000 {
        t.feed(format!("line {i}\r\n").as_bytes());
    }
    assert!(t.scrollback_rows() >= 19_990, "{}", t.scrollback_rows());

    let mut t = Terminal::new(
        Size::cells(80, 10),
        &Options {
            scrollback_lines: 1000,
            ..Options::default()
        },
    )
    .unwrap();
    for i in 0..20_000 {
        t.feed(format!("line {i}\r\n").as_bytes());
    }
    // The limit is a maximum. History goes a page (about 570 rows of 80 columns) at a time.
    let kept = t.scrollback_rows();
    assert!((400..=1000).contains(&kept), "{kept}");
}

#[test]
fn resize_changes_what_size_queries_report() {
    let mut t = terminal();
    assert_eq!(replies(&mut t, b"\x1b[18t"), "\x1b[8;24;80t");
    let size = Size {
        cols: 100,
        rows: 30,
        cell_width_px: 10,
        cell_height_px: 20,
    };
    t.resize(size).unwrap();
    assert_eq!(t.size(), size);
    assert_eq!(
        replies(&mut t, b"\x1b[18t\x1b[14t"),
        "\x1b[8;30;100t\x1b[4;600;1000t"
    );

    // With the cell's pixel size unknown, size queries go unanswered rather than say 0.
    t.resize(Size::cells(100, 30)).unwrap();
    assert_eq!(replies(&mut t, b"\x1b[16t\x1b[c"), "\x1b[?62;22c");
}
