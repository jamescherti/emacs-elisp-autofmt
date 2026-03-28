use crate::FmtConfig;
use crate::defs::{FmtDefs, FnArity, FnArityHints, NargsMax, SymbolType};
use crate::hints::{
    ArgHint, BreakMode, CmpOp, CmpProp, CmpValue, Condition, DocStringValue, IndentValue,
};
use crate::syntax_tree::{BracketType, NodeIndex, NodeKind, SexpIndex, SyntaxTree};

// ---------------------------------------------------------------------------
// calc_force_newline
// ---------------------------------------------------------------------------

/// Initialize `force_newline` for all nodes in a sexp tree.
/// Matches Python's `NdSexp.calc_force_newline` (line 1510).
pub fn calc_force_newline(tree: &mut SyntaxTree, sexp_index: SexpIndex, use_native: bool) {
    let si = sexp_index.0 as usize;
    let mut force_newline = false;
    let mut prev_index: Option<NodeIndex> = None;

    for index in 0..tree.sexps[si].nodes.len() {
        let ni = tree.sexps[si].nodes[index];
        let n = ni.0 as usize;

        // Each node type sets its own force_newline.
        // Read kind fields first, then write force_newline (split borrow).
        match tree.nodes[n].kind {
            NodeKind::Symbol(_) => {
                tree.nodes[n].force_newline = false;
            }
            NodeKind::Ws => {
                tree.nodes[n].force_newline = true;
            }
            NodeKind::Comment { is_own_line, .. } => {
                tree.nodes[n].force_newline = is_own_line;
            }
            NodeKind::String { data, lines } => {
                let starts_with_nl =
                    !data.is_empty() && tree.buf.as_bytes()[data.beg as usize] == b'\n';
                tree.nodes[n].force_newline = !starts_with_nl && lines > 0;
            }
            NodeKind::Sexp(child_si) => {
                // Recurse into child sexp.
                calc_force_newline(tree, child_si, use_native);
            }
        }

        // Re-read after potential recursion.
        let ni = tree.sexps[si].nodes[index];
        let n = ni.0 as usize;

        // After a comment or whitespace, force the next node to newline.
        if !tree.nodes[n].force_newline
            && let Some(prev) = prev_index
        {
            let p = prev.0 as usize;
            let should_force = match tree.nodes[p].kind {
                NodeKind::Comment { .. } | NodeKind::Ws => true,
                NodeKind::Symbol(span) => {
                    // Always keep trailing back-slashes,
                    // these are used to define a string literal across multiple lines.
                    span.as_str(&tree.buf) == "\\"
                        && tree.nodes[p].original_lines.0 != tree.nodes[n].original_lines.0
                }
                _ => false,
            };
            if should_force {
                tree.nodes[n].force_newline = true;
            }
        }

        force_newline |= tree.nodes[n].force_newline;
        prev_index = Some(ni);
    }

    // Set the sexp's own node force_newline.
    // Non-native: true if any child has force_newline.
    // Native: always false.
    let sexp_ni = tree.node_for_sexp(sexp_index);
    tree.node_mut(sexp_ni).force_newline = if use_native { false } else { force_newline };
}

// ---------------------------------------------------------------------------
// apply_comment_force_newline
// ---------------------------------------------------------------------------

/// Ensure new-lines are properly inserted to prevent code being placed
/// at the end of a comment (turning it into a comment).
///
/// Special calculation for lines with comments on same line,
/// don't merge these lines since it would make it seem as if
/// the comment applies to the statements on that line.
///
/// Walks the tree directly (like Python's generator), no pre-collection.
pub fn apply_comment_force_newline(tree: &mut SyntaxTree, sexp_index: SexpIndex) {
    let si = sexp_index.0 as usize;
    if tree.sexps[si].nodes.is_empty() {
        return;
    }

    let first_ni = tree.sexps[si].nodes[0];
    let mut line_start_index = first_ni;
    let mut line_start_parent = sexp_index;

    comment_force_newline_walk(
        tree,
        sexp_index,
        &mut line_start_index,
        &mut line_start_parent,
        true,
    );
}

fn comment_force_newline_walk(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    line_start_index: &mut NodeIndex,
    line_start_parent: &mut SexpIndex,
    is_root: bool,
) {
    let si = sexp_index.0 as usize;
    let node_count = tree.sexps[si].nodes.len();

    for index in 0..node_count {
        let ni = tree.sexps[si].nodes[index];
        let n = ni.0 as usize;

        // Skip the very first node of the root (matches Python's `&pairs[1..]`).
        if is_root && index == 0 {
            // Still recurse into it if it's a sexp.
            if let NodeKind::Sexp(child_si) = tree.nodes[n].kind {
                comment_force_newline_walk(
                    tree,
                    child_si,
                    line_start_index,
                    line_start_parent,
                    false,
                );
            }
            continue;
        }

        // Check if this node is a non-own-line comment.
        let is_non_own_line_comment = matches!(
            tree.nodes[n].kind,
            NodeKind::Comment {
                is_own_line: false,
                ..
            }
        );

        if is_non_own_line_comment {
            let ls = line_start_index.0 as usize;
            let is_ws = matches!(tree.nodes[ls].kind, NodeKind::Ws);
            if !is_ws && !tree.nodes[ls].force_newline {
                let lsp = line_start_parent.0 as usize;
                let first_of_parent = !tree.sexps[lsp].nodes.is_empty()
                    && tree.sexps[lsp].nodes[0] == *line_start_index;
                if first_of_parent {
                    let parent_ni = tree.sexp_to_node[lsp];
                    tree.nodes[parent_ni.0 as usize].force_newline = true;
                } else {
                    tree.nodes[ls].force_newline = true;
                }
            }
        }

        // Track line changes.
        {
            let ls_line = tree.nodes[line_start_index.0 as usize].original_lines.0;
            let ni_line = tree.nodes[n].original_lines.0;
            if ls_line != ni_line {
                *line_start_index = ni;
                *line_start_parent = sexp_index;
            }
        }

        // Recurse into child sexps.
        if let NodeKind::Sexp(child_si) = tree.nodes[n].kind {
            comment_force_newline_walk(tree, child_si, line_start_index, line_start_parent, false);
        }
    }
}

// ---------------------------------------------------------------------------
// apply_relaxed_wrap
// ---------------------------------------------------------------------------

