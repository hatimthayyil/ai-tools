//! The operations on the rule book: Add, Change and Remove.

use super::{Rule, RuleBook, is_valid};

/// Why an operation is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The name, the act or what the rule says is empty.
    RuleIsInvalid,
    NameIsTaken,
    NameIsAbsent,
}

/// Add: enters a valid rule under a name that no rule in the book has.
pub fn add_rule(book: &mut RuleBook, name: &str, added: Rule) -> Result<(), Refusal> {
    if !is_valid(name, &added) {
        return Err(Refusal::RuleIsInvalid);
    }
    if book.contains_key(name) {
        return Err(Refusal::NameIsTaken);
    }
    book.insert(name.to_owned(), added);
    Ok(())
}

/// Change: puts a valid rule in the place of the one that has this name.
pub fn change_rule(book: &mut RuleBook, name: &str, changed: Rule) -> Result<(), Refusal> {
    if !is_valid(name, &changed) {
        return Err(Refusal::RuleIsInvalid);
    }
    let rule = book.get_mut(name).ok_or(Refusal::NameIsAbsent)?;
    *rule = changed;
    Ok(())
}

/// Remove: takes the rule that has this name out of the book.
pub fn remove_rule(book: &mut RuleBook, name: &str) -> Result<(), Refusal> {
    book.remove(name).ok_or(Refusal::NameIsAbsent)?;
    Ok(())
}

/// The rules in the book on this act. Add tells its author which rules were on the act of the new
/// one before it.
pub fn rules_on(book: &RuleBook, act: &str) -> RuleBook {
    book.iter()
        .filter(|(_, rule)| rule.act == act)
        .map(|(name, rule)| (name.clone(), rule.clone()))
        .collect()
}
