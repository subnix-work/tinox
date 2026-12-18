//! ORM query planning and parameter binding (#790).
//!
//! Everything here decides *what* an ORM statement is: its SQL text, the order of its bound
//! values, how each entity column value is turned into a driver parameter and back, and which
//! filter shapes are rejected. Nothing here emits LLVM IR; `codegen.rs` walks a finished plan and
//! emits one evaluation per step, in plan order, so placeholder numbering and evaluation order can
//! be checked without a code generator.
//!
//! Binding contract (all three drivers bind and return text):
//! - Values are never spliced into SQL text. Every value, including string literals, is a `$n`
//!   parameter; the drivers rewrite `$n` (MySQL `?`, SQLite `?NNN`) outside quoted text, so a
//!   placeholder may repeat or appear out of order.
//! - `String?` fields map a null reference to SQL `NULL` both ways; an empty string stays `''`.
//!   Equality on such a field is NULL-aware (`null == null`, `null != "x"`), and comparing any
//!   field with a `null` literal becomes `IS NULL` / `IS NOT NULL`.
//! - `startsWith`/`endsWith`/`contains` match the argument literally: `%`, `_` and the escape
//!   character are escaped and the predicate carries `ESCAPE '!'` (a character with no backslash
//!   meaning in any of the drivers' string syntaxes).
//! - Identifiers (tables, columns) are written unquoted, exactly as the schema declares them.

use super::{EntityEntry, EntityFieldEntry};
use tinox_parser::{BinaryOp, Expr, ExprKind, Literal, UnaryOp};

/// The largest literal `limit(n)` a query may use.
pub(crate) const ORM_MAX_PAGE_SIZE: i64 = 10_000;

/// Escape character of every generated `LIKE` predicate.
pub(crate) const LIKE_ESCAPE: char = '!';

/// The parts of a `DB::of(T)...list()/first()/count()` chain, before any SQL is decided.
#[derive(Debug, Clone)]
pub(crate) struct OrmChain {
    pub(crate) entity_class: String,
    /// (lambda_param_name, lambda_body_expr)
    pub(crate) filters: Vec<(String, Expr)>,
    /// (field_name, is_desc)
    pub(crate) order_by: Vec<(String, bool)>,
    pub(crate) limit: Option<i64>,
    pub(crate) offset_val: Option<i64>,
    /// terminal operation: "list" | "first" | "count"
    pub(crate) terminal: String,
    /// Parts of the chain that cannot be lowered to SQL; reported as a compile error instead of
    /// being dropped (a dropped filter would return rows the caller excluded).
    pub(crate) problems: Vec<String>,
}

/// Try to unwind a `DB.of(T).filter(...).orderBy(...).limit(n).list()` chain
/// into an OrmChain descriptor. Returns None if the expr is not an ORM chain.
pub(crate) fn try_extract_orm_chain(expr: &Expr, terminal: &str) -> Option<OrmChain> {
    let mut chain = OrmChain {
        entity_class: String::new(),
        filters: Vec::new(),
        order_by: Vec::new(),
        limit: None,
        offset_val: None,
        terminal: terminal.to_string(),
        problems: Vec::new(),
    };
    unwind_orm_chain(expr, &mut chain)?;
    if chain.entity_class.is_empty() { None } else { Some(chain) }
}

