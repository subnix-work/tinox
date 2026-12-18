//! JSON lowering of `@JsonSerializable` classes (#789): the generated `{Class}_toJson` writer and
//! `{Class}_fromJson` reader. Both consume one field plan ([`JsonSlot`]), built from the checker's
//! field contract (`tinox_typecheck::json_contract`): wire name, nullability and whether the field
//! is written / read, joined with the class layout (slot, LLVM type, container marker).

use super::*;
use tinox_typecheck::json_contract::{JsonFieldContract, JsonNullability};

/// One field of a class's JSON plan, in object slot order.
#[derive(Debug, Clone)]
pub(crate) struct JsonSlot {
    pub(crate) source: String,
    pub(crate) wire: String,
    pub(crate) slot: usize,
    pub(crate) llvm_ty: String,
    pub(crate) nullability: JsonNullability,
    pub(crate) written: bool,
    pub(crate) read: bool,
}

impl CodeGen {
    /// The JSON plan of a class: its layout slots (without the vtable and the injected logger),
    /// each joined with its checked contract. A class without a contract (built without source,
    /// as in unit tests) falls back to the field's own name and the annotation sets.
    pub(crate) fn json_slots(&self, class_name: &str) -> Option<Vec<JsonSlot>> {
        let layout = self.struct_layouts.get(class_name)?;
        let llvm_types = self.struct_field_llvm_types.get(class_name)?;
        let contract: Option<&Vec<JsonFieldContract>> = self.json_contracts.get(class_name);
        let excluded: HashSet<(String, String)> =
            self.do_not_serialize_fields.iter().map(|f| (f.class_name.clone(), f.field_name.clone())).collect();
        let decl_types = self.struct_field_decl_types.get(class_name);
        let slots = layout
            .iter()
            .enumerate()
            .filter(|(_, f)| *f != "__vtable__" && *f != "log")
            .filter_map(|(slot, f)| {
                let llvm_ty = llvm_types.get(f)?.clone();
                let owner = self.field_declaring_class(class_name, f);
                let listed_excluded = excluded.contains(&(owner, f.clone()));
                Some(match contract.and_then(|c| c.iter().find(|c| c.source_name == *f)) {
                    Some(c) => JsonSlot {
                        source: f.clone(),
                        wire: c.wire_name.clone(),
                        slot,
                        llvm_ty,
                        nullability: c.nullability,
                        written: c.written && !listed_excluded,
                        read: c.read,
                    },
                    None => JsonSlot {
                        source: f.clone(),
                        wire: f.clone(),
                        slot,
                        nullability: match decl_types.and_then(|m| m.get(f)) {
                            Some(Type::Nullable(_)) if !matches!(llvm_ty.as_str(), "float" | "double" | "i1") => {
                                if llvm_ty == "i64" { JsonNullability::IntegerSentinel } else { JsonNullability::Reference }
                            }
                            _ => JsonNullability::NotNull,
                        },
                        llvm_ty,
                        written: !listed_excluded,
                        read: true,
                    },
                })
            })
            .collect();
        Some(slots)
    }

    pub(crate) fn pre_register_json_to_json(&mut self) {
        let class_names: Vec<String> = self.json_serializable_classes.clone();
        for class_name in &class_names {
            let key = format!("{}_toJson", class_name);
            self.method_ret_types.entry(key).or_insert_with(|| "i8*".to_string());
        }
    }

    pub(crate) fn pre_register_json_from_json(&mut self) {
        let class_names: Vec<String> = self.json_serializable_classes.clone();
        for class_name in &class_names {
            let key = format!("{}_fromJson", class_name);
            self.fn_sigs.entry(key).or_insert_with(|| ("i64*".to_string(), vec!["i64*".to_string()]));
            let ret_key = format!("{}_fromJson", class_name);
            self.method_ret_types.entry(ret_key).or_insert_with(|| "i64*".to_string());
        }
    }

