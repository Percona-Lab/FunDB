//! The errors and notes about accounts and roles, in the words of each mode.

use super::rights::quoted;
use crate::convert::NOTE;
use crate::describe::quote_name;
use crate::error::error;
use fundb_engine::Error;
use fundb_store::catalog::{AccountName, Compat};

const NO_USER: &str = "Can't find any matching row in the user table";

pub fn no_user() -> Error {
    error(1133, NO_USER)
}

/// A name in a message that is about users or, in MariaDB without a host, about roles.
fn called(c: Compat, n: &AccountName, role: bool) -> String {
    match role && c.is_maria() {
        true => format!("'{}'", n.user),
        false => n.quoted(),
    }
}

/// The error of a statement that does not fit to these accounts.
pub fn failed(c: Compat, what: &str, names: &[AccountName]) -> Error {
    let why = match (c, what) {
        (Compat::MySql97, "CREATE USER" | "CREATE ROLE") => " (User account already exists)",
        (Compat::MySql97, "RENAME USER") => "",
        (Compat::MySql97, _) => " (User account does not exist)",
        _ => "",
    };
    let one = |n: &AccountName| called(c, n, what.ends_with("ROLE")) + why;
    let names: Vec<_> = names.iter().map(one).collect();
    error(
        1396,
        format!("Operation {what} failed for {}", names.join(",")),
    )
}

/// What IF EXISTS and IF NOT EXISTS say instead.
pub fn noted(c: Compat, what: &str, n: &AccountName) -> (u32, String) {
    let name = called(c, n, what.ends_with("ROLE"));
    let (code, text) = match (c.is_maria(), what) {
        (false, "CREATE USER" | "CREATE ROLE") => {
            (3163, format!("Authorization ID {name} already exists."))
        }
        (false, _) => (3162, format!("Authorization ID {name} does not exist.")),
        (_, "CREATE USER") => (1973, format!("Can't create user {name}; it already exists")),
        (_, "DROP USER") => (1974, format!("Can't drop user {name}; it doesn't exist")),
        (_, "CREATE ROLE") => (1975, format!("Can't create role {name}; it already exists")),
        (_, "DROP ROLE") => (1976, format!("Can't drop role {name}; it doesn't exist")),
        _ => (1396, format!("Operation {what} failed for {name}")),
    };
    (code | NOTE, text)
}

/// A role that does not exist.
pub fn unknown_role(c: Compat, n: &AccountName) -> Error {
    match c.is_maria() {
        true => {
            let text = format!("Invalid role specification {}", quote_name(&n.user));
            error(1959, text)
        }
        false => error(3523, format!("Unknown authorization ID {}", quoted(n))),
    }
}

/// An account that is to get a role or to lose it does not exist.
pub fn unknown(c: Compat, n: &AccountName) -> Error {
    match c.is_maria() {
        true => no_user(),
        false => unknown_role(c, n),
    }
}

pub fn not_granted(c: Compat, role: &AccountName, to: &AccountName) -> Error {
    match c.is_maria() {
        true => {
            let (to, role) = (quoted(to), quote_name(&role.user));
            error(1959, format!("User {to} has not been granted role {role}"))
        }
        false => error(
            3530,
            format!("{} is not granted to {}", quoted(role), quoted(to)),
        ),
    }
}

/// A role would be granted to itself.
pub fn circle(c: Compat, role: &AccountName, to: &AccountName) -> Error {
    if c.is_maria() {
        let text = format!("Cannot grant role '{}' to: '{}'", role.user, to.user);
        return error(1961, text);
    }
    let text = format!(
        "User account {} is directly or indirectly granted to the role {}. The GRANT would create \
         a loop",
        quoted(to),
        quoted(role)
    );
    error(4027, text)
}

/// MariaDB's error for a role that somebody does not have.
pub fn not_held(role: &AccountName, from: &AccountName) -> Error {
    let text = format!("Cannot revoke role '{}' from: {}", role.user, from.quoted());
    error(1962, text)
}

pub fn no_such_grant(n: &AccountName) -> Error {
    let text = format!(
        "There is no such grant defined for user '{}' on host '{}'",
        n.user, n.host
    );
    error(1141, text)
}
