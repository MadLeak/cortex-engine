//! The engine's curator verbs behind `cortex_curate`, in process: where `cortex_mcp.py` builds the verb's command line
//! (`curate_argv`) and runs the vault's `brain.py`, this takes the arguments `curate_check` already checked against the
//! engine's parser spec and calls the Rust engine's own function for the verb, producing the exit code, stdout and
//! stderr `interpret` reads.
//!
//! What the Rust engine has: all 21 curator verbs — the graph writes (`new`, `link`, `unlink`, `move`, `promote`,
//! `demote`, `rename`, `status`, `edit`) and the maintenance verbs (`lint`, `doctor`, `activity`, `questions`, `ideas`,
//! `affinity`, `layers`, `externals`, `build`, `consolidate`, `external`, `prepush`).
//!
//! One thing the command line of Python does that this does not: argparse's own complaint about a value of the wrong
//! type (a word where `limit` takes a number) carries its `usage:` preamble there; here the complaint is the same
//! sentence without it, still exit code 2 and still "The arguments were wrong: fix them and retry.".
use crate::actions::scalar;
use crate::engine::Run;
use cortex_index::{curate as c, maint as m};
use serde_json::{Map, Value};
use std::path::Path;

/// The verbs of `cortex_curate` the Rust engine has.
pub const PORTED: [&str; 21] = [
    "activity",
    "affinity",
    "build",
    "consolidate",
    "demote",
    "doctor",
    "edit",
    "external",
    "externals",
    "ideas",
    "layers",
    "link",
    "lint",
    "move",
    "new",
    "prepush",
    "promote",
    "questions",
    "rename",
    "status",
    "unlink",
];

/// Whether the Rust engine has this verb.
pub fn is_ported(verb: &str) -> bool {
    PORTED.contains(&verb)
}

/// What `curate_argv` leaves out: `None`, `false`, an empty list or an empty string.
fn given<'a>(args: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    match args.get(name) {
        None | Some(Value::Null) | Some(Value::Bool(false)) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::Array(a)) if a.is_empty() => None,
        Some(v) => Some(v),
    }
}

fn one(args: &Map<String, Value>, name: &str) -> Option<String> {
    given(args, name).map(scalar)
}

fn req(args: &Map<String, Value>, name: &str) -> String {
    one(args, name).unwrap_or_default()
}

fn many(args: &Map<String, Value>, name: &str) -> Option<Vec<String>> {
    given(args, name).map(|v| match v {
        Value::Array(l) => l.iter().map(scalar).collect(),
        other => vec![scalar(other)],
    })
}

fn flag(args: &Map<String, Value>, name: &str) -> bool {
    given(args, name).is_some()
}

/// argparse's `type=int`: a value that is not a whole number is exit code 2.
fn int(args: &Map<String, Value>, name: &str, flag: &str) -> Result<Option<i64>, Run> {
    match one(args, name) {
        None => Ok(None),
        Some(v) => v.trim().parse::<i64>().map(Some).map_err(|_| Run {
            code: 2,
            out: String::new(),
            err: format!("argument {flag}: invalid int value: '{v}'"),
        }),
    }
}

fn written(r: Result<String, cortex_index::write::BrainError>) -> Run {
    match r {
        Ok(msg) => Run::ok(vec![msg]),
        Err(e) => Run::fail(e.msg, i32::from(e.code)),
    }
}

fn maint(f: impl FnOnce(&mut Vec<String>) -> Result<u8, cortex_index::write::BrainError>) -> Run {
    let mut out = Vec::new();
    let r = f(&mut out);
    Run::from_maint(r, out)
}

/// Runs `verb` on the vault at `root` with arguments `curate_check` accepted. `verb` is one of [`PORTED`].
pub fn run(root: &Path, verb: &str, a: &Map<String, Value>) -> Run {
    match dispatch(root, verb, a) {
        Ok(r) | Err(r) => r,
    }
}