    /// Emit `ClassName_toJson(i64* %self) -> i8*` for every @JsonSerializable class.
    /// Uses JsonBuilder for a single-pass, single-allocation approach instead of
    /// the old chain of tinox_string_concat calls (which did O(N) mallocs).
    pub(crate) fn emit_json_serialize_code(&mut self) {
        let class_names: Vec<String> = self.json_serializable_classes.clone();

        for class_name in class_names {
            let Some(slots) = self.json_slots(&class_name) else { continue };
            let field_class_types = self.struct_field_class_types.get(&class_name).cloned().unwrap_or_default();

            writeln!(&mut self.ir, "define i8* @{}_toJson(i64* %self) {{", class_name).unwrap();
            writeln!(&mut self.ir, "entry.tnx:").unwrap();
            let null_label=format!("str{}",self.strings.len());
            self.strings.insert(null_label.clone(),"null".into());
            writeln!(&mut self.ir,"  %json_self_null = icmp eq i64* %self, null").unwrap();
            writeln!(&mut self.ir,"  br i1 %json_self_null, label %json_null, label %json_object").unwrap();
            writeln!(&mut self.ir,"json_null:\n  ret i8* getelementptr ([5 x i8], [5 x i8]* @{null_label}, i64 0, i64 0)\njson_object:").unwrap();
            let builder = self.temp();
            if self.local_gc {
                let writer = format!(".tinox.json.write.{class_name}");
                writeln!(&mut self.ir, "  %json = call i8* @tinox_json_render(i64* %self, void (i64*, i8*)* @{writer})").unwrap();
                writeln!(&mut self.ir, "  ret i8* %json\n}}").unwrap();
                writeln!(&mut self.ir, "define internal void @{writer}(i64* %self, i8* {builder}) {{\nentry.tnx:").unwrap();
            } else {
                writeln!(&mut self.ir, "  {builder} = call i8* @jsonBuilderCreate()").unwrap();
            }

            for slot in slots.iter().filter(|s| s.written) {
                let (field_name, struct_idx, llvm_ty) = (&slot.source, &slot.slot, &slot.llvm_ty);
                // The wire name (@JsonField, or the field's own name) as a string constant
                let key_lbl = format!("str{}", self.strings.len());
                self.strings.insert(key_lbl.clone(), slot.wire.clone());
                let key_len = slot.wire.len() + 1;
                let key_ptr = self.temp();
                writeln!(&mut self.ir,
                    "  {key_ptr} = getelementptr [{key_len} x i8], [{key_len} x i8]* @{key_lbl}, i64 0, i64 0").unwrap();

                // Load the raw i64 slot
                let fptr = self.temp();
                let raw  = self.temp();
                writeln!(&mut self.ir, "  {fptr} = getelementptr i64, i64* %self, i64 {struct_idx}").unwrap();
                writeln!(&mut self.ir, "  {raw}  = load i64, i64* {fptr}").unwrap();

                let marker = field_class_types.get(field_name).cloned();

                // A nullable field holding null (a 0 slot: pointer null, or the
                // 0 sentinel of a nullable integer) is written as JSON `null`
                // instead of `0` / `""` (#749).
                let nullable_null_end = if slot.nullability != JsonNullability::NotNull {
                    let n = self.temp();
                    let id = n.trim_start_matches('%').to_string();
                    let is_null = self.temp();
                    let nl = format!("str{}", self.strings.len());
                    self.strings.insert(nl.clone(), "null".into());
                    writeln!(&mut self.ir, "  {is_null} = icmp eq i64 {raw}, 0").unwrap();
                    writeln!(&mut self.ir, "  br i1 {is_null}, label %jn_{id}, label %jv_{id}").unwrap();
                    writeln!(&mut self.ir, "jn_{id}:").unwrap();
                    let np = self.temp();
                    writeln!(&mut self.ir, "  {np} = getelementptr [5 x i8], [5 x i8]* @{nl}, i64 0, i64 0").unwrap();
                    writeln!(&mut self.ir, "  call void @jsonBuilderAddRaw(i8* {builder}, i8* {key_ptr}, i8* {np})").unwrap();
                    writeln!(&mut self.ir, "  br label %jd_{id}").unwrap();
                    writeln!(&mut self.ir, "jv_{id}:").unwrap();
                    Some(id)
                } else {
                    None
                };

                match llvm_ty.as_str() {
                    // A Map<String, String> field (e.g. every Kubernetes-style
                    // resource's labels/annotations) is ALSO "i8*" at this flat
                    // level -- indistinguishable from a plain String field
                    // without the marker, and previously always went through
                    // jsonBuilderAddString (reading the TinoxMap* pointer as if
                    // it were a C string: silent garbage, not a crash). Any
                    // other Map<String, V> value type is out of scope here (no
                    // current caller needs it) and falls back to a placeholder
                    // rather than risking the same silent misread.
                    // Map<String, Int*> / Map<String, Bool> (plain "Map" marker): the declared value
                    // type decides how the raw words are written (issue #640).
                    "i8*" if marker.as_deref() == Some("Map") => {
                        let value_ty = match self.struct_field_decl_types.get(&class_name).and_then(|m| m.get(field_name)) {
                            Some(Type::Map(_, v)) => Some(v.as_ref().clone()),
                            _ => None,
                        };
                        let func = match value_ty {
                            Some(Type::Int8 | Type::Int16 | Type::Int32 | Type::Int64 | Type::UInt8 | Type::UInt16 | Type::UInt32 | Type::UInt64) => Some("tinox_json_int_map_serialize"),
                            Some(Type::Bool) => Some("tinox_json_bool_map_serialize"),
                            _ => None,
                        };
                        if let Some(func) = func {
                            let map_ptr = self.temp();
                            writeln!(&mut self.ir, "  {map_ptr} = inttoptr i64 {raw} to i8*").unwrap();
                            let json = self.temp();
                            writeln!(&mut self.ir, "  {json} = call i8* @{func}(i8* {map_ptr})").unwrap();
                            writeln!(&mut self.ir, "  call void @jsonBuilderAddRaw(i8* {builder}, i8* {key_ptr}, i8* {json})").unwrap();
                        } else {
                            let placeholder = self.intern_json_placeholder_string();
                            writeln!(&mut self.ir, "  call void @jsonBuilderAddString(i8* {builder}, i8* {key_ptr}, i8* {placeholder})").unwrap();
                        }
                    }
                    "i8*" if marker.as_deref().map(|m| m.starts_with("Map:")).unwrap_or(false) => {
                        if marker.as_deref() == Some("Map:String") {
                            let map_ptr = self.temp();
                            writeln!(&mut self.ir, "  {map_ptr} = inttoptr i64 {raw} to i8*").unwrap();
                            let json = self.temp();
                            writeln!(&mut self.ir, "  {json} = call i8* @tinox_json_string_map_serialize(i8* {map_ptr})").unwrap();
                            writeln!(&mut self.ir, "  call void @jsonBuilderAddRaw(i8* {builder}, i8* {key_ptr}, i8* {json})").unwrap();
                        } else {
                            let placeholder = self.intern_json_placeholder_string();
                            writeln!(&mut self.ir, "  call void @jsonBuilderAddString(i8* {builder}, i8* {key_ptr}, i8* {placeholder})").unwrap();
                        }
                    }
                    "i8*" => {
                        let str_val = self.temp();
                        writeln!(&mut self.ir, "  {str_val} = inttoptr i64 {raw} to i8*").unwrap();
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddString(i8* {builder}, i8* {key_ptr}, i8* {str_val})").unwrap();
                    }
                    "float" => {
                        let bits=self.temp();let value=self.temp();let dbl=self.temp();
                        writeln!(&mut self.ir,"  {bits} = trunc i64 {raw} to i32").unwrap();
                        writeln!(&mut self.ir,"  {value} = bitcast i32 {bits} to float").unwrap();
                        writeln!(&mut self.ir,"  {dbl} = fpext float {value} to double").unwrap();
                        writeln!(&mut self.ir,"  call void @jsonBuilderAddFloat(i8* {builder}, i8* {key_ptr}, double {dbl})").unwrap();
                    }
                    "double" => {
                        let dbl = self.temp();
                        writeln!(&mut self.ir, "  {dbl} = bitcast i64 {raw} to double").unwrap();
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddFloat(i8* {builder}, i8* {key_ptr}, double {dbl})").unwrap();
                    }
                    "i1" => {
                        let truncated = self.temp();
                        let extended  = self.temp();
                        writeln!(&mut self.ir, "  {truncated} = trunc i64 {raw} to i1").unwrap();
                        writeln!(&mut self.ir, "  {extended}  = zext i1 {truncated} to i32").unwrap();
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddBool(i8* {builder}, i8* {key_ptr}, i32 {extended})").unwrap();
                    }
                    // "i64*" covers List<Int> (marker "Array"), List<String>
                    // ("Array:String"), List<SomeClass> ("List:SomeClass") AND
                    // a directly-nested @JsonSerializable class field (bare
                    // class-name marker, e.g. Pod.metadata: ObjectMeta) --
                    // all four are pointer-shaped and otherwise
                    // indistinguishable, and previously ALL went through
                    // jsonBuilderAddIntList regardless of which one they
                    // actually were (issue found while modeling Kubernetes
                    // resources: every nested spec/status/metadata field, and
                    // every List<Container>-shaped field, serialized as
                    // garbage int arrays).
                    // A JsonValue field is embedded as-is (issue #640).
                    "i64*" if marker.as_deref() == Some("JsonValue") => {
                        let value_ptr = self.temp();
                        writeln!(&mut self.ir, "  {value_ptr} = inttoptr i64 {raw} to i64*").unwrap();
                        let json = self.temp();
                        writeln!(&mut self.ir, "  {json} = call i8* @tinox_json_value_serialize(i64* {value_ptr})").unwrap();
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddRaw(i8* {builder}, i8* {key_ptr}, i8* {json})").unwrap();
                    }
                    "i64*" if marker.as_deref() == Some("Array:String") => {
                        let arr_ptr = self.temp();
                        writeln!(&mut self.ir, "  {arr_ptr} = inttoptr i64 {raw} to i64*").unwrap();
                        let json = self.temp();
                        writeln!(&mut self.ir, "  {json} = call i8* @tinox_json_string_list_serialize(i64* {arr_ptr})").unwrap();
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddRaw(i8* {builder}, i8* {key_ptr}, i8* {json})").unwrap();
                    }
                    "i64*" if marker.as_deref().and_then(|m| m.strip_prefix("List:"))
                        .map(|cls| self.json_serializable_classes.iter().any(|c| c == cls))
                        .unwrap_or(false) =>
                    {
                        let cls = marker.as_deref().and_then(|m| m.strip_prefix("List:")).unwrap().to_string();
                        let list_ptr = self.temp();
                        writeln!(&mut self.ir, "  {list_ptr} = inttoptr i64 {raw} to i64*").unwrap();
                        let json = self.temp();
                        writeln!(&mut self.ir, "  {json} = call i8* @tinox_json_list_serialize(i64* {list_ptr}, ptr @{cls}_toJson)").unwrap();
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddRaw(i8* {builder}, i8* {key_ptr}, i8* {json})").unwrap();
                    }
                    "i64*" if marker.as_deref()
                        .map(|m| !m.starts_with("Array") && !m.starts_with("List:") && !m.starts_with("Map")
                            && self.json_serializable_classes.iter().any(|c| c == m))
                        .unwrap_or(false) =>
                    {
                        let cls = marker.clone().unwrap();
                        let obj_ptr = self.temp();
                        writeln!(&mut self.ir, "  {obj_ptr} = inttoptr i64 {raw} to i64*").unwrap();
                        let json = self.temp();
                        writeln!(&mut self.ir, "  {json} = call i8* @{cls}_toJson(i64* {obj_ptr})").unwrap();
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddRaw(i8* {builder}, i8* {key_ptr}, i8* {json})").unwrap();
                    }
                    "i64*" if marker.as_deref() == Some("Array") || marker.is_none() => {
                        let arr_ptr = self.temp();
                        writeln!(&mut self.ir, "  {arr_ptr} = inttoptr i64 {raw} to i64*").unwrap();
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddIntList(i8* {builder}, i8* {key_ptr}, i64* {arr_ptr})").unwrap();
                    }
                    "i64*" => {
                        let placeholder = self.intern_json_placeholder_string();
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddString(i8* {builder}, i8* {key_ptr}, i8* {placeholder})").unwrap();
                    }
                    _ => {
                        // i64, i32, etc.
                        writeln!(&mut self.ir, "  call void @jsonBuilderAddInt(i8* {builder}, i8* {key_ptr}, i64 {raw})").unwrap();
                    }
                }
                if let Some(id) = nullable_null_end {
                    writeln!(&mut self.ir, "  br label %jd_{id}").unwrap();
                    writeln!(&mut self.ir, "jd_{id}:").unwrap();
                }
            }

            if self.local_gc {
                writeln!(&mut self.ir, "  ret void").unwrap();
            } else {
                let result = self.temp();
                writeln!(&mut self.ir, "  {result} = call i8* @jsonBuilderFinish(i8* {builder})").unwrap();
                writeln!(&mut self.ir, "  ret i8* {result}").unwrap();
            }
            writeln!(&mut self.ir, "}}").unwrap();
            writeln!(&mut self.ir).unwrap();
        }
    }

