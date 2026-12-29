//! Private, offline library. One request owns a single SQLite snapshot.
use crate::engines::zapret2::{
    Catalog,
    strategy::{Diagnostic, Report},
};
use crate::strategies::{policy::draft, printable, valid_id};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::collections::BTreeMap;

mod input;
mod revisions;
mod rules;
mod storage;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(super) struct Error(pub u16, pub Value);
type Result<T> = std::result::Result<T, Error>;
pub(super) fn error(status: u16, code: &str, message: &str) -> Error {
    Error(status, json!({"code":code,"message":message}))
}
fn bad() -> Error {
    error(400, "invalid_request", "Проверьте поля и типы запроса")
}
pub(super) fn unavailable() -> Error {
    error(503, "unavailable", "Локальная библиотека недоступна")
}
fn missing() -> Error {
    error(404, "not_found", "Запись не найдена")
}
fn quota() -> Error {
    error(409, "quota", "Исчерпан лимит библиотеки")
}
fn conflict() -> Error {
    error(409, "stale", "Данные изменились, перечитайте состояние")
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
            quota()
        } else {
            unavailable()
        }
    }
}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        unavailable()
    }
}
impl From<Diagnostic> for Error {
    fn from(d: Diagnostic) -> Self {
        Error(
            if d.code == "invalid_request" {
                400
            } else {
                422
            },
            json!(d),
        )
    }
}
fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or_else(unavailable)
}
fn array(v: &Value) -> Result<&[Value]> {
    v.as_array().map(Vec::as_slice).ok_or_else(unavailable)
}
fn parsed(s: String) -> Result<Value> {
    serde_json::from_str(&s).map_err(|_| unavailable())
}
fn audit(
    db: &Connection,
    op: &str,
    id: Option<&str>,
    rev: Option<u32>,
    binding: Option<&str>,
    generation: Option<i64>,
) -> Result<()> {
    db.execute(
        "INSERT INTO audit(operation,strategy_id,revision,binding_id,generation) VALUES(?,?,?,?,?)",
        params![op, id, rev, binding, generation],
    )?;
    db.execute(
        "DELETE FROM audit WHERE seq <= (SELECT max(seq)-256 FROM audit)",
        [],
    )?;
    Ok(())
}

pub(super) struct Library {
    methods: Catalog,
    db: Connection,
    identity: storage::Identity,
}
impl Library {
    pub(super) fn open(local: &std::path::Path) -> Result<Self> {
        let methods = Catalog::embedded().map_err(|_| unavailable())?;
        let (db, identity) = storage::open(local, &methods)?;
        Ok(Self {
            db,
            methods,
            identity,
        })
    }
    pub(super) fn run(&mut self, op: &str, bytes: &[u8]) -> Result<Vec<u8>> {
        let request = input::parse(op, bytes)?;
        self.identity.verify()?;
        let mode = if matches!(
            op,
            "create" | "copy" | "revise" | "delete" | "catalog" | "assign" | "unassign"
        ) {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        };
        let tx = self.db.transaction_with_behavior(mode)?;
        let methods = &self.methods;
        use input::Operation::*;
        let mut out = match request {
            Methods => json!(methods),
            State => rules::state(&tx, methods)?,
            List { offset, limit } => revisions::page(&tx, None, offset, limit)?,
            History {
                strategy_id,
                offset,
                limit,
            } => revisions::page(&tx, Some(&strategy_id), offset, limit)?,
            Get {
                strategy_id,
                revision,
            } => revisions::get(&tx, methods, &strategy_id, revision)?,
            Copy {
                strategy_id,
                revision,
            } => {
                let mut s = revisions::load(&tx, &strategy_id, revision)?;
                let obj = s.as_object_mut().ok_or_else(unavailable)?;
                obj.remove("id");
                obj.remove("revision");
                revisions::save(&tx, methods, op, None, &s.to_string())?
            }
            Create { strategy } => revisions::save(&tx, methods, op, None, strategy.get())?,
            Revise {
                strategy_id,
                expected_revision,
                strategy,
            } => revisions::save(
                &tx,
                methods,
                op,
                Some((&strategy_id, expected_revision)),
                strategy.get(),
            )?,
            Delete {
                strategy_id,
                expected_revision,
            } => revisions::delete(&tx, &strategy_id, expected_revision)?,
            Validate {
                strategy,
                binding_id,
                inventory,
            } => {
                let (_, report) =
                    revisions::check(methods, "preview", 1, strategy.get(), inventory)?;
                if let Some(id) = binding_id {
                    let c = rules::read(&tx)?;
                    let mut v = json!(c.assess(report, &id)?);
                    v["catalog_generation"] = json!(c.generation);
                    v
                } else {
                    json!(report)
                }
            }
            Catalog {
                expected_generation,
                catalog,
                component_names,
            } => rules::save(&tx, methods, expected_generation, &catalog, component_names)?,
            Assess {
                binding_id,
                strategy_id,
                revision,
                expected_generation,
            } => rules::select(
                &tx,
                methods,
                op,
                &binding_id,
                expected_generation,
                Some((strategy_id, revision)),
                false,
            )?,
            Assign {
                binding_id,
                strategy_id,
                revision,
                expected_generation,
                accept_needs_review,
            } => rules::select(
                &tx,
                methods,
                op,
                &binding_id,
                expected_generation,
                Some((strategy_id, revision)),
                accept_needs_review,
            )?,
            Unassign {
                binding_id,
                expected_generation,
            } => rules::select(
                &tx,
                methods,
                op,
                &binding_id,
                expected_generation,
                None,
                false,
            )?,
        };
        out["tested"] = json!(false);
        out["trial_status"] = json!("untested");
        let data = serde_json::to_vec(&out).map_err(|_| unavailable())?;
        if data.len() > 2 * 1024 * 1024 {
            return Err(quota());
        }
        tx.commit()?;
        Ok(data)
    }
}
