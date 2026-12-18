//! WebSocket endpoint adapter (#791). This module owns the generated accept loop and the
//! per-connection worker of each `@WebsocketEndpoint`. The frontend validates the annotations and
//! the callback signatures (`validate_ws_endpoint`); the shared bootstrap runs the accept loop on
//! its own thread through `register_background_task`.
//!
//! Ownership, decided once in `WsInput::prepare`:
//! - **Connection:** the accept loop owns the listening socket (closed on service shutdown). Each
//!   accepted connection belongs to its worker thread, which ends it exactly once: `@OnClose`,
//!   `Ws::close`, and the connection-budget release (`tinox_ws_release`).
//! - **Instance:** an endpoint class that is an application- or startup-scoped component is one
//!   shared singleton (`{Class}_di_get`), used by every connection; any other endpoint gets a fresh
//!   instance with its field defaults per connection.
use super::bootstrap::{self, BackgroundTask, Endpoint};
use super::{CodeGen, DiScope, WsEndpointEntry};
use std::fmt::Write;
use tinox_typecheck::ValueType;

/// Prepared emission input, checked against the semantic facts rather than inferred from the
/// generated LLVM text.
struct WsInput {
    instance_bytes: i64,
    port: i64,
    /// The endpoint is an application/startup-scoped component: one instance for all connections.
    shared_instance: bool,
    run_symbol: String,
    worker_symbol: String,
    wrapper_symbol: String,
    service_enabled: bool,
}

impl WsInput {
    fn prepare(codegen: &CodeGen, endpoint: &WsEndpointEntry, index: usize) -> Self {
        // Annotation validation has checked the callback signatures; their checked declarations
        // must have survived to the lowering boundary, and the frame field the worker reads must
        // have the checked type and slot. Synthetic, unchecked CodeGen clients keep their existing
        // behavior.
        if codegen.checked_semantics {
            for callback in [&endpoint.on_open, &endpoint.on_message, &endpoint.on_close].into_iter().flatten() {
                let symbol = format!("{}_{}", endpoint.class_name, callback);
                assert!(
                    codegen.semantics.declarations.contains_key(&symbol),
                    "WebSocket adapter invariant: missing checked callback {symbol}"
                );
            }
            let opcode = codegen.semantics.field_types.get("WsFrame").and_then(|fields| fields.get("opcode"));
            assert_eq!(opcode, Some(&ValueType::Int), "WebSocket adapter invariant: checked field WsFrame.opcode");
            assert_eq!(
                codegen.struct_layouts.get("WsFrame").and_then(|fields| fields.get(1)).map(String::as_str),
                Some("opcode"),
                "WebSocket adapter invariant: layout slot WsFrame.opcode"
            );
        }
        Self {
            instance_bytes: codegen
                .struct_layouts
                .get(&endpoint.class_name)
                .map(|fields| (fields.len().max(1) * 8) as i64)
                .unwrap_or(8),
            port: endpoint
                .port
                .or_else(|| std::env::var("TINOX_PORT").ok().and_then(|s| s.parse::<i64>().ok()))
                .unwrap_or(8080),
            shared_instance: codegen.di_components.iter().any(|component| {
                component.class_name == endpoint.class_name && matches!(component.scope, DiScope::Application | DiScope::Startup)
            }),
            run_symbol: format!("__tinox_run_ws_{index}"),
            worker_symbol: format!("__tinox_ws_conn_worker_{index}"),
            wrapper_symbol: format!("__tinox_ws_worker_wrapper_{index}"),
            service_enabled: codegen.service_enabled(),
        }
    }
}

