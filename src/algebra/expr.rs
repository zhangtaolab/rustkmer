//! Algebra AST types, strict JSON codec, static validation and text parser.
//!
//! Implements `docs/algebra-semantics-spec.md` §4, §7 and §8 stage 1.

use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::error::{ProcessingError, ProcessingResult};

/// Maximum N-ary input count (`1 <= N <= 256`).
pub const MAX_NARY_INPUTS: usize = 256;
/// Maximum AST depth (root node is at depth 1).
pub const MAX_AST_DEPTH: usize = 128;
/// Maximum root sample count for label-bitset expressions (`1 <= N_root <= 256`).
pub const MAX_LABEL_SAMPLES: usize = 256;

fn usage(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::usage(msg)
}

/// N-ary set algebra operators (`1 <= N <= 256`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NaryOp {
    Sum,
    Union,
    UnionMin,
    UnionMax,
    Intersect,
    IntersectMin,
    IntersectMax,
    IntersectSum,
    Difference,
    Subtract,
    SymmetricDifference,
}

impl NaryOp {
    pub const ALL: [Self; 11] = [
        Self::Sum,
        Self::Union,
        Self::UnionMin,
        Self::UnionMax,
        Self::Intersect,
        Self::IntersectMin,
        Self::IntersectMax,
        Self::IntersectSum,
        Self::Difference,
        Self::Subtract,
        Self::SymmetricDifference,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Union => "union",
            Self::UnionMin => "union-min",
            Self::UnionMax => "union-max",
            Self::Intersect => "intersect",
            Self::IntersectMin => "intersect-min",
            Self::IntersectMax => "intersect-max",
            Self::IntersectSum => "intersect-sum",
            Self::Difference => "difference",
            Self::Subtract => "subtract",
            Self::SymmetricDifference => "symmetric-difference",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "sum" | "union-sum" => Some(Self::Sum),
            "union" => Some(Self::Union),
            "union-min" => Some(Self::UnionMin),
            "union-max" => Some(Self::UnionMax),
            "intersect" => Some(Self::Intersect),
            "intersect-min" => Some(Self::IntersectMin),
            "intersect-max" => Some(Self::IntersectMax),
            "intersect-sum" => Some(Self::IntersectSum),
            "difference" => Some(Self::Difference),
            "subtract" => Some(Self::Subtract),
            "symmetric-difference" => Some(Self::SymmetricDifference),
            _ => None,
        }
    }

    pub fn allows_clamp_min(self) -> bool {
        matches!(self, Self::Subtract)
    }
}

/// Unary comparison / arithmetic operators (each takes one child stream and one `u64` parameter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    LessThan,
    GreaterThan,
    EqualTo,
    NotEqualTo,
    AtLeast,
    AtMost,
    Increase,
    Decrease,
    Multiply,
    Divide,
    DivideRound,
    Modulo,
}

impl UnaryOp {
    pub const ALL: [Self; 12] = [
        Self::LessThan,
        Self::GreaterThan,
        Self::EqualTo,
        Self::NotEqualTo,
        Self::AtLeast,
        Self::AtMost,
        Self::Increase,
        Self::Decrease,
        Self::Multiply,
        Self::Divide,
        Self::DivideRound,
        Self::Modulo,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LessThan => "less-than",
            Self::GreaterThan => "greater-than",
            Self::EqualTo => "equal-to",
            Self::NotEqualTo => "not-equal-to",
            Self::AtLeast => "at-least",
            Self::AtMost => "at-most",
            Self::Increase => "increase",
            Self::Decrease => "decrease",
            Self::Multiply => "multiply",
            Self::Divide => "divide",
            Self::DivideRound => "divide-round",
            Self::Modulo => "modulo",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "less-than" => Some(Self::LessThan),
            "greater-than" => Some(Self::GreaterThan),
            "equal-to" => Some(Self::EqualTo),
            "not-equal-to" => Some(Self::NotEqualTo),
            "at-least" => Some(Self::AtLeast),
            "at-most" => Some(Self::AtMost),
            "increase" => Some(Self::Increase),
            "decrease" => Some(Self::Decrease),
            "multiply" => Some(Self::Multiply),
            "divide" => Some(Self::Divide),
            "divide-round" => Some(Self::DivideRound),
            "modulo" => Some(Self::Modulo),
            _ => None,
        }
    }

    pub fn allows_clamp_min(self) -> bool {
        matches!(self, Self::Decrease)
    }

    pub fn requires_nonzero_param(self) -> bool {
        matches!(self, Self::Divide | Self::DivideRound | Self::Modulo)
    }
}

