//! Named jobs track a user's decisions, not a second copy of asset marks.
//! Only a job's source is fixed. Current photos and marks come from the normal
//! asset queries when the user opens it.
use anyhow::{ensure, Result};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{parse, Core};
use crate::ImportBatch;

mod store;
pub(super) use store::{preserve_local_source, verify_scope};

#[derive(Serialize)]
struct Workflow {
    id: String,
    name: String,
    library_id: String,
    library_name: String,
    source_unavailable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    import_batch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    batch: Option<ImportBatch>,
    stages: Vec<String>,
    completed: usize,
    archived: bool,
    revision: u64,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Get {
    id: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Binding {
    root: String,
    storage_id: Option<String>,
    #[serde(default)]
    source_prefix: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    name: String,
    library_id: String,
    expected_binding: Option<Binding>,
    folder: Option<String>,
    import_batch_id: Option<String>,
    stages: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    id: String,
    expected_revision: u64,
    name: Option<String>,
    stages: Option<Vec<String>>,
    completed: Option<usize>,
    archived: Option<bool>,
}

fn label(value: &str, limit: usize) -> Result<String> {
    let value = value.trim();
    ensure!(
        !value.is_empty()
            && value.chars().count() <= limit
            && !value
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
        "E_INVALID: Expected a single-line name of 1 to {limit} characters"
    );
    Ok(value.to_owned())
}

fn stages(values: &[String]) -> Result<Vec<String>> {
    ensure!(
        (1..=12).contains(&values.len()),
        "E_INVALID: A workflow needs 1 to 12 stages"
    );
    values.iter().map(|value| label(value, 32)).collect()
}

impl Create {
    fn validate(mut self) -> Result<Self> {
        self.name = label(&self.name, 100)?;
        self.stages = stages(&self.stages)?;
        self.folder = self.folder.filter(|f| !f.is_empty());
        ensure!(
            !self.library_id.trim().is_empty(),
            "E_INVALID: Missing library ID"
        );
        if let Some(folder) = &self.folder {
            ensure!(
                self.import_batch_id.is_none(),
                "E_INVALID: Choose a folder or an import batch"
            );
            ensure!(
                !folder.contains('\\')
                    && !folder.chars().any(char::is_control)
                    && folder.as_bytes().get(1..3) != Some(b":/")
                    && !folder
                        .split('/')
                        .any(|part| matches!(part, "" | "." | "..")),
                "E_INVALID: Expected a library-relative folder"
            );
        }
        if let Some(batch) = &self.import_batch_id {
            ensure!(!batch.trim().is_empty(), "E_INVALID: Missing batch ID");
        }
        Ok(self)
    }
}

impl Workflow {
    fn apply(&mut self, change: Update) -> Result<bool> {
        ensure!(
            self.revision == change.expected_revision,
            "E_CONFLICT: This workflow changed. Reload it before trying again"
        );
        let edit = change.name.is_some() || change.stages.is_some();
        ensure!(
            [edit, change.completed.is_some(), change.archived.is_some()]
                .into_iter()
                .filter(|v| *v)
                .count()
                == 1,
            "E_INVALID: Edit a workflow, confirm one stage, or change its archive state separately"
        );
        if let Some(archived) = change.archived {
            let changed = archived != self.archived;
            self.archived = archived;
            return Ok(changed);
        }
        ensure!(
            !self.archived && !self.source_unavailable,
            "E_CONFLICT: The workflow is archived or its source is unavailable"
        );
        if let Some(completed) = change.completed {
            ensure!(
                completed <= self.stages.len() && self.completed.abs_diff(completed) <= 1,
                "E_INVALID: Confirm or reopen one stage at a time"
            );
            let changed = completed != self.completed;
            self.completed = completed;
            return Ok(changed);
        }
        let mut changed = false;
        if let Some(name) = change.name {
            let name = label(&name, 100)?;
            changed = name != self.name;
            self.name = name;
        }
        if let Some(values) = change.stages {
            let next = stages(&values)?;
            ensure!(
                next.starts_with(&self.stages[..self.completed])
                    && (self.completed == self.stages.len()) == (self.completed == next.len()),
                "E_INVALID: Only pending stages can change. Reopen a completed stage first"
            );
            changed |= next != self.stages;
            self.stages = next;
        }
        Ok(changed)
    }
}

impl Core {
    pub(super) fn workflow_command(&self, command: &str, params: Value) -> Result<Value> {
        if command == "workflow.list" {
            ensure!(
                params == json!({}),
                "E_INVALID: Workflow list takes no parameters"
            );
            let items = {
                let db = self.db()?;
                let tx = db.unchecked_transaction()?;
                store::load(&tx, None)?
            };
            return Ok(json!({ "items": items }));
        }
        if command == "workflow.get" {
            let args: Get = parse(params)?;
            ensure!(!args.id.trim().is_empty(), "E_INVALID: Missing workflow ID");
            let item = {
                let db = self.db()?;
                let tx = db.unchecked_transaction()?;
                store::get(&tx, &args.id)?
            };
            return Ok(serde_json::to_value(item)?);
        }
        // A single immediate transaction serializes revision checks with
        // writes and keeps source validation atomic with library rebinding.
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let workflow = match command {
            "workflow.create" => store::create(&tx, parse::<Create>(params)?.validate()?)?,
            "workflow.update" => store::update(&tx, parse(params)?)?,
            _ => unreachable!("only workflow commands reach this handler"),
        };
        tx.commit()?;
        drop(db);
        Ok(serde_json::to_value(workflow)?)
    }
}
