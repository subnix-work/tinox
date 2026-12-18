//! AMQP 1.0 annotation adapter (#792), the counterpart of `amqp091_adapter.rs`. This module owns
//! only the generated receive loop of each `@Amqp10Consumer`: connect, begin, attach, then one
//! credit per message, the `@OnMessage` call, settlement (accept, or the `@MessageFailure` retry
//! and reject policy), reconnect after a lost link and the service shutdown path. Annotation
//! validation (including the callback signature, `validate_amqp_consumer`) belongs to the
//! frontend; registration on the shared bootstrap goes through `register_background_task`, the
//! same path the 0-9-1 consumer uses.
use super::amqp091_adapter::{amqp_reconnect_ir, amqp_setup_failed_ir};
use super::bootstrap::{BackgroundTask, Endpoint};
use super::{Amqp10ConsumerEntry, CodeGen};
use std::fmt::Write;
use tinox_typecheck::ValueType;

/// Prepared emission input, checked against the semantic facts rather than inferred from the
/// generated LLVM text.
struct Amqp10Input {
    instance_bytes: i64,
    run_symbol: String,
    service_enabled: bool,
}

/// `(class, field, layout slot or None for "any slot", checked type)` the loop reads directly.
const LOOP_FIELDS: [(&str, &str, Option<usize>, ValueType); 6] = [
    ("Amqp10Connection", "conn", Some(0), ValueType::Int),
    ("Amqp10Session", "chanId", Some(1), ValueType::Int),
    ("Amqp10Link", "handle", Some(2), ValueType::Int),
    ("Amqp10Message", "deliveryId", None, ValueType::Int),
    ("Amqp10Message", "ok", None, ValueType::Bool),
    ("Amqp10Message", "errorMessage", None, ValueType::String),
];

impl Amqp10Input {
    fn prepare(codegen: &CodeGen, consumer: &Amqp10ConsumerEntry, index: usize) -> Self {
        // Annotation validation has checked the callback signature; the checked declaration must
        // have survived to the lowering boundary. Synthetic, unchecked CodeGen clients keep their
        // existing behavior.
        if codegen.checked_semantics {
            let callback = consumer.on_message.as_deref().unwrap_or_else(|| {
                panic!("AMQP10 adapter invariant: {} has no checked @OnMessage callback", consumer.class_name)
            });
            let symbol = format!("{}_{}", consumer.class_name, callback);
            assert!(
                codegen.semantics.declarations.contains_key(&symbol),
                "AMQP10 adapter invariant: missing checked callback {symbol}"
            );
            for (owner, field, slot, expected) in LOOP_FIELDS {
                let actual = codegen.semantics.field_types.get(owner).and_then(|fields| fields.get(field));
                assert_eq!(actual, Some(&expected), "AMQP10 adapter invariant: checked field {owner}.{field}");
                let layout = codegen.struct_layouts.get(owner);
                let found = match slot {
                    Some(slot) => layout.and_then(|fields| fields.get(slot)).is_some_and(|f| f == field),
                    None => layout.is_some_and(|fields| fields.iter().any(|f| f == field)),
                };
                assert!(found, "AMQP10 adapter invariant: layout slot {owner}.{field}");
            }
        }
        Self {
            instance_bytes: codegen
                .struct_layouts
                .get(&consumer.class_name)
                .map(|fields| (fields.len().max(1) * 8) as i64)
                .unwrap_or(8),
            run_symbol: format!("__tinox_run_amqp10_{index}"),
            service_enabled: codegen.service_enabled(),
        }
    }
}