/// Label-bitset operators (SPEC §11): `label-and`/`label-or`/`label-xor`/`label-not`/`popcount`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LabelOp {
    And,
    Or,
    Xor,
    Not,
    Popcount,
}

impl LabelOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::And => "label-and",
            Self::Or => "label-or",
            Self::Xor => "label-xor",
            Self::Not => "label-not",
            Self::Popcount => "popcount",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "label-and" => Some(Self::And),
            "label-or" => Some(Self::Or),
            "label-xor" => Some(Self::Xor),
            "label-not" => Some(Self::Not),
            "popcount" => Some(Self::Popcount),
            _ => None,
        }
    }

    pub fn is_nary(self) -> bool {
        matches!(self, Self::And | Self::Or | Self::Xor)
    }
}

/// Supported `similarity` metrics (§5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimilarityMetric {
    Jaccard,
    WeightedJaccard,
    ContainmentAInB,
    ContainmentBInA,
}

impl SimilarityMetric {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jaccard => "jaccard",
            Self::WeightedJaccard => "weighted-jaccard",
            Self::ContainmentAInB => "containment-a-in-b",
            Self::ContainmentBInA => "containment-b-in-a",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "jaccard" => Some(Self::Jaccard),
            "weighted-jaccard" | "wjaccard" => Some(Self::WeightedJaccard),
            "containment-a-in-b" => Some(Self::ContainmentAInB),
            "containment-b-in-a" => Some(Self::ContainmentBInA),
            _ => None,
        }
    }
}

/// Set-algebra expression AST (JSON encoding is 1:1 with SPEC §7.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Db(PathBuf),
    Count(PathBuf),
    Nary {
        op: NaryOp,
        args: Vec<Expr>,
        clamp_min: bool,
    },
    Unary {
        op: UnaryOp,
        param: u64,
        args: Vec<Expr>,
        clamp_min: bool,
    },
    /// Label operator node; `param` is only meaningful for `LabelOp::Popcount`.
    Label {
        op: LabelOp,
        param: u64,
        args: Vec<Expr>,
    },
    Similarity {
        metric: SimilarityMetric,
        args: Vec<Expr>,
    },
}

impl Expr {
    pub fn db(path: impl Into<PathBuf>) -> Self {
        Self::Db(path.into())
    }

    pub fn count(path: impl Into<PathBuf>) -> Self {
        Self::Count(path.into())
    }

    pub fn nary(op: NaryOp, args: Vec<Expr>) -> Self {
        Self::Nary {
            op,
            args,
            clamp_min: false,
        }
    }

    pub fn unary(op: UnaryOp, param: u64, args: Vec<Expr>) -> Self {
        Self::Unary {
            op,
            param,
            args,
            clamp_min: false,
        }
    }

    /// Parse AST JSON text into a validated `Expr` (`rc=2` on any schema/static violation).
    pub fn from_json_str(json: &str) -> ProcessingResult<Self> {
        let mut de = serde_json::Deserializer::from_str(json);
        de.disable_recursion_limit();
        let value =
            Value::deserialize(&mut de).map_err(|e| usage(format!("invalid AST JSON: {e}")))?;
        let expr = Self::from_json_value(&value)?;
        expr.validate_static()?;
        Ok(expr)
    }

    /// Build a statically validated AST from a `serde_json::Value` using strict pre-order checks.
    pub fn from_json_value(value: &Value) -> ProcessingResult<Self> {
        let expr = build_json_node(value, 1)?;
        expr.validate_static()?;
        Ok(expr)
    }