impl CodeGen {
    /// Generates, per `@WebsocketEndpoint` class, the accept loop `__tinox_run_ws_<idx>()` (spawned
    /// by the bootstrap) and the connection worker `__tinox_ws_conn_worker_<idx>(conn)`, which runs
    /// on its own detached thread per accepted connection: open callback, text-message loop, then
    /// exactly one cleanup (`@OnClose`, close, budget release) however the loop ends.
    pub(super) fn emit_ws_code(&mut self) {
        if self.ws_endpoints.is_empty() || self.has_main {
            return;
        }

        // No `declare` here for WsServer_listen/accept/Ws_readMessage/Ws_text/Ws_close:
        // they are `define`d by tinox.core.websocket itself (required import, checked
        // below) — a redundant `declare` of an already-`define`d function is rejected
        // by the IR verifier gate as an "invalid redefinition".
        if !self.class_named_types.contains("WsFrame") {
            panic!("@WebsocketEndpoint requires `import tinox.core.websocket;` (WsFrame type not found)");
        }

        let endpoints = self.ws_endpoints.clone();
        for (idx, ep) in endpoints.iter().enumerate() {
            let input = WsInput::prepare(self, ep, idx);
            let inst_size = input.instance_bytes;
            let port = input.port;
            let service = input.service_enabled;

            // The accept loop lives in __tinox_run_ws_<idx>(), a plain callee
            // (not @tinox_main directly), so emit_tinox_main_bootstrap can
            // run it on its own thread instead of tail-calling it inline.
            //
            // Each accepted connection is handed off to its OWN detached
            // worker thread (__tinox_ws_conn_worker_<idx>, spawned via
            // tinox_task_spawn_detached) instead of being handled inline —
            // accept_loop immediately goes back to WsServer_accept without
            // waiting for that connection to finish. The original version of
            // this function ran conn_open/msg_loop/conn_end INLINE in the
            // accept loop, which meant WsServer_accept was never called
            // again until the current connection closed: a second client
            // could not connect at all while the first was still open. Found
            // while designing a multi-client server-driven UI framework on
            // top of this — a single-client-at-a-time WS server is fine for
            // a demo/echo endpoint (the only thing that ever exercised this
            // path before) but not for anything meant to serve real
            // concurrent users.
            let (run_fn, worker_fn, worker_wrapper) = (input.run_symbol, input.worker_symbol, input.wrapper_symbol);

            writeln!(&mut self.lambda_ir, "define i64 @{run_fn}() {{").unwrap();
            writeln!(&mut self.lambda_ir, "entry.tnx:").unwrap();
            writeln!(&mut self.lambda_ir, "  %srv = call i64 @WsServer_listen(i64* null, i64 {port})").unwrap();
            writeln!(&mut self.lambda_ir, "  %srv_bad = icmp slt i64 %srv, 0").unwrap();
            let listen_ok = if service {
                "listener_ready"
            } else {
                "accept_loop"
            };
            writeln!(&mut self.lambda_ir, "  br i1 %srv_bad, label %bind_fail, label %{listen_ok}").unwrap();

            writeln!(&mut self.lambda_ir, "bind_fail:").unwrap();
            writeln!(&mut self.lambda_ir, "  ret i64 1").unwrap();

            if service {
                writeln!(&mut self.lambda_ir, "listener_ready:\n  %port = call i64 @httpServerBoundPort(i64 %srv)\n  call void @tinox_service_listener_ready(i64 %port)\n  br label %accept_loop").unwrap();

            }
            writeln!(&mut self.lambda_ir, "accept_loop:").unwrap();
            if service {
            writeln!(&mut self.lambda_ir, "  %stopping = call i1 @serviceIsStopping()\n  br i1 %stopping, label %service_done, label %accept_next\naccept_next:").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  %conn = call i64 @WsServer_accept(i64* null, i64 %srv)").unwrap();
            writeln!(&mut self.lambda_ir, "  %conn_bad = icmp sle i64 %conn, 0").unwrap();
            writeln!(&mut self.lambda_ir, "  br i1 %conn_bad, label %accept_loop, label %admit").unwrap();

            // Over the connection budget: close the already-upgraded
            // connection right away instead of growing one thread per
            // client without bound (the client sees an immediate close).
            writeln!(&mut self.lambda_ir, "admit:").unwrap();
            writeln!(&mut self.lambda_ir, "  %admitted = call i64 @tinox_ws_admit()").unwrap();
            writeln!(&mut self.lambda_ir, "  %is_admitted = icmp ne i64 %admitted, 0").unwrap();
            writeln!(&mut self.lambda_ir, "  br i1 %is_admitted, label %dispatch, label %reject").unwrap();
            writeln!(&mut self.lambda_ir, "reject:").unwrap();
            writeln!(&mut self.lambda_ir, "  call void @Ws_close(i64* null, i64 %conn)").unwrap();
            writeln!(&mut self.lambda_ir, "  br label %accept_loop").unwrap();

            // 2-slot args array [worker_fn_ptr, conn] -- same convention
            // emit_spawn_wrapper's own caller (ExprKind::Spawn) already uses
            // for passing arguments through tinox_task_spawn's fixed
            // i8*(i8*) trampoline signature.
            writeln!(&mut self.lambda_ir, "dispatch:").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  %worker_admitted = call i64 @tinox_service_worker_start()\n  %worker_ok = icmp ne i64 %worker_admitted, 0\n  br i1 %worker_ok, label %worker_spawn, label %worker_rejected\nworker_rejected:\n  call void @tinox_ws_release()\n  call void @tinox_service_close_connection(i64 %conn)\n  br label %accept_loop\nworker_spawn:").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  %args_raw = call i8* @tinox_alloc(i64 16)").unwrap();
            writeln!(&mut self.lambda_ir, "  %args_ap = bitcast i8* %args_raw to [2 x i64]*").unwrap();
            writeln!(&mut self.lambda_ir, "  %fp_i64 = ptrtoint i64 (i64)* @{worker_fn} to i64").unwrap();
            writeln!(&mut self.lambda_ir, "  %fp_slot = getelementptr [2 x i64], [2 x i64]* %args_ap, i64 0, i64 0").unwrap();
            writeln!(&mut self.lambda_ir, "  store i64 %fp_i64, i64* %fp_slot").unwrap();
            writeln!(&mut self.lambda_ir, "  %conn_slot = getelementptr [2 x i64], [2 x i64]* %args_ap, i64 0, i64 1").unwrap();
            writeln!(&mut self.lambda_ir, "  store i64 %conn, i64* %conn_slot").unwrap();
            writeln!(&mut self.lambda_ir, "  call void @tinox_task_spawn_detached(i8* (i8*)* @{worker_wrapper}, i8* %args_raw)").unwrap();
            writeln!(&mut self.lambda_ir, "  br label %accept_loop").unwrap();
            if service {
                writeln!(
                    &mut self.lambda_ir,
                    "service_done:\n  call void @httpServerClose(i64 %srv)\n  ret i64 0"
                )
                .unwrap();
            }

            writeln!(&mut self.lambda_ir, "}}").unwrap();
            writeln!(&mut self.lambda_ir).unwrap();

            // Former conn_open/msg_loop/conn_end body, now its own real,
            // separately-spawnable function taking the connection handle as
            // its one argument.
            writeln!(&mut self.lambda_ir, "define i64 @{worker_fn}(i64 %conn) {{").unwrap();
            writeln!(&mut self.lambda_ir, "entry.tnx:").unwrap();
            if input.shared_instance {
                // Explicit singleton scope owns endpoint identity and injection.
                writeln!(&mut self.lambda_ir, "  %inst = call i64* @{}_di_get()", ep.class_name).unwrap();
            } else {
                writeln!(&mut self.lambda_ir, "  %raw = call i8* @tinox_alloc(i64 {inst_size})").unwrap();
                writeln!(&mut self.lambda_ir, "  %inst = bitcast i8* %raw to i64*").unwrap();
                self.emit_field_defaults(&ep.class_name, "%inst");
            }
            if service {
                writeln!(&mut self.lambda_ir, "  call void @tinox_service_existing_work_enter()"
                )
                .unwrap();
            }
            if let Some(ref on_open) = ep.on_open {
                writeln!(&mut self.lambda_ir, "  call void @{}_{}(i64* %inst, i64 %conn)", ep.class_name, on_open).unwrap();
            }
            if service {
                let label = self.emit_lambda_string_literal("WebSocket callback failed");
                writeln!(&mut self.lambda_ir, "  call void @tinox_service_work_exit()\n  %open_ok = call i64 @tinox_service_check_error(i8* {label})\n  %opened = icmp ne i64 %open_ok, 0\n  br i1 %opened, label %msg_loop, label %conn_end").unwrap();
            } else {
                // Bug 559: unmanaged, a failing callback is reported and ends only this connection
                // (through the one cleanup below); its error must not stay set for the next read.
                let label = self.emit_lambda_string_literal(&format!("{}.{} (@OnOpen)", ep.class_name, ep.on_open.as_deref().unwrap_or("")));
                writeln!(&mut self.lambda_ir, "  %open_err = load i64, i64* @__tinox_err\n  %open_failed = call i64 @tinox_message_handler_failed(i8* {label}, i64 %open_err)\n  %opened = icmp eq i64 %open_failed, 0\n  br i1 %opened, label %msg_loop, label %callback_failed").unwrap();
            }

            // opcode 1 (text) → @OnMessage; anything else (binary, close, EOF,
            // protocol error — Ping/Pong are already auto-handled inside
            // Ws::readMessage and never reach here) ends the connection.
            writeln!(&mut self.lambda_ir, "msg_loop:").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  %closing = call i1 @serviceIsStopping()\n  br i1 %closing, label %conn_end, label %read_next\nread_next:").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  %f = call i64* @Ws_readMessage(i64* null, i64 %conn)").unwrap();
            // A read that failed or was cancelled returns no frame (Bug 559): the connection is over;
            // clear the error so cleanup does not report it as an @OnClose failure.
            writeln!(&mut self.lambda_ir, "  %no_frame = icmp eq i64* %f, null\n  br i1 %no_frame, label %read_failed, label %frame_read\nread_failed:\n  store i64 0, i64* @__tinox_err\n  br label %conn_end\nframe_read:").unwrap();
            writeln!(&mut self.lambda_ir, "  %opcode_ptr = getelementptr %class.WsFrame, ptr %f, i32 0, i32 1").unwrap();
            writeln!(&mut self.lambda_ir, "  %opcode = load i64, i64* %opcode_ptr").unwrap();
            writeln!(&mut self.lambda_ir, "  %is_text = icmp eq i64 %opcode, 1").unwrap();
            writeln!(&mut self.lambda_ir, "  br i1 %is_text, label %handle_text, label %conn_end").unwrap();

            writeln!(&mut self.lambda_ir, "handle_text:").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  %message_admitted = call i64 @tinox_service_work_enter()\n  %message_ok = icmp ne i64 %message_admitted, 0\n  br i1 %message_ok, label %handle_admitted, label %conn_end\nhandle_admitted:").unwrap();
            }
            if let Some(ref on_message) = ep.on_message {
                writeln!(&mut self.lambda_ir, "  %msg = call i8* @Ws_text(i64* null, i64* %f)").unwrap();
                let span_name = self.emit_lambda_string_literal("ws.message");
                writeln!(&mut self.lambda_ir, "  %msg_span = call i64 @tinox_telemetry_message_begin(i8* {span_name})").unwrap();
                writeln!(&mut self.lambda_ir, "  call void @{}_{}(i64* %inst, i64 %conn, i8* %msg)", ep.class_name, on_message).unwrap();
                writeln!(&mut self.lambda_ir, "  call void @tinox_telemetry_message_end(i64 %msg_span)").unwrap();
            }
            if service {
                let label = self.emit_lambda_string_literal("WebSocket callback failed");
                writeln!(&mut self.lambda_ir, "  call void @tinox_service_work_exit()\n  %callback_ok = call i64 @tinox_service_check_error(i8* {label})\n  %callback_succeeded = icmp ne i64 %callback_ok, 0\n  br i1 %callback_succeeded, label %msg_loop, label %conn_end").unwrap();
            } else {
                let label = self.emit_lambda_string_literal(&format!("{}.{} (@OnMessage)", ep.class_name, ep.on_message.as_deref().unwrap_or("")));
                writeln!(&mut self.lambda_ir, "  %message_err = load i64, i64* @__tinox_err\n  %message_failed = call i64 @tinox_message_handler_failed(i8* {label}, i64 %message_err)\n  %message_ok = icmp eq i64 %message_failed, 0\n  br i1 %message_ok, label %msg_loop, label %callback_failed").unwrap();
                // RFC 6455 1011: the server ends the connection because of an unexpected condition.
                writeln!(&mut self.lambda_ir, "callback_failed:\n  call void @Ws_sendClose(i64* null, i64 %conn, i64 1011)\n  br label %conn_end").unwrap();
            }

