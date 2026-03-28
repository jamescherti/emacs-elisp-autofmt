use std::collections::HashSet;

use crate::FmtConfig;
use crate::defs::FnArity;
use crate::fmt_write::{EarlyExitSink, FmtWriteCtx, ScoreSink, calc_nodes_level_next, fmt_sexp};
use crate::rules;
use crate::syntax_tree::{NodeIndex, NodeKind, SexpIndex, SyntaxTree, WrapState};

// ---------------------------------------------------------------------------
// Helper: fmt_check_exceeds_column_max
// ---------------------------------------------------------------------------

/// Return a score for how much lines exceed the fill column (bigger is worse).
///
/// The score is the accumulated `2^overflow`.
/// The power is used so breaking a single line into two which both overflow
/// returns a better (lower) score than a single line that overflows.
fn fmt_check_exceeds_column_max_and_score(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
    test_node_terminate: Option<NodeIndex>,
) -> u128 {
    debug_assert!(cfg.fill_column != 0);

    let fill_column = (cfg.fill_column as i32 - level).max(0) as u32;
    let root_ni = tree
        .sexp(sexp_index)
        .nodes
        .first()
        .copied()
        .unwrap_or(NodeIndex(0));
    let node_index = tree.node_for_sexp(sexp_index);

    let mut sink = ScoreSink::new(fill_column);
    let mut ctx = FmtWriteCtx::new(root_ni);
    let _ = fmt_sexp(
        tree,
        sexp_index,
        node_index,
        cfg,
        &mut ctx,
        &mut sink,
        0,
        test_node_terminate,
    );

    let line_terminate: i32 = if cfg.use_trailing_parens {
        -1
    } else if ctx.line_terminate == ctx.line as i32 {
        ctx.line_terminate
    } else if test_node_terminate.is_none() {
        ctx.line as i32
    } else {
        -1
    };

    if line_terminate != -1 {
        sink.line_length += trailing_parens;
    }
    if sink.line_length > fill_column {
        let overflow = sink.line_length - fill_column;
        sink.score = sink
            .score
            .saturating_add(1u128 << u128::from(overflow).min(127));
    }
    sink.score
}

/// Return true when any lines exceed the fill column. Exits early on the first overlong line.
fn fmt_check_exceeds_column_max(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
    test_node_terminate: Option<NodeIndex>,
) -> bool {
    debug_assert!(cfg.fill_column != 0);

    let fill_column = (cfg.fill_column as i32 - level).max(0) as u32;
    let root_ni = tree
        .sexp(sexp_index)
        .nodes
        .first()
        .copied()
        .unwrap_or(NodeIndex(0));
    let node_index = tree.node_for_sexp(sexp_index);

    let mut sink = EarlyExitSink::new(fill_column);
    let mut ctx = FmtWriteCtx::new(root_ni);
    let result = fmt_sexp(
        tree,
        sexp_index,
        node_index,
        cfg,
        &mut ctx,
        &mut sink,
        0,
        test_node_terminate,
    );
    if result.is_err() {
        return true;
    }

    let line_terminate: i32 = if cfg.use_trailing_parens {
        -1
    } else if ctx.line_terminate == ctx.line as i32 {
        ctx.line_terminate
    } else if test_node_terminate.is_none() {
        ctx.line as i32
    } else {
        -1
    };

    if line_terminate != -1 {
        sink.line_length += trailing_parens;
    }
    sink.line_length > fill_column
}

/// Dispatch to either `_and_score` or the bool version based on `calc_score`.
fn fmt_check_exceeds_column_max_maybe_score(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
    test_node_terminate: Option<NodeIndex>,
    calc_score: bool,
) -> u128 {
    if calc_score {
        fmt_check_exceeds_column_max_and_score(
            tree,
            sexp_index,
            cfg,
            level,
            trailing_parens,
            test_node_terminate,
        )
    } else {
        u128::from(fmt_check_exceeds_column_max(
            tree,
            sexp_index,
            cfg,
            level,
            trailing_parens,
            test_node_terminate,
        ))
    }
}

// ---------------------------------------------------------------------------
// Helper: node_last_for_trailing_parens_test
// ---------------------------------------------------------------------------

/// Return the last node if it is also the last code node.
/// If so it would have trailing parentheses written after it.
fn node_last_for_trailing_parens_test(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
) -> Option<NodeIndex> {
    let sexp = tree.sexp(sexp_index);
    if let (Some(&last_all), Some(&last_code)) = (sexp.nodes.last(), sexp.nodes_only_code.last())
        && last_all == last_code
    {
        return Some(last_all);
    }
    None
}

// ---------------------------------------------------------------------------
// Helper: maybe_function_call
// ---------------------------------------------------------------------------