    /// Canonical SPEC §7.1 JSON representation.
    pub fn to_json_value(&self) -> Value {
        match self {
            Self::Db(p) => {
                let mut m = Map::new();
                m.insert(
                    "db".to_string(),
                    Value::String(p.to_string_lossy().into_owned()),
                );
                Value::Object(m)
            }
            Self::Count(p) => {
                let mut m = Map::new();
                m.insert(
                    "count".to_string(),
                    Value::String(p.to_string_lossy().into_owned()),
                );
                Value::Object(m)
            }
            Self::Nary {
                op,
                args,
                clamp_min,
            } => {
                let mut m = Map::new();
                m.insert("op".to_string(), Value::String(op.as_str().to_string()));
                m.insert(
                    "args".to_string(),
                    Value::Array(args.iter().map(Self::to_json_value).collect()),
                );
                if *clamp_min {
                    m.insert("clamp_min".to_string(), Value::Bool(true));
                }
                Value::Object(m)
            }
            Self::Unary {
                op,
                param,
                args,
                clamp_min,
            } => {
                let mut m = Map::new();
                m.insert("op".to_string(), Value::String(op.as_str().to_string()));
                m.insert("param".to_string(), Value::from(*param));
                m.insert(
                    "args".to_string(),
                    Value::Array(args.iter().map(Self::to_json_value).collect()),
                );
                if *clamp_min {
                    m.insert("clamp_min".to_string(), Value::Bool(true));
                }
                Value::Object(m)
            }
            Self::Label { op, param, args } => {
                let mut m = Map::new();
                m.insert("op".to_string(), Value::String(op.as_str().to_string()));
                if matches!(op, LabelOp::Popcount) {
                    m.insert("param".to_string(), Value::from(*param));
                }
                m.insert(
                    "args".to_string(),
                    Value::Array(args.iter().map(Self::to_json_value).collect()),
                );
                Value::Object(m)
            }
            Self::Similarity { metric, args } => {
                let mut m = Map::new();
                m.insert("op".to_string(), Value::String("similarity".to_string()));
                m.insert(
                    "metric".to_string(),
                    Value::String(metric.as_str().to_string()),
                );
                m.insert(
                    "args".to_string(),
                    Value::Array(args.iter().map(Self::to_json_value).collect()),
                );
                Value::Object(m)
            }
        }
    }

    pub fn to_json_string(&self) -> ProcessingResult<String> {
        serde_json::to_string(&self.to_json_value())
            .map_err(|e| usage(format!("failed to serialize AST: {e}")))
    }

    /// Stage 1 static validation (iterative pre-order traversal, no input files read).
    pub fn validate_static(&self) -> ProcessingResult<()> {
        let mut stack: Vec<(&Expr, usize)> = vec![(self, 1)];
        while let Some((node, depth)) = stack.pop() {
            if depth > MAX_AST_DEPTH {
                return Err(usage(format!(
                    "AST depth {} exceeds maximum {}",
                    depth, MAX_AST_DEPTH
                )));
            }
            match node {
                Self::Db(_) | Self::Count(_) => {}
                Self::Nary {
                    op,
                    args,
                    clamp_min,
                } => {
                    if args.is_empty() || args.len() > MAX_NARY_INPUTS {
                        return Err(usage(format!(
                            "operator '{}' requires 1..={} inputs, got {}",
                            op.as_str(),
                            MAX_NARY_INPUTS,
                            args.len()
                        )));
                    }
                    if *clamp_min && !op.allows_clamp_min() {
                        return Err(usage(format!(
                            "clamp_min is not supported for operator '{}'",
                            op.as_str()
                        )));
                    }
                    for child in args.iter().rev() {
                        stack.push((child, depth + 1));
                    }
                }
                Self::Unary {
                    op,
                    param,
                    args,
                    clamp_min,
                } => {
                    if args.len() != 1 {
                        return Err(usage(format!(
                            "operator '{}' requires exactly 1 input, got {}",
                            op.as_str(),
                            args.len()
                        )));
                    }
                    if op.requires_nonzero_param() && *param == 0 {
                        return Err(usage(format!(
                            "operator '{}' requires a non-zero parameter",
                            op.as_str()
                        )));
                    }
                    if *clamp_min && !op.allows_clamp_min() {
                        return Err(usage(format!(
                            "clamp_min is not supported for operator '{}'",
                            op.as_str()
                        )));
                    }
                    stack.push((&args[0], depth + 1));
                }
                Self::Label { op, args, .. } => {
                    if op.is_nary() {
                        if args.is_empty() || args.len() > MAX_NARY_INPUTS {
                            return Err(usage(format!(
                                "operator '{}' requires 1..={} inputs, got {}",
                                op.as_str(),
                                MAX_NARY_INPUTS,
                                args.len()
                            )));
                        }
                        for child in args.iter().rev() {
                            stack.push((child, depth + 1));
                        }
                    } else {
                        if args.len() != 1 {
                            return Err(usage(format!(
                                "operator '{}' requires exactly 1 input, got {}",
                                op.as_str(),
                                args.len()
                            )));
                        }
                        stack.push((&args[0], depth + 1));
                    }
                }
                Self::Similarity { args, .. } => {
                    if args.len() != 2 {
                        return Err(usage(format!(
                            "similarity requires exactly 2 inputs, got {}",
                            args.len()
                        )));
                    }
                    stack.push((&args[1], depth + 1));
                    stack.push((&args[0], depth + 1));
                }
            }
        }
        Ok(())
    }