impl CodeGen {
    /// Generates an auto-run `main` for a single `@Amqp10Consumer`-annotated
    /// class (Issue #81): connect/begin/attach/grantCredit/nextMessage/ack
    /// loop, calling the class's `@OnMessage` method directly by its mangled
    /// `{Class}_{method}` symbol — same hand-emitted-IR technique as
    /// `emit_ws_code`, calling the already-compiled `Amqp10Connection`/
    /// `Amqp10Session`/`Amqp10Link` static/instance methods from
    /// `tinox.core.amqp10` (which the file must import). The handler
    /// receives the whole `Amqp10Message` pointer (not a decoded body) so no
    /// string-building loop needs to be hand-rolled in raw IR.
    ///
    /// Fires once per `@Amqp10Consumer` class found (no upper limit — each
    /// gets its own uniquely-named `__tinox_run_amqp10_<idx>()`, spawned on
    /// its own thread by `emit_tinox_main_bootstrap`; multiple consumers
    /// against the same broker/port but different queues is a normal,
    /// expected shape, unlike WS where the same port would collide).
    pub(super) fn emit_amqp10_consumer_code(&mut self) {
        if self.amqp10_consumers.is_empty() || self.has_main {
            return;
        }

        if !self.class_named_types.contains("Amqp10Message") {
            panic!("@Amqp10Consumer requires `import tinox.core.amqp10;` (Amqp10Message type not found)");
        }

        let consumers = self.amqp10_consumers.clone();
        for (idx, c) in consumers.iter().enumerate() {
            let input = Amqp10Input::prepare(self, c, idx);
            let inst_size = input.instance_bytes;

            // The connect/receive loop lives in __tinox_run_amqp10_<idx>(), a
            // plain callee (not @tinox_main directly), so
            // emit_tinox_main_bootstrap can run it on its own thread instead
            // of tail-calling it inline.
            let run_fn = input.run_symbol;
            writeln!(&mut self.lambda_ir, "define i64 @{run_fn}() {{").unwrap();
            writeln!(&mut self.lambda_ir, "entry.tnx:").unwrap();

            let host_ptr = self.emit_lambda_string_literal(&c.host);
            let user_ptr = self.emit_lambda_string_literal(&c.user);
            let pass_ptr = self.emit_lambda_string_literal(&c.pass);
            let address_ptr = self.emit_lambda_string_literal(&c.address);
            let name_ptr = self.emit_lambda_string_literal("tinox-consumer");
            let consumer_label = self.emit_lambda_string_literal(&format!("{} (address {})", c.class_name, c.address));
            let unreachable_reason = self.emit_lambda_string_literal("broker unreachable");
            let setup_reason = self.emit_lambda_string_literal("session or link setup failed");
            let ok_idx = self.message_field_index("Amqp10Message", "ok");
            let err_idx = self.message_field_index("Amqp10Message", "errorMessage");
            let delivery_idx = self.message_field_index("Amqp10Message", "deliveryId");
            let service = input.service_enabled;

            // Bug 523: reconnect after losing an established connection (same contract as the
            // 0-9-1 consumer); the instance is created once and keeps its state.
            writeln!(&mut self.lambda_ir, "  %reconnect_slot = alloca i64\n  store i64 0, i64* %reconnect_slot\n  %connected_slot = alloca i64\n  store i64 0, i64* %connected_slot").unwrap();
            self.emit_callback_instance(&c.class_name, inst_size);
            writeln!(&mut self.lambda_ir, "  br label %connect\nconnect:").unwrap();

            writeln!(&mut self.lambda_ir, "  %conn_obj = call i64* @Amqp10Connection_connect(i64* null, i8* {host_ptr}, i64 {port}, i8* {user_ptr}, i8* {pass_ptr})", port = c.port).unwrap();
            writeln!(&mut self.lambda_ir, "  %conn_field = getelementptr %class.Amqp10Connection, ptr %conn_obj, i32 0, i32 0").unwrap();
            writeln!(&mut self.lambda_ir, "  %conn_val = load i64, i64* %conn_field").unwrap();
            writeln!(&mut self.lambda_ir, "  %conn_bad = icmp sle i64 %conn_val, 0").unwrap();
            writeln!(&mut self.lambda_ir, "  br i1 %conn_bad, label %connect_fail, label %do_begin").unwrap();

            writeln!(&mut self.lambda_ir, "connect_fail:").unwrap();
            writeln!(&mut self.lambda_ir, "{}", amqp_setup_failed_ir("cf", 1, false, None, &consumer_label, &unreachable_reason)).unwrap();

            writeln!(&mut self.lambda_ir, "do_begin:").unwrap();
            writeln!(&mut self.lambda_ir, "  %sess_obj = call i64* @Amqp10Session_begin(i64* null, i64* %conn_obj)").unwrap();
            writeln!(&mut self.lambda_ir, "  %chan_field = getelementptr %class.Amqp10Session, ptr %sess_obj, i32 0, i32 1").unwrap();
            writeln!(&mut self.lambda_ir, "  %chan_val = load i64, i64* %chan_field").unwrap();
            writeln!(&mut self.lambda_ir, "  %chan_bad = icmp eq i64 %chan_val, -1").unwrap();
            writeln!(&mut self.lambda_ir, "  br i1 %chan_bad, label %begin_fail, label %do_attach").unwrap();

            writeln!(&mut self.lambda_ir, "begin_fail:").unwrap();
            writeln!(&mut self.lambda_ir, "{}", amqp_setup_failed_ir("bf", 2, service, Some("@Amqp10Connection_close"), &consumer_label, &setup_reason)).unwrap();

            writeln!(&mut self.lambda_ir, "do_attach:").unwrap();
            writeln!(&mut self.lambda_ir, "  %link_obj = call i64* @Amqp10Link_attach(i64* null, i64* %sess_obj, i8* {name_ptr}, i1 1, i8* {address_ptr})").unwrap();
            writeln!(&mut self.lambda_ir, "  %handle_field = getelementptr %class.Amqp10Link, ptr %link_obj, i32 0, i32 2").unwrap();
            writeln!(&mut self.lambda_ir, "  %handle_val = load i64, i64* %handle_field").unwrap();
            writeln!(&mut self.lambda_ir, "  %handle_bad = icmp eq i64 %handle_val, -1").unwrap();
            writeln!(&mut self.lambda_ir, "  br i1 %handle_bad, label %attach_fail, label %consumer_ready").unwrap();

            writeln!(&mut self.lambda_ir, "attach_fail:").unwrap();
            writeln!(&mut self.lambda_ir, "{}", amqp_setup_failed_ir("af", 3, service, Some("@Amqp10Connection_close"), &consumer_label, &setup_reason)).unwrap();

            writeln!(&mut self.lambda_ir, "consumer_ready:").unwrap();
            writeln!(&mut self.lambda_ir, "  store i64 1, i64* %connected_slot\n  store i64 0, i64* %reconnect_slot").unwrap();
            writeln!(&mut self.lambda_ir, "  br label %recv_loop").unwrap();

            writeln!(&mut self.lambda_ir, "recv_loop:").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  %stopping = call i1 @serviceIsStopping()\n  br i1 %stopping, label %service_close, label %recv_next\nrecv_next:").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  call void @Amqp10Link_grantCredit(i64* %link_obj, i64 1)").unwrap();
            if service {
                writeln!(
                    &mut self.lambda_ir,
                    "  call void @tinox_service_listener_ready(i64 -1)"
                )
                .unwrap();
            }
            writeln!(&mut self.lambda_ir, "  %msg_obj = call i64* @Amqp10Link_nextMessage(i64* %link_obj)").unwrap();
            // A cancelled blocking receive (service shutdown) returns null with the error slot
            // set: never dereference it (issue #676); go back to the loop head, which sees the stop.
            writeln!(&mut self.lambda_ir, "  %msg_is_null = icmp eq i64* %msg_obj, null\n  br i1 %msg_is_null, label %msg_cancelled, label %msg_present\nmsg_cancelled:\n  store i64 0, i64* @__tinox_err\n  br label %recv_loop\nmsg_present:").unwrap();
            writeln!(&mut self.lambda_ir, "  %ok_field = getelementptr %class.Amqp10Message, ptr %msg_obj, i32 0, i32 {ok_idx}").unwrap();
            writeln!(&mut self.lambda_ir, "  %ok_val = load i64, i64* %ok_field").unwrap();
            writeln!(&mut self.lambda_ir, "  %is_ok = icmp ne i64 %ok_val, 0").unwrap();
            writeln!(&mut self.lambda_ir, "  br i1 %is_ok, label %handle_msg, label %not_ok").unwrap();
            // Bug 523: a failure without a delivery (EOF, close/detach from the broker, a protocol
            // error) means the link is gone: looping back re-read the dead inbox forever (a busy
            // loop). Report and reconnect. A failed message that has a delivery id is skipped as before.
            writeln!(&mut self.lambda_ir, "not_ok:\n  %bad_delivery_field = getelementptr %class.Amqp10Message, ptr %msg_obj, i32 0, i32 {delivery_idx}\n  %bad_delivery = load i64, i64* %bad_delivery_field\n  %link_gone = icmp eq i64 %bad_delivery, -1\n  br i1 %link_gone, label %connection_lost, label %recv_loop\nconnection_lost:").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  %lost_stopping = call i1 @serviceIsStopping()\n  br i1 %lost_stopping, label %service_close, label %lost_reconnect\nlost_reconnect:").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  %lost_err_field = getelementptr %class.Amqp10Message, ptr %msg_obj, i32 0, i32 {err_idx}\n  %lost_err = load i8*, i8** %lost_err_field\n  call void @Amqp10Connection_close(i64* %conn_obj)").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  call void @tinox_service_close_connection(i64 %conn_val)").unwrap();
            }
            writeln!(&mut self.lambda_ir, "{}", amqp_reconnect_ir("lost", &consumer_label, "%lost_err")).unwrap();

            writeln!(&mut self.lambda_ir, "handle_msg:").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  %message_admitted = call i64 @tinox_service_work_enter()\n  %message_ok = icmp ne i64 %message_admitted, 0\n  br i1 %message_ok, label %message_next, label %service_close\nmessage_next:").unwrap();
            }
            // Failure policy (issue #537), same contract as the 0-9-1 consumer: settle as accepted only when the
            // handler returned normally; otherwise retry with backoff up to maxAttempts, then reject
            // (MessageFailure10.onFailure) so the queue's own dead-letter exchange decides.
            let (max_attempts, backoff_ms) = c.failure.unwrap_or((1, 0));
            let handler_label = self.emit_lambda_string_literal(&format!("{}.{}", c.class_name, c.on_message.clone().unwrap_or_default()));
            writeln!(&mut self.lambda_ir, "  %attempt_slot = alloca i64\n  store i64 1, i64* %attempt_slot\n  br label %attempt_loop\nattempt_loop:").unwrap();
            if let Some(ref on_message) = c.on_message {
                let span_name = self.emit_lambda_string_literal("amqp10.consume");
                writeln!(&mut self.lambda_ir, "  %msg_span = call i64 @tinox_telemetry_message_begin(i8* {span_name})").unwrap();
                writeln!(&mut self.lambda_ir, "  call void @{}_{}(i64* %inst, i64* %msg_obj)", c.class_name, on_message).unwrap();
                writeln!(&mut self.lambda_ir, "  call void @tinox_telemetry_message_end(i64 %msg_span)").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  %handler_err = load i64, i64* @__tinox_err").unwrap();
            writeln!(&mut self.lambda_ir, "  %handler_failed = call i64 @tinox_message_handler_failed(i8* {handler_label}, i64 %handler_err)").unwrap();
            writeln!(&mut self.lambda_ir, "  %did_fail = icmp ne i64 %handler_failed, 0").unwrap();
            writeln!(&mut self.lambda_ir, "  br i1 %did_fail, label %on_fail, label %ack_message").unwrap();
            writeln!(&mut self.lambda_ir, "on_fail:").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  %fail_stopping = call i1 @serviceIsStopping()\n  br i1 %fail_stopping, label %fail_abandon, label %fail_settle\nfail_abandon:\n  call void @tinox_service_work_exit()\n  br label %service_close\nfail_settle:").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  %attempt = load i64, i64* %attempt_slot").unwrap();
            writeln!(&mut self.lambda_ir, "  %settled = call i64 @MessageFailure10_onFailure(i64* %link_obj, i64* %msg_obj, i64 %attempt, i64 {max_attempts}, i64 {backoff_ms})").unwrap();
            writeln!(&mut self.lambda_ir, "  %retry = icmp eq i64 %settled, 0\n  br i1 %retry, label %retry_attempt, label %settled_done").unwrap();
            writeln!(&mut self.lambda_ir, "retry_attempt:\n  %next_attempt = add i64 %attempt, 1\n  store i64 %next_attempt, i64* %attempt_slot\n  br label %attempt_loop").unwrap();
            writeln!(&mut self.lambda_ir, "settled_done:").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  call void @tinox_service_work_exit()").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  br label %recv_loop").unwrap();
            writeln!(&mut self.lambda_ir, "ack_message:").unwrap();
            writeln!(&mut self.lambda_ir, "  %delivery_field = getelementptr %class.Amqp10Message, ptr %msg_obj, i32 0, i32 {delivery_idx}").unwrap();
            writeln!(&mut self.lambda_ir, "  %delivery_val = load i64, i64* %delivery_field").unwrap();
            writeln!(&mut self.lambda_ir, "  call void @Amqp10Link_ack(i64* %link_obj, i64 %delivery_val)").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  call void @tinox_service_work_exit()").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  br label %recv_loop").unwrap();

            if service {
                writeln!(&mut self.lambda_ir, "service_close:\n  call void @tinox_service_cleanup_enter()\n  call void @Amqp10Connection_close(i64* %conn_obj)\n  call void @tinox_service_close_connection(i64 %conn_val)\n  ret i64 0").unwrap();
            }

            writeln!(&mut self.lambda_ir, "}}").unwrap();
            writeln!(&mut self.lambda_ir).unwrap();

            self.register_background_task(BackgroundTask::new("amqp10", Some(&c.class_name), &run_fn, "per_consumer_connection", "sequential receive/handler/credit loop", Endpoint::connect("AMQP 1.0", c.port, &c.host, &c.address)));
            self.startup_endpoints.push((
                "AMQP 1.0 (consumer)".to_string(),
                format!("{}:{} ({})", c.host, c.port, c.address),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinox_lexer::Lexer;
    use tinox_parser::Parser;

    fn consumer() -> Amqp10ConsumerEntry {
        Amqp10ConsumerEntry {
            class_name: "Consumer".into(),
            host: "host".into(),
            port: 5672,
            user: "user".into(),
            pass: "secret".into(),
            address: "/queues/q".into(),
            on_message: Some("receive".into()),
            failure: None,
        }
    }

    fn checked_generator() -> CodeGen {
        let source = r#"
class Amqp10Connection { var conn: Int64 }
class Amqp10Session { var conn: Int64
 var chanId: Int64 }
class Amqp10Link { var conn: Int64
 var chanId: Int64
 var handle: Int64 }
class Amqp10Message {
    var body: List<Int64>
 var deliveryId: Int64
 var ok: Bool
 var errorMessage: String
}
class Consumer { var marker: Int64 = 42
 fn receive(message: Amqp10Message) -> Nothing {} }
"#;
        let ast = Parser::new(Lexer::new(source).tokenize().unwrap()).parse().unwrap();
        let checked = tinox_typecheck::cache::check_program_cached(&ast, None).unwrap();
        let mut codegen = CodeGen::new();
        codegen.set_semantic_facts(checked.semantics);
        codegen.set_expr_value_types(checked.expr_types);
        codegen.gen(&ast).unwrap();
        codegen
    }

    #[test]
    fn prepared_input_uses_checked_identity_and_physical_layout() {
        let codegen = checked_generator();
        let input = Amqp10Input::prepare(&codegen, &consumer(), 2);
        assert_eq!(input.instance_bytes, 8);
        assert_eq!(input.run_symbol, "__tinox_run_amqp10_2");
        assert!(!input.service_enabled);
    }

    #[test]
    #[should_panic(expected = "AMQP10 adapter invariant: layout slot Amqp10Link.handle")]
    fn layout_drift_is_rejected_before_ir_emission() {
        let mut codegen = checked_generator();
        codegen.struct_layouts.get_mut("Amqp10Link").unwrap().swap(1, 2);
        Amqp10Input::prepare(&codegen, &consumer(), 0);
    }

    #[test]
    #[should_panic(expected = "AMQP10 adapter invariant: checked field Amqp10Message.ok")]
    fn semantic_type_drift_is_rejected_before_ir_emission() {
        let mut codegen = checked_generator();
        codegen.semantics.field_types.get_mut("Amqp10Message").unwrap().insert("ok".into(), ValueType::Int);
        Amqp10Input::prepare(&codegen, &consumer(), 0);
    }

    #[test]
    #[should_panic(expected = "missing checked callback Consumer_receive")]
    fn missing_callback_identity_is_rejected_before_ir_emission() {
        let mut codegen = checked_generator();
        codegen.semantics.declarations.remove("Consumer_receive");
        Amqp10Input::prepare(&codegen, &consumer(), 0);
    }

    #[test]
    #[should_panic(expected = "has no checked @OnMessage callback")]
    fn a_consumer_without_callback_is_rejected_before_ir_emission() {
        let codegen = checked_generator();
        Amqp10Input::prepare(&codegen, &Amqp10ConsumerEntry { on_message: None, ..consumer() }, 0);
    }

    #[test]
    fn two_service_consumers_settle_after_the_callback_and_close_once_on_shutdown() {
        let mut codegen = checked_generator();
        codegen.service_options = Some(super::super::lifecycle::ServiceOptions { startup_ms: 1000, shutdown_ms: 1000 });
        codegen.amqp10_consumers = vec![consumer(), Amqp10ConsumerEntry { failure: Some((3, 50)), ..consumer() }];
        codegen.emit_amqp10_consumer_code();
        let ir = &codegen.lambda_ir;
        assert_eq!(ir.matches("define i64 @__tinox_run_amqp10_").count(), 2);
        assert_eq!(codegen.background_tasks.len(), 2);
        // Accept only after the callback; a failure goes to the policy and is never accepted there.
        assert!(ir.find("call void @Consumer_receive").unwrap() < ir.find("call void @Amqp10Link_ack").unwrap());
        assert_eq!(ir.matches("call void @Amqp10Link_ack").count(), 2);
        assert_eq!(ir.matches("@MessageFailure10_onFailure(").count(), 2);
        assert!(ir.contains("i64 3, i64 50)"), "the second consumer's @MessageFailure policy");
        // A cancelled receive returns no message and is never dereferenced (#676).
        assert_eq!(ir.matches("msg_cancelled:\n  store i64 0, i64* @__tinox_err").count(), 2);
        // Exactly one shutdown close per consumer.
        assert_eq!(ir.matches("service_close:\n  call void @tinox_service_cleanup_enter()").count(), 2);
        assert!(ir.contains("i64 42"), "consumer field defaults must still be emitted");
    }

    #[test]
    fn explicit_entrypoint_still_suppresses_adapter_emission() {
        let mut codegen = CodeGen::new();
        codegen.has_main = true;
        codegen.amqp10_consumers = vec![consumer()];
        codegen.emit_amqp10_consumer_code();
        assert!(codegen.lambda_ir.is_empty());
        assert!(codegen.background_tasks.is_empty());
    }
}