    /// Interns `"<unsupported field type>"` as a global string constant in
    /// `self.ir` and returns a register holding a pointer to it -- the same
    /// placeholder text/spirit `emit_devui_component_state_handlers` already
    /// uses for a field kind it can't represent, reused here for
    /// `_toJson`'s own narrower unsupported cases (Map<String, non-String>,
    /// a pointer-shaped field with no recognizable marker at all).
    fn intern_json_placeholder_string(&mut self) -> String {
        let text = "<unsupported field type>";
        let lbl = format!("str{}", self.strings.len());
        self.strings.insert(lbl.clone(), text.to_string());
        let len = text.len() + 1;
        let ptr = self.temp();
        writeln!(&mut self.ir, "  {ptr} = getelementptr [{len} x i8], [{len} x i8]* @{lbl}, i64 0, i64 0").unwrap();
        ptr
    }

    /// Emit `ClassName_fromJson(i64* %json_val) -> i64*` for every @JsonSerializable class.
    pub(crate) fn emit_json_deserialize_code(&mut self) {
        let class_names: Vec<String> = self.json_serializable_classes.clone();

        for class_name in class_names {
            let layout = match self.struct_layouts.get(&class_name) {
                Some(l) => l.clone(),
                None => continue,
            };
            let Some(slots) = self.json_slots(&class_name) else { continue };
            let field_class_types = self.struct_field_class_types.get(&class_name).cloned().unwrap_or_default();

            let n_slots  = layout.len().max(1);
            let byte_size = n_slots * 8;
            let has_vtable = layout.first().map(|f| f == "__vtable__").unwrap_or(false);

            writeln!(&mut self.ir, "define i64* @{}_fromJson(i64* %json_val) {{", class_name).unwrap();
            writeln!(&mut self.ir, "entry.tnx:").unwrap();
            writeln!(&mut self.ir, "  %json_absent = icmp eq i64* %json_val, null").unwrap();
            writeln!(&mut self.ir, "  br i1 %json_absent, label %json_null, label %json_present").unwrap();
            writeln!(&mut self.ir, "json_null:\n  ret i64* null\njson_present:").unwrap();
            writeln!(&mut self.ir, "  %json_kind = load i64, i64* %json_val").unwrap();
            writeln!(&mut self.ir, "  %json_is_null = icmp eq i64 %json_kind, 0").unwrap();
            writeln!(&mut self.ir, "  br i1 %json_is_null, label %json_null, label %json_object\njson_object:").unwrap();
            let raw  = self.temp();
            let self_ = self.temp();
            writeln!(&mut self.ir, "  {raw}   = call i8* @tinox_alloc(i64 {byte_size})").unwrap();
            writeln!(&mut self.ir, "  {self_} = bitcast i8* {raw} to i64*").unwrap();

            // Zero all slots first so unhandled fields are safe
            for fi in 0..n_slots {
                let zp = self.temp();
                writeln!(&mut self.ir, "  {zp} = getelementptr i64, i64* {self_}, i64 {fi}").unwrap();
                writeln!(&mut self.ir, "  store i64 0, i64* {zp}").unwrap();
            }

            // Set vtable pointer if present
            if has_vtable {
                let vt_i64 = self.temp();
                let vt_ptr = self.temp();
                writeln!(&mut self.ir, "  {vt_i64} = ptrtoint i64* getelementptr ([1 x i64], [1 x i64]* @{class_name}_vtable, i64 0, i64 0) to i64").unwrap();
                writeln!(&mut self.ir, "  {vt_ptr} = getelementptr i64, i64* {self_}, i64 0").unwrap();
                writeln!(&mut self.ir, "  store i64 {vt_i64}, i64* {vt_ptr}").unwrap();
            }

            // Fill data fields from JSON
            for slot in slots.iter().filter(|s| s.read) {
                let (field_name, struct_idx, llvm_ty) = (&slot.source, slot.slot, slot.llvm_ty.clone());

                let key_lbl = format!("str{}", self.strings.len());
                self.strings.insert(key_lbl.clone(), slot.wire.clone());
                let key_len = slot.wire.len() + 1;
                let key_ptr = self.temp();
                writeln!(&mut self.ir,
                    "  {key_ptr} = getelementptr [{key_len} x i8], [{key_len} x i8]* @{key_lbl}, i64 0, i64 0").unwrap();

                let fptr = self.temp();
                writeln!(&mut self.ir, "  {fptr} = getelementptr i64, i64* {self_}, i64 {struct_idx}").unwrap();

                // A nullable reference keeps its zeroed (null) slot when the key is missing or
                // `null`; it used to read as "" / an empty value (#789).
                let null_skip = if slot.nullability == JsonNullability::Reference {
                    let is_null = self.temp();
                    let id = is_null.trim_start_matches('%').to_string();
                    writeln!(&mut self.ir, "  {is_null} = call i1 @tinox_json_field_is_null(i64* %json_val, i8* {key_ptr})").unwrap();
                    writeln!(&mut self.ir, "  br i1 {is_null}, label %jrn_{id}, label %jrv_{id}").unwrap();
                    writeln!(&mut self.ir, "jrv_{id}:").unwrap();
                    Some(id)
                } else {
                    None
                };

                let marker = field_class_types.get(field_name).cloned();
                let is_serializable_class = |m: &str| self.json_serializable_classes.iter().any(|c| c == m);

                // Same four-way pointer-shaped split as emit_json_serialize_code's
                // toJson (see the comment there for why "i64*"/"i8*" alone can't
                // tell these apart) -- mirrored here field-for-field so a class's
                // toJson/fromJson stay round-trip-consistent.
                let store_val: Option<String> = match llvm_ty.as_str() {
                    "i8*" if marker.as_deref() == Some("Map:String") => {
                        let map_ptr = self.temp();
                        let as_i64  = self.temp();
                        writeln!(&mut self.ir, "  {map_ptr} = call i8* @jsonGetStringMapField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir, "  {as_i64}  = ptrtoint i8* {map_ptr} to i64").unwrap();
                        Some(as_i64)
                    }
                    "i8*" if marker.as_deref().map(|m| m.starts_with("Map:")).unwrap_or(false) => None,
                    "i8*" => {
                        let str_val = self.temp();
                        let as_i64  = self.temp();
                        writeln!(&mut self.ir, "  {str_val} = call i8* @jsonGetStringField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir, "  {as_i64}  = ptrtoint i8* {str_val} to i64").unwrap();
                        Some(as_i64)
                    }
                    "float" => {
                        let dbl=self.temp();let value=self.temp();let bits=self.temp();let as_i64=self.temp();
                        writeln!(&mut self.ir,"  {dbl} = call double @jsonGetFloatField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir,"  {value} = fptrunc double {dbl} to float").unwrap();
                        writeln!(&mut self.ir,"  {bits} = bitcast float {value} to i32").unwrap();
                        writeln!(&mut self.ir,"  {as_i64} = zext i32 {bits} to i64").unwrap();
                        Some(as_i64)
                    }
                    "double" => {
                        let dbl    = self.temp();
                        let as_i64 = self.temp();
                        writeln!(&mut self.ir, "  {dbl}    = call double @jsonGetFloatField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir, "  {as_i64} = bitcast double {dbl} to i64").unwrap();
                        Some(as_i64)
                    }
                    "i1" => {
                        let b32    = self.temp();
                        let as_i64 = self.temp();
                        writeln!(&mut self.ir, "  {b32}    = call i32 @jsonGetBoolField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir, "  {as_i64} = zext i32 {b32} to i64").unwrap();
                        Some(as_i64)
                    }
                    // A JsonValue field keeps the parsed sub-tree as-is (#750); it used to be left null,
                    // so numbers and nulls were indistinguishable after deserialization.
                    "i64*" if marker.as_deref() == Some("JsonValue") => {
                        let sub = self.temp();
                        let as_i64 = self.temp();
                        writeln!(&mut self.ir, "  {sub} = call i64* @jsonGetField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir, "  {as_i64} = ptrtoint i64* {sub} to i64").unwrap();
                        Some(as_i64)
                    }
                    "i64*" if marker.as_deref() == Some("Array:String") => {
                        let arr_ptr = self.temp();
                        let as_i64  = self.temp();
                        writeln!(&mut self.ir, "  {arr_ptr} = call i64* @jsonGetStringListField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir, "  {as_i64}  = ptrtoint i64* {arr_ptr} to i64").unwrap();
                        Some(as_i64)
                    }
                    "i64*" if marker.as_deref().and_then(|m| m.strip_prefix("List:"))
                        .map(is_serializable_class).unwrap_or(false) =>
                    {
                        let cls = marker.as_deref().and_then(|m| m.strip_prefix("List:")).unwrap().to_string();
                        let field_val = self.temp();
                        let arr_ptr   = self.temp();
                        let as_i64    = self.temp();
                        writeln!(&mut self.ir, "  {field_val} = call i64* @jsonGetField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir, "  {arr_ptr}   = call i64* @tinox_json_list_deserialize(i64* {field_val}, ptr @{cls}_fromJson)").unwrap();
                        writeln!(&mut self.ir, "  {as_i64}    = ptrtoint i64* {arr_ptr} to i64").unwrap();
                        Some(as_i64)
                    }
                    "i64*" if marker.as_deref()
                        .map(|m| !m.starts_with("Array") && !m.starts_with("List:") && !m.starts_with("Map") && is_serializable_class(m))
                        .unwrap_or(false) =>
                    {
                        let cls = marker.clone().unwrap();
                        let field_val = self.temp();
                        let obj_ptr   = self.temp();
                        let as_i64    = self.temp();
                        writeln!(&mut self.ir, "  {field_val} = call i64* @jsonGetField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir, "  {obj_ptr}   = call i64* @{cls}_fromJson(i64* {field_val})").unwrap();
                        writeln!(&mut self.ir, "  {as_i64}    = ptrtoint i64* {obj_ptr} to i64").unwrap();
                        Some(as_i64)
                    }
                    "i64*" if marker.as_deref() == Some("Array") || marker.is_none() => {
                        let arr_ptr = self.temp();
                        let as_i64  = self.temp();
                        writeln!(&mut self.ir, "  {arr_ptr} = call i64* @jsonGetIntListField(i64* %json_val, i8* {key_ptr})").unwrap();
                        writeln!(&mut self.ir, "  {as_i64}  = ptrtoint i64* {arr_ptr} to i64").unwrap();
                        Some(as_i64)
                    }
                    // Unsupported pointer-shaped field kind (e.g. Map<String,
                    // non-String>, List<non-JsonSerializable class>): the slot
                    // was already zeroed above, so leaving it alone is a safe
                    // null default -- storing a value read via the wrong
                    // accessor would silently corrupt it instead.
                    "i64*" => None,
                    _ => {
                        // i64, i32, etc.
                        let val = self.temp();
                        writeln!(&mut self.ir, "  {val} = call i64 @jsonGetIntField(i64* %json_val, i8* {key_ptr})").unwrap();
                        Some(val)
                    }
                };

                if let Some(store_val) = store_val {
                    writeln!(&mut self.ir, "  store i64 {store_val}, i64* {fptr}").unwrap();
                }
                if let Some(id) = null_skip {
                    writeln!(&mut self.ir, "  br label %jrn_{id}").unwrap();
                    writeln!(&mut self.ir, "jrn_{id}:").unwrap();
                }
            }

            writeln!(&mut self.ir, "  ret i64* {self_}").unwrap();
            writeln!(&mut self.ir, "}}").unwrap();
            writeln!(&mut self.ir).unwrap();
        }
    }
}