    /// Pre-order list of leaf expressions (`Db` / `Count`) in left-to-right order.
    pub fn leaves(&self) -> Vec<&Expr> {
        let mut out = Vec::new();
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            match node {
                Self::Db(_) | Self::Count(_) => out.push(node),
                Self::Nary { args, .. }
                | Self::Unary { args, .. }
                | Self::Label { args, .. }
                | Self::Similarity { args, .. } => {
                    for child in args.iter().rev() {
                        stack.push(child);
                    }
                }
            }
        }
        out
    }

    /// Returns `true` if the AST contains at least one label operator node (`label-*` or `popcount`).
    pub fn contains_label_op(&self) -> bool {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            match node {
                Self::Label { .. } => return true,
                Self::Db(_) | Self::Count(_) => {}
                Self::Nary { args, .. }
                | Self::Unary { args, .. }
                | Self::Similarity { args, .. } => {
                    for child in args {
                        stack.push(child);
                    }
                }
            }
        }
        false
    }
}

fn check_allowed_keys(map: &Map<String, Value>, allowed: &[&str]) -> ProcessingResult<()> {
    for k in map.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(usage(format!("unexpected key '{}' in AST node", k)));
        }
    }
    Ok(())
}

fn json_param_u64(v: Option<&Value>) -> ProcessingResult<u64> {
    let v = v.ok_or_else(|| usage("unary operator is missing required 'param'"))?;
    if v.is_boolean() || !v.is_u64() {
        return Err(usage(
            "operator 'param' must be an unsigned 64-bit integer literal",
        ));
    }
    v.as_u64()
        .ok_or_else(|| usage("operator 'param' exceeds u64 range"))
}

fn json_clamp_min(
    map: &Map<String, Value>,
    allowed: bool,
    op_name: &str,
) -> ProcessingResult<bool> {
    match map.get("clamp_min") {
        None => Ok(false),
        Some(v) => match v.as_bool() {
            Some(b) => {
                if b && !allowed {
                    Err(usage(format!(
                        "clamp_min is not supported for operator '{}'",
                        op_name
                    )))
                } else {
                    Ok(b)
                }
            }
            None => Err(usage("'clamp_min' must be a boolean value")),
        },
    }
}

fn json_args_array(map: &Map<String, Value>) -> ProcessingResult<&[Value]> {
    match map.get("args") {
        Some(Value::Array(items)) => Ok(items.as_slice()),
        _ => Err(usage("AST operator node requires an 'args' array")),
    }
}

