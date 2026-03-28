use crate::hints::Hints;
use crate::span::Span;

// ---------------------------------------------------------------------------
// Index newtypes -- prevents mixing up node indices and sexp indices.

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct NodeIndex(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SexpIndex(pub u32);

// ---------------------------------------------------------------------------
// Bracket type

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BracketType {
    Round,  // ()
    Square, // []
}

impl BracketType {
    #[must_use]
    pub const fn open_char(self) -> u8 {
        match self {
            Self::Round => b'(',
            Self::Square => b'[',
        }
    }
    #[must_use]
    pub const fn close_char(self) -> u8 {
        match self {
            Self::Round => b')',
            Self::Square => b']',
        }
    }
    #[must_use]
    pub const fn open_str(self) -> &'static str {
        match self {
            Self::Round => "(",
            Self::Square => "[",
        }
    }
    #[must_use]
    pub const fn close_str(self) -> &'static str {
        match self {
            Self::Round => ")",
            Self::Square => "]",
        }
    }
    #[must_use]
    pub const fn pair_str(self) -> &'static str {
        match self {
            Self::Round => "()",
            Self::Square => "[]",
        }
    }
}

// ---------------------------------------------------------------------------
// WrapState bitmask

/// Compact bitset snapshot of `force_newline` for all children of an S-expression.
/// Matches Python's `tuple(node.force_newline for node in self.nodes)`.
#[derive(Clone, Debug)]
pub struct WrapState {
    words: Vec<u64>,
    len: u16,
}

impl WrapState {
    /// Create a state with all bits set to `false`.
    #[must_use]
    pub fn new_false(len: usize) -> Self {
        Self {
            words: vec![0u64; len.div_ceil(64)],
            len: len as u16,
        }
    }

    #[inline]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    #[must_use]
    pub fn get(&self, i: usize) -> bool {
        (self.words[i / 64] >> (i % 64)) & 1 != 0
    }

    #[inline]
    pub fn set(&mut self, i: usize, value: bool) {
        let (w, b) = (i / 64, i % 64);
        if value {
            self.words[w] |= 1u64 << b;
        } else {
            self.words[w] &= !(1u64 << b);
        }
    }

    /// True when every bit from `beg..len` equals `value`.
    #[must_use]
    pub fn all_from(&self, beg: usize, value: bool) -> bool {
        for i in beg..self.len as usize {
            if self.get(i) != value {
                return false;
            }
        }
        true
    }

    pub fn iter(&self) -> impl Iterator<Item = bool> + '_ {
        (0..self.len as usize).map(move |i| self.get(i))
    }
}

impl PartialEq for WrapState {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.words == other.words
    }
}
impl Eq for WrapState {}

impl std::hash::Hash for WrapState {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.len.hash(state);
        self.words.hash(state);
    }
}

impl std::iter::FromIterator<bool> for WrapState {
    fn from_iter<I: IntoIterator<Item = bool>>(iter: I) -> Self {
        let mut words = Vec::new();
        let mut len: u16 = 0;
        let mut word: u64 = 0;
        let mut bit: u32 = 0;
        for val in iter {
            if bit == 64 {
                words.push(word);
                word = 0;
                bit = 0;
            }
            if val {
                word |= 1u64 << bit;
            }
            bit += 1;
            len += 1;
        }
        if len > 0 {
            words.push(word);
        }
        Self { words, len }
    }
}

// ---------------------------------------------------------------------------
// Node

/// 28 bytes. `force_newline` is a plain bool field.
pub struct Node {
    pub force_newline: bool,
    pub original_lines: (u32, u32),
    pub kind: NodeKind,
}

/// 16 bytes. 5 variants, 1-byte discriminant.
pub enum NodeKind {
    Sexp(SexpIndex),
    Symbol(Span),
    String { data: Span, lines: u32 },
    Comment { data: Span, is_own_line: bool },
    Ws,
}

impl NodeKind {
    /// True for Symbol, String, Sexp (the "code" types, excluding Comment and Ws).
    #[must_use]
    pub const fn is_code(&self) -> bool {
        matches!(
            self,
            Self::Sexp(..) | Self::Symbol(..) | Self::String { .. }
        )
    }
}

// ---------------------------------------------------------------------------
// SexpData

/// S-expression specific data, stored in `SyntaxTree.sexps`.
pub struct SexpData {
    /// Prefix characters (e.g. `'`, `` ` ``, `#'`). Empty span = no prefix.
    pub prefix: Span,
    pub bracket_type: BracketType,
    /// All child nodes (including comments and whitespace).
    pub nodes: Vec<NodeIndex>,
    /// Children filtered to code types only (Symbol, String, Sexp).
    pub nodes_only_code: Vec<NodeIndex>,
    /// Index into `nodes_only_code` where wrapping starts.
    pub index_wrap_hint: u32,
    /// If any argument is wrapped, all are wrapped.
    pub wrap_all_or_nothing_hint: bool,
    /// Disallow re-wrapping children.
    pub wrap_locked: bool,
    /// Formatting hints (pre-resolved, inline, no heap).
    pub hints: Hints,
    /// History of `force_newline` bitmask states. Used by unwrap solver.
    pub prior_states: Vec<WrapState>,
}