/// Wrap nodes in `node_parent`, without taking the fill column into account.
///
/// Applies grouping of :key value pairs or explicit group hints.
pub fn apply_relaxed_wrap(tree: &mut SyntaxTree, sexp_index: SexpIndex, use_native: bool) {
    let si = sexp_index.0 as usize;
    let has_group = tree.sexps[si].hints.has_group();
    let group_beg = tree.sexps[si].hints.group_beg as usize;
    let group_len = tree.sexps[si].hints.group_len as usize;

    let noc_len = tree.sexps[si].nodes_only_code.len();
    let (iter_start, use_group) = if has_group {
        (group_beg, true)
    } else {
        (tree.sexps[si].index_wrap_hint as usize, false)
    };

    if iter_start >= noc_len {
        return;
    }

    let iter_count = noc_len - iter_start;
    let i_last = if iter_count == 0 { 0 } else { iter_count - 1 };

    // Build set of nodes with trailing comment or newline.
    // Read-only scan of tree.sexps[si].nodes and tree.nodes[].kind.
    let mut nodes_with_trailing: std::collections::HashSet<NodeIndex> =
        std::collections::HashSet::new();
    {
        let mut prev: Option<NodeIndex> = None;
        for j in 0..tree.sexps[si].nodes.len() {
            let ni = tree.sexps[si].nodes[j];
            if matches!(
                tree.nodes[ni.0 as usize].kind,
                NodeKind::Comment { .. } | NodeKind::Ws
            ) && let Some(p) = prev
            {
                nodes_with_trailing.insert(p);
            }
            prev = Some(ni);
        }
    }

    let mut force_newline = false;

    if use_group {
        // For data lists, the first group stays on the opening line.
        let wrap_skip = if tree.sexps[si].hints.is_data {
            (tree.sexps[si].index_wrap_hint as usize).saturating_sub(group_beg)
        } else {
            0
        };
        for i in 0..iter_count {
            let node_index = tree.sexps[si].nodes_only_code[iter_start + i];
            let ok = (i % group_len) == 0 && i >= wrap_skip;
            if ok {
                tree.nodes[node_index.0 as usize].force_newline = true;
            }
            force_newline |= tree.nodes[node_index.0 as usize].force_newline;
        }
    } else {
        let mut node_prev: Option<NodeIndex> = None;
        for i in 0..iter_count {
            let node_index = tree.sexps[si].nodes_only_code[iter_start + i];
            let node_next: Option<NodeIndex> = if i == i_last {
                None
            } else {
                Some(tree.sexps[si].nodes_only_code[iter_start + i + 1])
            };

            // Keep pairs:
            //     (foo
            //       :keyword value)
            //
            // Or:
            //     (foo
            //       :keyword value
            //       :other other-value)
            //
            // But only pairs, so multiple non keyword values after the (keyword, value)
            // split onto their own lines.
            //
            //     (foo
            //       :keyword
            //       value
            //       other-value)
            //
            // .. Better for use-package `config` sections.
            //
            // But keep their pairs in the case of a blank line or comment.
            //     (foo
            //       :keyword value
            //
            //       other-value)
            //
            // .. Useful for macros such as `define-minor-mode` which have properties, then a &rest.
            let is_keyword_value_pair = node_prev.is_some_and(|prev| {
                matches!(tree.node(prev).kind, NodeKind::Symbol(_))
                    && tree.is_keyword_symbol(prev)
                    && (node_next.is_none()
                        || nodes_with_trailing.contains(&node_index)
                        || node_next.is_some_and(|nn| {
                            matches!(tree.node(nn).kind, NodeKind::Symbol(_))
                                && tree.is_keyword_symbol(nn)
                        }))
            });
            let ok = !is_keyword_value_pair;

            if ok {
                tree.nodes[node_index.0 as usize].force_newline = true;
            }
            force_newline |= tree.nodes[node_index.0 as usize].force_newline;

            node_prev = Some(node_index);
        }
    }

    if !use_native && force_newline {
        let parent_ni = tree.node_for_sexp(sexp_index);
        tree.node_mut(parent_ni).force_newline = true;
    }
}

// ---------------------------------------------------------------------------
// apply_relaxed_wrap_when_multiple_args
// ---------------------------------------------------------------------------

/// Relaxed wrap when 2+ arguments.
pub fn apply_relaxed_wrap_when_multiple_args(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    use_native: bool,
) {
    let sexp = tree.sexp(sexp_index);
    let noc_len = sexp.nodes_only_code.len() as u32;
    let iwh = sexp.index_wrap_hint;
    if noc_len.saturating_sub(iwh) > 1 {
        apply_relaxed_wrap(tree, sexp_index, use_native);
    }
}

// ---------------------------------------------------------------------------
// parse_local_defs
// ---------------------------------------------------------------------------

