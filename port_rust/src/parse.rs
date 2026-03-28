use crate::span::Span;
use crate::syntax_tree::{BracketType, Node, NodeIndex, NodeKind, SexpData, SexpIndex, SyntaxTree};

use std::fmt;

#[derive(Debug)]
pub struct FmtError(pub String);

impl fmt::Display for FmtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for FmtError {}

/// Return true if the hash should be connected to the following text.
/// True when text starts with `#` but NOT `#'`.
#[must_use]
pub fn is_hash_prefix_special_case(text: &str) -> bool {
    text.starts_with('#') && !text.starts_with("#'")
}

fn is_prefix_symbol(text: &str) -> bool {
    text.bytes()
        .all(|b| matches!(b, b'#' | b',' | b'\'' | b'`'))
        || is_hash_prefix_special_case(text)
}

/// Parse the file buffer, returning (`first_line_unparsed`, tree, `root_index`).
/// Takes ownership of the input buffer and stores it in the tree.
///
/// # Errors
/// Returns `FmtError` on unbalanced or mismatched brackets, or an
/// unterminated string literal.
///
/// # Panics
/// Never: the `sexp_ctx.pop()` on a closing bracket is only reached after
/// the `sexp_level == 0` check above it has already returned `Err`, so the
/// stack always has an entry to pop.
pub fn parse_file(input_buf: String) -> Result<(String, SyntaxTree, SexpIndex), FmtError> {
    let buf: &str = &input_buf;
    let bytes = buf.as_bytes();
    let mut tree = SyntaxTree::new();
    let mut pos: usize = 0;
    let mut line: u32 = 0;
    let mut line_has_contents = false;

    // Fake top-level S-expression.
    let root_sexp_index = tree.add_sexp(SexpData::new(Span::default(), BracketType::Round));
    let root_node_index = tree.add_node(Node {
        force_newline: false,
        original_lines: (0, 0),
        kind: NodeKind::Sexp(root_sexp_index),
    });

    // Stack of sexp indices for nesting.
    let mut sexp_ctx: Vec<SexpIndex> = vec![root_sexp_index];
    let mut sexp_level: usize = 0;

    // Handle shebang line.
    let first_line_unparsed = if pos < bytes.len() && bytes[pos] == b'#' {
        let beg = pos;
        while pos < bytes.len() {
            if bytes[pos] == b'\n' {
                pos += 1;
                line += 1;
                break;
            }
            pos += 1;
        }
        buf[beg..pos].to_string()
    } else {
        String::new()
    };

    while pos < bytes.len() {
        let c = bytes[pos];
        match c {
            b'(' | b'[' => {
                let bt = if c == b'(' {
                    BracketType::Round
                } else {
                    BracketType::Square
                };
                let si = tree.add_sexp(SexpData::new(Span::default(), bt));
                let ni = tree.add_node(Node {
                    force_newline: false,
                    original_lines: (line, line),
                    kind: NodeKind::Sexp(si),
                });
                tree.sexp_mut(sexp_ctx[sexp_level]).nodes.push(ni);
                sexp_ctx.push(si);
                sexp_level += 1;
                line_has_contents = true;
                pos += 1;
            }
            b')' | b']' => {
                let bt = if c == b')' {
                    BracketType::Round
                } else {
                    BracketType::Square
                };
                let close_char = c as char;
                if sexp_level == 0 {
                    return Err(FmtError(format!(
                        "additional closing bracket {close_char:?}, line {line}"
                    )));
                }
                let si = sexp_ctx.pop().unwrap();
                sexp_level -= 1;
                if tree.sexp(si).bracket_type != bt {
                    return Err(FmtError(format!(
                        "closing bracket {close_char:?} line {line}, unmatched bracket types"
                    )));
                }
                let ni = tree.node_for_sexp(si);
                if tree.node(ni).original_lines.1 != line {
                    tree.node_mut(ni).original_lines.1 = line;
                }
                line_has_contents = true;
                pos += 1;
            }
            b'"' => {
                // String literal.
                let line_beg = line;
                pos += 1; // skip opening quote
                let data_start = pos;
                let mut is_slash = false;
                while pos < bytes.len() {
                    let ch = bytes[pos];
                    if ch == b'"' && !is_slash {
                        break;
                    }
                    if ch == b'\\' {
                        is_slash = !is_slash;
                    } else {
                        is_slash = false;
                        if ch == b'\n' {
                            line += 1;
                        }
                    }
                    pos += 1;
                }
                if pos >= bytes.len() {
                    return Err(FmtError(format!(
                        "unterminated string literal at line {line}"
                    )));
                }
                let data_end = pos;
                pos += 1; // skip closing quote
                let span = Span::new(data_start, data_end);
                let lines = line - line_beg;
                let ni = tree.add_node(Node {
                    force_newline: false,
                    original_lines: (line_beg, line),
                    kind: NodeKind::String { data: span, lines },
                });
                tree.sexp_mut(sexp_ctx[sexp_level]).nodes.push(ni);
                line_has_contents = true;
            }
            b';' => {
                // Comment.
                pos += 1; // skip ';'
                let data_start = pos;
                while pos < bytes.len() && bytes[pos] != b'\n' && bytes[pos] != b'\r' {
                    pos += 1;
                }
                let data_end = pos;
                let is_own_line = !line_has_contents;
                let span = Span::new(data_start, data_end);
                let ni = tree.add_node(Node {
                    force_newline: false,
                    original_lines: (line, line),
                    kind: NodeKind::Comment {
                        data: span,
                        is_own_line,
                    },
                });
                tree.sexp_mut(sexp_ctx[sexp_level]).nodes.push(ni);
                line_has_contents = true;
                // Don't advance past '\n' here; the '\n' case handles it.
            }
            b'\n' => {
                line += 1;
                if !line_has_contents {
                    let ni = tree.add_node(Node {
                        force_newline: false,
                        original_lines: (line, line),
                        kind: NodeKind::Ws,
                    });
                    tree.sexp_mut(sexp_ctx[sexp_level]).nodes.push(ni);
                }
                line_has_contents = false;
                pos += 1;
            }
            b' ' | b'\t' | b'\r' => {
                pos += 1;
            }
            _ => {
                // Symbol.
                let beg = pos;
                let mut is_slash = false;
                loop {
                    let ch = bytes[pos];
                    if ch == b'\\' {
                        is_slash = !is_slash;
                    } else {
                        is_slash = false;
                    }
                    pos += 1;
                    if pos >= bytes.len() {
                        break;
                    }
                    let next = bytes[pos];
                    if next == b'\n' {
                        break;
                    }
                    if !is_slash
                        && matches!(
                            next,
                            b'(' | b')' | b'[' | b']' | b';' | b' ' | b'\t' | b'\r' | b'"'
                        )
                    {
                        break;
                    }
                }

                let mut end = pos;

                // Special support for character literals.
                let text = &buf[beg..end];
                if text.starts_with('?')
                    && pos < bytes.len()
                    && (text.len() == 1
                        || (text.len() >= 4
                            && text.as_bytes()[text.len() - 1] == b'-'
                            && text.as_bytes()[text.len() - 2].is_ascii_alphabetic()
                            && text.as_bytes()[text.len() - 3] == b'\\'))
                {
                    end = pos + 1;
                    pos += 1;
                }

                let span = Span::new(beg, end);
                let ni = tree.add_node(Node {
                    force_newline: false,
                    original_lines: (line, line),
                    kind: NodeKind::Symbol(span),
                });
                tree.sexp_mut(sexp_ctx[sexp_level]).nodes.push(ni);
                line_has_contents = true;
            }
        }
    }

    if sexp_level != 0 {
        return Err(FmtError(format!(
            "unbalanced S-expressions at file-end, found {sexp_level} levels, expected 0"
        )));
    }

    // Update root end line.
    tree.node_mut(root_node_index).original_lines.1 = line;

    // Finalize parse.
    finalize_parse(&mut tree, buf, root_sexp_index);

    // Transfer ownership of the source buffer into the tree.
    tree.buf = input_buf;

    Ok((first_line_unparsed, tree, root_sexp_index))
}