fn build_json_node(value: &Value, depth: usize) -> ProcessingResult<Expr> {
    if depth > MAX_AST_DEPTH {
        return Err(usage(format!(
            "AST depth {} exceeds maximum {}",
            depth, MAX_AST_DEPTH
        )));
    }
    let map = value
        .as_object()
        .ok_or_else(|| usage("each AST node must be a JSON object"))?;

    if let Some(db_v) = map.get("db") {
        check_allowed_keys(map, &["db"])?;
        let path = db_v
            .as_str()
            .ok_or_else(|| usage("AST 'db' leaf must be a string path"))?;
        if path.is_empty() {
            return Err(usage("AST 'db' path must not be empty"));
        }
        return Ok(Expr::Db(PathBuf::from(path)));
    }
    if let Some(c_v) = map.get("count") {
        check_allowed_keys(map, &["count"])?;
        let path = c_v
            .as_str()
            .ok_or_else(|| usage("AST 'count' leaf must be a string path"))?;
        if path.is_empty() {
            return Err(usage("AST 'count' path must not be empty"));
        }
        return Ok(Expr::Count(PathBuf::from(path)));
    }

    let op_name = map
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| usage("AST operator node requires a string 'op' name"))?;

    if op_name == "similarity" {
        check_allowed_keys(map, &["op", "metric", "args"])?;
        let metric_str = map
            .get("metric")
            .and_then(Value::as_str)
            .ok_or_else(|| usage("similarity requires a string 'metric'"))?;
        let metric = SimilarityMetric::from_name(metric_str)
            .ok_or_else(|| usage(format!("unknown similarity metric '{}'", metric_str)))?;
        let raw_args = json_args_array(map)?;
        if raw_args.len() != 2 {
            return Err(usage(format!(
                "similarity requires exactly 2 inputs, got {}",
                raw_args.len()
            )));
        }
        let a0 = build_json_node(&raw_args[0], depth + 1)?;
        let a1 = build_json_node(&raw_args[1], depth + 1)?;
        return Ok(Expr::Similarity {
            metric,
            args: vec![a0, a1],
        });
    }

    if let Some(op) = LabelOp::from_name(op_name) {
        let raw_args = json_args_array(map)?;
        match op {
            LabelOp::And | LabelOp::Or | LabelOp::Xor => {
                check_allowed_keys(map, &["op", "args"])?;
                if raw_args.is_empty() || raw_args.len() > MAX_NARY_INPUTS {
                    return Err(usage(format!(
                        "operator '{}' requires 1..={} inputs, got {}",
                        op.as_str(),
                        MAX_NARY_INPUTS,
                        raw_args.len()
                    )));
                }
                let mut children = Vec::with_capacity(raw_args.len());
                for item in raw_args {
                    children.push(build_json_node(item, depth + 1)?);
                }
                return Ok(Expr::Label {
                    op,
                    param: 0,
                    args: children,
                });
            }
            LabelOp::Not => {
                check_allowed_keys(map, &["op", "args"])?;
                if raw_args.len() != 1 {
                    return Err(usage(format!(
                        "operator 'label-not' requires exactly 1 input, got {}",
                        raw_args.len()
                    )));
                }
                let child = build_json_node(&raw_args[0], depth + 1)?;
                return Ok(Expr::Label {
                    op,
                    param: 0,
                    args: vec![child],
                });
            }
            LabelOp::Popcount => {
                check_allowed_keys(map, &["op", "param", "args"])?;
                let param = json_param_u64(map.get("param"))?;
                if raw_args.len() != 1 {
                    return Err(usage(format!(
                        "operator 'popcount' requires exactly 1 input, got {}",
                        raw_args.len()
                    )));
                }
                let child = build_json_node(&raw_args[0], depth + 1)?;
                return Ok(Expr::Label {
                    op,
                    param,
                    args: vec![child],
                });
            }
        }
    }

    if let Some(op) = NaryOp::from_name(op_name) {
        check_allowed_keys(map, &["op", "args", "clamp_min"])?;
        let clamp_min = json_clamp_min(map, op.allows_clamp_min(), op.as_str())?;
        let raw_args = json_args_array(map)?;
        if raw_args.is_empty() || raw_args.len() > MAX_NARY_INPUTS {
            return Err(usage(format!(
                "operator '{}' requires 1..={} inputs, got {}",
                op.as_str(),
                MAX_NARY_INPUTS,
                raw_args.len()
            )));
        }
        let mut children = Vec::with_capacity(raw_args.len());
        for item in raw_args {
            children.push(build_json_node(item, depth + 1)?);
        }
        return Ok(Expr::Nary {
            op,
            args: children,
            clamp_min,
        });
    }

    if let Some(op) = UnaryOp::from_name(op_name) {
        check_allowed_keys(map, &["op", "param", "args", "clamp_min"])?;
        let param = json_param_u64(map.get("param"))?;
        if op.requires_nonzero_param() && param == 0 {
            return Err(usage(format!(
                "operator '{}' requires a non-zero parameter",
                op.as_str()
            )));
        }
        let clamp_min = json_clamp_min(map, op.allows_clamp_min(), op.as_str())?;
        let raw_args = json_args_array(map)?;
        if raw_args.len() != 1 {
            return Err(usage(format!(
                "operator '{}' requires exactly 1 input, got {}",
                op.as_str(),
                raw_args.len()
            )));
        }
        let child = build_json_node(&raw_args[0], depth + 1)?;
        return Ok(Expr::Unary {
            op,
            param,
            args: vec![child],
            clamp_min,
        });
    }

    Err(usage(format!("unknown algebra operator '{}'", op_name)))
}