/// Extract definitions from the file being formatted.
///
/// Extracts function properties and argument counts from `defun`, `defsubst`,
/// `defadvice`, `iter-defun`, and `defmacro` forms.
pub fn parse_local_defs(tree: &SyntaxTree, defs: &mut FmtDefs, sexp_index: SexpIndex) {
    let buf: &str = &tree.buf;
    let sexp = tree.sexp(sexp_index);
    if !sexp.nodes_only_code.is_empty() && sexp.bracket_type == BracketType::Round {
        let first_ni = sexp.nodes_only_code[0];
        if let NodeKind::Symbol(span) = &tree.node(first_ni).kind {
            let first_sym = span.as_str(buf);
            let symbol_type = match first_sym {
                "defsubst" | "defun" | "defadvice" | "iter-defun" => Some(SymbolType::Func),
                "defmacro" => Some(SymbolType::Macro),
                _ => None,
            };

            if let Some(symbol_type) = symbol_type
                && sexp.nodes_only_code.len() >= 3
            {
                let node_symbol_ni = sexp.nodes_only_code[1];
                let node_args_ni = sexp.nodes_only_code[2];

                let symbol_name =
                    if let NodeKind::Symbol(sym_span) = &tree.node(node_symbol_ni).kind {
                        Some(sym_span.as_str(buf).to_string())
                    } else {
                        None
                    };

                let args_sexp_index = if let NodeKind::Sexp(si) = tree.node(node_args_ni).kind {
                    Some(si)
                } else {
                    None
                };

                if let (Some(symbol_name), Some(args_si)) = (symbol_name, args_sexp_index) {
                    let args_sexp = tree.sexp(args_si);
                    let mut arg_index_min: u32 = 0;
                    let mut arg_index_max: NargsMax = NargsMax::Count(0);
                    let mut hints: Option<FnArityHints> = None;

                    for (i, &arg_ni) in args_sexp.nodes_only_code.iter().enumerate() {
                        if let NodeKind::Symbol(arg_span) = &tree.node(arg_ni).kind {
                            let arg_str = arg_span.as_str(buf);
                            if arg_str == "&rest" {
                                arg_index_min = i as u32;
                                arg_index_max = NargsMax::Many;
                                break;
                            }
                            if arg_str == "&optional" {
                                arg_index_min = i as u32;
                                arg_index_max = NargsMax::Count(i as u32);
                                // Count remaining optional arguments. A following
                                // `&rest` (and its rest-arg) must not be counted; it
                                // makes the maximum unbounded (`Many`).
                                for j in (i + 1)..args_sexp.nodes_only_code.len() {
                                    if let NodeKind::Symbol(arg_optional_span) =
                                        &tree.node(args_sexp.nodes_only_code[j]).kind
                                    {
                                        if arg_optional_span.as_str(buf) == "&rest" {
                                            arg_index_max = NargsMax::Many;
                                            break;
                                        }
                                        arg_index_max = NargsMax::Count(j as u32);
                                    }
                                }
                                break;
                            }
                        }
                    }

                    // Check for `declare` form with indent/doc-string hints.
                    if (first_sym == "defun" || first_sym == "defmacro")
                        && sexp.nodes_only_code.len() >= 4
                    {
                        let node_decl_ni = find_declare_node(tree, sexp, 3);
                        if let Some(decl_si) = node_decl_ni {
                            let decl_sexp = tree.sexp(decl_si);
                            if decl_sexp.nodes_only_code.len() > 1
                                && let NodeKind::Symbol(decl_span) =
                                    &tree.node(decl_sexp.nodes_only_code[0]).kind
                                && decl_span.as_str(buf) == "declare"
                            {
                                parse_declare_entries(tree, decl_sexp, &symbol_name, &mut hints);
                            }
                        }
                    }

                    // Merge with existing hints from JSON overrides (if any),
                    // so inline `declare' adds to rather than replaces JSON rules.
                    if let Some(existing) = defs.fn_arity.get(&symbol_name)
                        && let Some(ref existing_hints) = existing.hints
                    {
                        match hints {
                            None => {
                                hints = Some(existing_hints.clone());
                            }
                            Some(ref mut h) => {
                                // Declare hints override JSON: use JSON as base, merge declare on top.
                                let mut merged = existing_hints.clone();
                                merge_fn_arity_hints(&mut merged, h);
                                *h = merged;
                            }
                        }
                    }

                    defs.fn_arity.insert(
                        symbol_name,
                        FnArity {
                            symbol_type,
                            nargs_min: arg_index_min,
                            nargs_max: arg_index_max,
                            hints,
                        },
                    );
                }
            }
        }
    }

    // Recurse into child sexps.
    for &ni in &tree.sexp(sexp_index).nodes_only_code {
        if let NodeKind::Sexp(child_si) = tree.node(ni).kind {
            parse_local_defs(tree, defs, child_si);
        }
    }
}

/// Process entries in a `(declare ...)` form, extracting formatting hints.
/// Handles standard pairs like `(indent N)` and `(elisp-autofmt ...)` forms.
fn parse_declare_entries(
    tree: &SyntaxTree,
    decl_sexp: &crate::syntax_tree::SexpData,
    symbol_name: &str,
    hints: &mut Option<FnArityHints>,
) {
    let buf: &str = &tree.buf;
    for &iter_ni in &decl_sexp.nodes_only_code[1..] {
        let NodeKind::Sexp(iter_si) = tree.node(iter_ni).kind else {
            continue;
        };
        let iter_sexp = tree.sexp(iter_si);
        if iter_sexp.nodes_only_code.len() < 2 {
            continue;
        }
        let key_span = match &tree.node(iter_sexp.nodes_only_code[0]).kind {
            NodeKind::Symbol(span) => *span,
            _ => continue,
        };
        if key_span.as_str(buf) == "elisp-autofmt" {
            let val_ni = iter_sexp.nodes_only_code[1];
            let json_val = sexp_node_to_json(tree, val_ni);
            if let Some(parsed) =
                crate::defs::parse_fn_arity_hints(&json_val, "<declare>", symbol_name)
            {
                let h = hints.get_or_insert_with(FnArityHints::default);
                merge_fn_arity_hints(h, &parsed);
            }
        } else if iter_sexp.nodes_only_code.len() == 2 {
            parse_declare_pair(tree, iter_sexp, hints);
        }
    }
}

/// Find the declare sexp node in a defun/defmacro.
/// Python logic: if `nodes_only_code`[3] is `NdString`, check `nodes_only_code`[4] for sexp;
/// otherwise check `nodes_only_code`[3] for sexp.
fn find_declare_node(
    tree: &SyntaxTree,
    sexp: &crate::syntax_tree::SexpData,
    beg: usize,
) -> Option<SexpIndex> {
    if beg >= sexp.nodes_only_code.len() {
        return None;
    }
    let ni_at_start = sexp.nodes_only_code[beg];
    match &tree.node(ni_at_start).kind {
        NodeKind::String { .. } => {
            // If there's a string at `start`, look at `start+1` for the sexp.
            if beg + 1 < sexp.nodes_only_code.len()
                && let NodeKind::Sexp(si) = tree.node(sexp.nodes_only_code[beg + 1]).kind
            {
                return Some(si);
            }
            None
        }
        NodeKind::Sexp(si) => Some(*si),
        _ => None,
    }
}

/// Merge `src` hints into `dst`, overwriting fields that are set in `src`.
fn merge_fn_arity_hints(dst: &mut FnArityHints, src: &FnArityHints) {
    if src.is_data {
        dst.is_data = true;
    }
    if src.break_mode.is_some() {
        dst.break_mode = src.break_mode;
    }
    if src.break_point_overflow {
        dst.break_point_overflow = true;
    }
    if src.group.is_some() {
        dst.group = src.group;
    }
    if src.indent.is_some() {
        dst.indent.clone_from(&src.indent);
    }
    if src.doc_string.is_some() {
        dst.doc_string.clone_from(&src.doc_string);
    }
    if src.args.is_some() {
        dst.args.clone_from(&src.args);
    }
    if src.args_native.is_some() {
        dst.args_native.clone_from(&src.args_native);
    }
}