/// Absorb prefix symbols into S-expressions and build `nodes_only_code`.
fn finalize_parse(tree: &mut SyntaxTree, buf: &str, sexp_index: SexpIndex) {
    let mut new_nodes = std::mem::take(&mut tree.sexp_mut(sexp_index).nodes);
    let mut did_merge_prefix = false;

    // Connect: ' (  to '(
    // Forward pass: if an S-expression is preceded by a symbol that is
    // only quote/hash/comma chars, absorb it as the sexp's prefix.
    if new_nodes.len() > 1 {
        let mut prev_ni = new_nodes[0];
        for &ni in &new_nodes[1..] {
            if let NodeKind::Sexp(si) = tree.node(ni).kind
                && let NodeKind::Symbol(span) = tree.node(prev_ni).kind
                && is_prefix_symbol(span.as_str(buf))
            {
                tree.sexp_mut(si).prefix = span;

                // Tombstone the absorbed prefix symbol, then compact once below.
                if let NodeKind::Symbol(span_mut) = &mut tree.node_mut(prev_ni).kind {
                    *span_mut = Span::default();
                }
                did_merge_prefix = true;
            }
            prev_ni = ni;
        }
    }

    let mut code_nodes = Vec::with_capacity(new_nodes.len());
    let mut code_children = Vec::new();

    if did_merge_prefix {
        let mut write = 0;
        for read in 0..new_nodes.len() {
            let ni = new_nodes[read];
            if matches!(tree.node(ni).kind, NodeKind::Symbol(span) if span.is_empty()) {
                continue;
            }

            new_nodes[write] = ni;
            write += 1;

            if tree.node(ni).kind.is_code() {
                code_nodes.push(ni);
                if let NodeKind::Sexp(si) = tree.node(ni).kind {
                    code_children.push(si);
                }
            }
        }
        new_nodes.truncate(write);
    } else {
        for &ni in &new_nodes {
            if tree.node(ni).kind.is_code() {
                code_nodes.push(ni);
                if let NodeKind::Sexp(si) = tree.node(ni).kind {
                    code_children.push(si);
                }
            }
        }
    }

    tree.sexp_mut(sexp_index).nodes = new_nodes;
    tree.sexp_mut(sexp_index).nodes_only_code = code_nodes;

    // Recurse into child sexps.
    for si in code_children {
        finalize_parse(tree, buf, si);
    }
}

