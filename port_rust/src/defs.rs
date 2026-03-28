use std::collections::HashMap;

use crate::hints::{ArgHint, BreakMode, DocStringValue, IndentValue};

fn warn_json(filepath: &str, context: &str, msg: &str) {
    eprintln!("JSON definition: {context}: {msg} in {filepath:?}!");
}

const fn json_type_name(val: &serde_json::Value) -> &'static str {
    match val {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// Function/macro/special-form type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SymbolType {
    Func,
    Macro,
    Special,
}

/// Maximum number of arguments.
#[derive(Clone, Debug)]
pub enum NargsMax {
    Count(u32),
    Many,
    Unevalled,
}

/// Hints that live on `FnArity` (definition data from JSON / local defs).
/// Superset of per-node Hints: includes `args/args_native`.
/// These are read-only templates. Clone is OK (config data).
#[derive(Clone, Debug, Default)]
pub struct FnArityHints {
    pub is_data: bool,
    pub break_mode: Option<BreakMode>,
    pub break_point_overflow: bool,
    pub group: Option<(u32, u32)>,
    pub indent: Option<IndentValue>,
    pub doc_string: Option<DocStringValue>,
    pub args: Option<Vec<ArgHint>>,
    pub args_native: Option<Vec<ArgHint>>,
}

/// Definition data for a function/macro/special-form.
/// Stored in `FmtDefs.fn_arity`. Read-only after construction. Clone is OK.
#[derive(Clone, Debug)]
pub struct FnArity {
    pub symbol_type: SymbolType,
    pub nargs_min: u32,
    pub nargs_max: NargsMax,
    pub hints: Option<FnArityHints>,
}

/// Function definition data, hints about when to wrap arguments.
#[derive(Clone, Debug, Default)]
pub struct FmtDefs {
    pub fn_arity: HashMap<String, FnArity>,
}

impl FmtDefs {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Remove unused identifiers using a `fn_used` set.
    pub fn prune_unused(&mut self, fn_used: &std::collections::HashSet<String>) {
        self.fn_arity.retain(|k, _| fn_used.contains(k));
    }

    /// Load definitions from JSON files.
    pub fn from_json_files(&mut self, paths: impl Iterator<Item = String>) {
        for filepath in paths {
            if let Err(e) = self.load_json_file(&filepath) {
                eprintln!("JSON definition: error ({e}) parsing {filepath:?}!");
            }
        }
    }

    fn load_json_file(&mut self, filepath: &str) -> Result<(), Box<dyn std::error::Error>> {
        let contents = std::fs::read_to_string(filepath)?;
        let json: serde_json::Value = serde_json::from_str(&contents)?;

        if let Some(obj) = json.as_object() {
            for key in obj.keys() {
                if key != "functions" {
                    warn_json(filepath, "top-level", &format!("unexpected key {key:?}"));
                }
            }
        }

        let functions = match json.get("functions") {
            Some(serde_json::Value::Object(m)) => m,
            Some(other) => {
                warn_json(
                    filepath,
                    "top-level",
                    &format!(
                        "\"functions\" must be an object, got {}",
                        json_type_name(other)
                    ),
                );
                return Ok(());
            }
            None => return Ok(()),
        };

        // First pass: parse and insert all entries.
        for (key, val) in functions {
            match val {
                serde_json::Value::Array(arr) => {
                    if let Some(fn_arity) = parse_fn_arity_array(arr, filepath, key) {
                        self.fn_arity.insert(key.clone(), fn_arity);
                    }
                }
                serde_json::Value::String(_) => {
                    // Alias -- handled in second pass.
                }
                _ => {
                    warn_json(
                        filepath,
                        &format!("function {key:?}"),
                        &format!("expected a list or string, got {}", json_type_name(val)),
                    );
                }
            }
        }

        // Second pass: resolve aliases.
        let aliases: Vec<(String, String)> = functions
            .iter()
            .filter_map(|(k, v)| {
                if let serde_json::Value::String(target) = v {
                    Some((k.clone(), target.clone()))
                } else {
                    None
                }
            })
            .collect();

        for (key, alias_target) in aliases {
            let mut target = alias_target.clone();
            let mut visited = std::collections::HashSet::new();
            let context = format!("function {key:?}");
            loop {
                if visited.contains(&target) {
                    warn_json(
                        filepath,
                        &context,
                        &format!("alias {key:?} -> {alias_target:?} cycle"),
                    );
                    break;
                }
                visited.insert(target.clone());
                match self.fn_arity.get(&target) {
                    Some(resolved) => {
                        let resolved = resolved.clone();
                        self.fn_arity.insert(key, resolved);
                        break;
                    }
                    None => {
                        // Check if it's an alias to another alias in the original JSON.
                        if let Some(serde_json::Value::String(next)) = functions.get(&target) {
                            target = next.clone();
                        } else {
                            warn_json(
                                filepath,
                                &context,
                                &format!("alias {key:?} -> {alias_target:?} not found"),
                            );
                            break;
                        }
                    }
                }
            }
        }

        Ok(())
    }
}