/// Return true if this sexp may be a function call.
fn maybe_function_call(tree: &SyntaxTree, sexp_index: SexpIndex, allow_data: bool) -> bool {
    let sexp = tree.sexp(sexp_index);
    if !allow_data && sexp.hints.is_data {
        return false;
    }
    if let Some(&first_ni) = sexp.nodes_only_code.first()
        && let NodeKind::Symbol(span) = &tree.node(first_ni).kind
    {
        let s = span.as_str(&tree.buf);
        // Currently numbers are treated as symbols, check their contents here.
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Helper: fn_arity_get_from_first_symbol
// ---------------------------------------------------------------------------

/// Return the `FnArity` for the first symbol of a sexp, if it exists.
fn fn_arity_get_from_first_symbol<'a>(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &'a FmtConfig,
) -> Option<&'a FnArity> {
    let sexp = tree.sexp(sexp_index);
    if sexp.hints.is_data {
        return None;
    }
    if let Some(&first_ni) = sexp.nodes_only_code.first()
        && let NodeKind::Symbol(span) = &tree.node(first_ni).kind
    {
        return cfg.defs.fn_arity.get(span.as_str(&tree.buf));
    }
    None
}

// ---------------------------------------------------------------------------
// Helper: iter_nodes_recursive_with_prior_state
// ---------------------------------------------------------------------------

/// Collect sexp children (recursively) that have non-empty `prior_states`,
/// skipping any already in `visited`.
fn iter_nodes_recursive_with_prior_state(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
    visited: &mut [bool],
    out: &mut Vec<SexpIndex>,
) {
    for &ni in &tree.sexp(sexp_index).nodes {
        if let NodeKind::Sexp(child_si) = tree.node(ni).kind {
            let index = child_si.0 as usize;
            if index < visited.len() && !visited[index] {
                visited[index] = true;
                if !tree.sexp(child_si).prior_states.is_empty() {
                    out.push(child_si);
                }
                iter_nodes_recursive_with_prior_state(tree, child_si, visited, out);
            }
        }
    }
}

/// Like `iter_nodes_recursive_with_prior_state` but also yields `self` at the end.
fn iter_nodes_recursive_with_prior_state_and_self(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
    visited: &mut [bool],
    out: &mut Vec<SexpIndex>,
) {
    iter_nodes_recursive_with_prior_state(tree, sexp_index, visited, out);
    let index = sexp_index.0 as usize;
    if index < visited.len() && !visited[index] {
        visited[index] = true;
        if !tree.sexp(sexp_index).prior_states.is_empty() {
            out.push(sexp_index);
        }
    }
}

// ---------------------------------------------------------------------------
// Helper: save_initial_prior_states
// ---------------------------------------------------------------------------

/// Walk this sexp and all descendant sexps (recursively), excluding `wrap_locked`,
/// saving the initial newline state into `prior_states` in one pass.
/// Uses split borrows (sexps + nodes) to avoid collecting into a Vec.
fn save_initial_prior_states(tree: &mut SyntaxTree, sexp_index: SexpIndex) {
    let s = sexp_index.0 as usize;
    if tree.sexps[s].wrap_locked {
        return;
    }
    // Save state for this sexp.
    if !tree.sexps[s].nodes_only_code.is_empty() {
        // Compute newline_state_get inline with split borrows.
        let state: WrapState = tree.sexps[s]
            .nodes
            .iter()
            .map(|&nid| tree.nodes[nid.0 as usize].force_newline)
            .collect();
        tree.sexps[s].prior_states.push(state);
    }
    // Recurse into code children.
    // Note: `wrap_locked` is filtered by the early return at the top of this function,
    // so wrap-locked descendants are naturally excluded from receiving `prior_states`.
    for index in 0..tree.sexps[s].nodes_only_code.len() {
        let ni = tree.sexps[s].nodes_only_code[index];
        if let NodeKind::Sexp(child_si) = tree.nodes[ni.0 as usize].kind {
            save_initial_prior_states(tree, child_si);
        }
    }
}

// ---------------------------------------------------------------------------
// Helper: collect_nodes_with_prior_states
// ---------------------------------------------------------------------------

/// Collect sexp children (recursively) that have non-empty `prior_states`.
/// No visited set needed -- this walks a subtree (which is a tree, no cycles).
fn collect_nodes_with_prior_states(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
    out: &mut Vec<SexpIndex>,
) {
    for &ni in &tree.sexp(sexp_index).nodes {
        if let NodeKind::Sexp(child_si) = tree.node(ni).kind {
            if !tree.sexp(child_si).prior_states.is_empty() {
                out.push(child_si);
            }
            collect_nodes_with_prior_states(tree, child_si, out);
        }
    }
}

// ---------------------------------------------------------------------------
// 1. fmt_solver_fill_column_wrap_relaxed
// ---------------------------------------------------------------------------