/// Strip leading/trailing blank lines, limit consecutive blank lines.
pub fn finalize_style(tree: &mut SyntaxTree, sexp_index: SexpIndex, empty_lines: u32) {
    let mut nodes = std::mem::take(&mut tree.sexp_mut(sexp_index).nodes);

    // Strip trailing blank lines.
    while nodes
        .last()
        .is_some_and(|&ni| matches!(tree.node(ni).kind, NodeKind::Ws))
    {
        nodes.pop();
    }

    // Strip leading blank lines.
    let first_non_ws = nodes
        .iter()
        .position(|&ni| !matches!(tree.node(ni).kind, NodeKind::Ws))
        .unwrap_or(nodes.len());
    if first_non_ws > 0 {
        nodes.drain(..first_non_ws);
    }

    // Limit consecutive blank lines (forward retain avoids O(n) shifts from middle remove).
    let mut count: u32 = 0;
    nodes.retain(|&ni| {
        if matches!(tree.nodes[ni.0 as usize].kind, NodeKind::Ws) {
            count += 1;
            count <= empty_lines
        } else {
            count = 0;
            true
        }
    });

    tree.sexp_mut(sexp_index).nodes = nodes;

    // Rebuild nodes_only_code after modification.
    let code_nodes: Vec<NodeIndex> = tree
        .sexp(sexp_index)
        .nodes
        .iter()
        .copied()
        .filter(|&ni| tree.node(ni).kind.is_code())
        .collect();
    tree.sexp_mut(sexp_index).nodes_only_code = code_nodes;

    // Recurse.
    let child_sexps: Vec<SexpIndex> = tree
        .sexp(sexp_index)
        .nodes_only_code
        .iter()
        .filter_map(|&ni| {
            if let NodeKind::Sexp(si) = tree.node(ni).kind {
                Some(si)
            } else {
                None
            }
        })
        .collect();

    for si in child_sexps {
        finalize_style(tree, si, empty_lines);
    }
}