fn dispatch(root: &Path, verb: &str, a: &Map<String, Value>) -> Result<Run, Run> {
    Ok(match verb {
        "new" => written(c::new(
            root,
            &c::NewArgs {
                layer: int(a, "layer", "--layer")?.unwrap_or_default(),
                typ: one(a, "type"),
                up: one(a, "up"),
                title: req(a, "title"),
                summary: req(a, "summary"),
                aliases: many(a, "aliases"),
                source: one(a, "source"),
                system: many(a, "system"),
                verify_intent: one(a, "verify_intent"),
                verify_keywords: many(a, "verify_keywords"),
                verify: many(a, "verify"),
            },
        )),
        "link" => written(c::link(
            root,
            &c::LinkArgs {
                source: req(a, "source"),
                target: req(a, "target"),
                typ: req(a, "type"),
                reason: req(a, "reason"),
            },
        )),
        "unlink" => written(c::unlink(root, &req(a, "source"), &req(a, "target"))),
        "move" => written(c::move_node(root, &req(a, "title"), &req(a, "up"))),
        "promote" => written(c::promote(root, &req(a, "title"))),
        "demote" => written(c::demote(
            root,
            &req(a, "title"),
            &req(a, "up"),
            one(a, "type").as_deref(),
        )),
        "rename" => written(c::rename(root, &req(a, "old"), &req(a, "new"))),
        "status" => written(c::status(root, &req(a, "title"), &req(a, "status"))),
        "edit" => written(c::edit(
            root,
            &c::EditArgs {
                title: req(a, "title"),
                section: one(a, "section"),
                text: one(a, "text"),
                append: one(a, "append"),
                summary: one(a, "summary"),
            },
        )),
        "affinity" => maint(|o| m::cmd_affinity(root, o)),
        "doctor" => maint(|o| m::doctor::cmd_doctor(root, o)),
        "lint" => {
            let args = m::audit::LintArgs {
                fix: flag(a, "fix"),
                quiet: flag(a, "quiet"),
            };
            maint(|o| m::audit::cmd_lint(root, &args, o))
        }
        "activity" => {
            let args = m::ActivityArgs {
                event: req(a, "event"),
                nodes: one(a, "nodes"),
                note: one(a, "note"),
                alarm: flag(a, "alarm"),
            };
            maint(|o| m::cmd_activity(root, &args, o))
        }
        "questions" => {
            let args = m::QuestionsArgs {
                action: req(a, "action"),
                file: one(a, "file"),
                limit: int(a, "limit", "--limit")?.unwrap_or(100),
            };
            maint(|o| m::cmd_questions(root, &args, o))
        }
        "ideas" => {
            let args = m::ideas::IdeasArgs {
                min_count: int(a, "min_count", "--min-count")?.unwrap_or(4),
                limit: int(a, "limit", "--limit")?.unwrap_or(5),
                dry_run: flag(a, "dry_run"),
            };
            maint(|o| m::ideas::cmd_ideas(root, &args, o))
        }
        "externals" => {
            let args = m::ExternalsArgs {
                clean: flag(a, "clean"),
            };
            maint(|o| m::cmd_externals(root, &args, o))
        }
        "layers" => {
            let args = m::layers::LayersArgs {
                to: int(a, "to", "--to")?,
            };
            maint(|o| m::layers::cmd_layers(root, &args, o))
        }
        "build" => {
            let args = cortex_index::build::BuildArgs {
                quiet: flag(a, "quiet"),
            };
            maint(|o| cortex_index::build::cmd_build(root, &args, o))
        }
        "consolidate" => {
            let args = cortex_index::consolidate::ConsolidateArgs {
                apply: flag(a, "apply"),
            };
            maint(|o| cortex_index::consolidate::cmd_consolidate(root, &args, o))
        }
        "external" => {
            let action = req(a, "action");
            if action != "add" {
                return Err(Run {
                    code: 2,
                    out: String::new(),
                    err: format!("argument action: invalid choice: '{action}' (choose from 'add')"),
                });
            }
            let args = cortex_index::consolidate::ExternalAddArgs {
                title: req(a, "title"),
                in_vault: req(a, "in_vault"),
                note: req(a, "note"),
            };
            maint(|o| cortex_index::consolidate::cmd_external_add(root, &args, o))
        }
        "prepush" => {
            let args = cortex_index::build::PrepushArgs {
                remote: req(a, "remote"),
                url: req(a, "url"),
            };
            maint(|o| cortex_index::build::cmd_prepush(&args, o))
        }
        other => Run::not_ported(other),
    })
}
