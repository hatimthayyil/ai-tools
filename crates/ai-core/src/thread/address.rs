//! Addresses: what people and the assistant read and type, as in `103.2`, `b7.12.3`, `s14.0.3` and
//! `8+4`.
//!
//! Address: Of a branch: the letter `b` and its count. Of a sidethread: the letter `s` and its
//! count. Of a turn on a trunk: its number there. Of a turn of a branch or of a sidethread: that
//! one's address, a dot, and the turn's number there. Of an item: the address of its turn, a dot,
//! and the item's number. Of a run, which is two or more turns or items that stand next to each
//! other on one trunk, branch, sidethread or turn: the address of the first, a plus, and how many.
//!
//! The specification gives an address in its parts, a letter and numbers. Here it is one of the kinds
//! that the definition names, and `Display` and `FromStr` are its text.

use std::{error::Error, fmt, str::FromStr};

use super::{
    Branch, Id, LandedSegment, Sidethread, Turn, number_in_sidethread, number_in_turn,
    number_on_branch, number_on_trunk,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Address {
    /// By its count.
    Branch(usize),
    /// By its count.
    Sidethread(usize),
    Turn(TurnAddress),
    Item(ItemAddress),
    Turns(Run<TurnAddress>),
    /// Of one turn.
    Items(Run<ItemAddress>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TurnAddress {
    pub on: Place,
    pub number: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ItemAddress {
    pub turn: TurnAddress,
    pub number: usize,
}

/// Two or more turns or items that stand next to each other: the address of the first, and how many
/// there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Run<A> {
    first: A,
    how_many: usize,
}

impl<A: Copy> Run<A> {
    /// Fewer than two are no run.
    pub fn new(first: A, how_many: usize) -> Option<Self> {
        (how_many >= 2).then_some(Self { first, how_many })
    }

    pub fn first(&self) -> A {
        self.first
    }

    pub fn how_many(&self) -> usize {
        self.how_many
    }
}

/// Where a turn has a number: on the trunk, or on the branch or the sidethread with this count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Trunk,
    Branch(usize),
    Sidethread(usize),
}

pub fn address_of_branch(branch: &Branch) -> Address {
    Address::Branch(branch.count)
}

pub fn address_of_sidethread(sidethread: &Sidethread) -> Address {
    Address::Sidethread(sidethread.count)
}

/// The address of the turn with this id, on a trunk.
pub fn address_on_trunk(trunk: &[LandedSegment], turn_id: Id) -> Option<TurnAddress> {
    Some(TurnAddress {
        on: Place::Trunk,
        number: number_on_trunk(trunk, turn_id)?,
    })
}

/// The address of the turn with this id, on its branch.
pub fn address_on_branch(
    trunk: &[LandedSegment],
    branch: &Branch,
    turn_id: Id,
) -> Option<TurnAddress> {
    Some(TurnAddress {
        on: Place::Branch(branch.count),
        number: number_on_branch(trunk, branch, turn_id)?,
    })
}

/// The address of the turn with this id, in its sidethread.
pub fn address_in_sidethread(sidethread: &Sidethread, turn_id: Id) -> Option<TurnAddress> {
    Some(TurnAddress {
        on: Place::Sidethread(sidethread.count),
        number: number_in_sidethread(sidethread, turn_id)?,
    })
}

/// The address of the item with this id, in a turn that has this address.
pub fn address_of_item(turn_address: TurnAddress, turn: &Turn, item_id: Id) -> Option<ItemAddress> {
    Some(ItemAddress {
        turn: turn_address,
        number: number_in_turn(turn, item_id)?,
    })
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Branch(count) => write!(f, "b{count}"),
            Self::Sidethread(count) => write!(f, "s{count}"),
            Self::Turn(turn) => write!(f, "{turn}"),
            Self::Item(item) => write!(f, "{item}"),
            Self::Turns(run) => write!(f, "{run}"),
            Self::Items(run) => write!(f, "{run}"),
        }
    }
}

impl fmt::Display for TurnAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.on {
            Place::Trunk => {}
            Place::Branch(count) => write!(f, "{}.", Address::Branch(count))?,
            Place::Sidethread(count) => write!(f, "{}.", Address::Sidethread(count))?,
        }
        write!(f, "{}", self.number)
    }
}

impl fmt::Display for ItemAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.turn, self.number)
    }
}

impl<A: fmt::Display> fmt::Display for Run<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}+{}", self.first, self.how_many)
    }
}

/// The text is not an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotAnAddress(pub String);

impl fmt::Display for NotAnAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is not an address, as `103.2` or `b7.12` is",
            self.0
        )
    }
}

impl Error for NotAnAddress {}

impl FromStr for Address {
    type Err = NotAnAddress;

    /// An address has one text, so `007` and `8+1` are none.
    fn from_str(text: &str) -> Result<Self, NotAnAddress> {
        parse(text).ok_or_else(|| NotAnAddress(text.to_owned()))
    }
}

fn parse(text: &str) -> Option<Address> {
    let (first, how_many) = match text.split_once('+') {
        Some((first, how_many)) => (first, Some(parse_number(how_many)?)),
        None => (text, None),
    };

    let (on, numbers) = if let Some(rest) = first.strip_prefix('b') {
        let mut numbers = parse_numbers(rest)?;
        (Place::Branch(numbers.remove(0)), numbers)
    } else if let Some(rest) = first.strip_prefix('s') {
        let mut numbers = parse_numbers(rest)?;
        (Place::Sidethread(numbers.remove(0)), numbers)
    } else {
        (Place::Trunk, parse_numbers(first)?)
    };

    match (on, numbers.as_slice(), how_many) {
        (Place::Branch(count), [], None) => Some(Address::Branch(count)),
        (Place::Sidethread(count), [], None) => Some(Address::Sidethread(count)),
        (on, &[number], how_many) => {
            let turn = TurnAddress { on, number };
            Some(match how_many {
                Some(how_many) => Address::Turns(Run::new(turn, how_many)?),
                None => Address::Turn(turn),
            })
        }
        (on, &[turn, number], how_many) => {
            let turn = TurnAddress { on, number: turn };
            let item = ItemAddress { turn, number };
            Some(match how_many {
                Some(how_many) => Address::Items(Run::new(item, how_many)?),
                None => Address::Item(item),
            })
        }
        _ => None,
    }
}

/// One or more numbers, with a dot between each two.
fn parse_numbers(text: &str) -> Option<Vec<usize>> {
    text.split('.').map(parse_number).collect()
}

/// A number as it is written in an address: digits only, with no zero before them.
fn parse_number(text: &str) -> Option<usize> {
    let number: usize = text.parse().ok()?;
    (number.to_string() == text).then_some(number)
}