fn unwind_orm_chain(expr: &Expr, chain: &mut OrmChain) -> Option<()> {
    match &expr.node {
        ExprKind::MethodCall { obj, method, args } => {
            match method.as_str() {
                "filter" => {
                    if let Some(ExprKind::Lambda { params, body, .. }) = args.first().map(|a| &a.node) {
                        let param_name = params.first().map(|p| p.name.clone()).unwrap_or_default();
                        chain.filters.push((param_name, *body.clone()));
                    } else {
                        chain.problems.push("filter(...) needs a lambda such as `p => p.name == \"x\"`".to_string());
                    }
                    unwind_orm_chain(obj, chain)
                }
                "orderBy" | "orderByDesc" => {
                    let desc = method == "orderByDesc";
                    let mut field = None;
                    if let Some(ExprKind::Lambda { params, body, .. }) = args.first().map(|a| &a.node) {
                        if let ExprKind::FieldAccess { obj: o, field: f } = &body.node {
                            if matches!(&o.node, ExprKind::Ident(n) if params.first().is_some_and(|p| p.name == *n)) {
                                field = Some(f.clone());
                            }
                        }
                    }
                    match field {
                        Some(f) => chain.order_by.push((f, desc)),
                        None => chain.problems.push(format!("{method}(...) needs a lambda that returns one entity field, such as `p => p.name`")),
                    }
                    unwind_orm_chain(obj, chain)
                }
                "limit" => {
                    match args.first().map(|a| &a.node) {
                        Some(ExprKind::Literal(Literal::Integer(n))) if (1..=ORM_MAX_PAGE_SIZE).contains(n) => chain.limit = Some(*n),
                        Some(ExprKind::Literal(Literal::Integer(n))) => chain.problems.push(format!("limit({n}) is outside the allowed page size 1..={ORM_MAX_PAGE_SIZE}")),
                        _ => chain.problems.push("limit(...) must be an integer literal (the SQL text is fixed at compile time)".to_string()),
                    }
                    unwind_orm_chain(obj, chain)
                }
                "offset" => {
                    match args.first().map(|a| &a.node) {
                        Some(ExprKind::Literal(Literal::Integer(n))) if *n >= 0 => chain.offset_val = Some(*n),
                        _ => chain.problems.push("offset(...) must be a non-negative integer literal (the SQL text is fixed at compile time)".to_string()),
                    }
                    unwind_orm_chain(obj, chain)
                }
                "of" => {
                    // `DB.of(ClassName)` -- the dot spelling, kept for ASTs built before the
                    // `::`-only rule; new code lands in the EnumValue arm below.
                    if let ExprKind::Ident(db_name) = &obj.node {
                        if db_name == "DB" {
                            if let Some(ExprKind::Ident(class_name)) = args.first().map(|a| &a.node) {
                                chain.entity_class = class_name.clone();
                                return Some(());
                            }
                        }
                    }
                    None
                }
                _ => None,
            }
        }
        // `DB::of(ClassName)` parses as an EnumValue node, not a MethodCall. `DB.of` used to be
        // the only spelling recognised here, so rewriting call sites to `DB::of` once sent every
        // query down the generic static-call path (caught by the IR verifier, all orm e2e cases).
        ExprKind::EnumValue { enum_name, variant, args, .. }
            if enum_name == "DB" && variant == "of" =>
        {
            if let Some(ExprKind::Ident(class_name)) = args.first().map(|a| &a.node) {
                chain.entity_class = class_name.clone();
                return Some(());
            }
            None
        }
        _ => None,
    }
}

/// How one entity column value crosses the driver boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FieldCodec {
    /// `String`: the slot holds a string pointer; SQL `NULL` reads as `""`.
    Text,
    /// `String?`: a null pointer is SQL `NULL` in both directions.
    NullableText,
    /// Integers and `Bool`: decimal text (`0`/`1` for Bool; PostgreSQL's `t`/`f` read back as 1/0).
    Int,
    /// `Float64`: the slot holds the double's bits; bound as round-trip decimal text.
    Float,
    /// A payload-free enum: the column holds the variant's name.
    Enum(String),
}

impl FieldCodec {
    pub(crate) fn of(field: &EntityFieldEntry) -> FieldCodec {
        if let Some(enum_name) = &field.enum_name {
            return FieldCodec::Enum(enum_name.clone());
        }
        match field.field_llvm_type.as_str() {
            "i8*" if field.nullable => FieldCodec::NullableText,
            "i8*" => FieldCodec::Text,
            "double" => FieldCodec::Float,
            _ => FieldCodec::Int,
        }
    }
}

/// One bound value of a planned query, bound as `$n` in plan order.
#[derive(Debug, Clone)]
pub(crate) enum BindValue<'a> {
    /// A string known at compile time (a literal, or a literal's escaped LIKE pattern).
    Text(String),
    /// An integer or Bool literal, bound as decimal text.
    Int(i64),
    /// A run-time value, converted by its type: a string as is, integers and Bool as decimal,
    /// Float64 as round-trip decimal, a null `String?` as SQL NULL.
    Expr(&'a Expr),
    /// A run-time value compared with an enum field: bound as the variant's name.
    EnumExpr(&'a Expr, String),
    /// A run-time `String` turned into an escaped LIKE pattern.
    LikeExpr(&'a Expr, LikeKind),
}

/// Which wildcard a LIKE pattern gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LikeKind {
    StartsWith = 0,
    EndsWith = 1,
    Contains = 2,
}

/// One evaluation of a planned query, in the order the generated code performs them.
#[derive(Debug, Clone)]
pub(crate) enum Step<'a> {
    /// The next scalar placeholder's value.
    Bind(BindValue<'a>),
    /// `keys.contains(x.field)`: the list whose keys expand the `@IN@` marker at run time. Its
    /// placeholders are numbered after every scalar one.
    InList { list: &'a Expr, is_string: bool },
}

/// Plans refer to the very AST nodes they evaluate, so two plans are equal when they evaluate the
/// same nodes (identity, not structural equality).
impl PartialEq for BindValue<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (BindValue::Text(a), BindValue::Text(b)) => a == b,
            (BindValue::Int(a), BindValue::Int(b)) => a == b,
            (BindValue::Expr(a), BindValue::Expr(b)) => std::ptr::eq(*a, *b),
            (BindValue::EnumExpr(a, x), BindValue::EnumExpr(b, y)) => std::ptr::eq(*a, *b) && x == y,
            (BindValue::LikeExpr(a, x), BindValue::LikeExpr(b, y)) => std::ptr::eq(*a, *b) && x == y,
            _ => false,
        }
    }
}