impl SexpData {
    #[must_use]
    pub fn new(prefix: Span, bracket_type: BracketType) -> Self {
        Self {
            prefix,
            bracket_type,
            nodes: Vec::new(),
            nodes_only_code: Vec::new(),
            index_wrap_hint: 1,
            wrap_all_or_nothing_hint: false,
            wrap_locked: false,
            hints: Hints::default(),
            prior_states: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// SyntaxTree

/// Central storage for all nodes, S-expression data, and source text.
pub struct SyntaxTree {
    pub nodes: Vec<Node>,
    pub sexps: Vec<SexpData>,
    /// Lookup: `SexpIndex` -> `NodeIndex`. Built during parsing.
    /// `sexp_to_node[sexp_index]` = the `NodeIndex` whose kind is `Sexp(sexp_index)`.
    pub sexp_to_node: Vec<NodeIndex>,
    /// Source text buffer, moved in after parsing.
    pub buf: String,
}

impl Default for SyntaxTree {
    fn default() -> Self {
        Self::new()
    }
}

impl SyntaxTree {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            nodes: Vec::new(),
            sexps: Vec::new(),
            sexp_to_node: Vec::new(),
            buf: String::new(),
        }
    }

    /// Get the `NodeIndex` for a `SexpIndex`. O(1) lookup.
    #[must_use]
    pub fn node_for_sexp(&self, sexp_index: SexpIndex) -> NodeIndex {
        self.sexp_to_node[sexp_index.0 as usize]
    }

    // -- Node access --

    #[must_use]
    pub fn node(&self, index: NodeIndex) -> &Node {
        &self.nodes[index.0 as usize]
    }

    pub fn node_mut(&mut self, index: NodeIndex) -> &mut Node {
        &mut self.nodes[index.0 as usize]
    }

    pub fn add_node(&mut self, node: Node) -> NodeIndex {
        let index = NodeIndex(self.nodes.len() as u32);
        // If this node is a Sexp, register in sexp_to_node lookup.
        if let NodeKind::Sexp(si) = &node.kind {
            let si_usize = si.0 as usize;
            if si_usize >= self.sexp_to_node.len() {
                self.sexp_to_node.resize(si_usize + 1, NodeIndex(u32::MAX));
            }
            self.sexp_to_node[si_usize] = index;
        }
        self.nodes.push(node);
        index
    }

    // -- Sexp access --

    #[must_use]
    pub fn sexp(&self, index: SexpIndex) -> &SexpData {
        &self.sexps[index.0 as usize]
    }

    pub fn sexp_mut(&mut self, index: SexpIndex) -> &mut SexpData {
        &mut self.sexps[index.0 as usize]
    }

    pub fn add_sexp(&mut self, data: SexpData) -> SexpIndex {
        let index = SexpIndex(self.sexps.len() as u32);
        self.sexps.push(data);
        index
    }

    // -- Node query helpers --

    /// Check if a Symbol node's text starts with ':'.
    /// The caller must ensure `ni` refers to a `NodeKind::Symbol`.
    #[must_use]
    pub fn is_keyword_symbol(&self, ni: NodeIndex) -> bool {
        let NodeKind::Symbol(span) = &self.node(ni).kind else {
            debug_assert!(false, "is_keyword_symbol called on non-Symbol node");
            return false;
        };
        span.starts_with_byte(self.buf.as_bytes(), b':')
    }

    /// Check if an S-expression is multi-line (any descendant has `force_newline`).
    #[must_use]
    pub fn is_multiline(&self, sexp_index: SexpIndex) -> bool {
        // Fast check: if ANY direct child has force_newline, we're multiline.
        // In non-native (fixed) style, force_newline is propagated from children to parents,
        // so this first loop is sufficient. In native style, we must recurse.
        for &ni in &self.sexp(sexp_index).nodes {
            if self.node(ni).force_newline {
                return true;
            }
            if let NodeKind::Sexp(si) = self.node(ni).kind
                && self.is_multiline(si)
            {
                return true;
            }
        }
        false
    }

    // -- WrapState helpers (split borrows: sexps read, nodes write) --

    #[must_use]
    pub fn newline_state_get(&self, sexp_index: SexpIndex) -> WrapState {
        self.sexp(sexp_index)
            .nodes
            .iter()
            .map(|&nid| self.node(nid).force_newline)
            .collect()
    }

    /// Set `force_newline` on children from a state snapshot.
    /// Uses direct field access for split borrows (sexps read + nodes write).
    pub fn newline_state_set(&mut self, sexp_index: SexpIndex, state: &WrapState) {
        for (i, &nid) in self.sexps[sexp_index.0 as usize].nodes.iter().enumerate() {
            if i < state.len() {
                self.nodes[nid.0 as usize].force_newline = state.get(i);
            }
        }
    }
}
