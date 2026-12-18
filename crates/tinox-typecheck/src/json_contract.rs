//! The JSON field contract of `@JsonSerializable` classes (#789).
//!
//! One checked description per field, shared by every consumer of the wire shape: the generated
//! writer (`toJson`), the generated reader (`fromJson`), request-body validation and the OpenAPI
//! schemas of `tinox contract`. A field's contract says
//! - its source name and its wire name (`@JsonField("wire")`, otherwise the source name),
//! - which class declares it (inherited fields come first, a redeclared field replaces its parent's),
//! - how null crosses the wire ([`JsonNullability`]),
//! - whether it is written and whether it is read. `@DoNotSerialize` excludes a field from the
//!   output only: a request may still set it (for example a password in a sign-up DTO), which is
//!   also what the request schema of `tinox contract` advertises.

use std::collections::{BTreeMap, HashSet};

use tinox_common::Error;
use tinox_parser::{AnnotationArg, Class, Decl, DeclKind, FieldDef, Literal, Type};

/// How null crosses the wire for one field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonNullability {
    /// Not nullable: JSON `null` or a missing key reads as the type's empty value.
    NotNull,
    /// A nullable reference (`String?`, `JsonValue?`, a nullable DTO or list): a null reference
    /// is written as `null`, and `null` or a missing key reads back as a null reference.
    Reference,
    /// A nullable integer (`Int64?`, ...). Until nullable scalars get their own representation
    /// (#772) null and 0 share one value: 0 is written as `null`, and `null` reads as 0.
    IntegerSentinel,
}

/// The checked JSON contract of one field.
#[derive(Debug, Clone)]
pub struct JsonFieldContract {
    pub source_name: String,
    pub wire_name: String,
    pub declaring_class: String,
    pub ty: Type,
    pub nullability: JsonNullability,
    /// Part of the generated output (`false` for `@DoNotSerialize`).
    pub written: bool,
    /// Read from input (every field; `@DoNotSerialize` only affects the output).
    pub read: bool,
}