impl Serialize for Expr {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Expr {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        Self::from_json_value(&v).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------
// Text grammar parser (SPEC §7.2): functional calls + `|` pipe sugar.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    LParen,
    RParen,
    Comma,
    Pipe,
    Word(String),
    Quoted(String),
}

fn tokenize(text: &str) -> ProcessingResult<Vec<Token>> {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < n {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        match c {
            '(' => {
                out.push(Token::LParen);
                i += 1;
            }
            ')' => {
                out.push(Token::RParen);
                i += 1;
            }
            ',' => {
                out.push(Token::Comma);
                i += 1;
            }
            '|' => {
                out.push(Token::Pipe);
                i += 1;
            }
            '\'' => {
                // Single-quoted literals treat backslash literally (POSIX/SQL convention):
                // native Windows paths like 'D:\work\reads.fq' need zero escaping.
                let mut buf = String::new();
                let mut closed = false;
                i += 1;
                while i < n {
                    let ch = chars[i];
                    if ch == '\'' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    buf.push(ch);
                    i += 1;
                }
                if !closed {
                    return Err(usage("unterminated single-quoted string in expression"));
                }
                out.push(Token::Quoted(buf));
            }
            '"' => {
                // Double-quoted strings support \" and \\ escapes only.
                let mut buf = String::new();
                let mut closed = false;
                i += 1;
                while i < n {
                    let ch = chars[i];
                    if ch == '\\' {
                        if i + 1 >= n {
                            return Err(usage("unterminated escape sequence in string literal"));
                        }
                        let next = chars[i + 1];
                        if next == '\\' || next == '"' {
                            buf.push(next);
                            i += 2;
                            continue;
                        }
                        return Err(usage(format!("unsupported escape '\\{}'", next)));
                    }
                    if ch == '"' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    buf.push(ch);
                    i += 1;
                }
                if !closed {
                    return Err(usage("unterminated double-quoted string in expression"));
                }
                out.push(Token::Quoted(buf));
            }
            _ => {
                let start = i;
                while i < n {
                    let ch = chars[i];
                    if ch.is_whitespace() || matches!(ch, '(' | ')' | ',' | '|' | '\'' | '"') {
                        break;
                    }
                    i += 1;
                }
                if start == i {
                    return Err(usage("invalid character in expression"));
                }
                out.push(Token::Word(chars[start..i].iter().collect()));
            }
        }
    }
    Ok(out)
}

fn strict_u64_literal(s: &str) -> ProcessingResult<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(usage(format!(
            "parameter '{}' must be a non-negative decimal integer (no signs, floats or scientific notation)",
            s
        )));
    }
    s.parse::<u64>()
        .map_err(|_| usage(format!("parameter '{}' exceeds u64::MAX", s)))
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn bump(&mut self) -> Option<Token> {
        let t = self.tokens.get(self.pos).cloned();
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn expect(&mut self, want: Token) -> ProcessingResult<()> {
        let got = self.bump();
        if got.as_ref() == Some(&want) {
            Ok(())
        } else {
            Err(usage(format!(
                "expected {:?} in expression, got {:?}",
                want, got
            )))
        }
    }

    fn parse_path_arg(&mut self) -> ProcessingResult<String> {
        match self.bump() {
            Some(Token::Word(w)) => {
                if w.is_empty() {
                    Err(usage("empty path literal"))
                } else {
                    Ok(w)
                }
            }
            Some(Token::Quoted(s)) => {
                if s.is_empty() {
                    Err(usage("empty quoted path literal"))
                } else {
                    Ok(s)
                }
            }
            other => Err(usage(format!("expected path literal, got {:?}", other))),
        }
    }

    fn parse_expr(&mut self, depth: usize) -> ProcessingResult<Expr> {
        if depth > MAX_AST_DEPTH {
            return Err(usage(format!(
                "AST depth exceeds maximum {} at parse time",
                MAX_AST_DEPTH
            )));
        }
        let mut lhs = self.parse_term(depth)?;
        while matches!(self.peek(), Some(Token::Pipe)) {
            self.bump();
            lhs = self.parse_pipe_stage(lhs, depth + 1)?;
        }
        Ok(lhs)
    }

    fn parse_term(&mut self, depth: usize) -> ProcessingResult<Expr> {
        if depth > MAX_AST_DEPTH {
            return Err(usage(format!(
                "AST depth exceeds maximum {} at parse time",
                MAX_AST_DEPTH
            )));
        }
        match self.bump() {
            Some(Token::Quoted(s)) => {
                if s.is_empty() {
                    return Err(usage("empty database path"));
                }
                Ok(Expr::Db(PathBuf::from(s)))
            }
            Some(Token::Word(w)) => {
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.bump(); // '('
                    self.parse_call_by_name(&w, depth)
                } else if is_known_op_or_reserved(&w) {
                    Err(usage(format!(
                        "operator '{}' must be called with parentheses",
                        w
                    )))
                } else if w.is_empty() {
                    Err(usage("empty database path"))
                } else {
                    Ok(Expr::Db(PathBuf::from(w)))
                }
            }
            other => Err(usage(format!(
                "expected expression term, found {:?}",
                other
            ))),
        }
    }

    fn parse_count_call(&mut self) -> ProcessingResult<Expr> {
        let p = self.parse_path_arg()?;
        self.expect(Token::RParen)?;
        Ok(Expr::Count(PathBuf::from(p)))
    }

    fn parse_call_by_name(&mut self, name: &str, depth: usize) -> ProcessingResult<Expr> {
        if depth > MAX_AST_DEPTH {
            return Err(usage(format!(
                "AST depth exceeds maximum {} at parse time",
                MAX_AST_DEPTH
            )));
        }
        if name == "count" {
            return self.parse_count_call();
        }
        if name == "similarity" {
            return self.parse_similarity_call(depth);
        }
        if let Some(op) = NaryOp::from_name(name) {
            let args = self.parse_comma_args(depth)?;
            return Ok(Expr::Nary {
                op,
                args,
                clamp_min: false,
            });
        }
        if let Some(op) = LabelOp::from_name(name) {
            return match op {
                LabelOp::And | LabelOp::Or | LabelOp::Xor | LabelOp::Not => {
                    let args = self.parse_comma_args(depth)?;
                    Ok(Expr::Label { op, param: 0, args })
                }
                LabelOp::Popcount => {
                    let param = self.parse_param_token(name)?;
                    self.expect(Token::Comma)?;
                    let child = self.parse_expr(depth + 1)?;
                    self.expect(Token::RParen)?;
                    Ok(Expr::Label {
                        op,
                        param,
                        args: vec![child],
                    })
                }
            };
        }
        if let Some(op) = UnaryOp::from_name(name) {
            let param = self.parse_param_token(name)?;
            self.expect(Token::Comma)?;
            let child = self.parse_expr(depth + 1)?;
            self.expect(Token::RParen)?;
            return Ok(Expr::Unary {
                op,
                param,
                args: vec![child],
                clamp_min: false,
            });
        }
        Err(usage(format!("unknown algebra operator '{}'", name)))
    }

    fn parse_param_token(&mut self, name: &str) -> ProcessingResult<u64> {
        match self.bump() {
            Some(Token::Word(w)) => strict_u64_literal(&w),
            other => Err(usage(format!(
                "operator '{}' expects an integer parameter, got {:?}",
                name, other
            ))),
        }
    }

    fn parse_comma_args(&mut self, depth: usize) -> ProcessingResult<Vec<Expr>> {
        if matches!(self.peek(), Some(Token::RParen)) {
            self.bump();
            return Ok(Vec::new());
        }
        let mut args = vec![self.parse_expr(depth + 1)?];
        while matches!(self.peek(), Some(Token::Comma)) {
            self.bump();
            args.push(self.parse_expr(depth + 1)?);
        }
        self.expect(Token::RParen)?;
        Ok(args)
    }

    fn parse_similarity_call(&mut self, depth: usize) -> ProcessingResult<Expr> {
        let metric_tok = self.bump();
        let metric_name = match metric_tok {
            Some(Token::Word(w)) => w,
            Some(Token::Quoted(s)) => s,
            other => {
                return Err(usage(format!(
                    "invalid similarity metric token {:?}",
                    other
                )))
            }
        };
        let metric = SimilarityMetric::from_name(&metric_name)
            .ok_or_else(|| usage(format!("unknown similarity metric '{}'", metric_name)))?;
        self.expect(Token::Comma)?;
        let a = self.parse_expr(depth + 1)?;
        self.expect(Token::Comma)?;
        let b = self.parse_expr(depth + 1)?;
        self.expect(Token::RParen)?;
        Ok(Expr::Similarity {
            metric,
            args: vec![a, b],
        })
    }

    fn parse_pipe_stage(&mut self, lhs: Expr, depth: usize) -> ProcessingResult<Expr> {
        if depth > MAX_AST_DEPTH {
            return Err(usage(format!(
                "AST depth exceeds maximum {} at pipe stage",
                MAX_AST_DEPTH
            )));
        }
        let name = match self.bump() {
            Some(Token::Word(w)) => w,
            other => {
                return Err(usage(format!(
                    "expected operator name after '|', got {:?}",
                    other
                )))
            }
        };
        if name == "count" || name == "similarity" {
            return Err(usage(format!("'{}' is not allowed as a pipe stage", name)));
        }
        if let Some(op) = NaryOp::from_name(&name) {
            if matches!(self.peek(), Some(Token::LParen)) {
                self.bump(); // '('
                let mut args = self.parse_comma_args(depth)?;
                args.insert(0, lhs);
                return Ok(Expr::Nary {
                    op,
                    args,
                    clamp_min: false,
                });
            }
            return Ok(Expr::Nary {
                op,
                args: vec![lhs],
                clamp_min: false,
            });
        }
        if let Some(op) = LabelOp::from_name(&name) {
            return match op {
                LabelOp::And | LabelOp::Or | LabelOp::Xor => {
                    let mut args = if matches!(self.peek(), Some(Token::LParen)) {
                        self.bump(); // '('
                        self.parse_comma_args(depth)?
                    } else {
                        Vec::new()
                    };
                    args.insert(0, lhs);
                    Ok(Expr::Label { op, param: 0, args })
                }
                LabelOp::Not => {
                    if matches!(self.peek(), Some(Token::LParen)) {
                        self.bump(); // '('
                        self.expect(Token::RParen)?;
                    }
                    Ok(Expr::Label {
                        op,
                        param: 0,
                        args: vec![lhs],
                    })
                }
                LabelOp::Popcount => {
                    self.expect(Token::LParen)?;
                    let param = self.parse_param_token(&name)?;
                    self.expect(Token::RParen)?;
                    Ok(Expr::Label {
                        op,
                        param,
                        args: vec![lhs],
                    })
                }
            };
        }
        if let Some(op) = UnaryOp::from_name(&name) {
            self.expect(Token::LParen)?;
            let param = self.parse_param_token(&name)?;
            self.expect(Token::RParen)?;
            return Ok(Expr::Unary {
                op,
                param,
                args: vec![lhs],
                clamp_min: false,
            });
        }
        Err(usage(format!(
            "unknown algebra operator '{}' after '|'",
            name
        )))
    }
}

