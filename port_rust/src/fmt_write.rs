use crate::FmtConfig;
use crate::span::Span;
use crate::syntax_tree::{NodeIndex, NodeKind, SexpIndex, SyntaxTree};

// ---------------------------------------------------------------------------
// EarlyExit sentinel

pub struct EarlyExit;

// ---------------------------------------------------------------------------
// FmtSink trait -- monomorphized for zero-cost scoring

pub trait FmtSink {
    /// # Errors
    /// Returns `EarlyExit` if this sink is bailing out early (e.g. an
    /// overlong-line check already failed).
    fn write_str(&mut self, s: &str) -> Result<(), EarlyExit>;

    /// Write `n` spaces. Override for scoring sinks to avoid touching memory.
    ///
    /// # Errors
    /// Returns `EarlyExit` if this sink is bailing out early (e.g. an
    /// overlong-line check already failed).
    fn write_spaces(&mut self, n: u32) -> Result<(), EarlyExit> {
        write_spaces_default(self, n)
    }

    /// Write a string known to contain no newlines.
    /// Override for scoring sinks: just add length.
    ///
    /// # Errors
    /// Returns `EarlyExit` if this sink is bailing out early (e.g. an
    /// overlong-line check already failed).
    fn write_no_newline(&mut self, s: &str) -> Result<(), EarlyExit> {
        self.write_str(s)
    }

    /// Write text referenced by a span. Scoring sinks only use `span.len()`.
    ///
    /// # Errors
    /// Returns `EarlyExit` if this sink is bailing out early (e.g. an
    /// overlong-line check already failed).
    fn write_span_no_newline(&mut self, span: Span, buf: &str) -> Result<(), EarlyExit> {
        self.write_no_newline(span.as_str(buf))
    }
}

// Kept as &[u8] intentionally: using `&str` here would require a 256-char literal or a
// const-eval workaround; the unsafe below is trivially sound (all bytes are ASCII space)
// and avoids a runtime UTF-8 check on a known-good constant. Do not "fix" this.
const SPACES: &[u8; 256] = &[b' '; 256];

fn write_spaces_default<S: FmtSink + ?Sized>(sink: &mut S, n: u32) -> Result<(), EarlyExit> {
    let n = n as usize;
    if n <= SPACES.len() {
        // SAFETY: all bytes are valid UTF-8 space characters.
        let s = unsafe { std::str::from_utf8_unchecked(&SPACES[..n]) };
        sink.write_str(s)
    } else {
        // Unlikely: indent > 256.
        let s = " ".repeat(n);
        sink.write_str(&s)
    }
}

// ---------------------------------------------------------------------------
// StringSink -- writes to a String

pub struct StringSink<'a>(pub &'a mut String);

