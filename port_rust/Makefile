# Makefile for the elisp-autofmt Rust port.

.PHONY: \
	check_clippy \
	format

# Clippy lint flags, one per line so each `-A` records why the lint is off.
# The `-W` lines enable whole groups; the final `-D warnings` denies them all.

# Default lint groups: correctness, style, complexity, and perf.
CLIPPY_FLAGS := -W clippy::all
# Opt into the stricter pedantic group.
CLIPPY_FLAGS += -W clippy::pedantic
# Opt into nursery (work-in-progress) lints.
CLIPPY_FLAGS += -W clippy::nursery

# Exclude Flags
# =============

# Keep: `fn_used`/`prune_unused` are only ever called with the default
# hasher; genericizing over `BuildHasher` adds a type parameter with no
# real caller needing it.
CLIPPY_FLAGS += -A clippy::implicit_hasher
# Keep: `Args` holds independent CLI flags (one per `--flag`), not a state
# machine; a two-variant-enum remedy doesn't fit and would only obscure
# the 1:1 mapping to command-line options.
CLIPPY_FLAGS += -A clippy::struct_excessive_bools
# Keep: `args`/`argv` is the standard, unambiguous convention for "parsed
# options" vs. "raw process argument vector"; renaming either would only
# make the CLI-parsing code harder to follow.
CLIPPY_FLAGS += -A clippy::similar_names
# Keep: deliberate narrowing casts (usize/u64/i64 -> u32/i32/u16) for source
# byte offsets, line numbers, and node/sexp counts. Formatted elisp files
# never approach these bounds; threading `try_from` + error handling
# through the parse/format hot path buys no real safety.
CLIPPY_FLAGS += -A clippy::cast_possible_truncation
# Keep: same unsigned/signed pairs as cast_possible_truncation above (line
# numbers, column widths, scores) cast between u32/i32/u128/i128; values
# stay far below each type's signed range in practice.
CLIPPY_FLAGS += -A clippy::cast_possible_wrap
# Keep: same casts as cast_possible_wrap above; the signed side (indent,
# level, diff offsets) is non-negative by construction (clamped with
# `.max(0)` or derived from a `usize` length) before crossing to unsigned.
CLIPPY_FLAGS += -A clippy::cast_sign_loss
# Keep: the two flagged functions (`fmt_sexp`, recursive hot-path formatter;
# `fmt_solver_fill_column_unwrap_test_state`, the wrap-search inner loop)
# mix shared refs, independent `&mut` borrows, and (for `fmt_sexp`) a
# generic sink type parameter. A params struct would relocate the
# complexity rather than reduce it, and risks destabilizing
# performance-critical recursive/backtracking code for 1-3 args over the
# threshold.
CLIPPY_FLAGS += -A clippy::too_many_arguments
# Keep: the flagged functions (parser, recursive formatter, solver core)
# are only modestly over the 100-line threshold and intentionally mirror
# the Python original's control flow line-for-line (several have comments
# cross-referencing specific Python line numbers). Splitting them would
# separate tightly-coupled local state and break that traceability.
CLIPPY_FLAGS += -A clippy::too_many_lines
# Geometry math reads best with x, y, w, h.
CLIPPY_FLAGS += -A clippy::many_single_char_names
# First-paragraph length is not enforced for our doc prose.
CLIPPY_FLAGS += -A clippy::too_long_first_doc_paragraph
# By-ref Copy params are kept for smithay trait signatures.
CLIPPY_FLAGS += -A clippy::trivially_copy_pass_by_ref
# Exact float equality is used deliberately here.
CLIPPY_FLAGS += -A clippy::float_cmp
# Nursery noise: phantom flags on guard-returning accessors.
CLIPPY_FLAGS += -A clippy::significant_drop_tightening
# Prefer `as` over `::from()` in numeric-heavy code.
# Keep: resolving requires (widen -> compute -> narrow), allow overflow instead
#       as in practice values should be in a range which doesn't overflow.
CLIPPY_FLAGS += -A clippy::cast_lossless
# Keep: the flagged fns take sets of independent, non-exclusive flags (window
#       state, modifier state); clippy's two-variant-enum remedy doesn't fit,
#       and a struct or bitflags param would only bloat call sites or weaken
#       the fixtures' tests.
CLIPPY_FLAGS += -A clippy::fn_params_excessive_bools
# Keep: `_state` fields mirror their smithay type names; `desktop_*` /
#       `*_defaults` are public `ion.types` attribute names.
CLIPPY_FLAGS += -A clippy::struct_field_names
# Keep: fires on 300+ trivial fns; `const` on public fns is an API commitment
#       for no gain, since none are actually called in const contexts.
CLIPPY_FLAGS += -A clippy::missing_const_for_fn

# Treat any remaining warning as an error.
CLIPPY_FLAGS += -D warnings

# Run clippy on all targets with broad lint coverage and deny all warnings.
check_clippy:
	cargo clippy --all-targets -- $(CLIPPY_FLAGS)

# Format Rust source files.
format:
	find src -name '*.rs' -exec rustfmt --edition 2024 {} +