impl PartialEq for Step<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Step::Bind(a), Step::Bind(b)) => a == b,
            (Step::InList { list: a, is_string: x }, Step::InList { list: b, is_string: y }) => std::ptr::eq(*a, *b) && x == y,
            _ => false,
        }
    }
}

/// The terminal operation of a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Terminal {
    List,
    First,
    Count,
}

/// A fully decided `DB::of(T)` query.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct QueryPlan<'a> {
    pub(crate) sql: String,
    pub(crate) steps: Vec<Step<'a>>,
    pub(crate) n_scalar: usize,
    pub(crate) terminal: Terminal,
}

#[cfg(test)]
impl QueryPlan<'_> {
    /// The scalar binds, in placeholder order.
    pub(crate) fn binds(&self) -> impl Iterator<Item = &BindValue<'_>> {
        self.steps.iter().filter_map(|s| match s {
            Step::Bind(b) => Some(b),
            Step::InList { .. } => None,
        })
    }
}

/// Why a filter could not be planned.
enum FilterError {
    Untranslatable,
    SecondInList,
}

struct FilterPlanner<'a, 'f> {
    param: &'f str,
    fields: &'f [EntityFieldEntry],
    steps: Vec<Step<'a>>,
    n_scalar: usize,
    in_list: bool,
}