impl FmtSink for StringSink<'_> {
    fn write_str(&mut self, s: &str) -> Result<(), EarlyExit> {
        self.0.push_str(s);
        Ok(())
    }

    fn write_spaces(&mut self, n: u32) -> Result<(), EarlyExit> {
        let n = n as usize;
        if n <= SPACES.len() {
            let s = unsafe { std::str::from_utf8_unchecked(&SPACES[..n]) };
            self.0.push_str(s);
        } else {
            for _ in 0..n {
                self.0.push(' ');
            }
        }
        Ok(())
    }

    fn write_no_newline(&mut self, s: &str) -> Result<(), EarlyExit> {
        self.0.push_str(s);
        Ok(())
    }

    fn write_span_no_newline(&mut self, span: Span, buf: &str) -> Result<(), EarlyExit> {
        self.0.push_str(span.as_str(buf));
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// ScoreSink -- tracks line_length and score, zero allocation

pub struct ScoreSink {
    pub line_length: u32,
    pub score: u128,
    pub fill_column: u32,
}

impl ScoreSink {
    #[must_use]
    pub const fn new(fill_column: u32) -> Self {
        Self {
            line_length: 0,
            score: 0,
            fill_column,
        }
    }
}

impl FmtSink for ScoreSink {
    fn write_str(&mut self, s: &str) -> Result<(), EarlyExit> {
        scan_newlines(s, &mut self.line_length, |line_length| {
            if line_length > self.fill_column {
                let overflow = line_length - self.fill_column;
                self.score = self.score.saturating_add(1u128 << overflow.min(127));
            }
            Ok(())
        })
    }

    fn write_spaces(&mut self, n: u32) -> Result<(), EarlyExit> {
        self.line_length += n;
        Ok(())
    }

    fn write_no_newline(&mut self, s: &str) -> Result<(), EarlyExit> {
        self.line_length += s.len() as u32;
        Ok(())
    }

    fn write_span_no_newline(&mut self, span: Span, _buf: &str) -> Result<(), EarlyExit> {
        self.line_length += span.len();
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// EarlyExitSink -- returns Err on first overlong line

pub struct EarlyExitSink {
    pub line_length: u32,
    pub fill_column: u32,
}

impl EarlyExitSink {
    #[must_use]
    pub const fn new(fill_column: u32) -> Self {
        Self {
            line_length: 0,
            fill_column,
        }
    }

    const fn check(&self) -> Result<(), EarlyExit> {
        if self.line_length > self.fill_column {
            Err(EarlyExit)
        } else {
            Ok(())
        }
    }
}

impl FmtSink for EarlyExitSink {
    fn write_str(&mut self, s: &str) -> Result<(), EarlyExit> {
        scan_newlines(s, &mut self.line_length, |line_length| {
            if line_length > self.fill_column {
                Err(EarlyExit)
            } else {
                Ok(())
            }
        })?;
        self.check()
    }

    fn write_spaces(&mut self, n: u32) -> Result<(), EarlyExit> {
        self.line_length += n;
        self.check()
    }

    fn write_no_newline(&mut self, s: &str) -> Result<(), EarlyExit> {
        self.line_length += s.len() as u32;
        self.check()
    }
}

/// Scan `s` for newlines, updating `line_length`. At each newline, call
/// `on_line_end(line_length)` with the completed line's length before resetting.
/// After the loop, `line_length` holds the partial length of the last (unterminated) line.
#[inline]
fn scan_newlines(
    s: &str,
    line_length: &mut u32,
    mut on_line_end: impl FnMut(u32) -> Result<(), EarlyExit>,
) -> Result<(), EarlyExit> {
    let bytes = s.as_bytes();
    let mut beg = 0;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            *line_length += (i - beg) as u32;
            on_line_end(*line_length)?;
            *line_length = 0;
            beg = i + 1;
        }
    }
    *line_length += (bytes.len() - beg) as u32;
    Ok(())
}

// ---------------------------------------------------------------------------
// FmtWriteCtx -- mutable state during formatting

pub struct FmtWriteCtx {
    pub last_node: NodeIndex,
    pub is_newline: bool,
    pub line: u32,
    pub column: u32,
    pub line_terminate: i32, // -1 = not set
}

impl FmtWriteCtx {
    #[must_use]
    pub const fn new(root: NodeIndex) -> Self {
        Self {
            last_node: root,
            is_newline: true,
            line: 0,
            column: 0,
            line_terminate: -1,
        }
    }
}

// ---------------------------------------------------------------------------
// LevelNext -- compact indentation levels, no Vec allocation

#[derive(Clone, Copy)]
pub struct LevelNext {
    pub first: u32,
    pub pre: u32,
    pub post: u32,
    /// code-index where first -> pre transition occurs.
    pub switch_pre: u32,
    /// code-index where pre -> post transition occurs.
    pub switch_post: u32,
}

impl LevelNext {
    #[must_use]
    pub const fn uniform(level: u32) -> Self {
        Self {
            first: level,
            pre: level,
            post: level,
            switch_pre: 0,
            switch_post: 0,
        }
    }

    #[must_use]
    pub const fn get(&self, code_index: u32) -> u32 {
        if code_index <= self.switch_pre {
            self.first
        } else if code_index <= self.switch_post {
            self.pre
        } else {
            self.post
        }
    }
}

// ---------------------------------------------------------------------------
// Formatting functions (generic over FmtSink)

/// # Errors
/// Returns `EarlyExit` if `sink` bails out early (e.g. an overlong-line
/// check already failed).
pub fn fmt_node<S: FmtSink>(
    tree: &SyntaxTree,
    node_index: NodeIndex,
    cfg: &FmtConfig,
    ctx: &mut FmtWriteCtx,
    sink: &mut S,
    level: i32,
) -> Result<(), EarlyExit> {
    let buf: &str = &tree.buf;
    let node = tree.node(node_index);
    match &node.kind {
        NodeKind::Sexp(sexp_index) => {
            fmt_sexp(tree, *sexp_index, node_index, cfg, ctx, sink, level, None)
        }
        NodeKind::Symbol(span) => {
            let s = span.as_str(buf);
            sink.write_no_newline(s)?;
            ctx.column += span.len();
            ctx.is_newline = false;
            Ok(())
        }
        NodeKind::String { data, lines } => {
            sink.write_no_newline("\"")?;
            let s = data.as_str(buf);
            sink.write_str(s)?;
            sink.write_no_newline("\"")?;
            ctx.is_newline = false;
            ctx.line += lines;
            if *lines > 0 {
                // Column = chars after last newline + 1 for closing quote.
                let last_nl = s.rfind('\n').unwrap_or(0);
                ctx.column = (s.len() - last_nl) as u32;
            } else {
                ctx.column += data.len() + 2;
            }
            Ok(())
        }
        NodeKind::Comment { data, .. } => {
            sink.write_no_newline(";")?;
            let s = data.as_str(buf);
            sink.write_no_newline(s)?;
            ctx.column += 1 + data.len();
            ctx.is_newline = false;
            Ok(())
        }
        NodeKind::Ws => {
            sink.write_str("\n")?;
            ctx.line += 1;
            ctx.column = 0;
            ctx.is_newline = true;
            Ok(())
        }
    }
}

/// # Errors
/// Returns `EarlyExit` if `sink` bails out early (e.g. an overlong-line
/// check already failed).
pub fn fmt_sexp<S: FmtSink>(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
    node_index: NodeIndex,
    cfg: &FmtConfig,
    ctx: &mut FmtWriteCtx,
    sink: &mut S,
    level: i32,
    test_node_terminate: Option<NodeIndex>,
) -> Result<(), EarlyExit> {
    let buf: &str = &tree.buf;
    let sexp = tree.sexp(sexp_index);
    let line_sexpr_prev = ctx.line;

    // `level` may be reassigned for wrap_locked (matches Python line 1736).
    let mut level = level;

    if level != -1 {
        if ctx.is_newline {
            sink.write_spaces(level as u32)?;
            ctx.column += level as u32;
        } else if sexp.wrap_locked {
            // Needed to properly indent:
            //   (a b c d (e
            //             f))
            level = ctx.column as i32;
        }

        let prefix = sexp.prefix;
        if !prefix.is_empty() {
            let prefix_str = prefix.as_str(buf);
            sink.write_no_newline(prefix_str)?;
            ctx.column += prefix.len();

            // A single `#` is used for advanced macros,
            // we can't put a new-line after them.
            if !cfg.style.use_native
                && !crate::parse::is_hash_prefix_special_case(prefix_str)
                && tree.is_multiline(sexp_index)
            {
                sink.write_str("\n")?;
                ctx.line += 1;
                ctx.column = 0;
                ctx.is_newline = true;
                sink.write_spaces(level as u32)?;
                ctx.column += level as u32;
                ctx.is_newline = false;
            }
        }

        sink.write_no_newline(sexp.bracket_type.open_str())?;
        ctx.column += 1;
        ctx.is_newline = false;
    }

    ctx.last_node = node_index;

    let mut is_first = true;
    let mut node_prev_is_multiline = false;

    let levels = calc_nodes_level_next(tree, sexp_index, cfg, level);
    let mut code_index: u32 = 0;

    // No clone needed: fmt_sexp only takes &SyntaxTree (shared borrow).
    let sexp = tree.sexp(sexp_index);
    let wrap_locked = sexp.wrap_locked;
    let sexp_nodes = &sexp.nodes;

    for &child_index in sexp_nodes {
        let child = &tree.nodes[child_index.0 as usize];
        let child_kind = &child.kind;
        let level_next = levels.get(code_index) as i32;

        // Handle test_node_terminate.
        if let Some(term) = test_node_terminate
            && child_index == term
            && ctx.line_terminate == -1
        {
            ctx.line_terminate = ctx.line as i32;
        }

        let child_is_comment_not_own_line = matches!(
            child_kind,
            NodeKind::Comment {
                is_own_line: false,
                ..
            }
        );

        if (child.force_newline
            || (node_prev_is_multiline && !wrap_locked && !child_is_comment_not_own_line))
            && !ctx.is_newline
        {
            sink.write_str("\n")?;
            ctx.line += 1;
            ctx.column = 0;
            ctx.is_newline = true;
        }

        if !matches!(child_kind, NodeKind::Ws) {
            if ctx.is_newline {
                sink.write_spaces(level_next as u32)?;
                ctx.column += level_next as u32;
                ctx.is_newline = false;
            } else if !is_first || child_is_comment_not_own_line {
                // Ensure we have:
                //     ( ;; Comment.
                //
                // Instead of:
                //     (;; Comment.
                sink.write_no_newline(" ")?;
                ctx.column += 1;
            }
        }

        if ctx.line_terminate != -1 && ctx.line_terminate != ctx.line as i32 {
            return Ok(());
        }

        let line_before = ctx.line;
        fmt_node(tree, child_index, cfg, ctx, sink, level_next)?;
        node_prev_is_multiline = ctx.line != line_before;

        ctx.last_node = child_index;
        is_first = false;

        if ctx.line_terminate != -1 && ctx.line_terminate != ctx.line as i32 {
            return Ok(());
        }

        if child_kind.is_code() {
            code_index += 1;
        }
    }

    if level != -1 {
        let level_next = levels.post;

        let last_is_comment = matches!(tree.node(ctx.last_node).kind, NodeKind::Comment { .. });

        if ctx.is_newline {
            sink.write_spaces(level_next)?;
            ctx.column += level_next;
            ctx.is_newline = false;
        } else if (cfg.use_trailing_parens && ctx.line != line_sexpr_prev) || last_is_comment {
            sink.write_str("\n")?;
            ctx.line += 1;
            ctx.column = 0;
            ctx.is_newline = true;
            sink.write_spaces(level_next)?;
            ctx.column += level_next;
            ctx.is_newline = false;
        }

        sink.write_no_newline(tree.sexp(sexp_index).bracket_type.close_str())?;
        ctx.column += 1;
        ctx.is_newline = false;
    }

    Ok(())
}

/// Calculate indentation levels for children of a sexp.
#[must_use]
pub fn calc_nodes_level_next(
    tree: &SyntaxTree,
    sexp_index: SexpIndex,
    cfg: &FmtConfig,
    level: i32,
) -> LevelNext {
    let buf: &str = &tree.buf;
    let sexp = tree.sexp(sexp_index);

    if !cfg.style.use_native || cfg.fill_column == 0 {
        if level == -1 {
            return LevelNext::uniform(0);
        }
        return LevelNext::uniform(level as u32 + 2);
    }

    if sexp.wrap_locked {
        // Locked: simple indent.
        // Support formatting such as:
        //   '(choice (const :tag "Foo" test)
        //            (const :tag "Bar" case))
        // Even when formatting is locked.
        if sexp.nodes_only_code.len() > 1 {
            let first = sexp.nodes_only_code[0];
            if let NodeKind::Symbol(span) = tree.node(first).kind
                && !tree.node(first).force_newline
            {
                let second = sexp.nodes_only_code[1];
                if !tree.node(second).force_newline {
                    let lv = level as u32 + sexp.prefix.len() + span.len() + 2;
                    return LevelNext::uniform(lv);
                }
            }
        }
        return LevelNext::uniform(level as u32 + 1 + sexp.prefix.len());
    }

    // The complex native case.
    if level == -1 {
        return LevelNext::uniform(0);
    }

    let level_u = level as u32;
    let level_next_base = level_u + sexp.prefix.len();

    let mut level_next_first = level_next_base + 1;
    let mut level_next_pre = level_next_base + 1;
    let mut level_next_post = level_next_base + 1;
    let mut node_code_index_pre_newline: u32 = 0;

    // Check if first two code nodes are non-wrapped and first is a symbol.
    if sexp.nodes_only_code.len() > 1 {
        let first = sexp.nodes_only_code[0];
        if let NodeKind::Symbol(span) = tree.node(first).kind
            && !tree.node(first).force_newline
        {
            let second = sexp.nodes_only_code[1];
            if !tree.node(second).force_newline {
                // Grouped data lists use simple indent, not alignment to the first value.
                if !(sexp.hints.is_data && sexp.hints.has_group()) {
                    let aligned = level_next_base + span.len() + 2;
                    // Values may be overwritten below.
                    level_next_first = aligned;
                    level_next_pre = aligned;
                    node_code_index_pre_newline = 1;
                }
            }
        }
    }

    let indent = sexp.hints.indent;
    let indent_is_defun = sexp.hints.indent_is_defun;

    if indent >= 0 {
        // Perhaps this should be indented further.
        if sexp.nodes_only_code.len() > 1 {
            let first = sexp.nodes_only_code[0];
            if let NodeKind::Symbol(span) = tree.node(first).kind
                && !tree.node(first).force_newline
            {
                let second_force = tree.node(sexp.nodes_only_code[1]).force_newline;

                // Determine is_aligned.
                let fn_data = cfg.defs.fn_arity.get(span.as_str(buf));
                let is_aligned;

                if second_force {
                    is_aligned = false;
                } else if let Some(fd) = fn_data {
                    if fd.symbol_type == crate::defs::SymbolType::Special {
                        is_aligned = false;
                    } else {
                        let two_or_more_non_wrapped = sexp.nodes_only_code.len() > 2
                            && !tree.node(sexp.nodes_only_code[1]).force_newline
                            && !tree.node(sexp.nodes_only_code[2]).force_newline;

                        is_aligned = fd.nargs_min <= indent as u32
                            && two_or_more_non_wrapped
                            && span.as_str(buf) != "defun";
                    }
                } else {
                    is_aligned = false;
                }

                if is_aligned {
                    level_next_pre = level_next_base + span.len() + 2;
                } else {
                    level_next_pre = level_next_base + 4;
                }

                level_next_post = level_next_base + 2;

                if let Some(fd) = fn_data {
                    // All wrapped, no special indents handling.
                    if indent_is_defun
                        && ((matches!(fd.nargs_max, crate::defs::NargsMax::Unevalled)
                            && fd.symbol_type == crate::defs::SymbolType::Special)
                            || matches!(
                                fd.symbol_type,
                                crate::defs::SymbolType::Func | crate::defs::SymbolType::Macro
                            ))
                    {
                        level_next_pre = level_next_base + 2;
                        level_next_post = level_next_base + 2;
                    }
                }
            }
        }
    }

    let node_code_index_to_indent = if indent >= 0 {
        indent as u32
    } else {
        // Never use 'level_next_post', when no indent, everything is 'pre'.
        (sexp.nodes_only_code.len() + 1) as u32
    };

    // All future elements will use this value (post) once code_index > switch_post.
    LevelNext {
        first: level_next_first,
        pre: level_next_pre,
        post: level_next_post,
        switch_pre: node_code_index_pre_newline,
        switch_post: node_code_index_to_indent,
    }
}
