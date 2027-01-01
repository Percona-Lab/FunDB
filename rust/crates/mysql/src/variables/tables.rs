//! Tables about the variables.

use super::{Form, Reach, Table, Vars};
use crate::listing::{Cell, Listing, row};
use fundb_engine::Result;
use fundb_store::ddl::IDENTITY;
use fundb_store::{Catalog, datetime};

const VALUES: &str = "VARIABLE_NAME VARIABLE_VALUE";

fn values(vars: &Vars, global: bool) -> Result<Listing> {
    let rows = vars.all(global)?.into_iter().map(|(n, v)| row![n, v]);
    Ok(Listing::new(VALUES, rows.collect()))
}

pub fn global_variables(vars: &Vars, _: &Catalog) -> Result<Listing> {
    values(vars, true)
}

pub fn session_variables(vars: &Vars, _: &Catalog) -> Result<Listing> {
    values(vars, false)
}

/// Where the global values come from.
pub fn info(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let stored = vars.globals.stored();
    let all = vars.table().all.iter();
    let rows = all.map(|v| {
        let set = stored.get(v.base).filter(|s| !s.user.is_empty());
        let source = match set {
            Some(_) => "DYNAMIC",
            None if vars.globals.is_own(v) => "COMMAND_LINE",
            None => "COMPILED",
        };
        let (low, high) = v.range().unwrap_or_else(|| ("0".into(), "0".into()));
        let mut row = row![v.name, source, "", low, high];
        match set {
            None => row.extend([Cell::Null, Cell::Null, Cell::Null]),
            Some(s) => {
                let (user, host) = s.user.rsplit_once('@').unwrap_or((&s.user, ""));
                row.push(Cell::Value(datetime::from_micros(s.time.0, 6).to_owned()));
                row.extend(row![user, host]);
            }
        }
        row
    });
    let names = "VARIABLE_NAME VARIABLE_SOURCE VARIABLE_PATH MIN_VALUE MAX_VALUE SET_TIME@ \
        SET_USER SET_HOST";
    Ok(Listing::new(names, rows.collect()))
}

/// What the variables are like.
pub fn metadata(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let all = vars.table().all.iter();
    let rows = all.map(|v| {
        let scope = match v.reach {
            Reach::Global => "GLOBAL",
            Reach::Session => "SESSION_ONLY",
            Reach::Both => "SESSION",
        };
        let kind = match v.form {
            Form::Flag => "Boolean",
            Form::Int { .. } => "Integer",
            Form::Float { .. } => "Numeric",
            Form::Enum(_) => "Enumeration",
            Form::Set(_) | Form::Switches(_) => "Set",
            Form::Text(_) => "String",
        };
        let (low, high) = v.range().unwrap_or_default();
        row![v.name, scope, kind, low, high, ""]
    });
    let names = "VARIABLE_NAME VARIABLE_SCOPE DATA_TYPE MIN_VALUE MAX_VALUE DOCUMENTATION";
    Ok(Listing::new(names, rows.collect()))
}

/// The stored values, all of which outlive the servers.
pub fn persisted(vars: &Vars, _: &Catalog) -> Result<Listing> {
    let stored = vars.globals.stored();
    let table: &Table = vars.table();
    let all = stored.iter().filter(|(name, _)| &***name != IDENTITY);
    let rows = all.filter_map(|(name, s)| {
        let v = table.find(name)?;
        Some(row![v.name, v.form.shown(&v.form.stored(&s.value).get())])
    });
    Ok(Listing::new(VALUES, rows.collect()))
}