impl<'a> FilterPlanner<'a, '_> {
    fn field(&self, expr: &Expr) -> Option<&EntityFieldEntry> {
        orm_field(expr, self.param, self.fields)
    }

    fn bind(&mut self, value: BindValue<'a>) -> String {
        self.steps.push(Step::Bind(value));
        self.n_scalar += 1;
        format!("${}", self.n_scalar)
    }

    fn predicate(&mut self, body: &'a Expr) -> Result<String, FilterError> {
        match &body.node {
            ExprKind::Binary { op: BinaryOp::And, lhs, rhs } => {
                let l = self.predicate(lhs)?;
                let r = self.predicate(rhs)?;
                Ok(format!("({l}) AND ({r})"))
            }
            ExprKind::Binary { op: BinaryOp::Or, lhs, rhs } => {
                let l = self.predicate(lhs)?;
                let r = self.predicate(rhs)?;
                Ok(format!("({l}) OR ({r})"))
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let Some(sql_op) = comparison(op) else { return Err(FilterError::Untranslatable) };
                // Field on the left as written, or on the right with the comparison mirrored.
                let (field, value, sql_op) = if let Some(f) = self.field(lhs) {
                    (f.clone(), &**rhs, sql_op)
                } else if let Some(f) = self.field(rhs) {
                    (f.clone(), &**lhs, mirrored(sql_op))
                } else {
                    return Err(FilterError::Untranslatable);
                };
                self.comparison(&field, sql_op, value)
            }
            ExprKind::Unary { op: UnaryOp::Not, operand } => {
                let inner = self.predicate(operand)?;
                Ok(format!("NOT ({inner})"))
            }
            ExprKind::MethodCall { obj, method, args } if args.len() == 1 => {
                // `keys.contains(x.field)`: a runtime-sized IN list (one query for a whole batch of keys).
                if method == "contains" && self.field(obj).is_none() {
                    if let Some(f) = self.field(&args[0]) {
                        let col = f.column_name.clone();
                        let is_string = f.field_llvm_type == "i8*" && f.enum_name.is_none();
                        if self.in_list {
                            return Err(FilterError::SecondInList);
                        }
                        self.in_list = true;
                        self.steps.push(Step::InList { list: obj, is_string });
                        // The CASE makes an empty list "matches nothing" even under `!`, where a bare IN (NULL) would yield NULL.
                        return Ok(format!("(CASE WHEN {col} IN (@IN@) THEN 1 ELSE 0 END = 1)"));
                    }
                }
                let kind = match method.as_str() {
                    "startsWith" => LikeKind::StartsWith,
                    "endsWith" => LikeKind::EndsWith,
                    "contains" => LikeKind::Contains,
                    _ => return Err(FilterError::Untranslatable),
                };
                let Some(f) = self.field(obj) else { return Err(FilterError::Untranslatable) };
                if !matches!(FieldCodec::of(f), FieldCodec::Text | FieldCodec::NullableText) {
                    return Err(FilterError::Untranslatable);
                }
                let col = f.column_name.clone();
                // A literal argument becomes its pattern at compile time; anything else is built at
                // run time (issue #238: a non-literal argument used to drop the whole predicate).
                let value = match &args[0].node {
                    ExprKind::Literal(Literal::String(s)) => BindValue::Text(like_pattern(s, kind)),
                    ExprKind::Literal(_) => return Err(FilterError::Untranslatable),
                    _ => BindValue::LikeExpr(&args[0], kind),
                };
                let p = self.bind(value);
                Ok(format!("{col} LIKE {p} ESCAPE '{LIKE_ESCAPE}'"))
            }
            _ => Err(FilterError::Untranslatable),
        }
    }

    fn comparison(&mut self, field: &EntityFieldEntry, sql_op: &'static str, value: &'a Expr) -> Result<String, FilterError> {
        let col = field.column_name.clone();
        let codec = FieldCodec::of(field);
        if matches!(value.node, ExprKind::Literal(Literal::Null)) {
            // `x.f == null`: SQL's `= NULL` matches nothing, so null comparisons are spelled out.
            return match sql_op {
                "=" => Ok(format!("{col} IS NULL")),
                "!=" => Ok(format!("{col} IS NOT NULL")),
                _ => Err(FilterError::Untranslatable),
            };
        }
        let bound = match (&value.node, &codec) {
            (_, FieldCodec::Enum(enum_name)) => BindValue::EnumExpr(value, enum_name.clone()),
            (ExprKind::Literal(Literal::String(s)), _) => BindValue::Text(s.clone()),
            (ExprKind::Literal(Literal::Integer(n)), _) => BindValue::Int(*n),
            (ExprKind::Literal(Literal::Bool(b)), _) => BindValue::Int(i64::from(*b)),
            _ => BindValue::Expr(value),
        };
        let p = self.bind(bound);
        if codec == FieldCodec::NullableText && matches!(sql_op, "=" | "!=") {
            // NULL-aware equality, two-valued so `!` and `!=` keep their Tinox meaning. The plain
            // comparison comes first: PostgreSQL types an untyped parameter from its first use,
            // and `$n IS NULL` alone gives it no type ("could not determine data type").
            let truth = if sql_op == "=" { 1 } else { 0 };
            return Ok(format!(
                "(CASE WHEN {col} = {p} THEN 1 WHEN {col} IS NULL AND {p} IS NULL THEN 1 ELSE 0 END = {truth})"
            ));
        }
        Ok(format!("{col} {sql_op} {p}"))
    }
}

fn comparison(op: &BinaryOp) -> Option<&'static str> {
    Some(match op {
        BinaryOp::Eq => "=",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        _ => return None,
    })
}

fn mirrored(sql_op: &'static str) -> &'static str {
    match sql_op {
        "<" => ">",
        "<=" => ">=",
        ">" => "<",
        ">=" => "<=",
        other => other,
    }
}

/// The entity field `param.field` in a lambda body.
pub(crate) fn orm_field<'f>(expr: &Expr, param: &str, fields: &'f [EntityFieldEntry]) -> Option<&'f EntityFieldEntry> {
    if let ExprKind::FieldAccess { obj, field } = &expr.node {
        if matches!(&obj.node, ExprKind::Ident(name) if name == param) {
            return fields.iter().find(|f| f.field_name == *field);
        }
    }
    None
}

/// `s` as a LIKE pattern matching it literally, with the wildcard `kind` asks for.
pub(crate) fn like_pattern(s: &str, kind: LikeKind) -> String {
    let mut escaped = String::with_capacity(s.len() + 2);
    for ch in s.chars() {
        if ch == '%' || ch == '_' || ch == LIKE_ESCAPE {
            escaped.push(LIKE_ESCAPE);
        }
        escaped.push(ch);
    }
    match kind {
        LikeKind::StartsWith => format!("{escaped}%"),
        LikeKind::EndsWith => format!("%{escaped}"),
        LikeKind::Contains => format!("%{escaped}%"),
    }
}