            writeln!(&mut self.lambda_ir, "conn_end:").unwrap();
            if service {
                writeln!(&mut self.lambda_ir, "  call void @tinox_service_cleanup_enter()\n  call void @tinox_service_existing_work_enter()\n  %shutdown_close = call i1 @serviceIsStopping()\n  br i1 %shutdown_close, label %send_shutdown_close, label %close_callback\nsend_shutdown_close:\n  call void @Ws_sendClose(i64* null, i64 %conn, i64 1001)\n  br label %close_callback\nclose_callback:").unwrap();
            }
            if let Some(ref on_close) = ep.on_close {
                writeln!(&mut self.lambda_ir, "  call void @{}_{}(i64* %inst, i64 %conn)", ep.class_name, on_close).unwrap();
            }
            if service {
                let label = self.emit_lambda_string_literal("WebSocket OnClose failed");
                writeln!(&mut self.lambda_ir, "  call void @tinox_service_cleanup_error(i8* {label})\n  call void @tinox_service_work_exit()").unwrap();
            } else if let Some(ref on_close) = ep.on_close {
                let label = self.emit_lambda_string_literal(&format!("{}.{on_close} (@OnClose)", ep.class_name));
                writeln!(&mut self.lambda_ir, "  %close_err = load i64, i64* @__tinox_err\n  %close_failed = call i64 @tinox_message_handler_failed(i8* {label}, i64 %close_err)").unwrap();
            }
            writeln!(&mut self.lambda_ir, "  call void @Ws_close(i64* null, i64 %conn)").unwrap();
            writeln!(&mut self.lambda_ir, "  call void @tinox_ws_release()").unwrap();
            if service {
                writeln!(
                    &mut self.lambda_ir,
                    "  call void @tinox_service_worker_end()"
                )
                .unwrap();
            }
            writeln!(&mut self.lambda_ir, "  ret i64 0").unwrap();

