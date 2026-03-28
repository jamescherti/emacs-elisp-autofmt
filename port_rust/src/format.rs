use std::io::{self, Read, Write};

use crate::FmtConfig;
use crate::fmt_write::{FmtWriteCtx, StringSink, fmt_sexp};
use crate::parse::{self, FmtError, finalize_style};
use crate::rules;
use crate::solver;
use crate::syntax_tree::{Node, NodeIndex, NodeKind, SexpIndex, SyntaxTree};

/// Write to stdout, treating broken pipe as a silent success.
fn stdout_write(out: &mut impl Write, args: std::fmt::Arguments<'_>) -> Result<(), FmtError> {
    match out.write_fmt(args) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(FmtError(format!("stdout write failed: {e}"))),
    }
}

/// Write the root S-expression into a String.
fn write_file(
    tree: &SyntaxTree,
    cfg: &FmtConfig,
    root_sexp_index: SexpIndex,
    root_node_index: NodeIndex,
    first_line: &str,
) -> String {
    let buf: &str = &tree.buf;
    let mut output = String::with_capacity(buf.len() + buf.len() / 8);

    if !first_line.is_empty() {
        output.push_str(first_line);
    }

    let mut ctx = FmtWriteCtx::new(root_node_index);
    let mut sink = StringSink(&mut output);
    let _ = fmt_sexp(
        tree,
        root_sexp_index,
        root_node_index,
        cfg,
        &mut ctx,
        &mut sink,
        -1,
        None,
    );
    output.push('\n');
    output
}

/// Main file formatting function.
///
/// # Errors
/// Returns `FmtError` if `filepath`/stdin can't be read, the source fails
/// to parse, or the formatted output can't be written to `filepath`/stdout.
pub fn format_file(
    filepath: &str,
    cfg: &mut FmtConfig,
    line_range: Option<(u32, u32)>,
    use_stdin: bool,
    use_stdout: bool,
    use_diff_range: bool,
) -> Result<(), FmtError> {
    // Read input.
    let input_buf: String = if use_stdin || use_diff_range {
        let mut s = String::new();
        io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| FmtError(format!("failed to read stdin: {e}")))?;
        s
    } else {
        std::fs::read_to_string(filepath)
            .map_err(|e| FmtError(format!("failed to read {filepath:?}: {e}")))?
    };

    // Parse (moves input_buf into tree.buf).
    let (first_line, mut tree, root_sexp_index) = parse::parse_file(input_buf)?;

    let root_node_index = tree.node_for_sexp(root_sexp_index);

    // Extract local definitions.
    rules::parse_local_defs(&tree, &mut cfg.defs, root_sexp_index);

    // Check for a newline at file start (preserve for lexical-binding).
    let starts_with_blank_line = {
        let root_nodes = &tree.sexp(root_sexp_index).nodes;
        !root_nodes.is_empty() && matches!(tree.node(root_nodes[0]).kind, NodeKind::Ws)
    };

    // Finalize style (strip leading/trailing blanks, limit consecutive).
    finalize_style(&mut tree, root_sexp_index, cfg.empty_lines);

    // Re-insert leading blank line if it was present.
    if starts_with_blank_line {
        let ws_node = tree.add_node(Node {
            force_newline: false,
            original_lines: (0, 0),
            kind: NodeKind::Ws,
        });
        tree.sexp_mut(root_sexp_index).nodes.insert(0, ws_node);
    }

    // Initialize force_newline.
    rules::calc_force_newline(&mut tree, root_sexp_index, cfg.style.use_native);

    // Prevent code after comments.
    rules::apply_comment_force_newline(&mut tree, root_sexp_index);

    // Apply format: on/off directives.
    rules::apply_rules_from_comments(&mut tree, root_sexp_index);

    // Root's force_newline = true.
    tree.node_mut(root_node_index).force_newline = true;

    if cfg.use_wrap {
        // All root level nodes get their own line.
        let root_code_nodes: Vec<NodeIndex> = tree.sexp(root_sexp_index).nodes_only_code.clone();
        for &ni in &root_code_nodes {
            tree.node_mut(ni).force_newline = true;
        }

        // Lock content outside line range.
        if let Some((range_start, range_end)) = line_range {
            for &ni in &root_code_nodes {
                if let NodeKind::Sexp(si) = tree.node(ni).kind {
                    let lines = tree.node(ni).original_lines;
                    if lines.0 > range_end || lines.1 < range_start {
                        tree.sexp_mut(si).wrap_locked = true;
                        rules::apply_rules_recursive_locked(&mut tree, si);
                    }
                }
            }
        }

        // Single-threaded wrapping.
        solver::do_wrap_level_0(&mut tree, cfg, root_sexp_index);
    }

    // Write output.
    let output = write_file(&tree, cfg, root_sexp_index, root_node_index, &first_line);

    if use_diff_range {
        let buf: &str = &tree.buf;
        let (diff_sub, diff_ofs_beg, diff_ofs_end) = crate::diff::diff_range_calc(buf, &output);

        let stdout = io::stdout();
        let mut out = stdout.lock();

        if diff_ofs_beg == -1 && diff_ofs_end == -1 {
            stdout_write(&mut out, format_args!("(-1 . -1)\n"))?;
        } else {
            // Convert byte offsets to character offsets for Emacs (which uses character positions).
            let char_beg = buf[..diff_ofs_beg as usize].chars().count() as i64;
            let byte_end = buf.len() as i64 - diff_ofs_end;
            let char_end = buf[..byte_end as usize].chars().count() as i64;
            stdout_write(
                &mut out,
                format_args!("({} . {})\n", char_beg + 1, char_end + 1),
            )?;
            stdout_write(&mut out, format_args!("{diff_sub}"))?;
        }
    } else if use_stdout {
        let stdout = io::stdout();
        let mut out = stdout.lock();
        stdout_write(&mut out, format_args!("{output}"))?;
    } else {
        std::fs::write(filepath, &output)
            .map_err(|e| FmtError(format!("failed to write {filepath:?}: {e}")))?;
    }

    Ok(())
}