/// Perform relaxed wrapping for blocks where any lines exceed the fill-column.
/// First be relaxed, then again if it fails.
fn fmt_solver_fill_column_wrap_relaxed(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
) {
    if fmt_check_exceeds_column_max(tree, sexp_index, cfg, level, trailing_parens, None) {
        let check_state = cfg.fill_column != 0 && !tree.sexp(sexp_index).wrap_all_or_nothing_hint;
        let state_init = if check_state {
            tree.newline_state_get(sexp_index)
        } else {
            WrapState::new_false(0)
        };

        rules::apply_relaxed_wrap(tree, sexp_index, cfg.style.use_native);

        if check_state {
            let state_test = tree.newline_state_get(sexp_index);
            if state_init != state_test {
                tree.sexp_mut(sexp_index).prior_states.push(state_init);
            }
        }

        if !cfg.style.use_native {
            let parent_ni = tree.node_for_sexp(sexp_index);
            tree.node_mut(parent_ni).force_newline = true;
        }
    }
}

// ---------------------------------------------------------------------------
// 2. fmt_solver_fill_column_wrap_each_argument
// ---------------------------------------------------------------------------

/// Check that each argument fits within the fill-column, wrapping as necessary.
fn fmt_solver_fill_column_wrap_each_argument(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
) {
    let s = sexp_index.0 as usize;
    let index_wrap_hint = tree.sexps[s].index_wrap_hint as usize;
    debug_assert!(index_wrap_hint != 0);
    let noc_len = tree.sexps[s].nodes_only_code.len();
    debug_assert!(noc_len > 1);

    let mut node_force_newline: Vec<NodeIndex> = Vec::new();
    // Wrap items before if absolutely needed, one at a time.
    let mut force_newline = false;

    let i_last = noc_len - 1;
    let mut i = index_wrap_hint.min(i_last);
    debug_assert!(i > 0);

    let node = tree.sexps[s].nodes_only_code[i];
    let score_init = fmt_check_exceeds_column_max_and_score(
        tree,
        sexp_index,
        cfg,
        level,
        trailing_parens,
        Some(node),
    );

    if score_init != 0 {
        // Don't attempt to wrap the first item,
        // as this will simply push it onto the line below.
        //
        // This:
        //   (argument "Long string that does not fit")
        //
        // Gets converted to this:
        //   (
        //     argument
        //     "Long string that does not fit")
        //
        // Where as we would prefer this:
        //   (argument
        //     "Long string that does not fit")
        let hint_group = if tree.sexps[s].hints.has_group() {
            Some((
                tree.sexps[s].hints.group_beg as usize,
                tree.sexps[s].hints.group_len as usize,
            ))
        } else {
            None
        };
        while i != 0 {
            // When grouping, only wrap at group boundaries.
            if let Some((group_beg, group_len)) = hint_group {
                let idx = i as isize - group_beg as isize;
                if idx >= 0 && !(idx as usize).is_multiple_of(group_len) {
                    i -= 1;
                    continue;
                }
            }
            let node_i = tree.sexps[s].nodes_only_code[i];
            if !tree.nodes[node_i.0 as usize].force_newline {
                tree.nodes[node_i.0 as usize].force_newline = true;
                node_force_newline.push(node_i);
                force_newline = true;

                if !fmt_check_exceeds_column_max(
                    tree,
                    sexp_index,
                    cfg,
                    level,
                    trailing_parens,
                    Some(node_i),
                ) {
                    // Imply 'wrap_all_or_nothing_hint', even when not set.
                    let break_point_overflow = tree.sexps[s].hints.break_point_overflow;
                    if break_point_overflow {
                        // pass
                    } else {
                        // When the break was added before `index_wrap_hint`,
                        // wrap everything so there are no breaks added in random locations
                        // that might seem significant.
                        if i < index_wrap_hint {
                            for j in 1..i {
                                let node_iter = tree.sexps[s].nodes_only_code[j];
                                if !tree.nodes[node_iter.0 as usize].force_newline {
                                    tree.nodes[node_iter.0 as usize].force_newline = true;
                                    node_force_newline.push(node_iter);
                                }
                            }
                        }
                    }
                    break;
                }
            }
            i -= 1;
        }

        i = index_wrap_hint.min(i_last);
        let node = tree.sexps[s].nodes_only_code[i];
        let score_test = fmt_check_exceeds_column_max_and_score(
            tree,
            sexp_index,
            cfg,
            level,
            trailing_parens,
            Some(node),
        );

        // If none of the changes made an improvement, revert them.
        if score_init <= score_test {
            for &ni in &node_force_newline {
                tree.node_mut(ni).force_newline = false;
            }
            force_newline = false;
        }
    }

    if !cfg.style.use_native && force_newline {
        {
            let parent_ni = tree.node_for_sexp(sexp_index);
            tree.node_mut(parent_ni).force_newline = true;
        }
    }

    // If after wrapping 'everything', we still overflow,
    // don't use this for tests in future, it confuses checks
    // causing other lines to wrap because of this node.
    if cfg.style.use_native && noc_len > 1 {
        let node1 = tree.sexps[s].nodes_only_code[1];
        if !tree.nodes[node1.0 as usize].force_newline {
            let score_init2 = fmt_check_exceeds_column_max_and_score(
                tree,
                sexp_index,
                cfg,
                level,
                trailing_parens,
                None,
            );
            if score_init2 != 0 {
                tree.nodes[node1.0 as usize].force_newline = true;
                let score_test2 = fmt_check_exceeds_column_max_and_score(
                    tree,
                    sexp_index,
                    cfg,
                    level,
                    trailing_parens,
                    None,
                );
                if score_test2 >= score_init2 {
                    // Don't add line break.
                    tree.nodes[node1.0 as usize].force_newline = false;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. fmt_solver_fill_column_wrap_recursive
// ---------------------------------------------------------------------------

/// For lists that will need wrapping even when all parents are wrapped,
/// wrap these beforehand.
fn fmt_solver_fill_column_wrap_recursive(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
) {
    if tree.sexp(sexp_index).wrap_locked {
        return;
    }
    if tree.sexp(sexp_index).nodes_only_code.is_empty() {
        return;
    }

    let node_parent_is_multiline_prev = tree.is_multiline(sexp_index);

    let node_trailing_parens = node_last_for_trailing_parens_test(tree, sexp_index);

    let levels = calc_nodes_level_next(tree, sexp_index, cfg, level);
    let si = sexp_index.0 as usize;

    let mut code_index: u32 = 0;
    for index in 0..tree.sexps[si].nodes.len() {
        let ni = tree.sexps[si].nodes[index];
        if let NodeKind::Sexp(child_si) = tree.nodes[ni.0 as usize].kind {
            let level_next = levels.get(code_index) as i32;
            let child_trailing = if Some(ni) == node_trailing_parens {
                trailing_parens + 1
            } else {
                0
            };
            fmt_solver_fill_column_wrap_recursive(tree, child_si, cfg, level_next, child_trailing);
            if !cfg.style.use_native && tree.nodes[ni.0 as usize].force_newline {
                let parent_ni = tree.sexp_to_node[si];
                tree.nodes[parent_ni.0 as usize].force_newline = true;
            }
        }
        if tree.nodes[ni.0 as usize].kind.is_code() {
            code_index += 1;
        }
    }

    let state_init;
    if cfg.fill_column != 0 {
        state_init = tree.newline_state_get(sexp_index);

        if tree.sexp(sexp_index).nodes_only_code.len() > 1 {
            fmt_solver_fill_column_wrap_relaxed(tree, sexp_index, cfg, level, trailing_parens);
            fmt_solver_fill_column_wrap_each_argument(
                tree,
                sexp_index,
                cfg,
                level,
                trailing_parens,
            );
        }
    } else {
        state_init = WrapState::new_false(0);
    }

    // Some blocks don't allow mixed wrapping.
    if tree.sexp(sexp_index).wrap_all_or_nothing_hint
        && (node_parent_is_multiline_prev || tree.is_multiline(sexp_index))
    {
        rules::apply_relaxed_wrap(tree, sexp_index, cfg.style.use_native);
    }

    if cfg.fill_column != 0 {
        let state_test = tree.newline_state_get(sexp_index);
        if state_init != state_test {
            tree.sexp_mut(sexp_index).prior_states.push(state_init);
        }
    }
}

// ---------------------------------------------------------------------------
// 4. fmt_solver_fill_column_unwrap_aggressive
// ---------------------------------------------------------------------------

/// Perform aggressive unwrap: restore all descendant nodes to their initial state.
fn fmt_solver_fill_column_unwrap_aggressive(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
    visited: &mut [bool],
) -> bool {
    debug_assert!({
        let ni = tree.node_for_sexp(sexp_index);
        tree.node(ni).force_newline
    });

    let mut nodes_recursive_all: Vec<SexpIndex> = Vec::new();
    collect_nodes_with_prior_states(tree, sexp_index, &mut nodes_recursive_all);

    if !nodes_recursive_all.is_empty() {
        let mut calc_score = true;
        let mut states_recursive_curr: Vec<WrapState> =
            Vec::with_capacity(nodes_recursive_all.len());
        let mut states_recursive_test: Vec<WrapState> =
            Vec::with_capacity(nodes_recursive_all.len());
        let mut nodes_recursive: Vec<SexpIndex> = Vec::with_capacity(nodes_recursive_all.len());

        for &node_si in &nodes_recursive_all {
            let state_curr = tree.newline_state_get(node_si);
            let state_test = tree.sexp(node_si).prior_states[0].clone();
            if state_curr != state_test {
                states_recursive_curr.push(state_curr);
                states_recursive_test.push(state_test);
                nodes_recursive.push(node_si);
            }
        }

        // It's possible there are no new states worth testing.
        if !nodes_recursive.is_empty() {
            // Calculate score before making changes.
            let parent_score_curr = fmt_check_exceeds_column_max_and_score(
                tree,
                sexp_index,
                cfg,
                level,
                trailing_parens,
                None,
            );
            if parent_score_curr == 0 {
                calc_score = false;
            }

            // Set the new state.
            for (node_si, state_test) in nodes_recursive.iter().zip(states_recursive_test.iter()) {
                tree.newline_state_set(*node_si, state_test);
            }

            fmt_solver_newline_constraints_apply_recursive(tree, sexp_index, cfg, true);
            let parent_score_test = fmt_check_exceeds_column_max_maybe_score(
                tree,
                sexp_index,
                cfg,
                level,
                trailing_parens,
                None,
                calc_score,
            );

            if parent_score_test <= parent_score_curr {
                // Keep the new state.
                for &node_si in &nodes_recursive_all {
                    tree.sexp_mut(node_si).prior_states.clear();
                    visited[node_si.0 as usize] = true;
                }
                return true;
            }

            // Restore the initial state.
            for (node_si, state_curr) in nodes_recursive.iter().zip(states_recursive_curr.iter()) {
                tree.newline_state_set(*node_si, state_curr);
            }
        }
    }

    false
}

// ---------------------------------------------------------------------------
// 5. fmt_solver_fill_column_unwrap_test_state
// ---------------------------------------------------------------------------

/// Test a specific newline state on a descendant sexp.
/// Returns `Some(new_score)` on success, None if the state was rejected.
fn fmt_solver_fill_column_unwrap_test_state(
    tree: &mut SyntaxTree,
    parent_sexp_index: SexpIndex,
    node_sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
    parent_score_curr: u128,
    state_visit: &mut HashSet<WrapState>,
    state_curr: &mut WrapState,
    state_test: &WrapState,
) -> Option<u128> {
    // Should never be an empty list.
    debug_assert!(!state_test.is_empty());

    if state_visit.contains(state_test) {
        return None;
    }

    tree.newline_state_set(node_sexp_index, state_test);

    if fmt_solver_newline_constraints_apply(tree, node_sexp_index, cfg, true) {
        let state_test_updated = tree.newline_state_get(node_sexp_index);
        if state_visit.contains(&state_test_updated) {
            tree.newline_state_set(node_sexp_index, state_curr);
            return None;
        }
    }

    // If the current state has no over-length lines (such as long comments),
    // there is no need to do extra work. Any over-long line caused by the state being
    // tested can immediately be considered an error and early exit.
    // In this case the score will only ever be 0/1 but that's fine.
    let parent_score_test = fmt_check_exceeds_column_max_maybe_score(
        tree,
        parent_sexp_index,
        cfg,
        level,
        trailing_parens,
        None,
        parent_score_curr != 0,
    );

    if parent_score_test <= parent_score_curr {
        let new_state = tree.newline_state_get(node_sexp_index);
        *state_curr = new_state;
        // The most ambitious (early) states are first, no need to try others.
        return Some(parent_score_test);
    }

    // This state was unsuccessful; don't attempt to test it again.
    state_visit.insert(state_test.clone());
    tree.newline_state_set(node_sexp_index, state_curr);
    None
}

// ---------------------------------------------------------------------------
// 6. fmt_solver_fill_column_unwrap_test_state_permutations
// ---------------------------------------------------------------------------

/// Scan previous line wrapping states and attempt to apply them.
fn fmt_solver_fill_column_unwrap_test_state_permutations(
    tree: &mut SyntaxTree,
    parent_sexp_index: SexpIndex,
    node_sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
    parent_score_curr: u128,
) -> Option<u128> {
    // While in general duplicate states are not added,
    // it's also not guaranteed that this can never happen.
    // Since it's fairly rare, track states here which have already been tested.
    let state_curr_initial = tree.newline_state_get(node_sexp_index);
    let mut state_visit: HashSet<WrapState> = HashSet::new();
    state_visit.insert(state_curr_initial.clone());

    let mut state_curr = state_curr_initial;

    // Iterate over prior states.
    let nsi = node_sexp_index.0 as usize;
    for index in 0..tree.sexps[nsi].prior_states.len() {
        let state_test = tree.sexps[nsi].prior_states[index].clone();
        let result = fmt_solver_fill_column_unwrap_test_state(
            tree,
            parent_sexp_index,
            node_sexp_index,
            cfg,
            level,
            trailing_parens,
            parent_score_curr,
            &mut state_visit,
            &mut state_curr,
            &state_test,
        );
        if result.is_some() {
            return result;
        }
    }

    // Existing states handled, if this is reached, calculate new states (fun!).
    // NOTE: in many cases one of the states from above will be used
    // and the following code will not run.

    // Check conditions for generating additional states.
    let num_nodes = tree.sexp(node_sexp_index).nodes.len();
    // `(False not in state_curr[1:])` means all bits from position 1 onward are set.
    let all_wrapped_after_first = num_nodes > 1 && state_curr.all_from(1, true);

    // Generate additional unwrapped states on the fly.
    // This is done so arguments that each onto their own line can have
    // single line wrapped versions, e.g:
    //
    //    (function-call
    //     a
    //     b
    //     c
    //     d
    //     e)
    //
    // When `d` and `e` are optional arguments a split in the argument list may be used:
    //
    //    (function-call
    //     a b c d e)
    //
    //    (function-call a b c
    //                   d e)
    //
    // Finally (if all else fails), attempt moving all arguments onto the previous line.
    // This is typically only done when each argument itself is very long, otherwise
    // they will normally fit onto a single line.
    //
    //    (function-call a
    //                   b
    //                   c
    //                   d
    //                   e)
    //
    // Note that this is only attempted as a last resort because attempting this style
    // early on causes an awkward and unbalanced formatting.
    // Ensure this is not a literal list of strings or numbers.
    // NOTE: that we may want to handle data differently,
    // currently matching logic for values inside `let` & `cond` works nicely.
    if maybe_function_call(tree, node_sexp_index, true) && all_wrapped_after_first {
        let noc_len = tree.sexp(node_sexp_index).nodes_only_code.len();
        let nodes_len = tree.sexp(node_sexp_index).nodes.len();
        let wrap_all_or_nothing = tree.sexp(node_sexp_index).wrap_all_or_nothing_hint;

        // The initial state is significant because any lines that _must_ be wrapped
        // will be enabled in this state.
        // Check `(True not in state_init[1:])` -- all bits from 1 onward are clear.
        let all_unwrapped_init = tree.sexps[nsi].prior_states[0].all_from(1, false);

        // No mixed wrapping allowed,
        // this is a hint that the block was for a macro or special such as `progn`.
        // In this case don't attempt to wrap arguments onto a single line,
        // reserve this for function-calls.
        if !wrap_all_or_nothing
            && noc_len > 1
            // At the moment they are used interchangeably so mis-alignment is not supported.
            && noc_len == nodes_len
            && all_unwrapped_init
        {
            let index_wrap_hint = tree.sexp(node_sexp_index).index_wrap_hint as usize;
            let effective_wrap_hint = if index_wrap_hint < noc_len {
                index_wrap_hint
            } else {
                1
            };

            // Map from nodes_only_code index -> nodes index.
            // Since noc_len == nodes_len, they are the same.
            let mut state_gen = WrapState::new_false(num_nodes);

            // Provide: (function-call \n a b c d e)
            state_gen.set(effective_wrap_hint, true);
            if let Some(result) = fmt_solver_fill_column_unwrap_test_state(
                tree,
                parent_sexp_index,
                node_sexp_index,
                cfg,
                level,
                trailing_parens,
                parent_score_curr,
                &mut state_visit,
                &mut state_curr,
                &state_gen,
            ) {
                return Some(result);
            }

            // Check if the line can be broken up.
            if effective_wrap_hint > 1 {
                // Provide: (function-call a b c \n d e)
                state_gen.set(1, true);
                if let Some(result) = fmt_solver_fill_column_unwrap_test_state(
                    tree,
                    parent_sexp_index,
                    node_sexp_index,
                    cfg,
                    level,
                    trailing_parens,
                    parent_score_curr,
                    &mut state_visit,
                    &mut state_curr,
                    &state_gen,
                ) {
                    return Some(result);
                }
                state_gen.set(1, false);
            }
            // state_gen cleared (not needed, but match Python logic).
            let _ = state_gen;
        }

        // Second generated state: move arg 1 onto first line.
        // `len(state_curr) > 2` maps to `num_nodes > 2`.
        if num_nodes > 2 && all_wrapped_after_first {
            // We never want to move comments or white-space around,
            // any other line may include comments or blank lines.
            let node0_is_code = tree
                .sexp(node_sexp_index)
                .nodes
                .first()
                .is_some_and(|&ni| tree.node(ni).kind.is_code());
            let node1_is_code = tree
                .sexp(node_sexp_index)
                .nodes
                .get(1)
                .is_some_and(|&ni| tree.node(ni).kind.is_code());

            if node0_is_code && node1_is_code {
                // Check for indent hint.
                let has_indent = fn_arity_get_from_first_symbol(tree, node_sexp_index, cfg)
                    .and_then(|fa| fa.hints.as_ref())
                    .is_some_and(|h| h.indent.is_some());

                // Don't attempt to wrap anything that defines an indent.
                // It's too likely to lead to:
                //
                //     (some-macro awkwardly
                //        indented
                //      arguments)
                if !has_indent {
                    // Provide: (function-call a \n b \n c \n d \n e)
                    let mut state_gen = WrapState::new_false(num_nodes);
                    for bit in 2..num_nodes {
                        state_gen.set(bit, true);
                    }
                    // bit 0 = false, bit 1 = false.

                    if let Some(result) = fmt_solver_fill_column_unwrap_test_state(
                        tree,
                        parent_sexp_index,
                        node_sexp_index,
                        cfg,
                        level,
                        trailing_parens,
                        parent_score_curr,
                        &mut state_visit,
                        &mut state_curr,
                        &state_gen,
                    ) {
                        return Some(result);
                    }
                }
            }
        }
    }

    None
}

// ---------------------------------------------------------------------------
// 7. fmt_solver_fill_column_unwrap_recursive
// ---------------------------------------------------------------------------

/// Unwrap lines that were split but no longer need to be.
fn fmt_solver_fill_column_unwrap_recursive(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
    trailing_parens: u32,
    visited: &mut [bool],
) {
    if tree.sexp(sexp_index).wrap_locked {
        return;
    }
    if tree.sexp(sexp_index).nodes_only_code.is_empty() {
        return;
    }

    let parent_force_newline = tree.node(tree.node_for_sexp(sexp_index)).force_newline;

    if parent_force_newline
        && fmt_solver_fill_column_unwrap_aggressive(
            tree,
            sexp_index,
            cfg,
            level,
            trailing_parens,
            visited,
        )
    {
        return;
    }

    let node_trailing_parens = node_last_for_trailing_parens_test(tree, sexp_index);
    let levels = calc_nodes_level_next(tree, sexp_index, cfg, level);
    let si = sexp_index.0 as usize;

    let mut code_index: u32 = 0;
    for index in 0..tree.sexps[si].nodes.len() {
        let ni = tree.sexps[si].nodes[index];
        if let NodeKind::Sexp(child_si) = tree.nodes[ni.0 as usize].kind {
            let level_next = levels.get(code_index) as i32;
            let child_trailing = if Some(ni) == node_trailing_parens {
                trailing_parens + 1
            } else {
                0
            };
            fmt_solver_fill_column_unwrap_recursive(
                tree,
                child_si,
                cfg,
                level_next,
                child_trailing,
                visited,
            );
            if !cfg.style.use_native && tree.nodes[ni.0 as usize].force_newline {
                let parent_ni = tree.sexp_to_node[si];
                tree.nodes[parent_ni.0 as usize].force_newline = true;
            }
        }
        if tree.nodes[ni.0 as usize].kind.is_code() {
            code_index += 1;
        }
    }

    // If this isn't a newline, let a parent node handle it.
    let parent_force_newline_now = tree.node(tree.node_for_sexp(sexp_index)).force_newline;

    let mut parent_score_curr: i128 = -1;

    if parent_force_newline_now {
        let nodes_with_prior_state = {
            let mut out = Vec::new();
            if level == 0 {
                // When at level zero, include ourself,
                // needed unless this function is called with a single `root` node.
                iter_nodes_recursive_with_prior_state_and_self(tree, sexp_index, visited, &mut out);
            } else {
                iter_nodes_recursive_with_prior_state(tree, sexp_index, visited, &mut out);
            }
            out
        };

        for node_si in nodes_with_prior_state {
            // Locked nodes should never have a prior state.
            debug_assert!(!tree.sexp(node_si).wrap_locked);

            // Calculate the score to compare new states to.
            if parent_score_curr == -1 {
                parent_score_curr = fmt_check_exceeds_column_max_and_score(
                    tree,
                    sexp_index,
                    cfg,
                    level,
                    trailing_parens,
                    None,
                ) as i128;
            }

            // Attempt to load or calculate a better state.
            let parent_score_test = fmt_solver_fill_column_unwrap_test_state_permutations(
                tree,
                sexp_index,
                node_si,
                cfg,
                level,
                trailing_parens,
                parent_score_curr as u128,
            );
            if let Some(score) = parent_score_test {
                debug_assert!(score <= parent_score_curr as u128);
                parent_score_curr = score as i128;
            }

            // Avoid checking these ever again - either they were useful or not.
            tree.sexp_mut(node_si).prior_states.clear();
        }
    }
}

// ---------------------------------------------------------------------------
// 8. fmt_solver_newline_constraints_apply
// ---------------------------------------------------------------------------

/// Add newlines based on constraints (unrelated to fill-column).
/// Return true when a change was made.
fn fmt_solver_newline_constraints_apply(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    check_parent_multiline: bool,
) -> bool {
    let use_native = cfg.style.use_native;
    let mut changed = false;

    if check_parent_multiline && tree.is_multiline(sexp_index) {
        let si = sexp_index.0 as usize;
        let index_wrap_hint = tree.sexps[si].index_wrap_hint as usize;
        let noc_len = tree.sexps[si].nodes_only_code.len();

        // Finally, if the node is multi-line, ensure it's also split at the hinted location.
        // Ensures we don't get:
        //     (or foo
        //        (bar
        //          bob))
        //
        // Instead it's all one line:
        //     (or foo (bar bob))
        //
        // Or both are wrapped onto a new line:
        //     (or
        //       foo
        //       (bar bob))
        //
        // ... respecting the hint for where to split.
        if noc_len > index_wrap_hint {
            let is_fn_call = maybe_function_call(tree, sexp_index, true);
            let first_is_sexp = if noc_len > 0 {
                let first_ni = tree.sexps[si].nodes_only_code[0];
                matches!(tree.nodes[first_ni.0 as usize].kind, NodeKind::Sexp(_))
            } else {
                false
            };

            if is_fn_call || first_is_sexp {
                // Split borrow: read from sexps, write to nodes.
                let node_at_hint = tree.sexps[si].nodes_only_code[index_wrap_hint];
                if !tree.nodes[node_at_hint.0 as usize].force_newline {
                    tree.nodes[node_at_hint.0 as usize].force_newline = true;
                    changed = true;
                }
            }
        }

        // Ensure colon-prefixed arguments are on new lines if the block is multi-line.
        //
        // When multi-line, don't use this formatting:
        //     (foo
        //       :keyword long-value-which-causes-next-line-to-wrap
        //       :other value :third value)
        //
        // Instead do:
        //     (foo
        //       :keyword long-value-which-causes-next-line-to-wrap
        //       :other value
        //       :third value)
        // But don't do:
        //     (:eval
        //        ...)
        if index_wrap_hint < noc_len {
            let first_ni = tree.sexps[si].nodes_only_code[0];
            for j in index_wrap_hint..noc_len {
                let ni = tree.sexps[si].nodes_only_code[j];
                if !tree.nodes[ni.0 as usize].force_newline
                    && matches!(tree.node(ni).kind, NodeKind::Symbol(_))
                    && tree.is_keyword_symbol(ni)
                {
                    // Don't wrap if this is the first code node.
                    if ni != first_ni {
                        tree.nodes[ni.0 as usize].force_newline = true;
                        changed = true;
                    }
                }
            }
        }
    }

    if use_native {
        changed |= rules::flush_newlines_from_nodes_for_native(tree, sexp_index);
    }

    changed
}

// ---------------------------------------------------------------------------
// 9. fmt_solver_newline_constraints_apply_recursive
// ---------------------------------------------------------------------------

/// Perform line wrapping, taking indent-levels into account.
fn fmt_solver_newline_constraints_apply_recursive(
    tree: &mut SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    check_parent_multiline: bool,
) {
    if tree.sexp(sexp_index).wrap_locked {
        return;
    }

    // First handle S-expressions one at a time, then all of them.
    // Not very efficient, but it avoids over wrapping.
    let mut force_newline = false;

    let si = sexp_index.0 as usize;
    for index in 0..tree.sexps[si].nodes.len() {
        let ni = tree.sexps[si].nodes[index];
        if let NodeKind::Sexp(child_si) = tree.nodes[ni.0 as usize].kind {
            fmt_solver_newline_constraints_apply_recursive(
                tree,
                child_si,
                cfg,
                check_parent_multiline,
            );
        }
        force_newline |= tree.nodes[ni.0 as usize].force_newline;
    }

    if !cfg.style.use_native && force_newline {
        let parent_ni = tree.sexp_to_node[si];
        tree.nodes[parent_ni.0 as usize].force_newline = true;
    }

    if fmt_solver_newline_constraints_apply(tree, sexp_index, cfg, check_parent_multiline)
        && !cfg.style.use_native
    {
        let parent_ni = tree.node_for_sexp(sexp_index);
        tree.node_mut(parent_ni).force_newline = true;
    }
}

// ---------------------------------------------------------------------------
// 10. fmt_solver_for_root_node
// ---------------------------------------------------------------------------

/// Calculate line wrapping for a single top-level node.
///
/// # Panics
/// Panics (debug builds only) if unwrapping a node leaves a stale
/// `force_newline` flag behind, which would indicate a bug in
/// `flush_newlines_from_nodes_for_native_recursive`.
pub fn fmt_solver_for_root_node(tree: &mut SyntaxTree, cfg: &FmtConfig, sexp_index: SexpIndex) {
    // Apply rules before line constraint solving.
    rules::apply_rules_recursive(tree, cfg, sexp_index);
    fmt_solver_newline_constraints_apply_recursive(tree, sexp_index, cfg, false);

    // It's important to store the initial newlines before `check_parent_multiline` is applied,
    // to allow restoring to a point that doesn't include lines wrapped by the parent state.
    // Ensures unwrap never attempts to change this node back to a previous state (as it's locked).
    save_initial_prior_states(tree, sexp_index);

    fmt_solver_newline_constraints_apply_recursive(tree, sexp_index, cfg, true);

    fmt_solver_fill_column_wrap_recursive(tree, sexp_index, cfg, 0, 0);
    fmt_solver_newline_constraints_apply_recursive(tree, sexp_index, cfg, true);

    if cfg.style.use_native && cfg.fill_column != 0 {
        let mut visited = vec![false; tree.sexps.len()];
        fmt_solver_fill_column_unwrap_recursive(tree, sexp_index, cfg, 0, 0, &mut visited);
    }

    // Paranoid assert (debug only).
    #[cfg(debug_assertions)]
    {
        assert!(
            !rules::flush_newlines_from_nodes_for_native_recursive(tree, sexp_index),
            "flush_newlines_from_nodes_for_native_recursive should be maintained while unwrapping!"
        );
    }
}

// ---------------------------------------------------------------------------
// 11. do_wrap_level_0
// ---------------------------------------------------------------------------

/// Calculate wrapping for all top-level nodes.
pub fn do_wrap_level_0(tree: &mut SyntaxTree, cfg: &FmtConfig, root_index: SexpIndex) {
    let code_nodes: Vec<SexpIndex> = tree
        .sexp(root_index)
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

    for si in code_nodes {
        fmt_solver_for_root_node(tree, cfg, si);
    }
}
