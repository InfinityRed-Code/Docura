//! Runs the JavaScript of PDF forms: formats, validation and calculations.
//!
//! The scripts run in an embedded interpreter (`boa`) that has no way out:
//! no file system, no network, no process, no host functions at all. The
//! state of the form goes in as JSON, the result comes back as JSON; the
//! Acrobat forms API the scripts expect (`getField`, `event`, `util`, the
//! `AF…` functions) is itself JavaScript inside the sandbox
//! (`acroform.js`). Loops and recursion are bounded, so a script that never
//! ends is stopped.
//!
//! There is no memory limit: a script can make the interpreter allocate
//! until the process runs out. The caller decides whether scripts of a
//! document run at all.

use std::collections::BTreeMap;

use boa_engine::{Context, Source};
use serde::{Deserialize, Serialize};

const API: &str = include_str!("acroform.js");

/// Backward jumps a script may take before it is stopped.
const LOOP_LIMIT: u64 = 2_000_000;
const RECURSION_LIMIT: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum ScriptError {
    #[error("form script engine: {0}")]
    Engine(String),
}

/// The scripts of a field (`/AA` entries K, V, C, F). Empty: none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Scripts {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub keystroke: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub validate: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub calculate: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub format: String,
}

impl Scripts {
    pub fn is_empty(&self) -> bool {
        self.keystroke.is_empty() && self.validate.is_empty() && self.calculate.is_empty() && self.format.is_empty()
    }
}

/// A field as the scripts see it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Field {
    /// The value: text, the export value of a ticked box, or "Off".
    pub value: String,
    /// "text", "checkbox", "radio", "combobox", "listbox", "pushbutton",
    /// "signature".
    pub kind: String,
    #[serde(rename = "defaultValue")]
    pub default_value: String,
    pub readonly: bool,
    pub required: bool,
    /// 0 visible, 1 hidden, 2 not printed, 3 printed only.
    pub display: u8,
    /// Shown texts and export values of a choice field.
    pub options: Vec<String>,
    pub exports: Vec<String>,
    pub scripts: Scripts,
}

/// A form: its fields by full name and the order of its calculations
/// (`/AcroForm /CO`).
#[derive(Debug, Clone, Default)]
pub struct Form {
    pub fields: BTreeMap<String, Field>,
    pub order: Vec<String>,
}

impl Form {
    /// Whether any field has a script.
    pub fn has_scripts(&self) -> bool {
        self.fields.values().any(|f| !f.scripts.is_empty())
    }
}

/// What a committed change did.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Outcome {
    /// The value was refused (keystroke or validate script); nothing else
    /// happened. `message` is what the script told the user.
    pub rejected: bool,
    pub message: String,
    /// New values, the changed field's included (a script may adjust it).
    pub values: BTreeMap<String, String>,
    /// What fields with a format show.
    pub display: BTreeMap<String, String>,
    /// Properties scripts set on fields, by field name: `readonly` and
    /// `required` (bool), `display` (0 visible, 1 hidden, 2 not printed,
    /// 3 printed only), and others the caller may ignore.
    #[serde(default)]
    pub props: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
    /// `app.alert` messages.
    pub alerts: Vec<String>,
    /// `console.println` output and script errors.
    pub log: Vec<String>,
}

#[derive(Serialize)]
struct Input<'a> {
    fields: &'a BTreeMap<String, Field>,
    order: &'a [String],
    changed: Option<&'a str>,
    value: &'a str,
}

/// Runs what a committed value sets off: `changed` is the field and its
/// new value; without it every calculation and format runs (after a reset,
/// or when the form was changed in the designer).
pub fn commit(form: &Form, changed: Option<(&str, &str)>) -> Result<Outcome, ScriptError> {
    run("__commit", form, changed)
}

/// Runs `script` as the click on `field` (a button's action), then the
/// calculations and formats that follow from what it changed.
pub fn action(form: &Form, field: &str, script: &str) -> Result<Outcome, ScriptError> {
    run("__action", form, Some((field, script)))
}

fn run(entry: &str, form: &Form, changed: Option<(&str, &str)>) -> Result<Outcome, ScriptError> {
    let engine = |e: String| ScriptError::Engine(e);
    let input = Input { fields: &form.fields, order: &form.order, changed: changed.map(|c| c.0), value: changed.map_or("", |c| c.1) };
    let json = serde_json::to_string(&input).map_err(|e| engine(e.to_string()))?;
    // A JSON string is a JavaScript string literal.
    let literal = serde_json::to_string(&json).map_err(|e| engine(e.to_string()))?;

    let mut ctx = Context::default();
    ctx.runtime_limits_mut().set_loop_iteration_limit(LOOP_LIMIT);
    ctx.runtime_limits_mut().set_recursion_limit(RECURSION_LIMIT);
    ctx.eval(Source::from_bytes(API)).map_err(|e| engine(e.to_string()))?;
    let out = ctx.eval(Source::from_bytes(&format!("{entry}({literal})"))).map_err(|e| engine(e.to_string()))?;
    let text = out.as_string().map(|s| s.to_std_string_escaped()).ok_or_else(|| engine("no result".into()))?;
    serde_json::from_str(&text).map_err(|e| engine(e.to_string()))
}
