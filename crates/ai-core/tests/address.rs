//! The text of an address, which the specification cannot put together. That each turn and item has
//! the address of the specification is for `thread_replay`.

use ai_core::thread::{Address, ItemAddress, NotAnAddress, Place, Run, TurnAddress};

const fn turn(on: Place, number: usize) -> TurnAddress {
    TurnAddress { on, number }
}

#[test]
fn a_text_and_its_address_give_each_other() {
    let first = turn(Place::Branch(7), 12);
    let first_item = ItemAddress {
        turn: first,
        number: 3,
    };
    let on_trunk = turn(Place::Trunk, 103);
    let addresses = [
        ("b7", Address::Branch(7)),
        ("s14", Address::Sidethread(14)),
        ("103", Address::Turn(on_trunk)),
        ("b7.12", Address::Turn(first)),
        ("s14.0", Address::Turn(turn(Place::Sidethread(14), 0))),
        (
            "103.2",
            Address::Item(ItemAddress {
                turn: on_trunk,
                number: 2,
            }),
        ),
        ("b7.12.3", Address::Item(first_item)),
        (
            "s14.0.3",
            Address::Item(ItemAddress {
                turn: turn(Place::Sidethread(14), 0),
                number: 3,
            }),
        ),
        (
            "8+4",
            Address::Turns(Run::new(turn(Place::Trunk, 8), 4).unwrap()),
        ),
        ("b7.12+2", Address::Turns(Run::new(first, 2).unwrap())),
        (
            "b7.12.3+10",
            Address::Items(Run::new(first_item, 10).unwrap()),
        ),
    ];
    for (text, address) in addresses {
        assert_eq!(address.to_string(), text);
        assert_eq!(text.parse(), Ok(address));
    }
}

#[test]
fn a_run_has_two_or_more() {
    let first = turn(Place::Trunk, 8);
    assert_eq!(Run::new(first, 0), None);
    assert_eq!(Run::new(first, 1), None);
    let run = Run::new(first, 2).unwrap();
    assert_eq!((run.first(), run.how_many()), (first, 2));
}

/// Text that has no address, or that another text has. A run has two or more, of turns or items.
#[test]
fn other_text_is_not_an_address() {
    let texts = [
        "",
        "b",
        "s",
        "x7",
        "B7",
        "7b",
        "b-7",
        "-1",
        " 8",
        "8 ",
        "b 7",
        "b7.",
        ".7",
        "7..1",
        "1.2.3",
        "b7.1.2.3",
        "numbering",
        "numbering.12",
        "b7+2",
        "s1+2",
        "8+",
        "+4",
        "8+0",
        "8+1",
        "8+4+2",
        "8++4",
        "8-4",
        "007",
        "b07",
        "8.01",
        "8+04",
        "8.+4",
        "٨",
        "99999999999999999999999",
    ];
    for text in texts {
        assert_eq!(
            text.parse::<Address>(),
            Err(NotAnAddress(text.to_owned())),
            "{text:?}"
        );
    }
}