fn is_known_op_or_reserved(name: &str) -> bool {
    name == "count"
        || name == "similarity"
        || NaryOp::from_name(name).is_some()
        || UnaryOp::from_name(name).is_some()
        || LabelOp::from_name(name).is_some()
}

/// Parse a complete text expression per SPEC §7.2 (`rc=2` on any syntax/arity/parameter error).
pub fn parse_expr(text: &str) -> ProcessingResult<Expr> {
    let tokens = tokenize(text)?;
    if tokens.is_empty() {
        return Err(usage("expression is empty"));
    }
    let mut p = Parser { tokens, pos: 0 };
    let expr = p.parse_expr(1)?;
    if p.pos != p.tokens.len() {
        return Err(usage(format!(
            "unexpected trailing token {:?} after expression",
            p.tokens.get(p.pos)
        )));
    }
    expr.validate_static()?;
    Ok(expr)
}

/// Parse the `filter` subcommand's single-input expression applied to `-i <input>` (SPEC §7.3).
///
/// Accepts one or more unary threshold/arithmetic pipe stages, e.g. `greater-than(5)` or
/// `decrease(2) | at-least(3)`.
pub fn parse_filter_expr(text: &str, input: &std::path::Path) -> ProcessingResult<Expr> {
    let tokens = tokenize(text)?;
    if tokens.is_empty() {
        return Err(usage("filter expression is empty"));
    }
    let mut p = Parser { tokens, pos: 0 };
    let mut lhs = Expr::Db(input.to_path_buf());
    let mut stages = 0usize;
    loop {
        if stages > 0 {
            if matches!(p.peek(), Some(Token::Pipe)) {
                p.bump();
            } else {
                return Err(usage(
                    "expected '|' between filter stages or unexpected trailing tokens",
                ));
            }
        }
        lhs = p.parse_pipe_stage(lhs, stages + 2)?;
        match &lhs {
            Expr::Unary { .. }
            | Expr::Label {
                op: LabelOp::Popcount,
                ..
            } => {}
            _ => {
                return Err(usage(
                    "filter subcommand only accepts unary threshold/arithmetic/popcount stages",
                ))
            }
        }
        stages += 1;
        if p.pos == p.tokens.len() {
            break;
        }
    }
    lhs.validate_static()?;
    Ok(lhs)
}