// Indices into the `[symbol_type, nargs_min, nargs_max, hints]` JSON array.
const FN_ARITY_IDX_SYMBOL_TYPE: usize = 0;
const FN_ARITY_IDX_NARGS_MIN: usize = 1;
const FN_ARITY_IDX_NARGS_MAX: usize = 2;
const FN_ARITY_IDX_HINTS: usize = 3;

/// Parse a `[symbol_type, nargs_min, nargs_max, hints_or_null]` JSON array into `FnArity`.
fn parse_fn_arity_array(
    arr: &[serde_json::Value],
    filepath: &str,
    fn_name: &str,
) -> Option<FnArity> {
    let context = format!("function {fn_name:?}");

    if arr.len() != 4 {
        warn_json(
            filepath,
            &context,
            &format!("expected 4 elements, got {}", arr.len()),
        );
        return None;
    }

    let symbol_type = match arr[FN_ARITY_IDX_SYMBOL_TYPE].as_str() {
        Some("func") => SymbolType::Func,
        Some("macro") => SymbolType::Macro,
        Some("special") => SymbolType::Special,
        Some(other) => {
            warn_json(filepath, &context, &format!("unknown type {other:?}"));
            return None;
        }
        None => {
            warn_json(filepath, &context, "type must be a string");
            return None;
        }
    };

    let nargs_min = arr[FN_ARITY_IDX_NARGS_MIN].as_u64().map_or_else(
        || {
            if !arr[FN_ARITY_IDX_NARGS_MIN].is_null() {
                warn_json(filepath, &context, "nargs_min must be a number");
            }
            0
        },
        |n| n as u32,
    );

    let nargs_max = if let Some(n) = arr[FN_ARITY_IDX_NARGS_MAX].as_u64() {
        NargsMax::Count(n as u32)
    } else {
        match arr[FN_ARITY_IDX_NARGS_MAX].as_str() {
            Some("many") => NargsMax::Many,
            Some("unevalled") => NargsMax::Unevalled,
            Some(other) => {
                warn_json(filepath, &context, &format!("unknown nargs_max {other:?}"));
                return None;
            }
            None => {
                warn_json(filepath, &context, "nargs_max must be a number or string");
                return None;
            }
        }
    };

    let hints = if arr[FN_ARITY_IDX_HINTS].is_null()
        || (arr[FN_ARITY_IDX_HINTS].is_object()
            && arr[FN_ARITY_IDX_HINTS].as_object().unwrap().is_empty())
    {
        None
    } else {
        parse_fn_arity_hints(&arr[FN_ARITY_IDX_HINTS], filepath, &context)
    };

    Some(FnArity {
        symbol_type,
        nargs_min,
        nargs_max,
        hints,
    })
}

/// Valid keys for the hints object.
const VALID_HINT_KEYS: &[&str] = &[
    "indent",
    "break",
    "break_point",
    "doc-string",
    "group",
    "args",
    "args_native",
    "is_data",
];

/// Valid keys for per-argument property objects.
const VALID_PROP_KEYS: &[&str] = &["if", "newline", "is_data", "break", "children", "group"];