/// The wire name of a field: `@JsonField("name")`, or the source name.
pub fn wire_name(field: &FieldDef) -> String {
    field
        .annotations
        .iter()
        .find(|a| a.name == "JsonField")
        .and_then(|a| match a.args.first() {
            Some(AnnotationArg::Literal(Literal::String(s))) if !s.is_empty() => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_else(|| field.name.clone())
}

fn nullability(ty: &Type) -> Option<JsonNullability> {
    Some(match ty {
        Type::Nullable(inner) => match inner.as_ref() {
            Type::Int8 | Type::Int16 | Type::Int32 | Type::Int64 | Type::UInt8 | Type::UInt16 | Type::UInt32 | Type::UInt64 => {
                JsonNullability::IntegerSentinel
            }
            // A nullable float, Bool or Char is stored like its plain type: null would be written as
            // 0 / false and could never be read back.
            Type::Float32 | Type::Float64 | Type::Bool | Type::Char => return None,
            _ => JsonNullability::Reference,
        },
        _ => JsonNullability::NotNull,
    })
}

/// The JSON fields of class `name`, ancestors' fields first. The injected `log` field is not part
/// of the wire shape.
pub fn class_fields(name: &str, classes: &BTreeMap<String, Class>) -> Vec<JsonFieldContract> {
    fn walk(name: &str, classes: &BTreeMap<String, Class>, seen: &mut Vec<String>, out: &mut Vec<JsonFieldContract>) {
        if seen.iter().any(|n| n == name) {
            return;
        }
        seen.push(name.to_string());
        let Some(class) = classes.get(name) else { return };
        if let Some(parent) = &class.extends {
            walk(parent, classes, seen, out);
        }
        for field in &class.fields {
            if field.name == "log" {
                continue;
            }
            out.retain(|f| f.source_name != field.name);
            out.push(JsonFieldContract {
                source_name: field.name.clone(),
                wire_name: wire_name(field),
                declaring_class: class.name.clone(),
                ty: field.field_type.clone(),
                nullability: nullability(&field.field_type).unwrap_or(JsonNullability::NotNull),
                written: !field.annotations.iter().any(|a| a.name == "DoNotSerialize"),
                read: true,
            });
        }
        seen.pop();
    }
    let mut out = Vec::new();
    walk(name, classes, &mut Vec::new(), &mut out);
    out
}

/// Every class of a declaration list by name, namespaces flattened.
pub fn collect_classes(decls: &[Decl], out: &mut BTreeMap<String, Class>) {
    for decl in decls {
        match &decl.node {
            DeclKind::Class(c) => {
                out.insert(c.name.clone(), c.clone());
            }
            DeclKind::Namespace(ns) => collect_classes(&ns.decls, out),
            _ => {}
        }
    }
}

fn is_json_serializable(class: &Class) -> bool {
    class.annotations.iter().any(|a| a.name == "JsonSerializable")
}

/// Contract errors of the source's classes (`extra` supplies imported declarations):
/// - `@JsonField` needs exactly one non-empty string literal and a `@JsonSerializable` class
///   (anywhere else nothing reads it, so it used to be ignored silently),
/// - two fields of one class may not share a wire name (one would shadow the other),
/// - a nullable float, Bool or Char field has no JSON representation for null.
pub fn contract_errors(decls: &[Decl], extra: &[Decl]) -> Vec<Error> {
    let mut classes = BTreeMap::new();
    collect_classes(extra, &mut classes);
    collect_classes(decls, &mut classes);
    let mut own = BTreeMap::new();
    collect_classes(decls, &mut own);

    let mut errors = Vec::new();
    for class in own.values() {
        let serializable = is_json_serializable(class);
        for field in &class.fields {
            if let Some(a) = field.annotations.iter().find(|a| a.name == "JsonField") {
                if !serializable {
                    errors.push(Error::new(field.span, format!(
                        "@JsonField on '{}.{}' has no effect: the class is not @JsonSerializable",
                        class.name, field.name
                    )));
                } else if !matches!(a.args.as_slice(), [AnnotationArg::Literal(Literal::String(s))] if !s.is_empty()) {
                    errors.push(Error::new(field.span, format!(
                        "@JsonField on '{}.{}' needs one non-empty string literal, e.g. @JsonField(\"first_name\")",
                        class.name, field.name
                    )));
                }
            }
            if serializable && nullability(&field.field_type).is_none() {
                errors.push(Error::new(field.span, format!(
                    "@JsonSerializable field '{}.{}' is a nullable float, Bool or Char: null has no representation of its own and would be written as 0 / false (#772); use a non-nullable type or JsonValue?",
                    class.name, field.name
                )));
            }
        }
        if serializable {
            let mut seen: HashSet<String> = HashSet::new();
            for f in class_fields(&class.name, &classes) {
                if !seen.insert(f.wire_name.clone()) {
                    let span = class.fields.iter().find(|d| d.name == f.source_name).map(|d| d.span).unwrap_or_default();
                    errors.push(Error::new(span, format!(
                        "@JsonSerializable class '{}' has two fields with the JSON name \"{}\" (field '{}')",
                        class.name, f.wire_name, f.source_name
                    )));
                }
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinox_lexer::Lexer;
    use tinox_parser::Parser;

    fn parse(src: &str) -> Vec<Decl> {
        Parser::new(Lexer::new(src).tokenize().unwrap()).parse().unwrap().decls
    }

    fn classes(src: &str) -> BTreeMap<String, Class> {
        let mut map = BTreeMap::new();
        collect_classes(&parse(src), &mut map);
        map
    }

    const DTOS: &str = r#"
@JsonSerializable
class Base {
    var id: Int64
    @DoNotSerialize
    var token: String
    var kind: String
}
@JsonSerializable
class User extends Base {
    @JsonField("display_name")
    var displayName: String
    var note: String?
    var age: Int32?
    var meta: JsonValue?
    var kind: String
}
"#;

    #[test]
    fn contract_lists_wire_names_inheritance_nullability_and_exclusion() {
        let fields = class_fields("User", &classes(DTOS));
        let names: Vec<(&str, &str, &str)> =
            fields.iter().map(|f| (f.source_name.as_str(), f.wire_name.as_str(), f.declaring_class.as_str())).collect();
        assert_eq!(
            names,
            vec![
                ("id", "id", "Base"),
                ("token", "token", "Base"),
                ("displayName", "display_name", "User"),
                ("note", "note", "User"),
                ("age", "age", "User"),
                ("meta", "meta", "User"),
                ("kind", "kind", "User"),
            ]
        );
        let by = |n: &str| fields.iter().find(|f| f.source_name == n).unwrap();
        assert!(!by("token").written && by("token").read);
        assert!(by("displayName").written && by("displayName").read);
        assert_eq!(by("id").nullability, JsonNullability::NotNull);
        assert_eq!(by("note").nullability, JsonNullability::Reference);
        assert_eq!(by("meta").nullability, JsonNullability::Reference);
        assert_eq!(by("age").nullability, JsonNullability::IntegerSentinel);
    }

    #[test]
    fn contract_errors_reject_ignored_ambiguous_and_unrepresentable_fields() {
        assert!(contract_errors(&parse(DTOS), &[]).is_empty());
        let errors = |src: &str| -> Vec<String> { contract_errors(&parse(src), &[]).into_iter().map(|e| e.message).collect() };

        let plain = errors("class P {\n @JsonField(\"x\")\n var a: String\n}");
        assert!(plain[0].contains("not @JsonSerializable"), "{plain:?}");

        let empty = errors("@JsonSerializable\nclass P {\n @JsonField(\"\")\n var a: String\n}");
        assert!(empty[0].contains("non-empty string literal"), "{empty:?}");

        let clash = errors("@JsonSerializable\nclass P {\n var a_b: String\n @JsonField(\"a_b\")\n var aB: String\n}");
        assert!(clash[0].contains("two fields with the JSON name \"a_b\""), "{clash:?}");

        let float = errors("@JsonSerializable\nclass P {\n var ratio: Float64?\n var ok: Bool?\n}");
        assert_eq!(float.len(), 2, "{float:?}");
        assert!(float[0].contains("'P.ratio' is a nullable float"), "{float:?}");

        // Only the source's own classes are checked; an imported class is someone else's error.
        assert!(contract_errors(&[], &parse("class P {\n @JsonField(\"x\")\n var a: String\n}")).is_empty());
    }
}