            writeln!(&mut self.lambda_ir, "}}").unwrap();
            writeln!(&mut self.lambda_ir).unwrap();

            self.emit_spawn_wrapper(&worker_wrapper, 2, "i64", &["i64".to_string()]);

            self.register_background_task(BackgroundTask::new("websocket", Some(&ep.class_name), &run_fn, "per_connection", "detached worker thread per accepted connection", Endpoint::listen("WebSocket", port, if ep.port.is_some() { "annotation" } else { bootstrap::environment_port_source(port) }, Some(&ep.path))));
            self.startup_endpoints.push(("WebSocket".to_string(), format!(":{port}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinox_lexer::Lexer;
    use tinox_parser::Parser;

    fn endpoint(name: &str, port: i64) -> WsEndpointEntry {
        WsEndpointEntry {
            class_name: name.into(),
            path: "/ws".into(),
            port: Some(port),
            on_open: Some("opened".into()),
            on_message: Some("received".into()),
            on_close: Some("closed".into()),
        }
    }

    fn checked_generator() -> CodeGen {
        let source = r#"
class WsFrame { var fin: Bool
 var opcode: Int64
 var payload: List<Int64> }
class Echo { var marker: Int64 = 42
 fn opened(conn: Int64) -> Nothing {}
 fn received(conn: Int64, msg: String) -> Nothing {}
 fn closed(conn: Int64) -> Nothing {} }
class Other { var marker: Int64 = 7
 fn opened(conn: Int64) -> Nothing {}
 fn received(conn: Int64, msg: String) -> Nothing {}
 fn closed(conn: Int64) -> Nothing {} }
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
    fn prepared_input_fixes_symbols_port_and_instance_ownership() {
        let codegen = checked_generator();
        let input = WsInput::prepare(&codegen, &endpoint("Echo", 9001), 1);
        assert_eq!((input.instance_bytes, input.port, input.shared_instance), (8, 9001, false));
        assert_eq!(input.run_symbol, "__tinox_run_ws_1");
        assert_eq!(input.worker_symbol, "__tinox_ws_conn_worker_1");
        assert_eq!(input.wrapper_symbol, "__tinox_ws_worker_wrapper_1");
    }

    #[test]
    #[should_panic(expected = "WebSocket adapter invariant: layout slot WsFrame.opcode")]
    fn frame_layout_drift_is_rejected_before_ir_emission() {
        let mut codegen = checked_generator();
        codegen.struct_layouts.get_mut("WsFrame").unwrap().swap(0, 1);
        WsInput::prepare(&codegen, &endpoint("Echo", 9001), 0);
    }

    #[test]
    #[should_panic(expected = "WebSocket adapter invariant: checked field WsFrame.opcode")]
    fn frame_type_drift_is_rejected_before_ir_emission() {
        let mut codegen = checked_generator();
        codegen.semantics.field_types.get_mut("WsFrame").unwrap().insert("opcode".into(), ValueType::String);
        WsInput::prepare(&codegen, &endpoint("Echo", 9001), 0);
    }

    #[test]
    #[should_panic(expected = "missing checked callback Echo_closed")]
    fn missing_callback_identity_is_rejected_before_ir_emission() {
        let mut codegen = checked_generator();
        codegen.semantics.declarations.remove("Echo_closed");
        WsInput::prepare(&codegen, &endpoint("Echo", 9001), 0);
    }

    /// One worker per endpoint, and in each worker exactly one cleanup: one `@OnClose` call, one
    /// close and one budget release on the shared exit, which every path reaches.
    fn assert_one_cleanup_per_worker(ir: &str, classes: &[&str]) {
        for (idx, class) in classes.iter().enumerate() {
            let start = ir.find(&format!("define i64 @__tinox_ws_conn_worker_{idx}(")).unwrap();
            let worker = &ir[start..start + ir[start..].find("\n}\n").unwrap()];
            assert_eq!(worker.matches(&format!("call void @{class}_closed(")).count(), 1, "{class}");
            assert_eq!(worker.matches("call void @Ws_close(").count(), 1, "{class}");
            assert_eq!(worker.matches("call void @tinox_ws_release()").count(), 1, "{class}");
            assert_eq!(worker.matches("conn_end:").count(), 1, "{class}");
            assert!(worker.contains("%no_frame = icmp eq i64* %f, null"), "a failed read is never dereferenced");
        }
    }

    #[test]
    fn unmanaged_endpoints_report_failing_callbacks_and_close_with_1011() {
        let mut codegen = checked_generator();
        codegen.ws_endpoints = vec![endpoint("Echo", 9001), endpoint("Other", 9002)];
        codegen.emit_ws_code();
        let ir = codegen.lambda_ir.clone();
        assert_eq!(codegen.background_tasks.len(), 2);
        assert_one_cleanup_per_worker(&ir, &["Echo", "Other"]);
        // Open and message failures end the connection with 1011; an @OnClose failure is reported.
        assert_eq!(ir.matches("@tinox_message_handler_failed(").count(), 6);
        assert_eq!(ir.matches("call void @Ws_sendClose(i64* null, i64 %conn, i64 1011)").count(), 2);
        // A fresh instance with field defaults per connection.
        assert!(ir.contains("i64 42") && ir.contains("i64 7"), "field defaults per connection");
        assert!(!ir.contains("_di_get()"));
    }

    #[test]
    fn service_endpoints_admit_work_and_close_once_on_shutdown() {
        let mut codegen = checked_generator();
        codegen.service_options = Some(super::super::lifecycle::ServiceOptions { startup_ms: 1000, shutdown_ms: 1000 });
        codegen.ws_endpoints = vec![endpoint("Echo", 9001), endpoint("Other", 9002)];
        codegen.emit_ws_code();
        let ir = codegen.lambda_ir.clone();
        assert_one_cleanup_per_worker(&ir, &["Echo", "Other"]);
        assert_eq!(ir.matches("call void @Ws_sendClose(i64* null, i64 %conn, i64 1001)").count(), 2);
        assert_eq!(ir.matches("@tinox_service_check_error(").count(), 4);
        assert!(!ir.contains("@tinox_message_handler_failed("), "managed failures are service failures");
        assert_eq!(ir.matches("service_done:\n  call void @httpServerClose(i64 %srv)").count(), 2);
    }

    #[test]
    fn explicit_entrypoint_still_suppresses_adapter_emission() {
        let mut codegen = CodeGen::new();
        codegen.has_main = true;
        codegen.ws_endpoints = vec![endpoint("Echo", 9001)];
        codegen.emit_ws_code();
        assert!(codegen.lambda_ir.is_empty());
        assert!(codegen.background_tasks.is_empty());
    }
}