/// Plan a query chain against its entity. The error is the message after `DB::of(T): `.
pub(crate) fn plan_query<'a>(chain: &'a OrmChain, entity: &EntityEntry) -> Result<QueryPlan<'a>, String> {
    if let Some(problem) = chain.problems.first() {
        return Err(problem.clone());
    }
    let fields = &entity.fields;
    let known_fields = || fields.iter().map(|f| f.field_name.as_str()).collect::<Vec<_>>().join(", ");
    let terminal = match chain.terminal.as_str() {
        "count" => Terminal::Count,
        "first" => Terminal::First,
        _ => Terminal::List,
    };

    let mut planner = FilterPlanner { param: "", fields, steps: Vec::new(), n_scalar: 0, in_list: false };
    let mut where_parts: Vec<String> = Vec::new();
    for (param_name, body) in &chain.filters {
        planner.param = param_name;
        match planner.predicate(body) {
            Ok(sql) => where_parts.push(sql),
            Err(FilterError::SecondInList) => {
                return Err("a query can use list.contains(x.field) only once (the keys of one IN list are expanded at run time)".to_string());
            }
            Err(FilterError::Untranslatable) => {
                return Err(format!(
                    "this filter cannot be translated to SQL and would silently match every row. Supported: comparing an entity field with a value (== != < <= > >=, the field is `{param_name}.<field>`; fields: {}), combined with && || !, and startsWith/endsWith/contains on a String field",
                    known_fields()
                ));
            }
        }
    }

    // ORDER BY: explicit columns first (validated), then the primary key as a tiebreaker so the
    // order -- and therefore every page -- is deterministic.
    let mut order_cols: Vec<String> = Vec::new();
    for (name, desc) in &chain.order_by {
        let Some(f) = fields.iter().find(|f| f.field_name == *name) else {
            return Err(format!("orderBy: unknown field '{name}' (fields: {})", known_fields()));
        };
        order_cols.push(format!("{} {}", f.column_name, if *desc { "DESC" } else { "ASC" }));
    }
    for k in fields.iter().filter(|f| f.is_id) {
        if !chain.order_by.iter().any(|(c, _)| *c == k.field_name) {
            order_cols.push(format!("{} ASC", k.column_name));
        }
    }
    if (chain.limit.is_some() || chain.offset_val.is_some()) && order_cols.is_empty() {
        return Err("limit/offset need a deterministic order: add orderBy(...) (this entity has no @Id to order by)".to_string());
    }
    if chain.offset_val.is_some() && chain.limit.is_none() && terminal != Terminal::First {
        return Err("offset(...) needs limit(...): an unbounded page is not allowed".to_string());
    }
    let order_sql = if order_cols.is_empty() || terminal == Terminal::Count {
        String::new()
    } else {
        format!(" ORDER BY {}", order_cols.join(", "))
    };
    // first() needs one row only.
    let limit = chain.limit.or(if terminal == Terminal::First { Some(1) } else { None });
    let limit_sql = limit.map(|n| format!(" LIMIT {n}")).unwrap_or_default();
    let offset_sql = chain.offset_val.map(|n| format!(" OFFSET {n}")).unwrap_or_default();
    // Several filters are ANDed as whole predicates: an unparenthesized `a OR b` next to `AND c`
    // read as `a OR (b AND c)` and returned rows the other filter excluded (Bug 563).
    let where_sql = match where_parts.len() {
        0 => String::new(),
        1 => format!(" WHERE {}", where_parts[0]),
        _ => format!(" WHERE {}", where_parts.iter().map(|p| format!("({p})")).collect::<Vec<_>>().join(" AND ")),
    };
    let table = &entity.table_name;
    // count() asks the database for the number (#756). With limit/offset the page is counted in a
    // subquery so `limit(n).count()` keeps meaning "rows in that page".
    let sql = if terminal == Terminal::Count {
        if limit_sql.is_empty() && offset_sql.is_empty() {
            format!("SELECT count(*) FROM {table}{where_sql}")
        } else {
            format!("SELECT count(*) FROM (SELECT 1 FROM {table}{where_sql}{limit_sql}{offset_sql}) AS tinox_page")
        }
    } else {
        let cols = fields.iter().map(|f| f.column_name.as_str()).collect::<Vec<_>>().join(", ");
        format!("SELECT {cols} FROM {table}{where_sql}{order_sql}{limit_sql}{offset_sql}")
    };
    Ok(QueryPlan { sql, steps: planner.steps, n_scalar: planner.n_scalar, terminal })
}