/// Parse the hints JSON object into `FnArityHints`.
#[must_use]
pub fn parse_fn_arity_hints(
    val: &serde_json::Value,
    filepath: &str,
    context: &str,
) -> Option<FnArityHints> {
    let Some(obj) = val.as_object() else {
        warn_json(
            filepath,
            context,
            &format!("expected an object for hints, got {}", json_type_name(val)),
        );
        return None;
    };

    for key in obj.keys() {
        if !VALID_HINT_KEYS.contains(&key.as_str()) {
            warn_json(filepath, context, &format!("unexpected hint {key:?}"));
        }
    }

    let mut h = FnArityHints::default();

    if let Some(v) = obj.get("is_data") {
        match v.as_bool() {
            Some(b) => h.is_data = b,
            None => warn_json(filepath, context, "\"is_data\" must be a boolean"),
        }
    }

    if let Some(v) = obj.get("break") {
        match v.as_str() {
            Some("always") => h.break_mode = Some(BreakMode::Always),
            Some("multi") => h.break_mode = Some(BreakMode::Multi),
            Some("to_wrap") => h.break_mode = Some(BreakMode::ToWrap),
            Some(other) => warn_json(
                filepath,
                context,
                &format!("unknown \"break\" value {other:?}"),
            ),
            None => warn_json(filepath, context, "\"break\" must be a string"),
        }
    }

    if let Some(v) = obj.get("break_point") {
        match v.as_str() {
            Some("overflow") => h.break_point_overflow = true,
            Some(other) => warn_json(
                filepath,
                context,
                &format!("unknown \"break_point\" value {other:?}"),
            ),
            None => warn_json(filepath, context, "\"break_point\" must be a string"),
        }
    }

    if let Some(v) = obj.get("group") {
        match v.as_array() {
            Some(arr) if arr.len() == 2 => match (arr[0].as_u64(), arr[1].as_u64()) {
                (Some(a), Some(b)) => h.group = Some((a as u32, b as u32)),
                _ => warn_json(filepath, context, "\"group\" elements must be numbers"),
            },
            Some(arr) => warn_json(
                filepath,
                context,
                &format!("\"group\" must have 2 elements, got {}", arr.len()),
            ),
            None => warn_json(filepath, context, "\"group\" must be an array"),
        }
    }

    if let Some(v) = obj.get("indent") {
        if let Some(n) = v.as_i64() {
            h.indent = Some(IndentValue::Int(n as i32));
        } else if let Some(s) = v.as_str() {
            if s == "defun" {
                h.indent = Some(IndentValue::Defun);
            } else {
                h.indent = Some(IndentValue::FnRef(s.to_string()));
            }
        }
    }

    if let Some(v) = obj.get("doc-string") {
        if let Some(n) = v.as_i64() {
            h.doc_string = Some(DocStringValue::Int(n as i32));
        } else if let Some(s) = v.as_str() {
            h.doc_string = Some(DocStringValue::FnRef(s.to_string()));
        }
    }

    if let Some(v) = obj.get("args") {
        h.args = parse_args_hints(v, filepath, context);
    }
    if let Some(v) = obj.get("args_native") {
        h.args_native = parse_args_hints(v, filepath, context);
    }

    Some(h)
}

/// Parse per-argument formatting rules from JSON.
fn parse_args_hints(
    val: &serde_json::Value,
    filepath: &str,
    context: &str,
) -> Option<Vec<ArgHint>> {
    let Some(arr) = val.as_array() else {
        warn_json(
            filepath,
            context,
            &format!("expected a list, got {}", json_type_name(val)),
        );
        return None;
    };
    let mut result = Vec::with_capacity(arr.len());
    for item in arr {
        let pair = match item.as_array() {
            Some(a) if a.len() == 2 => a,
            _ => {
                warn_json(
                    filepath,
                    context,
                    &format!("args entry must be a 2-element list, got {item:?}"),
                );
                continue;
            }
        };
        let Some(range) = parse_arg_range(&pair[0]) else {
            continue;
        };
        let Some(props) = parse_arg_props(&pair[1], filepath, context) else {
            continue;
        };
        result.push(ArgHint { range, props });
    }
    Some(result)
}

fn parse_arg_range(val: &serde_json::Value) -> Option<Vec<Option<i32>>> {
    let arr = val.as_array()?;
    let mut result = Vec::with_capacity(arr.len());
    for item in arr {
        if item.is_null() {
            result.push(None);
        } else {
            result.push(Some(item.as_i64()? as i32));
        }
    }
    Some(result)
}