/// Convert an AST node to a `serde_json::Value` for use as formatting hints.
///
/// - Symbols: numbers become Number, `t` becomes true, `nil` becomes null,
///   keywords (`:`) become string keys, other symbols become strings.
/// - Strings: become JSON strings.
/// - Sexp starting with keyword: becomes a JSON object (plist).
/// - Sexp otherwise: becomes a JSON array.
fn sexp_node_to_json(tree: &SyntaxTree, ni: NodeIndex) -> serde_json::Value {
    use serde_json::Value;
    let buf: &str = &tree.buf;
    match &tree.node(ni).kind {
        NodeKind::Symbol(span) => {
            let data = span.as_str(buf);
            if data == "t" {
                Value::Bool(true)
            } else if data == "nil" {
                Value::Null
            } else if let Ok(n) = data.parse::<i64>() {
                Value::Number(n.into())
            } else {
                Value::String(data.to_string())
            }
        }
        NodeKind::String { data, .. } => {
            let s = data.as_str(buf);
            // Strip surrounding quotes.
            let inner = if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
                &s[1..s.len() - 1]
            } else {
                s
            };
            Value::String(inner.to_string())
        }
        NodeKind::Sexp(si) => {
            let children = &tree.sexp(*si).nodes_only_code;
            if children.is_empty() {
                return Value::Array(vec![]);
            }
            // Plist: first child is a keyword symbol.
            if let NodeKind::Symbol(first_span) = &tree.node(children[0]).kind
                && first_span.starts_with_byte(buf.as_bytes(), b':')
            {
                let mut map = serde_json::Map::new();
                let mut i = 0;
                while i + 1 < children.len() {
                    if let NodeKind::Symbol(key_span) = &tree.node(children[i]).kind {
                        let key_str = key_span.as_str(buf);
                        // Strip leading ':' and convert hyphens to underscores.
                        let key = key_str[1..].replace('-', "_");
                        let val = sexp_node_to_json(tree, children[i + 1]);
                        map.insert(key, val);
                        i += 2;
                    } else {
                        break;
                    }
                }
                return Value::Object(map);
            }
            // Otherwise a list.
            Value::Array(
                children
                    .iter()
                    .map(|&c| sexp_node_to_json(tree, c))
                    .collect(),
            )
        }
        _ => Value::Null,
    }
}