/// The fixed statements of one entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntityStatements {
    pub(crate) select: String,
    pub(crate) insert: String,
    pub(crate) update: String,
    pub(crate) delete: String,
    /// Composite keys only: does a row with this key exist.
    pub(crate) exists: Option<String>,
}

/// One bound entity column: its object slot and conversion.
pub(crate) type FieldBind = (usize, FieldCodec);

/// INSERT parameters: every non-generated field, in declaration order.
pub(crate) fn insert_binds(fields: &[EntityFieldEntry]) -> Vec<FieldBind> {
    fields.iter().enumerate().filter(|(_, f)| !f.is_generated).map(|(i, f)| (i, FieldCodec::of(f))).collect()
}

/// Key parameters: every @Id field, in declaration order.
pub(crate) fn key_binds(fields: &[EntityFieldEntry]) -> Vec<FieldBind> {
    fields.iter().enumerate().filter(|(_, f)| f.is_id).map(|(i, f)| (i, FieldCodec::of(f))).collect()
}

/// UPDATE parameters: the non-key fields (`SET col = $1, ...`), then the keys (`WHERE`).
pub(crate) fn update_binds(fields: &[EntityFieldEntry]) -> Vec<FieldBind> {
    let mut binds: Vec<FieldBind> = fields.iter().enumerate().filter(|(_, f)| !f.is_id).map(|(i, f)| (i, FieldCodec::of(f))).collect();
    binds.extend(key_binds(fields));
    binds
}