fn parse_arg_props(
    val: &serde_json::Value,
    filepath: &str,
    context: &str,
) -> Option<crate::hints::ArgProps> {
    let Some(obj) = val.as_object() else {
        warn_json(
            filepath,
            context,
            &format!("expected an object, got {}", json_type_name(val)),
        );
        return None;
    };

    for key in obj.keys() {
        if !VALID_PROP_KEYS.contains(&key.as_str()) {
            warn_json(filepath, context, &format!("unexpected property {key:?}"));
        }
    }

    let mut props = crate::hints::ArgProps {
        newline: false,
        is_data: false,
        group: None,
        break_mode: None,
        children: None,
        condition: None,
    };

    if let Some(v) = obj.get("newline") {
        match v.as_bool() {
            Some(b) => props.newline = b,
            None => warn_json(filepath, context, "\"newline\" must be a boolean"),
        }
    }
    if let Some(v) = obj.get("is_data") {
        match v.as_bool() {
            Some(b) => props.is_data = b,
            None => warn_json(filepath, context, "\"is_data\" must be a boolean"),
        }
    }
    if let Some(v) = obj.get("break") {
        match v.as_str() {
            Some("always") => props.break_mode = Some(BreakMode::Always),
            Some("multi") => props.break_mode = Some(BreakMode::Multi),
            Some("to_wrap") => props.break_mode = Some(BreakMode::ToWrap),
            Some(other) => warn_json(
                filepath,
                context,
                &format!("unknown \"break\" value {other:?}"),
            ),
            None => warn_json(filepath, context, "\"break\" must be a string"),
        }
    }
    if let Some(v) = obj.get("group") {
        if let Some(arr) = v.as_array()
            && arr.len() == 2
            && let (Some(a), Some(b)) = (arr[0].as_u64(), arr[1].as_u64())
        {
            props.group = Some((a as u32, b as u32));
        }
        if props.group.is_none() {
            warn_json(filepath, context, "\"group\" must be [int, int]");
        }
    }
    if let Some(v) = obj.get("children") {
        props.children = parse_args_hints(v, filepath, context);
    }
    if let Some(v) = obj.get("if") {
        props.condition = parse_condition(v, filepath, context);
    }

    Some(props)
}

fn parse_condition(
    val: &serde_json::Value,
    filepath: &str,
    context: &str,
) -> Option<crate::hints::Condition> {
    use crate::hints::{CmpOp, CmpProp, CmpValue, Condition};

    let arr = match val.as_array() {
        Some(a) if !a.is_empty() => a,
        _ => {
            warn_json(
                filepath,
                context,
                &format!("condition must be a non-empty list, got {val:?}"),
            );
            return None;
        }
    };
    let Some(op) = arr[0].as_str() else {
        warn_json(filepath, context, "condition operator must be a string");
        return None;
    };

    match op {
        "and" => {
            if arr.len() < 2 {
                warn_json(
                    filepath,
                    context,
                    &format!("{op:?} requires at least 1 argument"),
                );
                return None;
            }
            let conds: Option<Vec<_>> = arr[1..]
                .iter()
                .map(|v| parse_condition(v, filepath, context))
                .collect();
            Some(Condition::And(conds?))
        }
        "or" => {
            if arr.len() < 2 {
                warn_json(
                    filepath,
                    context,
                    &format!("{op:?} requires at least 1 argument"),
                );
                return None;
            }
            let conds: Option<Vec<_>> = arr[1..]
                .iter()
                .map(|v| parse_condition(v, filepath, context))
                .collect();
            Some(Condition::Or(conds?))
        }
        "not" => {
            if arr.len() != 2 {
                warn_json(
                    filepath,
                    context,
                    &format!("\"not\" takes exactly 1 argument, got {}", arr.len() - 1),
                );
                return None;
            }
            let c = parse_condition(&arr[1], filepath, context)?;
            Some(Condition::Not(Box::new(c)))
        }
        "==" | "!=" | ">=" | ">" | "<=" | "<" => {
            if arr.len() != 3 {
                warn_json(
                    filepath,
                    context,
                    &format!("{:?} takes exactly 2 arguments, got {}", op, arr.len() - 1),
                );
                return None;
            }
            let cmp_op = match op {
                "==" => CmpOp::Eq,
                "!=" => CmpOp::Ne,
                ">=" => CmpOp::Ge,
                ">" => CmpOp::Gt,
                "<=" => CmpOp::Le,
                "<" => CmpOp::Lt,
                _ => unreachable!(),
            };
            let prop = match arr[1].as_str() {
                Some("children_count") => CmpProp::ChildrenCount,
                Some("bracket_type") => CmpProp::BracketType,
                Some(other) => {
                    warn_json(
                        filepath,
                        context,
                        &format!("unknown condition property {other:?}"),
                    );
                    return None;
                }
                None => {
                    warn_json(filepath, context, "condition property must be a string");
                    return None;
                }
            };
            let value = if let Some(n) = arr[2].as_i64() {
                CmpValue::Int(n as i32)
            } else if let Some(s) = arr[2].as_str() {
                CmpValue::Str(s.to_string())
            } else {
                warn_json(
                    filepath,
                    context,
                    "condition value must be a number or string",
                );
                return None;
            };
            Some(Condition::Cmp {
                op: cmp_op,
                prop,
                value,
            })
        }
        _ => {
            warn_json(
                filepath,
                context,
                &format!("unknown condition operator {op:?}"),
            );
            None
        }
    }
}
