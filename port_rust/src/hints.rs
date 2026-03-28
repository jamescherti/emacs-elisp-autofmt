/// Break mode for S-expression children.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BreakMode {
    Always,
    Multi,
    ToWrap,
}

/// Indent value on `FnArityHints` (before resolution).
/// Can be an int, "defun", or a function name to look up.
#[derive(Clone, Debug)]
pub enum IndentValue {
    Int(i32),
    Defun,
    FnRef(String),
}

/// Doc-string value on `FnArityHints` (before resolution).
#[derive(Clone, Debug)]
pub enum DocStringValue {
    Int(i32),
    FnRef(String),
}

/// Per-node hints. Stored inline on `SexpData`. NOT Clone, NOT Copy.
///
/// All values are pre-resolved to plain ints during `apply_rules_recursive`.
/// No String variants, no `HashMap` lookups during the scoring hot path.
/// Total: 20 bytes.
pub struct Hints {
    /// Treat this S-expression as data (not a function call).
    pub is_data: bool,
    /// How to break children onto new lines.
    pub break_mode: Option<BreakMode>,
    /// Only break at the fill column, don't force all-or-nothing.
    pub break_point_overflow: bool,
    /// Was the original indent value "defun"?
    pub indent_is_defun: bool,
    /// Group children: (beg, len). (0, 0) = not set.
    pub group_beg: u32,
    pub group_len: u32,
    /// Pre-resolved indent depth. -1 = not set.
    pub indent: i32,
    /// Pre-resolved doc-string position. -1 = not set.
    pub doc_string: i32,
}

impl Default for Hints {
    fn default() -> Self {
        Self {
            is_data: false,
            break_mode: None,
            break_point_overflow: false,
            indent_is_defun: false,
            group_beg: 0,
            group_len: 0,
            indent: -1,
            doc_string: -1,
        }
    }
}

impl Hints {
    #[must_use]
    pub const fn has_group(&self) -> bool {
        self.group_len != 0
    }

    #[must_use]
    pub const fn has_indent(&self) -> bool {
        self.indent >= 0
    }

    #[must_use]
    pub const fn has_doc_string(&self) -> bool {
        self.doc_string >= 0
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Comparison operator for conditions in `args` hint rules.
#[derive(Clone, Debug)]
pub enum CmpOp {
    Eq,
    Ne,
    Ge,
    Gt,
    Le,
    Lt,
}

/// Property to compare in conditions.
#[derive(Clone, Debug)]
pub enum CmpProp {
    ChildrenCount,
    BracketType,
}

/// Value in a comparison condition.
#[derive(Clone, Debug)]
pub enum CmpValue {
    Int(i32),
    Str(String),
}

/// Condition tree for `if` in arg props.
#[derive(Clone, Debug)]
pub enum Condition {
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Box<Self>),
    Cmp {
        op: CmpOp,
        prop: CmpProp,
        value: CmpValue,
    },
}

/// Per-argument formatting rule properties.
#[derive(Clone, Debug)]
pub struct ArgProps {
    pub newline: bool,
    pub is_data: bool,
    pub group: Option<(u32, u32)>,
    pub break_mode: Option<BreakMode>,
    pub children: Option<Vec<ArgHint>>,
    pub condition: Option<Condition>,
}

/// Per-argument formatting rule: range + properties.
#[derive(Clone, Debug)]
pub struct ArgHint {
    /// Argument range: [start] or [start, end]. None = open-ended.
    pub range: Vec<Option<i32>>,
    pub props: ArgProps,
}