pub(crate) fn entity_statements(entity: &EntityEntry) -> EntityStatements {
    let table = &entity.table_name;
    let fields = &entity.fields;
    let cols: Vec<&str> = fields.iter().map(|f| f.column_name.as_str()).collect();
    let select = format!("SELECT {} FROM {table}", cols.join(", "));

    let ins: Vec<&str> = fields.iter().filter(|f| !f.is_generated).map(|f| f.column_name.as_str()).collect();
    let phs: Vec<String> = (1..=ins.len()).map(|i| format!("${i}")).collect();
    let id_fields: Vec<&EntityFieldEntry> = fields.iter().filter(|f| f.is_id).collect();
    // A composite key is supplied by the caller, so there is no generated id to read back.
    let composite = id_fields.len() > 1;
    let insert = format!(
        "INSERT INTO {table} ({}) VALUES ({}){}",
        ins.join(", "),
        phs.join(", "),
        if composite { "" } else { " RETURNING id" }
    );

    let non_id: Vec<&EntityFieldEntry> = fields.iter().filter(|f| !f.is_id).collect();
    let set: Vec<String> = non_id.iter().enumerate().map(|(i, f)| format!("{} = ${}", f.column_name, i + 1)).collect();
    let key_where = |first: usize| -> String {
        if id_fields.is_empty() {
            return format!("id = ${first}");
        }
        id_fields.iter().enumerate().map(|(i, f)| format!("{} = ${}", f.column_name, first + i)).collect::<Vec<_>>().join(" AND ")
    };
    let update = format!("UPDATE {table} SET {} WHERE {}", set.join(", "), key_where(non_id.len() + 1));
    let delete = format!("DELETE FROM {table} WHERE {}", key_where(1));
    let exists = composite.then(|| format!("SELECT 1 FROM {table} WHERE {}", key_where(1)));
    EntityStatements { select, insert, update, delete, exists }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinox_lexer::Lexer;
    use tinox_parser::{Parser, StmtKind};

    fn field(name: &str, llvm: &str) -> EntityFieldEntry {
        EntityFieldEntry {
            field_name: name.to_string(),
            column_name: name.to_string(),
            is_id: false,
            is_generated: false,
            not_null: false,
            field_llvm_type: llvm.to_string(),
            nullable: false,
            enum_name: None,
        }
    }

    fn entity() -> EntityEntry {
        let mut id = field("id", "i64");
        id.is_id = true;
        id.is_generated = true;
        let mut note = field("note", "i8*");
        note.nullable = true;
        let mut status = field("status", "i8*");
        status.enum_name = Some("Status".to_string());
        let mut renamed = field("createdBy", "i8*");
        renamed.column_name = "created_by".to_string();
        EntityEntry {
            class_name: "Item".to_string(),
            table_name: "items".to_string(),
            fields: vec![id, field("name", "i8*"), note, field("price", "double"), field("qty", "i64"), field("flag", "i1"), status, renamed],
        }
    }

    /// The ORM chain of a query expression statement inside a method body.
    fn chain(query: &str) -> OrmChain {
        let source = format!("class T {{ fn f(other: String, keys: List<Int64>) -> Nothing {{ {query} }} }}");
        let ast = Parser::new(Lexer::new(&source).tokenize().unwrap()).parse().unwrap();
        let tinox_parser::DeclKind::Class(class) = &ast.decls[0].node else { panic!("class expected") };
        let StmtKind::Block(body) = &class.methods[0].body.node else { panic!("block expected") };
        let StmtKind::Expr(value) = &body[0].node else { panic!("expression expected: {:?}", body[0].node) };
        let ExprKind::MethodCall { obj, method, .. } = &value.node else { panic!("terminal call expected") };
        try_extract_orm_chain(obj, method).expect("an ORM chain")
    }

    fn sql(query: &str) -> String {
        let c = chain(query);
        plan_query(&c, &entity()).unwrap().sql
    }

    #[test]
    fn placeholders_follow_evaluation_order_across_filters_and_mirrored_comparisons() {
        let c = chain("DB::of(Item).filter(i => i.qty > 3 && 10 >= i.price).filter(x => x.name == other || !(x.flag == true)).list()");
        let plan = plan_query(&c, &entity()).unwrap();
        assert_eq!(
            plan.sql,
            // The chain is unwound from its terminal, so the last filter is planned first.
            "SELECT id, name, note, price, qty, flag, status, created_by FROM items WHERE ((name = $1) OR (NOT (flag = $2))) AND ((qty > $3) AND (price <= $4)) ORDER BY id ASC"
        );
        let binds: Vec<_> = plan.binds().cloned().collect();
        assert_eq!(binds.len(), 4);
        assert!(matches!(binds[0], BindValue::Expr(e) if matches!(&e.node, ExprKind::Ident(n) if n == "other")));
        assert_eq!(binds[1], BindValue::Int(1));
        assert_eq!(binds[2], BindValue::Int(3));
        assert_eq!(binds[3], BindValue::Int(10));
        assert_eq!(plan.n_scalar, 4);
    }

    #[test]
    fn in_list_placeholders_follow_every_scalar_one() {
        let c = chain("DB::of(Item).filter(i => keys.contains(i.id) && i.name == \"a\").count()");
        let plan = plan_query(&c, &entity()).unwrap();
        assert_eq!(plan.sql, "SELECT count(*) FROM items WHERE ((CASE WHEN id IN (@IN@) THEN 1 ELSE 0 END = 1)) AND (name = $1)");
        assert!(matches!(plan.steps[0], Step::InList { is_string: false, .. }));
        assert_eq!(plan.steps[1], Step::Bind(BindValue::Text("a".to_string())));
        assert_eq!(plan.n_scalar, 1);
        let twice = chain("DB::of(Item).filter(i => keys.contains(i.id) || keys.contains(i.qty)).list()");
        assert!(plan_query(&twice, &entity()).unwrap_err().contains("only once"));
    }

    #[test]
    fn nullable_equality_repeats_its_placeholder_and_null_literals_become_is_null() {
        let eq = sql("DB::of(Item).filter(i => i.note == other).list()");
        assert!(eq.contains("WHERE (CASE WHEN note = $1 THEN 1 WHEN note IS NULL AND $1 IS NULL THEN 1 ELSE 0 END = 1)"), "{eq}");
        let ne = sql("DB::of(Item).filter(i => \"\" != i.note).list()");
        assert!(ne.contains("AND $1 IS NULL THEN 1 ELSE 0 END = 0)"), "{ne}");
        assert_eq!(sql("DB::of(Item).filter(i => i.note == null).count()"), "SELECT count(*) FROM items WHERE note IS NULL");
        assert_eq!(sql("DB::of(Item).filter(i => null != i.note).count()"), "SELECT count(*) FROM items WHERE note IS NOT NULL");
        // A non-nullable column keeps the plain comparison; an empty string is a value, not NULL.
        let c = chain("DB::of(Item).filter(i => i.name == \"\").count()");
        let plan = plan_query(&c, &entity()).unwrap();
        assert_eq!(plan.sql, "SELECT count(*) FROM items WHERE name = $1");
        assert_eq!(plan.steps, vec![Step::Bind(BindValue::Text(String::new()))]);
        assert!(plan_query(&chain("DB::of(Item).filter(i => i.qty < null).list()"), &entity()).is_err());
    }

    #[test]
    fn values_never_enter_the_sql_text_and_like_patterns_match_literally() {
        let c = chain("DB::of(Item).filter(i => i.name == \"x'); DROP TABLE items; --\" && i.name.contains(\"50%_!\")).list()");
        let plan = plan_query(&c, &entity()).unwrap();
        assert!(!plan.sql.contains("DROP") && !plan.sql.contains("50%"), "{}", plan.sql);
        assert!(plan.sql.contains("(name = $1) AND (name LIKE $2 ESCAPE '!')"), "{}", plan.sql);
        let binds: Vec<_> = plan.binds().cloned().collect();
        assert_eq!(binds[0], BindValue::Text("x'); DROP TABLE items; --".to_string()));
        assert_eq!(binds[1], BindValue::Text("%50!%!_!!%".to_string()));
        assert_eq!(like_pattern("a_b", LikeKind::StartsWith), "a!_b%");
        assert_eq!(like_pattern("", LikeKind::EndsWith), "%");
        let runtime = chain("DB::of(Item).filter(i => i.note.endsWith(other)).list()");
        let plan = plan_query(&runtime, &entity()).unwrap();
        assert!(matches!(plan.steps[0], Step::Bind(BindValue::LikeExpr(_, LikeKind::EndsWith))));
        assert!(plan_query(&chain("DB::of(Item).filter(i => i.qty.contains(\"1\")).list()"), &entity()).is_err());
    }

    #[test]
    fn enum_and_renamed_columns_bind_through_their_codec() {
        let c = chain("DB::of(Item).filter(i => i.status == other && i.createdBy == \"me\").first()");
        let plan = plan_query(&c, &entity()).unwrap();
        assert!(plan.sql.ends_with("WHERE (status = $1) AND (created_by = $2) ORDER BY id ASC LIMIT 1"), "{}", plan.sql);
        assert!(matches!(&plan.steps[0], Step::Bind(BindValue::EnumExpr(_, e)) if e == "Status"));
        assert_eq!(plan.terminal, Terminal::First);
    }

    #[test]
    fn paging_rules_and_unknown_fields_are_reported() {
        assert_eq!(
            sql("DB::of(Item).orderByDesc(i => i.price).limit(5).offset(10).count()"),
            "SELECT count(*) FROM (SELECT 1 FROM items LIMIT 5 OFFSET 10) AS tinox_page"
        );
        assert!(sql("DB::of(Item).orderByDesc(i => i.price).limit(5).list()").ends_with("ORDER BY price DESC, id ASC LIMIT 5"));
        let unknown = plan_query(&chain("DB::of(Item).orderBy(i => i.missing).list()"), &entity()).unwrap_err();
        assert!(unknown.contains("unknown field 'missing'"), "{unknown}");
        let unbounded = plan_query(&chain("DB::of(Item).offset(3).list()"), &entity()).unwrap_err();
        assert!(unbounded.contains("needs limit"), "{unbounded}");
    }

    #[test]
    fn entity_statements_and_bind_orders_agree() {
        let e = entity();
        let s = entity_statements(&e);
        assert_eq!(s.insert, "INSERT INTO items (name, note, price, qty, flag, status, created_by) VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id");
        assert_eq!(s.update, "UPDATE items SET name = $1, note = $2, price = $3, qty = $4, flag = $5, status = $6, created_by = $7 WHERE id = $8");
        assert_eq!(s.delete, "DELETE FROM items WHERE id = $1");
        assert_eq!(s.exists, None);
        let ins = insert_binds(&e.fields);
        assert_eq!(ins.iter().map(|(slot, _)| *slot).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(ins[1].1, FieldCodec::NullableText);
        assert_eq!(ins[2].1, FieldCodec::Float);
        assert_eq!(ins[4].1, FieldCodec::Int);
        assert_eq!(ins[5].1, FieldCodec::Enum("Status".to_string()));
        let upd = update_binds(&e.fields);
        assert_eq!(upd.last().unwrap(), &(0, FieldCodec::Int));
        assert_eq!(upd.len(), 8);

        let mut composite = entity();
        composite.fields[1].is_id = true;
        let s = entity_statements(&composite);
        assert!(!s.insert.contains("RETURNING"));
        assert_eq!(s.delete, "DELETE FROM items WHERE id = $1 AND name = $2");
        assert_eq!(s.exists.as_deref(), Some("SELECT 1 FROM items WHERE id = $1 AND name = $2"));
        assert_eq!(s.update, "UPDATE items SET note = $1, price = $2, qty = $3, flag = $4, status = $5, created_by = $6 WHERE id = $7 AND name = $8");
        assert_eq!(key_binds(&composite.fields), vec![(0, FieldCodec::Int), (1, FieldCodec::Text)]);
    }
}