/// Parse a `(key value)` pair from a declare form.
fn parse_declare_pair(
    tree: &SyntaxTree,
    pair_sexp: &crate::syntax_tree::SexpData,
    hints: &mut Option<FnArityHints>,
) {
    let buf: &str = &tree.buf;
    let node_key_ni = pair_sexp.nodes_only_code[0];
    let node_val_ni = pair_sexp.nodes_only_code[1];

    if let NodeKind::Symbol(key_span) = &tree.node(node_key_ni).kind {
        let key = key_span.as_str(buf);
        if key == "indent" {
            if let NodeKind::Symbol(val_span) = &tree.node(node_val_ni).kind {
                let val_str = val_span.as_str(buf);
                let h = hints.get_or_insert_with(FnArityHints::default);
                if let Ok(n) = val_str.parse::<i32>() {
                    h.indent = Some(IndentValue::Int(n));
                } else if val_str == "defun" {
                    h.indent = Some(IndentValue::Defun);
                } else {
                    h.indent = Some(IndentValue::FnRef(val_str.to_string()));
                }
            }
        } else if key == "doc-string"
            && let NodeKind::Symbol(val_span) = &tree.node(node_val_ni).kind
        {
            let val_str = val_span.as_str(buf);
            let h = hints.get_or_insert_with(FnArityHints::default);
            if let Ok(n) = val_str.parse::<i32>() {
                h.doc_string = Some(DocStringValue::Int(n));
            } else {
                h.doc_string = Some(DocStringValue::FnRef(val_str.to_string()));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// apply_rules_from_comments
// ---------------------------------------------------------------------------

/// Apply `format:on`/`format:off` and `format-next-line:on/off` directives from comments.
pub fn apply_rules_from_comments(tree: &mut SyntaxTree, sexp_index: SexpIndex) {
    let mut wrap_locked = false;
    let mut wrap_locked_next = false;
    let mut do_next_line = false;
    apply_rules_from_comments_walk(
        tree,
        sexp_index,
        &mut wrap_locked,
        &mut wrap_locked_next,
        &mut do_next_line,
    );
}

/// Recursive pre-order walk for `apply_rules_from_comments`.
/// Replaces the previous collect-into-Vec pattern with a direct walk,
/// passing mutable state through the recursion to preserve flat-iteration semantics.
fn apply_rules_from_comments_walk(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    wrap_locked: &mut bool,
    wrap_locked_next: &mut bool,
    do_next_line: &mut bool,
) {
    // Extract node kind data before mutating tree.
    enum NodeAction {
        Comment {
            comment_start: u32,
            comment_end: u32,
        },
        Sexp(SexpIndex),
        Other,
    }

    let autofmt_text = "format";
    let autofmt_text_next = "-next-line:";
    let si = sexp_index.0 as usize;

    for index in 0..tree.sexps[si].nodes.len() {
        let ni = tree.sexps[si].nodes[index];
        let n = ni.0 as usize;

        let action = match tree.nodes[n].kind {
            NodeKind::Comment { data, .. } => NodeAction::Comment {
                comment_start: data.beg,
                comment_end: data.end,
            },
            NodeKind::Sexp(child_si) => NodeAction::Sexp(child_si),
            _ => NodeAction::Other,
        };

        match action {
            NodeAction::Comment {
                comment_start,
                comment_end,
            } => {
                let comment = &tree.buf[comment_start as usize..comment_end as usize];
                let mut skip_reset = false;
                if let Some(autofmt_text_index) = comment.find(autofmt_text) {
                    // Ensure only ';', ' ', '\t' before the match.
                    let ok_prefix = comment[..autofmt_text_index]
                        .bytes()
                        .all(|b| b == b';' || b == b' ' || b == b'\t');

                    if ok_prefix {
                        let mut cindex = autofmt_text_index + autofmt_text.len();
                        let mut this_do_next_line = false;
                        let mut ok = true;

                        if cindex < comment.len() && comment.as_bytes()[cindex] == b':' {
                            cindex += 1;
                            this_do_next_line = false;
                        } else if comment[cindex..].starts_with(autofmt_text_next) {
                            cindex += autofmt_text_next.len();
                            this_do_next_line = true;
                        } else {
                            ok = false;
                        }

                        if ok {
                            // Skip whitespace.
                            while cindex < comment.len()
                                && (comment.as_bytes()[cindex] == b' '
                                    || comment.as_bytes()[cindex] == b'\t')
                            {
                                cindex += 1;
                            }

                            let bool_text = &comment[cindex..];
                            if bool_text.starts_with("on") {
                                let after = if bool_text.len() > 2 {
                                    bool_text.as_bytes()[2]
                                } else {
                                    0
                                };
                                if is_punctuation_space_or_empty(after) {
                                    if this_do_next_line {
                                        *wrap_locked_next = false;
                                    } else {
                                        *wrap_locked = false;
                                    }
                                    *do_next_line = this_do_next_line;
                                    skip_reset = true;
                                }
                            } else if bool_text.starts_with("off") {
                                let after = if bool_text.len() > 3 {
                                    bool_text.as_bytes()[3]
                                } else {
                                    0
                                };
                                if is_punctuation_space_or_empty(after) {
                                    if this_do_next_line {
                                        *wrap_locked_next = true;
                                    } else {
                                        *wrap_locked = true;
                                    }
                                    *do_next_line = this_do_next_line;
                                    skip_reset = true;
                                }
                            }
                        }
                    }
                }
                // If a valid format comment was found, skip the do_next_line reset
                // (equivalent to 'continue' in the original flat loop).
                if skip_reset {
                    continue;
                }
            }
            NodeAction::Sexp(child_si) => {
                if *do_next_line {
                    if *wrap_locked_next {
                        tree.sexps[child_si.0 as usize].wrap_locked = true;
                        apply_rules_recursive_locked(tree, child_si);
                    }
                } else if *wrap_locked {
                    tree.sexps[child_si.0 as usize].wrap_locked = true;
                    apply_rules_recursive_locked(tree, child_si);
                }
                // Recurse into children (pre-order walk continues inside).
                apply_rules_from_comments_walk(
                    tree,
                    child_si,
                    wrap_locked,
                    wrap_locked_next,
                    do_next_line,
                );
            }
            NodeAction::Other => {}
        }

        // Ensure the comment afterwards is immediately afterwards.
        *do_next_line = false;
    }
}

/// Check if byte is punctuation, space, tab, or 0 (end of string).
fn is_punctuation_space_or_empty(b: u8) -> bool {
    if b == 0 {
        return true; // empty
    }
    if b == b' ' || b == b'\t' {
        return true;
    }
    // Punctuation check (ASCII punctuation ranges).
    (b'!'..=b'/').contains(&b)
        || (b':'..=b'@').contains(&b)
        || (b'['..=b'`').contains(&b)
        || (b'{'..=b'~').contains(&b)
}

// ---------------------------------------------------------------------------
// apply_rules_recursive_locked
// ---------------------------------------------------------------------------

/// Recursively apply new-lines based on the input, needed so existing formatting can be kept.
/// Used for `format:off` and `--fmt-quoted=0` support.
pub fn apply_rules_recursive_locked(tree: &mut SyntaxTree, sexp_index: SexpIndex) {
    // Walk all nodes recursively. Track original line to detect line changes.

    // We need the parent sexp's original line. In Python this is `node_parent.original_lines[0]`.
    // The sexp's own node has original_lines. Find it.
    let parent_line = tree.node(tree.node_for_sexp(sexp_index)).original_lines.0;

    let mut prev_line = parent_line;
    apply_rules_recursive_locked_walk(tree, sexp_index, &mut prev_line);
}

/// Inline recursive walk for `apply_rules_recursive_locked`.
/// Replaces the previous collect-into-Vec pattern with a direct walk using split borrows.
fn apply_rules_recursive_locked_walk(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    prev_line: &mut u32,
) {
    let si = sexp_index.0 as usize;
    for index in 0..tree.sexps[si].nodes.len() {
        let ni = tree.sexps[si].nodes[index];
        let n = ni.0 as usize;
        if let NodeKind::Sexp(child_si) = tree.nodes[n].kind {
            tree.sexps[child_si.0 as usize].wrap_locked = true;
        }
        if *prev_line != tree.nodes[n].original_lines.0 {
            tree.nodes[n].force_newline = true;
            *prev_line = tree.nodes[n].original_lines.0;
        }
        // Recurse into child sexps.
        if let NodeKind::Sexp(child_si) = tree.nodes[n].kind {
            apply_rules_recursive_locked_walk(tree, child_si, prev_line);
        }
    }
}

// ---------------------------------------------------------------------------
// resolve_arg_range
// ---------------------------------------------------------------------------

/// Resolve an argument range list into a (start, end) exclusive range.
///
/// Supports:
/// - `[0]` - single index.
/// - `[2, null]` - from index 2 to end.
/// - `[0, -1]` - all but last.
/// - `[-1]` - last only.
/// - `[1, 3]` - indices 1, 2.
fn resolve_arg_range(arg_range: &[Option<i32>], num_items: usize) -> (usize, usize) {
    let resolve_index = |index: i32| -> i32 {
        if index < 0 {
            num_items as i32 + index
        } else {
            index
        }
    };

    let beg_raw = arg_range.first().copied().flatten().unwrap_or(0);
    let beg = resolve_index(beg_raw);

    let end = match arg_range.get(1) {
        None => beg + 1,
        Some(None) => num_items as i32,
        Some(Some(idx)) => resolve_index(*idx),
    };

    // Clamp to valid bounds.
    let beg = beg.max(0).min(num_items as i32) as usize;
    let end = end.max(beg as i32).min(num_items as i32) as usize;

    (beg, end)
}

// ---------------------------------------------------------------------------
// _eval_condition
// ---------------------------------------------------------------------------

/// Recursively evaluate a condition against a node.
fn eval_condition(tree: &SyntaxTree, ni: NodeIndex, condition: &Condition) -> bool {
    match condition {
        Condition::And(conds) => conds.iter().all(|c| eval_condition(tree, ni, c)),
        Condition::Or(conds) => conds.iter().any(|c| eval_condition(tree, ni, c)),
        Condition::Not(c) => !eval_condition(tree, ni, c),
        Condition::Cmp { op, prop, value } => eval_condition_cmp(tree, ni, op, prop, value),
    }
}

fn eval_condition_cmp(
    tree: &SyntaxTree,
    ni: NodeIndex,
    op: &CmpOp,
    prop: &CmpProp,
    value: &CmpValue,
) -> bool {
    match prop {
        CmpProp::ChildrenCount => {
            let actual = if let NodeKind::Sexp(si) = tree.node(ni).kind {
                tree.sexp(si).nodes_only_code.len() as i32
            } else {
                0
            };
            let value_int = match value {
                CmpValue::Int(n) => *n,
                CmpValue::Str(s) => s.parse::<i32>().unwrap_or(0),
            };
            match op {
                CmpOp::Eq => actual == value_int,
                CmpOp::Ne => actual != value_int,
                CmpOp::Ge => actual >= value_int,
                CmpOp::Gt => actual > value_int,
                CmpOp::Le => actual <= value_int,
                CmpOp::Lt => actual < value_int,
            }
        }
        CmpProp::BracketType => {
            let actual = if let NodeKind::Sexp(si) = tree.node(ni).kind {
                tree.sexp(si).bracket_type.pair_str()
            } else {
                ""
            };
            let value_str = match value {
                CmpValue::Str(s) => s.as_str(),
                CmpValue::Int(_) => "",
            };
            match op {
                CmpOp::Eq => actual == value_str,
                CmpOp::Ne => actual != value_str,
                // Ordered comparisons on strings don't make much sense but be consistent.
                CmpOp::Ge => actual >= value_str,
                CmpOp::Gt => actual > value_str,
                CmpOp::Le => actual <= value_str,
                CmpOp::Lt => actual < value_str,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// _apply_hint_props
// ---------------------------------------------------------------------------

/// Apply hint properties to a single node.
fn apply_hint_props(
    tree: &mut SyntaxTree,
    cfg: &FmtConfig,
    ni: NodeIndex,
    props: &crate::hints::ArgProps,
) {
    // Check condition before applying any properties.
    if let Some(ref condition) = props.condition
        && !eval_condition(tree, ni, condition)
    {
        return;
    }

    if props.newline {
        tree.node_mut(ni).force_newline = true;
    }

    if let NodeKind::Sexp(si) = tree.node(ni).kind {
        if props.is_data {
            tree.sexp_mut(si).hints.is_data = true;
        }

        if let Some((group_beg, group_len)) = props.group {
            let noc_len = tree.sexp(si).nodes_only_code.len() as u32;
            if noc_len > group_beg + group_len {
                tree.sexp_mut(si).hints.group_beg = group_beg;
                tree.sexp_mut(si).hints.group_len = group_len;
                tree.sexp_mut(si).hints.break_point_overflow = true;
                tree.sexp_mut(si).index_wrap_hint = group_beg + group_len;
            }
        }

        if let Some(ref break_val) = props.break_mode {
            match break_val {
                BreakMode::Always => {
                    apply_relaxed_wrap(tree, si, cfg.style.use_native);
                }
                BreakMode::Multi => {
                    apply_relaxed_wrap_when_multiple_args(tree, si, cfg.style.use_native);
                }
                BreakMode::ToWrap => {
                    // Default -- do nothing.
                }
            }
        }

        if let Some(ref children_hints) = props.children {
            let s = si.0 as usize;
            let num_children = tree.sexps[s].nodes_only_code.len();
            for child_hint in children_hints {
                let (beg, end) = resolve_arg_range(&child_hint.range, num_children);
                for j in beg..end {
                    let child_ni = tree.sexps[s].nodes_only_code[j];
                    apply_hint_props(tree, cfg, child_ni, &child_hint.props);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// apply_args_hints
// ---------------------------------------------------------------------------

/// Apply per-argument formatting rules from the `args` hint.
/// Arguments are 0-indexed from the first argument (excluding function symbol).
fn apply_args_hints(
    tree: &mut SyntaxTree,
    cfg: &FmtConfig,
    sexp_index: SexpIndex,
    args_hints: &[ArgHint],
) {
    let si = sexp_index.0 as usize;
    let noc_len = tree.sexps[si].nodes_only_code.len();
    let num_args = if noc_len == 0 { 0 } else { noc_len - 1 };

    for hint in args_hints {
        let (beg, end) = resolve_arg_range(&hint.range, num_args);
        for i in beg..end {
            let ni = tree.sexps[si].nodes_only_code[i + 1];
            apply_hint_props(tree, cfg, ni, &hint.props);
        }
    }
}

// ---------------------------------------------------------------------------
// apply_rules_recursive
// ---------------------------------------------------------------------------

/// Merge `FnArityHints` into a sexp's per-node `Hints`.
/// Pre-resolves `indent` and `doc_string` from their enum forms to plain i32.
fn merge_fn_arity_hints_into_sexp(
    tree: &mut SyntaxTree,
    defs: &FmtDefs,
    sexp_index: SexpIndex,
    fn_hints: &FnArityHints,
) {
    let hints = &mut tree.sexp_mut(sexp_index).hints;

    if fn_hints.is_data {
        hints.is_data = true;
    }
    if fn_hints.break_mode.is_some() {
        hints.break_mode = fn_hints.break_mode;
    }
    if fn_hints.break_point_overflow {
        hints.break_point_overflow = true;
    }
    if let Some((beg, len)) = fn_hints.group {
        hints.group_beg = beg;
        hints.group_len = len;
    }

    // Resolve indent.
    if let Some(ref indent_val) = fn_hints.indent {
        match indent_val {
            IndentValue::Int(n) => {
                hints.indent = *n;
                hints.indent_is_defun = false;
            }
            IndentValue::Defun => {
                // Use a sentinel; the actual value depends on context.
                // In the Python code, `indent` with value "defun" is stored as a string.
                // Here we store indent=0 and mark indent_is_defun=true.
                hints.indent = 0;
                hints.indent_is_defun = true;
            }
            IndentValue::FnRef(fn_name) => {
                // Look up the referenced function's indent.
                if let Some(target) = defs.fn_arity.get(fn_name.as_str())
                    && let Some(ref target_hints) = target.hints
                    && let Some(ref target_indent) = target_hints.indent
                {
                    match target_indent {
                        IndentValue::Int(n) => {
                            hints.indent = *n;
                            hints.indent_is_defun = false;
                        }
                        IndentValue::Defun => {
                            hints.indent = 0;
                            hints.indent_is_defun = true;
                        }
                        IndentValue::FnRef(_) => {
                            // Nested FnRef -- just use 0.
                            hints.indent = 0;
                        }
                    }
                }
            }
        }
    }

    // Resolve doc-string.
    if let Some(ref ds_val) = fn_hints.doc_string {
        match ds_val {
            DocStringValue::Int(n) => {
                hints.doc_string = *n;
            }
            DocStringValue::FnRef(fn_name) => {
                if let Some(target) = defs.fn_arity.get(fn_name.as_str())
                    && let Some(ref target_hints) = target.hints
                    && let Some(ref target_ds) = target_hints.doc_string
                    && let DocStringValue::Int(n) = target_ds
                {
                    hints.doc_string = *n;
                }
            }
        }
    }
}

/// Apply formatting rules based on function definitions.
///
/// Defines line breaks using rules set by:
/// - Function properties.
/// - Function argument count.
/// - Per-argument formatting rules (`args` hint).
pub fn apply_rules_recursive(tree: &mut SyntaxTree, cfg: &FmtConfig, sexp_index: SexpIndex) {
    let use_native = cfg.style.use_native;
    let mut wrap_locked = false;

    let si = sexp_index.0 as usize;
    let noc_len = tree.sexps[si].nodes_only_code.len();
    let bracket_type = tree.sexps[si].bracket_type;

    if noc_len > 0 && bracket_type == BracketType::Round {
        // Check for quoted prefix.
        let prefix_str = tree.sexps[si].prefix;
        if !cfg.use_quoted && prefix_str.as_str(&tree.buf).contains('\'') {
            wrap_locked = true;
        } else if let NodeKind::Symbol(span) = tree.node(tree.sexps[si].nodes_only_code[0]).kind {
            let sym_str = span.as_str(&tree.buf);
            let data_strip = sym_str.trim_end_matches(['-', '*']);

            // Check is_data hint.
            if tree.sexp(sexp_index).hints.is_data {
                // pass -- skip function lookup.
            } else {
                // Look up function definition (try stripped, then original).
                // No clone: cfg and tree are separate, borrows don't conflict.
                let fn_data_opt = cfg
                    .defs
                    .fn_arity
                    .get(data_strip)
                    .or_else(|| cfg.defs.fn_arity.get(sym_str));

                if let Some(fn_data) = fn_data_opt {
                    let symbol_type = fn_data.symbol_type;
                    let nargs_min = fn_data.nargs_min;

                    // Merge hints from fn_data into sexp hints.
                    if let Some(ref fn_hints) = fn_data.hints {
                        merge_fn_arity_hints_into_sexp(tree, &cfg.defs, sexp_index, fn_hints);
                    }

                    // Read back resolved hints.
                    let _hint_indent = tree.sexp(sexp_index).hints.indent;
                    let has_indent = tree.sexp(sexp_index).hints.has_indent();

                    if has_indent
                        && (symbol_type == SymbolType::Special || symbol_type == SymbolType::Macro)
                        && tree.sexp(sexp_index).hints.break_mode.is_none()
                    {
                        tree.sexp_mut(sexp_index).hints.break_mode = Some(BreakMode::Always);
                    }

                    // First symbol counts for 1, another since wrapping takes place after this argument.
                    tree.sexp_mut(sexp_index).index_wrap_hint = nargs_min + 1;

                    // Wrap the first argument, instead of the last argument
                    // so all arguments are at an equal level as having the last
                    // argument split from the rest doesn't signify an important difference.
                    if symbol_type == SymbolType::Func {
                        if !has_indent {
                            let break_point_overflow =
                                tree.sexp(sexp_index).hints.break_point_overflow;
                            if !break_point_overflow {
                                let noc_len = tree.sexp(sexp_index).nodes_only_code.len() as u32;
                                if tree.sexp(sexp_index).index_wrap_hint >= noc_len {
                                    tree.sexp_mut(sexp_index).index_wrap_hint = 1;
                                }
                            }
                        }
                    } else if symbol_type == SymbolType::Macro {
                        if matches!(fn_data.nargs_max, NargsMax::Many) {
                            // So (with ...) macros don't keep the first argument aligned.
                            tree.sexp_mut(sexp_index).wrap_all_or_nothing_hint = true;
                            tree.sexp_mut(sexp_index).hints.break_point_overflow = true;
                        }
                    } else if symbol_type == SymbolType::Special {
                        // Used for special forms `unwind-protect`, `progn` .. etc.
                        tree.sexp_mut(sexp_index).wrap_all_or_nothing_hint = true;
                        if tree.sexp(sexp_index).hints.break_mode.is_none() {
                            tree.sexp_mut(sexp_index).hints.break_mode = Some(BreakMode::Always);
                        }
                    }

                    // Doc-string hint.
                    let hint_docstring = tree.sexp(sexp_index).hints.doc_string;
                    if hint_docstring >= 0 {
                        let current_iwh = tree.sexp(sexp_index).index_wrap_hint;
                        if (hint_docstring as u32) < current_iwh {
                            tree.sexp_mut(sexp_index).index_wrap_hint = hint_docstring as u32;
                        }
                    }

                    // Group hint.
                    let has_group = tree.sexp(sexp_index).hints.has_group();
                    if has_group {
                        let group_beg = tree.sexp(sexp_index).hints.group_beg;
                        let group_len = tree.sexp(sexp_index).hints.group_len;
                        let noc_len = tree.sexp(sexp_index).nodes_only_code.len() as u32;
                        if noc_len > group_beg + group_len {
                            tree.sexp_mut(sexp_index).index_wrap_hint = group_beg + group_len;
                        } else {
                            // Group not in use -- clear it.
                            tree.sexp_mut(sexp_index).hints.group_beg = 0;
                            tree.sexp_mut(sexp_index).hints.group_len = 0;
                        }
                    }

                    // Apply per-argument formatting rules.
                    // No clone: borrow args from cfg.defs (separate from tree).
                    if cfg.use_wrap {
                        let args_hints_ref: Option<&Vec<ArgHint>> = if use_native {
                            fn_data
                                .hints
                                .as_ref()
                                .and_then(|h| h.args_native.as_ref().or(h.args.as_ref()))
                        } else {
                            fn_data.hints.as_ref().and_then(|h| h.args.as_ref())
                        };

                        if let Some(args_hints) = args_hints_ref {
                            apply_args_hints(tree, cfg, sexp_index, args_hints);
                        }

                        let break_mode = tree.sexp(sexp_index).hints.break_mode;
                        if let Some(bm) = break_mode {
                            match bm {
                                BreakMode::Always => {
                                    apply_relaxed_wrap(tree, sexp_index, use_native);
                                }
                                BreakMode::Multi => {
                                    apply_relaxed_wrap_when_multiple_args(
                                        tree, sexp_index, use_native,
                                    );
                                }
                                BreakMode::ToWrap => {
                                    // Default -- do nothing.
                                }
                            }
                        }
                    }
                } else {
                    // Unknown symbol: treat as a function call, wrapping after
                    // the first element (the function name).
                    tree.sexp_mut(sexp_index).index_wrap_hint = 1;
                }
            }
        }
    }

    if wrap_locked {
        if !tree.sexp(sexp_index).wrap_locked {
            tree.sexp_mut(sexp_index).wrap_locked = true;
            apply_rules_recursive_locked(tree, sexp_index);
        }
    } else {
        for i in 0..tree.sexps[si].nodes_only_code.len() {
            let ni = tree.sexps[si].nodes_only_code[i];
            if let NodeKind::Sexp(child_si) = tree.nodes[ni.0 as usize].kind {
                apply_rules_recursive(tree, cfg, child_si);
            }
            if !use_native && tree.nodes[ni.0 as usize].force_newline {
                let parent_ni = tree.sexp_to_node[si];
                tree.nodes[parent_ni.0 as usize].force_newline = true;
            }
        }
    }

    if !use_native {
        flush_newlines_from_nodes(tree, sexp_index);
    }
}

// ---------------------------------------------------------------------------
// flush_newlines_from_nodes
// ---------------------------------------------------------------------------

/// Ensure parent nodes are on their own-line when any of their children are multi-line.
/// (Non-native style.)
pub fn flush_newlines_from_nodes(tree: &mut SyntaxTree, sexp_index: SexpIndex) -> bool {
    // Split borrow: read from sexps/sexp_to_node, write to nodes.
    let si = sexp_index.0 as usize;
    let parent_ni = tree.sexp_to_node[si];
    let mut changed = false;
    if !tree.nodes[parent_ni.0 as usize].force_newline {
        for i in 0..tree.sexps[si].nodes_only_code.len() {
            let ni = tree.sexps[si].nodes_only_code[i];
            if tree.nodes[ni.0 as usize].force_newline {
                tree.nodes[parent_ni.0 as usize].force_newline = true;
                changed = true;
                break;
            }
        }
    }
    changed
}

/// Flush new-lines from children to parents, recursively. (Non-native style.)
pub fn flush_newlines_from_nodes_recursive(tree: &mut SyntaxTree, sexp_index: SexpIndex) -> bool {
    let si = sexp_index.0 as usize;
    let parent_ni = tree.sexp_to_node[si];
    let mut changed = false;

    for i in 0..tree.sexps[si].nodes_only_code.len() {
        let ni = tree.sexps[si].nodes_only_code[i];
        if tree.nodes[ni.0 as usize].force_newline
            && !tree.nodes[parent_ni.0 as usize].force_newline
        {
            changed = true;
            tree.nodes[parent_ni.0 as usize].force_newline = true;
        }
        if let NodeKind::Sexp(child_si) = tree.nodes[ni.0 as usize].kind {
            changed |= flush_newlines_from_nodes_recursive(tree, child_si);
        }
    }

    changed
}

/// Ensure some kinds of expressions are wrapped onto new lines. (Native style.)
///
/// A multi-line S-expression must always wrap onto the next line. e.g:
/// ```text
///    (a b c d (e
///              f
///              g))
/// ```
/// .. becomes:
/// ```text
///    (a b c d
///       (e
///        f
///        g))
/// ```
///
/// Function calls exempt the first argument (index 1), since a multi-line
/// first argument on the same line as the function name produces the
/// canonical:
/// ```text
///    (a (e
///        f
///        g))
/// ```
/// Data lists have no function-name exemption, so a multi-line value at
/// index 1 must also wrap.
pub fn flush_newlines_from_nodes_for_native(tree: &mut SyntaxTree, sexp_index: SexpIndex) -> bool {
    let si = sexp_index.0 as usize;
    let i_min = if tree.sexps[si].hints.is_data { 1 } else { 2 };
    let mut changed = false;
    for i in 0..tree.sexps[si].nodes_only_code.len() {
        if i >= i_min {
            let ni = tree.sexps[si].nodes_only_code[i];
            if let NodeKind::Sexp(child_si) = tree.nodes[ni.0 as usize].kind
                && !tree.nodes[ni.0 as usize].force_newline
                && tree.is_multiline(child_si)
            {
                tree.nodes[ni.0 as usize].force_newline = true;
                changed = true;
            }
        }
    }
    changed
}

/// Run `flush_newlines_from_nodes_for_native` recursively.
pub fn flush_newlines_from_nodes_for_native_recursive(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
) -> bool {
    let si = sexp_index.0 as usize;
    let i_min = if tree.sexps[si].hints.is_data { 1 } else { 2 };
    let mut changed = false;
    for i in 0..tree.sexps[si].nodes_only_code.len() {
        let ni = tree.sexps[si].nodes_only_code[i];
        if i >= i_min
            && let NodeKind::Sexp(child_si) = tree.nodes[ni.0 as usize].kind
            && !tree.nodes[ni.0 as usize].force_newline
            && tree.is_multiline(child_si)
        {
            tree.nodes[ni.0 as usize].force_newline = true;
            changed = true;
        }
        if let NodeKind::Sexp(child_si) = tree.nodes[ni.0 as usize].kind {
            changed |= flush_newlines_from_nodes_for_native_recursive(tree, child_si);
        }
    }
    changed
}

// ---------------------------------------------------------------------------
// scan_used_fn_defs
// ---------------------------------------------------------------------------

/// Fill `fn_used` with a list of definitions used in this document.
/// Used to implement `FmtDefs.prune_unused`.
pub fn scan_used_fn_defs(
    tree: &SyntaxTree,
    defs: &FmtDefs,
    sexp_index: SexpIndex,
    fn_used: &mut std::collections::HashSet<String>,
) {
    let buf: &str = &tree.buf;
    let sexp = tree.sexp(sexp_index);
    if !sexp.nodes_only_code.is_empty() {
        let first_ni = sexp.nodes_only_code[0];
        // When `is_data`, the `fn_arity` value should be ignored.
        if let NodeKind::Symbol(span) = &tree.node(first_ni).kind
            && !sexp.hints.is_data
        {
            let symbol = span.as_str(buf);
            if fn_used.insert(symbol.to_string()) {
                // Check if the symbol references other functions via hints.
                if let Some(fn_data) = defs.fn_arity.get(symbol)
                    && let Some(hints) = &fn_data.hints
                {
                    if let Some(ds) = &hints.doc_string
                        && let DocStringValue::FnRef(name) = ds
                    {
                        fn_used.insert(name.clone());
                    }
                    if let Some(indent) = &hints.indent
                        && let IndentValue::FnRef(name) = indent
                    {
                        fn_used.insert(name.clone());
                    }
                }
            }
        }
    }

    for &ni in &tree.sexp(sexp_index).nodes_only_code {
        if let NodeKind::Sexp(child_si) = tree.node(ni).kind {
            scan_used_fn_defs(tree, defs, child_si, fn_used);
        }
    }
}
