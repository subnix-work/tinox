use std::collections::{HashMap, HashSet};
use tinox_common::{Error, Span};
use tinox_parser::{Annotation, AnnotationArg, Class, DeclKind, FieldDef, Function, Literal, Method, Namespace, Type};

fn media_type_arg_to_mime(arg: &AnnotationArg) -> Option<String> {
    match arg {
        AnnotationArg::EnumValue(type_name, variant) if type_name == "MediaType" => {
            match variant.as_str() {
                "APPLICATION_JSON" => Some("application/json".to_string()),
                "PLAIN_TEXT"       => Some("text/plain".to_string()),
                _ => None,
            }
        }
        // String literal form: @Produces("application/json")
        AnnotationArg::Literal(Literal::String(s)) => Some(s.clone()),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationTarget {
    Function,
    Method,
    Class,
    Field,
    Interface,
    Enum,
    Trait,
    Namespace,
    Param,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AnnotationInfo {
    pub name: String,
    pub valid_targets: Vec<AnnotationTarget>,
    pub min_args: usize,
    pub max_args: usize,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct ProcessedAnnotation {
    pub name: String,
    pub args: Vec<tinox_parser::Literal>,
    pub span: Span,
}

/// Which of the four REST parameter-binding annotations a handler
/// parameter carries -- see CLAUDE.md's REST parameter binding section.
/// Every parameter of an `@GET`/`@POST`/etc. handler carries exactly one
/// (validated in `extract_route_from_method`); there is no unannotated/
/// implicit shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteParamKind {
    PathParam,
    QueryParam,
    PostParam,
    /// multipart/form-data body parsed into a `MultipartResult` (issue #542)
    MultipartParam,
    HttpContext,
}

#[derive(Debug, Clone)]
pub struct RouteParamBinding {
    pub kind: RouteParamKind,
    /// The Tinox parameter's own name -- also the `:name` path segment /
    /// query string key it binds to for Path/QueryParam (no separate key
    /// argument on the annotation).
    pub name: String,
    pub ty: Type,
    /// `@LogField` / `@LogField("key")` on a `@PathParam`/`@QueryParam` parameter: the MDC key
    /// the raw bound value is stored under for the duration of the request (default: the
    /// parameter name).
    pub log_field: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RouteInfo {
    pub method: String,
    pub path: String,
    pub class_name: String,
    pub method_name: String,
    pub status_code: Option<i64>,
    pub produces: Option<String>,
    pub consumes: Option<String>,
    pub auth_type: Option<String>,
    /// Roles from @OIDCRolesAllowed(["role1", "role2"]) -- request must
    /// carry a verified OIDC access token with at least one of these
    /// realm roles. Empty = no OIDC role check on this route.
    pub oidc_roles: Vec<String>,
    pub is_static: bool,
    /// Per-parameter bindings, in declared order -- drives the shim's
    /// call-argument construction (emit_route_shim_body, codegen.rs).
    pub params: Vec<RouteParamBinding>,
    /// `HttpContext` = manual-response mode (handler builds `ctx.response`
    /// itself); anything else = auto-serialize mode (the shim serializes
    /// the returned value as the JSON response body).
    pub return_type: Type,
    /// `@Blocking(workers, queue)`: run the handler on a dedicated bounded pool (#552).
    pub blocking: Option<(i64, i64)>,
}

/// The payload type remains in route metadata even though the transport
/// receives only a serialized body. Shared by validation and API contracts.
pub fn response_body_type(ty: &Type) -> Option<&Type> {
    match ty {
        Type::Generic { name, args } if name == "Response" && args.len() == 1 => args.first(),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DiScope {
    Application,
    Startup,
    HttpRequest,
}

#[derive(Debug, Clone)]
pub struct DiInjectField {
    pub field_name: String,
    pub field_type: String,
    /// Concrete scoped provider selected at compile time.
    pub provider_class: String,
    pub qualifier: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DiComponentInfo {
    pub class_name: String,
    pub scope: DiScope,
    pub inject_fields: Vec<DiInjectField>,
}

#[derive(Debug, Clone)]
pub struct ConfigFieldInfo {
    pub class_name: String,
    pub field_name: String,
    pub config_key: String,
    /// LLVM type of the field: "i8*" for String, "i64" for Int*, "i1" for Bool
    pub field_llvm_type: String,
    /// The field declares a `= literal` default, so an absent key is not an error.
    pub has_default: bool,
}

#[derive(Debug, Clone)]
pub struct LogMaskFieldInfo {
    pub class_name: String,
    pub field_name: String,
}

#[derive(Debug, Clone)]
pub struct TestInfo {
    pub class_name: String,
    pub method_name: String,
    pub description: String,
    /// One-based source position of the test method.
    pub line: u32,
    pub column: u32,
    /// Zero-based index of the `@Case` this entry runs, `None` for a plain @Test.
    pub case_index: Option<usize>,
    /// Literal arguments of that `@Case`, passed to the test method's parameters.
    pub case_args: Vec<Literal>,
}

/// `@BeforeEach` / `@AfterEach` method of a test class (#547).
#[derive(Debug, Clone)]
pub struct TestHookInfo {
    pub class_name: String,
    pub method_name: String,
    pub after: bool,
}

#[derive(Debug, Clone)]
pub struct EntityFieldInfo {
    pub field_name: String,
    pub column_name: String,
    pub is_id: bool,
    pub is_generated: bool,
    pub not_null: bool,
    /// "i8*" (String, String?, enum), "i1" (Bool), "double" (Float64), "i64" (other integers).
    pub field_llvm_type: String,
    /// `String?`: a null reference is SQL NULL in both directions.
    pub nullable: bool,
    /// The enum type of a payload-free enum field: stored as the variant's name in a text column.
    pub enum_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EntityInfo {
    pub class_name: String,
    pub table_name: String,
    pub fields: Vec<EntityFieldInfo>,
}

#[derive(Debug, Clone)]
pub struct CliOptionInfo {
    pub field_name: String,
    /// All flag names, e.g. `["--name", "-n"]`.
    pub names: Vec<String>,
    pub description: String,
    pub required: bool,
    /// "String" | "Bool" | "Int"
    pub field_type: String,
}

#[derive(Debug, Clone)]
pub struct CliArgumentInfo {
    pub field_name: String,
    pub index: usize,
    pub description: String,
    pub required: bool,
    pub field_type: String,
}

#[derive(Debug, Clone)]
pub struct CliCommandInfo {
    pub class_name: String,
    pub cmd_name: String,
    pub description: String,
    pub version: Option<String>,
    pub options: Vec<CliOptionInfo>,
    pub arguments: Vec<CliArgumentInfo>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MetricKind {
    Timed,
    Counted,
    Gauge,
}

#[derive(Debug, Clone)]
pub struct WsEndpointInfo {
    pub class_name: String,
    pub path: String,
    pub port: Option<i64>,
    pub on_open: Option<String>,
    pub on_message: Option<String>,
    pub on_close: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Amqp10ConsumerInfo {
    pub class_name: String,
    pub host: String,
    pub port: i64,
    pub user: String,
    pub pass: String,
    pub address: String,
    pub on_message: Option<String>,
    /// @MessageFailure(maxAttempts, backoffMs) on the handler (issue #537); dead-lettering is the queue's own DLX
    pub failure: Option<(i64, i64)>,
}

/// A class annotated `@OutboxDispatcher(host, port, vhost, user, pass, maxAttempts, backoffMs)` (issue #538).
#[derive(Debug, Clone)]
pub struct OutboxDispatcherInfo {
    pub class_name: String,
    pub host: String,
    pub port: i64,
    pub vhost: String,
    pub user: String,
    pub pass: String,
    pub max_attempts: i64,
    pub backoff_ms: i64,
}

/// A method annotated `@Scheduled("<cron>")` (issue #536).
#[derive(Debug, Clone)]
pub struct ScheduledJobInfo {
    pub class_name: String,
    pub method_name: String,
    pub cron: String,
}

#[derive(Debug, Clone)]
pub struct Amqp091ConsumerInfo {
    pub class_name: String,
    pub host: String,
    pub port: i64,
    pub vhost: String,
    pub user: String,
    pub pass: String,
    pub queue: String,
    pub on_message: Option<String>,
    /// @MessageFailure(maxAttempts, backoffMs[, deadLetterQueue]) on the handler (issue #537)
    pub failure: Option<(i64, i64, String)>,
}

/// @Http3RestController(port, certPath, keyPath) on a class -- routes
/// every @GET/@POST/@PUT/@PATCH/@DELETE route in the program (the same
/// program-wide route_entries the TCP auto-server uses) through
/// tinox.core.http3_server.Http3Server on this port/cert/key instead of
/// the GC-crash-prone tinox_HttpServer_listen (issue #140). At most one
/// per program (checked in main.rs, same as WsEndpointInfo/
/// Amqp10ConsumerInfo/Amqp091ConsumerInfo).
#[derive(Debug, Clone)]
pub struct Http3RestControllerInfo {
    pub class_name: String,
    pub port: i64,
    pub cert_path: String,
    pub key_path: String,
}

/// The HTTP port a `@TinoxUIApp` with no explicit port binds; the WS port
/// defaults to this + 1. Deliberately the same 8080 the REST auto-server
/// defaults to and the same pair every `docs/tinox-core/ui/examples/*.tnx`
/// already spells out by hand -- a UI app is normally the whole program,
/// so the conventional "the app" port is the right default. A program that
/// really does combine a UI app with REST routes or a @WebsocketEndpoint
/// no longer collides silently: `check_bind_port_collisions` (main.rs)
/// rejects it at compile time, which is what makes this default safe
/// rather than a trap (two processes sharing a port via SO_REUSEPORT is
/// the single most confusing failure mode in this codebase's history).
pub const TINOXUI_DEFAULT_HTTP_PORT: i64 = 8080;

/// Reads one `@TinoxUIApp` port argument, if it is present AND an integer
/// literal. `None` means "use the default" for a missing argument; a
/// present-but-not-an-integer argument also lands here, and is reported by
/// `AnnotationProcessor::validate` rather than silently defaulted.
fn tinoxui_port_arg(arg: Option<&tinox_parser::AnnotationArg>) -> Option<i64> {
    match arg {
        Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(p))) => Some(*p),
        _ => None,
    }
}

/// @TinoxUIApp(httpPort, wsPort) on a class (issue #215, Phase 4) --
/// annotation sugar over the hand-wired @WebsocketEndpoint + HttpServer
/// shell-serving boilerplate every Tinox-UI app (tinox_ui_hello,
/// tinox_ui_signup) previously had to write by hand: the compiler
/// generates an HTTP server on httpPort serving the shell page ("/") and
/// client JS ("/ui.js"), plus a WebSocket accept loop on wsPort driving
/// the class's own @View method -- diff-based rendering (since #225):
/// TinoxUIRuntime::assignIdsOnly/diff/collectHandlers/sendPatch run on both
/// the init path and every message, so only patches go over the wire, not
/// a full tree resend. The per-connection id-counter state this needs
/// lives in a local alloca inside the generated worker function (which
/// already runs once per connection for the whole message loop), not a
/// class field -- an earlier version of this comment claimed the sugar
/// had nowhere to put that state, which turned out to be wrong.
/// `view_methods` collects every method carrying
/// @View so the caller (main.rs) can validate "exactly one", the same
/// place Http3RestControllerInfo's "at most one class" cardinality is
/// enforced today.
#[derive(Debug, Clone)]
pub struct TinoxUIAppInfo {
    pub class_name: String,
    pub http_port: i64,
    pub ws_port: i64,
    pub view_methods: Vec<String>,
    /// @Route(path)-annotated methods on this class, in declaration order
    /// (first-match-wins at dispatch time) -- (path pattern, method name).
    /// Empty when the app doesn't use @Route at all (the common case,
    /// unchanged from pre-@Route behavior: `view_methods[0]` alone builds
    /// every render). See annotations.rs's "Route" registry entry for the
    /// pattern syntax.
    pub route_entries: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct MetricInfo {
    pub kind: MetricKind,
    /// Custom label from the annotation argument, e.g. @Timed("my_label").
    /// Falls back to "<ClassName>_<methodName>" or "<funcName>" when omitted.
    pub metric_name: String,
    /// Set for methods; empty for top-level functions.
    pub class_name: String,
    /// The Tinox function / method name.
    pub fn_name: String,
}

#[derive(Debug, Clone, Default)]
pub struct AnnotationProcessingResult {
    /// Payload-free enums (those with a synthesized `__Enum_<Enum>` helper class), for enum entity fields.
    pub name_enums: HashSet<String>,
    pub route_entries: Vec<RouteInfo>,
    pub inline_functions: HashSet<String>,
    pub inline_methods: HashSet<(String, String)>,
    /// (class, method) -> propagation mode (0 REQUIRED, 1 NESTED, 2 REQUIRES_NEW)
    /// for methods that run inside a DB transaction -- either the method itself
    /// carries @Transactional, or its class does (class-level applies to every
    /// method; a method-level annotation overrides the class-level mode).
    pub transactional_methods: HashMap<(String, String), i64>,
    pub deprecated_warnings: Vec<String>,
    pub shared_state_warnings: Vec<String>,
    pub custom_annotation_names: Vec<String>,
    pub di_components: Vec<DiComponentInfo>,
    pub log_classes: HashSet<String>,
    pub config_fields: Vec<ConfigFieldInfo>,
    pub sensitive_fields: Vec<LogMaskFieldInfo>,
    pub masked_fields: Vec<LogMaskFieldInfo>,
    pub do_not_serialize_fields: Vec<LogMaskFieldInfo>,
    pub json_serializable_classes: Vec<String>,
    pub cli_commands: Vec<CliCommandInfo>,
    pub test_entries: Vec<TestInfo>,
    pub test_hooks: Vec<TestHookInfo>,
    /// `@ErrorMap("CODE", status)` entries from every class (#524).
    pub error_maps: Vec<(String, i64)>,
    /// Browser-security policy lines from `@Cors` / `@Csrf` (#529), emitted as the runtime's policy table.
    pub security_policy: Vec<String>,
    pub metric_entries: Vec<MetricInfo>,
    pub entity_entries: Vec<EntityInfo>,
    pub ws_endpoints: Vec<WsEndpointInfo>,
    pub amqp10_consumers: Vec<Amqp10ConsumerInfo>,
    pub amqp091_consumers: Vec<Amqp091ConsumerInfo>,
    pub scheduled_jobs: Vec<ScheduledJobInfo>,
    pub outbox_dispatchers: Vec<OutboxDispatcherInfo>,
    /// (class, method) -> (ttl seconds, max entries) for @Cacheable methods (issue #543)
    pub cached_methods: HashMap<(String, String), (i64, i64)>,
    /// (class, method) -> cache names ("Class.method") evicted after the method completes normally
    pub evict_methods: HashMap<(String, String), Vec<String>>,
    pub http3_rest_controllers: Vec<Http3RestControllerInfo>,
    pub tinoxui_apps: Vec<TinoxUIAppInfo>,
}

pub struct AnnotationProcessor {
    registry: HashMap<String, AnnotationInfo>,
}

impl AnnotationProcessor {
    /// Expose the exact metadata used by annotation validation to API consumers.
    pub fn info(&self, name: &str) -> Option<&AnnotationInfo> { self.registry.get(name) }

    pub fn register_source(&mut self, source: &tinox_parser::SourceFile) {
        for decl in &source.decls { collect_custom_annotation_classes(&decl.node, self); }
    }

    pub fn new() -> Self {
        let mut registry: HashMap<String, AnnotationInfo> = HashMap::new();

        // HTTP method annotations
        for (name, arity, description) in [
            ("Required", 0, "Request field must be present and non-null"),
            ("Optional", 0, "Request field may be absent or null"),
            ("Length", 2, "Inclusive string code-point or collection length bounds"),
            ("Range", 2, "Inclusive numeric request field bounds"),
        ] {
            registry.insert(name.into(), AnnotationInfo { name: name.into(), valid_targets: vec![AnnotationTarget::Field], min_args: arity, max_args: arity, description: description.into() });
        }
        registry.insert(
            "GET".to_string(),
            AnnotationInfo {
                name: "GET".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 1,
                description: "Marks a method as a GET endpoint. Optional path arg, or use @Path.".to_string(),
            },
        );
        registry.insert(
            "POST".to_string(),
            AnnotationInfo {
                name: "POST".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 1,
                description: "Marks a method as a POST endpoint. Optional path arg, or use @Path.".to_string(),
            },
        );
        registry.insert(
            "PUT".to_string(),
            AnnotationInfo {
                name: "PUT".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 1,
                description: "Marks a method as a PUT endpoint. Optional path arg, or use @Path.".to_string(),
            },
        );
        registry.insert(
            "PATCH".to_string(),
            AnnotationInfo {
                name: "PATCH".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 1,
                description: "Marks a method as a PATCH endpoint. Optional path arg, or use @Path.".to_string(),
            },
        );
        registry.insert(
            "DELETE".to_string(),
            AnnotationInfo {
                name: "DELETE".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 1,
                description: "Marks a method as a DELETE endpoint. Optional path arg, or use @Path.".to_string(),
            },
        );

        // REST framework annotations
        registry.insert(
            "Path".to_string(),
            AnnotationInfo {
                name: "Path".to_string(),
                valid_targets: vec![AnnotationTarget::Class, AnnotationTarget::Method],
                min_args: 1,
                max_args: 1,
                description: "Sets the URL path prefix for a controller or route".to_string(),
            },
        );
        registry.insert(
            "Produces".to_string(),
            AnnotationInfo {
                name: "Produces".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 1,
                max_args: 1,
                description: "Specifies the response content type".to_string(),
            },
        );
        registry.insert(
            "Consumes".to_string(),
            AnnotationInfo {
                name: "Consumes".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 1,
                max_args: 1,
                description: "Specifies the accepted request content type".to_string(),
            },
        );
        registry.insert(
            "StatusCode".to_string(),
            AnnotationInfo {
                name: "StatusCode".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 1,
                max_args: 1,
                description: "Sets the default HTTP status code for the response".to_string(),
            },
        );
        registry.insert(
            "Auth".to_string(),
            AnnotationInfo {
                name: "Auth".to_string(),
                valid_targets: vec![AnnotationTarget::Method, AnnotationTarget::Class],
                min_args: 1,
                max_args: 1,
                description: "Requires authentication (\"bearer\" or \"basic\")".to_string(),
            },
        );
        registry.insert(
            "OIDCRolesAllowed".to_string(),
            AnnotationInfo {
                name: "OIDCRolesAllowed".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 1,
                max_args: 1,
                description: "Requires a verified OIDC access token (RS256/JWKS, IdP config via OIDC_ISSUER/OIDC_JWKS_URI/OIDC_AUDIENCE env vars) carrying at least one of the listed realm roles".to_string(),
            },
        );
        registry.insert(
            "Blocking".to_string(),
            AnnotationInfo {
                name: "Blocking".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 2,
                max_args: 2,
                description: "REST route whose handler blocks (slow database, upstream call, ...): @Blocking(workers, queue) gives it its own bounded worker pool (1..256 workers, queue 1..1000000), so it cannot occupy the HTTP epoll workers that serve other routes. A full queue answers 503 with Retry-After; the connection is closed after the response. HTTP/1 plain server only (#552)".to_string(),
            },
        );
        registry.insert(
            "AllowComplexity".to_string(),
            AnnotationInfo {
                name: "AllowComplexity".to_string(),
                valid_targets: vec![AnnotationTarget::Method, AnnotationTarget::Class],
                min_args: 0,
                max_args: 1,
                description: "Exempts the method (or every method of the class) from the [analysis] complexity limits in tinox.toml. Optional string argument: the reason".to_string(),
            },
        );
        registry.insert(
            "Transactional".to_string(),
            AnnotationInfo {
                name: "Transactional".to_string(),
                valid_targets: vec![AnnotationTarget::Method, AnnotationTarget::Class],
                min_args: 0,
                max_args: 1,
                description: "Wraps the method (or every method of the class) in a database transaction: BEGIN before, COMMIT on normal return, ROLLBACK on any thrown exception. Optional propagation: \"REQUIRED\" (default, joins an open transaction), \"NESTED\" (savepoint inside an open transaction), \"REQUIRES_NEW\" (independent transaction on a second connection). PostgreSQL, MySQL and SQLite (issues #191, #531, #532; REQUIRES_NEW not on SQLite) -- a hard compile error without one of these [database] drivers".to_string(),
            },
        );
        // REST parameter binding annotations -- exactly one required on
        // every parameter of an @GET/@POST/etc. handler (see
        // extract_route_from_method's validation and CLAUDE.md's REST
        // parameter binding section; no backward-compat "bare ctx param"
        // shape -- every handler parameter must be annotated).
        registry.insert(
            "PathParam".to_string(),
            AnnotationInfo {
                name: "PathParam".to_string(),
                valid_targets: vec![AnnotationTarget::Param],
                min_args: 0,
                max_args: 0,
                description: "Binds a `:name` path segment (same name as the parameter) to this parameter — String/Int64/Int32/Bool/Float64/Float32".to_string(),
            },
        );
        registry.insert(
            "QueryParam".to_string(),
            AnnotationInfo {
                name: "QueryParam".to_string(),
                valid_targets: vec![AnnotationTarget::Param],
                min_args: 0,
                max_args: 0,
                description: "Binds a query string key (same name as the parameter) to this parameter — String/Int64/Int32/Bool/Float64/Float32".to_string(),
            },
        );
        registry.insert(
            "LogField".to_string(),
            AnnotationInfo {
                name: "LogField".to_string(),
                valid_targets: vec![AnnotationTarget::Param],
                min_args: 0,
                max_args: 1,
                description: "On a @PathParam/@QueryParam handler parameter: adds the raw bound value to the log context (Mdc) for the request, so every log record carries it as a JSON field. Optional key argument (default: the parameter name); see docs/observability.md".to_string(),
            },
        );
        registry.insert(
            "PostParam".to_string(),
            AnnotationInfo {
                name: "PostParam".to_string(),
                valid_targets: vec![AnnotationTarget::Param],
                min_args: 0,
                max_args: 0,
                description: "Binds the deserialized JSON request body to this parameter — type must be @JsonSerializable".to_string(),
            },
        );
        registry.insert(
            "MultipartParam".to_string(),
            AnnotationInfo {
                name: "MultipartParam".to_string(),
                valid_targets: vec![AnnotationTarget::Param],
                min_args: 0,
                max_args: 0,
                description: "Binds the multipart/form-data request body, parsed with MultipartLimits::defaults(), to a MultipartResult parameter -- a missing/invalid boundary or an over-budget body is answered with 400 before the handler runs.".to_string(),
            },
        );
        registry.insert(
            "HttpContext".to_string(),
            AnnotationInfo {
                name: "HttpContext".to_string(),
                valid_targets: vec![AnnotationTarget::Param],
                min_args: 0,
                max_args: 0,
                description: "Binds the request/response handle to this parameter — type must be HttpContext".to_string(),
            },
        );
        registry.insert(
            "annotation".to_string(),
            AnnotationInfo {
                name: "annotation".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 0,
                max_args: 0,
                description: "Marks a class as an annotation definition".to_string(),
            },
        );

        // WebSocket endpoint annotations
        registry.insert(
            "WebsocketEndpoint".to_string(),
            AnnotationInfo {
                name: "WebsocketEndpoint".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 1,
                max_args: 2,
                description: "@WebsocketEndpoint(\"/path\"[, port]) — marks a class as a WebSocket endpoint; the compiler generates an auto-run accept/message loop as `main` (port defaults to the TINOX_PORT env var, else 8080). Only valid when the file defines no `main` and has exactly one @WebsocketEndpoint class.".to_string(),
            },
        );
        registry.insert(
            "OnOpen".to_string(),
            AnnotationInfo {
                name: "OnOpen".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 0,
                description: "Marks the method called once a WebSocket connection is accepted; signature fn(conn: Int64) -> Nothing".to_string(),
            },
        );
        registry.insert(
            "OnMessage".to_string(),
            AnnotationInfo {
                name: "OnMessage".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 0,
                description: "Marks the method called for each incoming message; exact signature depends on the enclosing class annotation: fn(conn: Int64, msg: String) -> Nothing for @WebsocketEndpoint, fn(msg: Amqp10Message) -> Nothing for @Amqp10Consumer, fn(msg: AmqpMessage091) -> Nothing for @Amqp091Consumer".to_string(),
            },
        );
        registry.insert(
            "OnClose".to_string(),
            AnnotationInfo {
                name: "OnClose".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 0,
                description: "Marks the method called when the connection ends (Close/EOF/protocol error); signature fn(conn: Int64) -> Nothing".to_string(),
            },
        );

        // Annotation-driven HTTP/3 REST controller: routes @GET/@POST/
        // @PUT/@PATCH/@DELETE methods through tinox.core.http3_server's
        // Http3Server (not the GC-crash-prone TCP auto-server, issue #140).
        registry.insert(
            "Http3RestController".to_string(),
            AnnotationInfo {
                name: "Http3RestController".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 3,
                max_args: 3,
                description: "@Http3RestController(port, certPath, keyPath) — marks a class whose @GET/@POST/@PUT/@PATCH/@DELETE methods (anywhere in the program) should be served over HTTP/3 (QUIC) via tinox.core.http3_server.Http3Server, instead of the TCP auto-server. Requires `import tinox.core.http3_server;` and a runtime built with TINOX_HTTP3=1. Only valid when the file defines no `main`, has exactly one @Http3RestController class, and no @WebsocketEndpoint/@Amqp10Consumer/@Amqp091Consumer.".to_string(),
            },
        );

        // Tinox-UI annotation sugar (issue #215, Phase 4)
        registry.insert(
            "TinoxUIApp".to_string(),
            AnnotationInfo {
                name: "TinoxUIApp".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 0,
                max_args: 2,
                description: "@TinoxUIApp — marks a class as a Tinox-UI application; the compiler generates the HTTP shell/client-JS server on httpPort and a WebSocket accept loop on wsPort that calls the class's own @View method to build/rebuild the component tree (diff-based rendering: only patches are sent, not a full resend, after every event). Both ports are optional: @TinoxUIApp defaults to (8080, 8081), @TinoxUIApp(httpPort) uses httpPort and httpPort + 1, @TinoxUIApp(httpPort, wsPort) sets both explicitly. Every bound port in the program is checked for collisions at compile time. Requires `import tinox.core.ui;`, `import tinox.core.websocket;`, and `import tinox.core.http_server;`. At most one @TinoxUIApp class per program, with exactly one @View method.".to_string(),
            },
        );
        registry.insert(
            "View".to_string(),
            AnnotationInfo {
                name: "View".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 0,
                description: "Marks the method that builds this @TinoxUIApp's component tree; signature fn() -> Component".to_string(),
            },
        );
        registry.insert(
            "Route".to_string(),
            AnnotationInfo {
                name: "Route".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 1,
                max_args: 1,
                description: "@Route(\"/path/:param\") -- on a `fn() -> Component` method inside a @TinoxUIApp class, registers it as that path's builder (Vaadin-style route dispatch). The class must declare `var currentRoute: String;`: the compiler seeds it from the browser's initial request path at WS connect time, and the app's own navigation (e.g. Component::link's onNavigate handler) is expected to assign it on every subsequent navigation -- the compiler re-dispatches off its current value on every render. Patterns may use `:name` path-parameter segments (RouteMatcher syntax); a matched `:name` is auto-assigned into a same-named String field on the class, if one exists, before the method runs. When the current route matches no @Route pattern, the class's plain @View method renders instead (fallback/404 case) -- @View stays required even when @Route is used. Also registers the HTTP shell at each literal @Route path so a hard reload/deep link doesn't 404.".to_string(),
            },
        );

        // AMQP-1.0 annotation-driven consumer (Issue #81)
        registry.insert(
            "Amqp10Consumer".to_string(),
            AnnotationInfo {
                name: "Amqp10Consumer".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 5,
                max_args: 5,
                description: "@Amqp10Consumer(host, port, user, pass, address) — marks a class as an auto-run AMQP-1.0 receiver; the compiler generates a connect/begin/attach/grantCredit/nextMessage/ack loop as `main` that calls the class's @OnMessage method for each delivered message. Only valid when the file defines no `main` and has exactly one @Amqp10Consumer class.".to_string(),
            },
        );

        // AMQP-0-9-1 annotation-driven consumer (Issue #126)
        registry.insert(
            "Amqp091Consumer".to_string(),
            AnnotationInfo {
                name: "Amqp091Consumer".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 6,
                max_args: 6,
                description: "@Amqp091Consumer(host, port, vhost, user, pass, queue) — marks a class as an auto-run AMQP-0-9-1 receiver; the compiler generates a connect/open/qos/consume/nextMessage/ack loop as `main` that calls the class's @OnMessage method for each delivered message. Only valid when the file defines no `main` and has exactly one @Amqp091Consumer class.".to_string(),
            },
        );

        // Config injection annotation
        registry.insert(
            "Config".to_string(),
            AnnotationInfo {
                name: "Config".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 1,
                max_args: 1,
                description: "Injects a value from application.properties into the field".to_string(),
            },
        );

        registry.insert(
            "Retry".to_string(),
            AnnotationInfo {
                name: "Retry".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 3,
                max_args: 6,
                description: "@Retry(maxAttempts, backoffMs, [\"ERROR_PREFIX\", ...][, maxBackoffMs, jitterPercent, budgetMs]) -- bounded retry with exponential backoff for the listed failures; requires @Idempotent (#527)".to_string(),
            },
        );
        registry.insert(
            "CircuitBreaker".to_string(),
            AnnotationInfo {
                name: "CircuitBreaker".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 2,
                max_args: 4,
                description: "@CircuitBreaker(failureThreshold, openMs[, [\"ERROR_PREFIX\", ...][, probes]]) -- opens after consecutive eligible failures, half-open probes after openMs; rejected calls throw \"CIRCUIT_OPEN: ...\" (#527)".to_string(),
            },
        );
        registry.insert(
            "Idempotent".to_string(),
            AnnotationInfo {
                name: "Idempotent".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 0,
                description: "Declares that repeating the method is safe; required for @Retry (#527)".to_string(),
            },
        );
        registry.insert(
            "Cors".to_string(),
            AnnotationInfo {
                name: "Cors".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 3,
                max_args: 4,
                description: "@Cors([\"https://app.example\"], credentials, maxAgeSeconds[, [\"Allowed-Header\", ...]]) -- program-wide CORS policy: preflight answers, origin rejection, response headers (#529)".to_string(),
            },
        );
        registry.insert(
            "Csrf".to_string(),
            AnnotationInfo {
                name: "Csrf".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 0,
                max_args: 1,
                description: "@Csrf([\"https://extra-trusted.example\"]) -- rejects cookie-carrying unsafe requests (POST/PUT/PATCH/DELETE) whose Origin/Referer is not same-origin or trusted (#529)".to_string(),
            },
        );
        registry.insert(
            "Error".to_string(),
            AnnotationInfo {
                name: "Error".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 1,
                max_args: 2,
                description: "@Error(\"CODE\"[, status]) — declares a checked error class (must have `var message: String`); with a status it also maps to that HTTP status".to_string(),
            },
        );
        registry.insert(
            "Throws".to_string(),
            AnnotationInfo {
                name: "Throws".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 1,
                max_args: 16,
                description: "@Throws(ErrorClass, ...) — lists the @Error classes this method may throw".to_string(),
            },
        );
        registry.insert(
            "ErrorMap".to_string(),
            AnnotationInfo {
                name: "ErrorMap".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 2,
                max_args: 2,
                description: "@ErrorMap(\"CODE\", status) — maps handler errors thrown as \"CODE: message\" to an HTTP status and the structured error envelope; repeatable, program-wide".to_string(),
            },
        );

        // Logging annotation
        registry.insert(
            "Log".to_string(),
            AnnotationInfo {
                name: "Log".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 0,
                max_args: 0,
                description: "Injects a 'log: Logger' field initialized with Logger::new(ClassName)".to_string(),
            },
        );

        registry.insert("Service".into(), AnnotationInfo {
            name: "Service".into(), valid_targets: vec![AnnotationTarget::Class],
            min_args: 0, max_args: 2,
            description: "Enable coordinated lifecycle on Main; optional startup and shutdown deadlines in milliseconds (30000, 5000)".into(),
        });
        for (name, description) in [
            ("OnStart", "Run a singleton initialization hook before starting required services"),
            ("OnStop", "Run a singleton disposal hook after draining, in reverse dependency/method order"),
            ("Readiness", "Contribute a synchronous Bool to readiness after required listeners/consumers are usable"),
            ("Liveness", "Contribute a synchronous Bool to liveness"),
        ] {
            registry.insert(name.into(), AnnotationInfo { name: name.into(), valid_targets: vec![AnnotationTarget::Method],
                min_args: 0, max_args: 0, description: description.into() });
        }
        registry.insert("Synchronized".into(), AnnotationInfo {
            name: "Synchronized".into(),
            valid_targets: vec![AnnotationTarget::Class, AnnotationTarget::Method],
            min_args: 0, max_args: 0,
            description: "Serialize annotated singleton instance methods with one recursive class monitor; release on return, error and cancellation".into(),
        });
        // DI scope annotations
        registry.insert(
            "ApplicationComponent".to_string(),
            AnnotationInfo {
                name: "ApplicationComponent".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 0,
                max_args: 0,
                description: "Lazy singleton — one instance for the lifetime of the application".to_string(),
            },
        );
        registry.insert(
            "Startup".to_string(),
            AnnotationInfo {
                name: "Startup".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 0,
                max_args: 0,
                description: "Eager singleton — created immediately at application startup".to_string(),
            },
        );
        registry.insert(
            "HttpRequestScoped".to_string(),
            AnnotationInfo {
                name: "HttpRequestScoped".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 0,
                max_args: 0,
                description: "One instance per HTTP request, lives as long as the request".to_string(),
            },
        );
        registry.insert(
            "Inject".to_string(),
            AnnotationInfo {
                name: "Inject".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 0,
                max_args: 0,
                description: "Marks a field for compile-time dependency injection".to_string(),
            },
        );

        registry.insert("Provider".into(), AnnotationInfo {
            name: "Provider".into(), valid_targets: vec![AnnotationTarget::Class],
            min_args: 1, max_args: 1,
            description: "Names a scoped concrete provider for explicit qualifier selection".into(),
        });
        registry.insert("Qualifier".into(), AnnotationInfo {
            name: "Qualifier".into(), valid_targets: vec![AnnotationTarget::Field],
            min_args: 1, max_args: 1,
            description: "Selects the named provider of an @Inject field".into(),
        });

        // Test framework annotations
        registry.insert(
            "Test".to_string(),
            AnnotationInfo {
                name: "Test".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 0,
                max_args: 1,
                description: "@Test[(\"description\")] — marks a method as a test case".to_string(),
            },
        );

        registry.insert(
            "Case".to_string(),
            AnnotationInfo {
                name: "Case".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 1,
                max_args: 8,
                description: "@Case(literal, ...) — one parameterized run of a @Test method; repeat for more cases".to_string(),
            },
        );
        for (name, text) in [("BeforeEach", "runs before every @Test of its class"), ("AfterEach", "runs after every @Test of its class, even when it fails or throws")] {
            registry.insert(
                name.to_string(),
                AnnotationInfo {
                    name: name.to_string(),
                    valid_targets: vec![AnnotationTarget::Method],
                    min_args: 0,
                    max_args: 0,
                    description: format!("@{name} — {text}"),
                },
            );
        }

        // CLI framework annotations (@Command / @Option / @Argument)
        registry.insert(
            "Command".to_string(),
            AnnotationInfo {
                name: "Command".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 1,
                max_args: 3,
                description: "@Command(\"name\", \"description\"[, \"version\"]) — marks a class as a CLI command".to_string(),
            },
        );
        registry.insert(
            "Option".to_string(),
            AnnotationInfo {
                name: "Option".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 1,
                max_args: 3,
                description: "@Option(\"--long,-s\", \"description\"[, required]) — CLI option backed by a field".to_string(),
            },
        );
        registry.insert(
            "Argument".to_string(),
            AnnotationInfo {
                name: "Argument".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 1,
                max_args: 3,
                description: "@Argument(index, \"description\"[, required]) — positional CLI argument".to_string(),
            },
        );

        // Log masking annotations
        registry.insert(
            "Sensitive".to_string(),
            AnnotationInfo {
                name: "Sensitive".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 0,
                max_args: 0,
                description: "Marks a field as fully sensitive — logged as '***'".to_string(),
            },
        );
        registry.insert(
            "Masked".to_string(),
            AnnotationInfo {
                name: "Masked".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 0,
                max_args: 0,
                description: "Marks a field for partial masking in logs (shows first/last chars)".to_string(),
            },
        );

        // Serialization annotations
        registry.insert(
            "DoNotSerialize".to_string(),
            AnnotationInfo {
                name: "DoNotSerialize".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 0,
                max_args: 0,
                description: "Excludes a field from all serialization (JSON, XML, etc.)".to_string(),
            },
        );

        // Metrics annotations
        registry.insert(
            "Timed".to_string(),
            AnnotationInfo {
                name: "Timed".to_string(),
                valid_targets: vec![AnnotationTarget::Function, AnnotationTarget::Method],
                min_args: 0,
                max_args: 1,
                description: "@Timed[(\"label\")] — records execution time as a Prometheus summary".to_string(),
            },
        );
        registry.insert(
            "Counted".to_string(),
            AnnotationInfo {
                name: "Counted".to_string(),
                valid_targets: vec![AnnotationTarget::Function, AnnotationTarget::Method],
                min_args: 0,
                max_args: 1,
                description: "@Counted[(\"label\")] — increments a Prometheus counter on each call".to_string(),
            },
        );
        registry.insert(
            "Gauge".to_string(),
            AnnotationInfo {
                name: "Gauge".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 1,
                max_args: 1,
                description: "@Gauge(\"label\") — tracks a numeric field as a Prometheus gauge".to_string(),
            },
        );

        // ORM annotations
        registry.insert(
            "Entity".to_string(),
            AnnotationInfo {
                name: "Entity".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 0,
                max_args: 0,
                description: "Marks a class as a database entity".to_string(),
            },
        );
        registry.insert(
            "Table".to_string(),
            AnnotationInfo {
                name: "Table".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 1,
                max_args: 1,
                description: "@Table(\"table_name\") — sets the DB table name".to_string(),
            },
        );
        registry.insert(
            "Id".to_string(),
            AnnotationInfo {
                name: "Id".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 0,
                max_args: 0,
                description: "Marks field as primary key".to_string(),
            },
        );
        registry.insert(
            "OutboxDispatcher".to_string(),
            AnnotationInfo {
                name: "OutboxDispatcher".to_string(),
                valid_targets: vec![AnnotationTarget::Class],
                min_args: 7,
                max_args: 7,
                description: "@OutboxDispatcher(host, port, vhost, user, pass, maxAttempts, backoffMs) -- runs a transactional-outbox dispatcher (tinox.core.outbox) on its own thread: publishes pending outbox records with publisher confirms, retries with backoff, parks after maxAttempts, reports backlog gauges, and drains/stops with a @Service. At-least-once delivery".to_string(),
            },
        );
        registry.insert(
            "Cacheable".to_string(),
            AnnotationInfo {
                name: "Cacheable".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 2,
                max_args: 2,
                description: "@Cacheable(ttlSeconds, maxEntries) -- caches the result per argument values in a bounded in-process cache (LRU, TTL, single-flight: concurrent identical misses run the method once). Parameters and result must be String/Int64/Int32/Bool; a method that throws caches nothing. The cache is shared by all instances of the class".to_string(),
            },
        );
        registry.insert(
            "CacheEvict".to_string(),
            AnnotationInfo {
                name: "CacheEvict".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 1,
                max_args: 8,
                description: "@CacheEvict(\"Class.method\", ...) -- empties the named @Cacheable caches after the method completed normally (after its own @Transactional commit) and invalidates loads in flight".to_string(),
            },
        );
        registry.insert(
            "MessageFailure".to_string(),
            AnnotationInfo {
                name: "MessageFailure".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 2,
                max_args: 3,
                description: "@MessageFailure(maxAttempts, backoffMs[, \"dead-letter-queue\"]) on an @Amqp091Consumer's (or, without the queue name, @Amqp10Consumer's) @OnMessage method -- a failing handler is retried with exponential backoff up to maxAttempts, then published to the dead-letter queue (or rejected without requeue); the delivery is never acknowledged as handled. At-least-once, never exactly-once".to_string(),
            },
        );
        registry.insert(
            "Scheduled".to_string(),
            AnnotationInfo {
                name: "Scheduled".to_string(),
                valid_targets: vec![AnnotationTarget::Method],
                min_args: 1,
                max_args: 1,
                description: "@Scheduled(\"m h dom mon dow\") -- runs the zero-argument instance method on a background thread whenever the five-field cron expression matches (UTC, minute resolution). One run at a time per job, missed minutes are skipped, a failing run is logged and counted without stopping the job, runs stop with the service. In memory only: no persistence across restarts".to_string(),
            },
        );
        registry.insert(
            "ForeignKey".to_string(),
            AnnotationInfo {
                name: "ForeignKey".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 2,
                max_args: 2,
                description: "@ForeignKey(\"table\", \"column\") -- the field references the primary key of another entity's table; checked at compile time, emitted as a REFERENCES constraint by `tinox db generate`, enforced by the database. No implicit loading".to_string(),
            },
        );
        registry.insert(
            "Column".to_string(),
            AnnotationInfo {
                name: "Column".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 0,
                max_args: 1,
                description: "@Column[(\"col_name\")] — maps field to DB column".to_string(),
            },
        );
        registry.insert(
            "GeneratedValue".to_string(),
            AnnotationInfo {
                name: "GeneratedValue".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 0,
                max_args: 0,
                description: "ID is generated by the DB (AUTO_INCREMENT / SERIAL)".to_string(),
            },
        );
        registry.insert(
            "NotNull".to_string(),
            AnnotationInfo {
                name: "NotNull".to_string(),
                valid_targets: vec![AnnotationTarget::Field],
                min_args: 0,
                max_args: 0,
                description: "Column is NOT NULL".to_string(),
            },
        );

        // @Getter/@Setter (Lombok-style accessor generation): on a class,
        // generates get<Field>()/set<Field>(value) for every field that
        // doesn't already have a hand-written method of that exact name;
        // on a single field, generates just that one accessor even
        // without the class-level annotation. Actual generation happens
        // as an AST-synthesis pass in tinox/src/main.rs
        // (synthesize_accessors, called right after resolve_imports) --
        // by the time typecheck/codegen run, a synthesized accessor is
        // a completely ordinary method, so neither of those needs any
        // special-casing for it.
        registry.insert(
            "Getter".to_string(),
            AnnotationInfo {
                name: "Getter".to_string(),
                valid_targets: vec![AnnotationTarget::Class, AnnotationTarget::Field],
                min_args: 0,
                max_args: 0,
                description: "Generates get<Field>() for every field (on a class) or just the annotated field (on a field) that has no hand-written method of that name".to_string(),
            },
        );
        registry.insert(
            "Setter".to_string(),
            AnnotationInfo {
                name: "Setter".to_string(),
                valid_targets: vec![AnnotationTarget::Class, AnnotationTarget::Field],
                min_args: 0,
                max_args: 0,
                description: "Generates set<Field>(value) for every field (on a class) or just the annotated field (on a field) that has no hand-written method of that name".to_string(),
            },
        );

        // Compiler annotations
        registry.insert(
            "inline".to_string(),
            AnnotationInfo {
                name: "inline".to_string(),
                valid_targets: vec![AnnotationTarget::Function, AnnotationTarget::Method],
                min_args: 0,
                max_args: 1,
                description: "Hints that the function should be inlined".to_string(),
            },
        );
        registry.insert(
            "deprecated".to_string(),
            AnnotationInfo {
                name: "deprecated".to_string(),
                valid_targets: vec![
                    AnnotationTarget::Function,
                    AnnotationTarget::Method,
                    AnnotationTarget::Class,
                ],
                min_args: 0,
                max_args: 1,
                description: "Marks the declaration as deprecated".to_string(),
            },
        );

        Self { registry }
    }

    /// Read-only, stable view of the registry used by annotation validation.
    pub fn reference_annotations(&self) -> Vec<&AnnotationInfo> {
        let mut entries: Vec<_> = self.registry.values().collect();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        entries
    }

    pub fn register_custom_annotation(&mut self, name: &str) {
        self.registry.insert(
            name.to_string(),
            AnnotationInfo {
                name: name.to_string(),
                valid_targets: vec![
                    AnnotationTarget::Function,
                    AnnotationTarget::Method,
                    AnnotationTarget::Class,
                    AnnotationTarget::Field,
                    AnnotationTarget::Interface,
                    AnnotationTarget::Enum,
                    AnnotationTarget::Trait,
                    AnnotationTarget::Namespace,
                ],
                min_args: 0,
                max_args: usize::MAX,
                description: format!("User-defined annotation @{}", name),
            },
        );
    }

    pub fn validate(&self, annotations: &[Annotation], target: AnnotationTarget) -> Vec<Error> {
        let mut errors = Vec::new();
        for ann in annotations {
            match self.registry.get(&ann.name) {
                Some(info) => {
                    if !info.valid_targets.contains(&target) {
                        errors.push(Error::new(
                            ann.span,
                            format!(
                                "@{} cannot be applied to {:?} (valid targets: {})",
                                ann.name,
                                target,
                                info.valid_targets
                                    .iter()
                                    .map(|t| format!("{:?}", t))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        ));
                    }
                    if ann.args.len() < info.min_args {
                        errors.push(Error::new(
                            ann.span,
                            format!(
                                "@{} requires at least {} argument(s), found {}",
                                ann.name,
                                info.min_args,
                                ann.args.len()
                            ),
                        ));
                    }
                    if ann.args.len() > info.max_args {
                        errors.push(Error::new(
                            ann.span,
                            format!(
                                "@{} accepts at most {} argument(s), found {}",
                                ann.name,
                                info.max_args,
                                ann.args.len()
                            ),
                        ));
                    }
                    // @TinoxUIApp's arguments are optional, so a malformed
                    // one can't be caught by the arity checks above -- and
                    // silently falling back to the default port would be
                    // exactly the "mostly works somehow" behaviour this
                    // project refuses. Both positions are ports.
                    if ann.name == "Transactional" {
                        if let Some(arg) = ann.args.first() {
                            if !matches!(arg, tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(m)) if transactional_mode_value(m).is_some()) {
                                errors.push(Error::new(
                                    ann.span,
                                    "@Transactional's propagation must be the string literal \"REQUIRED\", \"NESTED\" or \"REQUIRES_NEW\"",
                                ));
                            }
                        }
                    }
                    if ann.name == "TinoxUIApp" {
                        for (idx, arg) in ann.args.iter().enumerate() {
                            if tinoxui_port_arg(Some(arg)).is_none() {
                                errors.push(Error::new(
                                    ann.span,
                                    format!(
                                        "@TinoxUIApp's {} argument must be an integer port literal (omit it to use the default)",
                                        if idx == 0 { "first (httpPort)" } else { "second (wsPort)" }
                                    ),
                                ));
                            }
                        }
                    }
                }
                None => {
                    errors.push(Error::new(
                        ann.span,
                        format!("unknown annotation: @{}", ann.name),
                    ));
                }
            }
        }
        errors
    }

    pub fn process_source(
        &self,
        source: &tinox_parser::SourceFile,
    ) -> AnnotationProcessingResult {
        let mut result = AnnotationProcessingResult::default();
        collect_name_enums(&source.decls, &mut result.name_enums);

        for decl in &source.decls {
            match &decl.node {
                DeclKind::Class(c) => {
                    self.process_class_annotations(c, &mut result);
                }
                DeclKind::Function(f) => {
                    self.process_function_annotations(f, &mut result);
                }
                DeclKind::Namespace(ns) => {
                    self.process_namespace_annotations(ns, &mut result);
                }
                _ => {}
            }
        }

        // Entities inherit the columns of their (non-entity) base classes: ancestor fields first, own last,
        // which is also the object's slot order the ORM reads and writes (#563). Invalid shapes keep their
        // own fields here and are reported by `entity_inheritance_errors`.
        let mut classes = HashMap::new();
        collect_classes(&source.decls, &mut classes);
        let enums = result.name_enums.clone();
        for entry in &mut result.entity_entries {
            if let Some(class) = classes.get(entry.class_name.as_str()) {
                if let Ok(fields) = entity_class_fields(class, &classes) {
                    entry.fields = fields.iter().map(|f| entity_field_info(f, &enums)).collect();
                }
            }
        }

        resolve_di_providers(source, &mut result);

        for component in &result.di_components {
            if !matches!(component.scope, DiScope::Application | DiScope::Startup) { continue; }
            fn request_path(name: &str, components: &[DiComponentInfo], seen: &mut HashSet<String>) -> Option<String> {
                if !seen.insert(name.into()) { return None; }
                let component = components.iter().find(|c| c.class_name == name)?;
                if component.scope == DiScope::HttpRequest { return Some(name.into()); }
                for field in &component.inject_fields {
                    if let Some(path) = request_path(&field.provider_class, components, seen) {
                        return Some(format!("{name}.{} -> {path}", field.field_name));
                    }
                }
                None
            }
            if let Some(path) = request_path(&component.class_name, &result.di_components, &mut HashSet::new()) {
                result.shared_state_warnings.push(format!(
                    "shared-state: singleton captures request-scoped state ({path}); use @HttpRequestScoped for the request owner and inject application services instead"));
            }
        }
        result
    }

    fn process_class_annotations(
        &self,
        class: &Class,
        result: &mut AnnotationProcessingResult,
    ) {
        let mut class_base_path: Option<String> = None;
        let mut class_auth: Option<String> = None;
        let mut class_transactional: Option<i64> = None;
        let mut di_scope: Option<DiScope> = None;
        let singleton = class.annotations.iter().any(|a| matches!(a.name.as_str(), "ApplicationComponent" | "Startup"));
        let synchronized = class.annotations.iter().any(|a| a.name == "Synchronized");
        let state: Vec<_> = class.fields.iter().filter(|f| f.mutable
            && !f.annotations.iter().any(|a| matches!(a.name.as_str(), "Inject" | "Config"))).collect();
        let unguarded = !synchronized && class.methods.iter().any(|m| !m.static_
            && !m.annotations.iter().any(|a| a.name == "Synchronized"));
        let exposed = state.iter().any(|f| !matches!(f.visibility, tinox_parser::Visibility::Private));
        if singleton && !state.is_empty() && (unguarded || exposed) {
            result.shared_state_warnings.push(format!(
                "shared-state: singleton '{}' has mutable shared fields; protect every access (for example @Synchronized with private fields). Public field access and escaped collections bypass method locks; this diagnostic does not prove race freedom", class.name));
        }

        let mut ws_endpoint_path: Option<String> = None;
        let mut ws_endpoint_port: Option<i64> = None;
        let mut amqp10_consumer_args: Option<(String, i64, String, String, String)> = None;
        let mut amqp091_consumer_args: Option<(String, i64, String, String, String, String)> = None;
        let mut http3_rest_controller_args: Option<(i64, String, String)> = None;
        let mut tinoxui_app_args: Option<(i64, i64)> = None;

        for ann in &class.annotations {
            match ann.name.as_str() {
                "Path" => {
                    if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        class_base_path = Some(s.clone());
                    }
                }
                "WebsocketEndpoint" => {
                    if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        ws_endpoint_path = Some(s.clone());
                    }
                    if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(p))) = ann.args.get(1) {
                        ws_endpoint_port = Some(*p);
                    }
                }
                "Amqp10Consumer" => {
                    let host = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() { Some(s.clone()) } else { None };
                    let port = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(p))) = ann.args.get(1) { Some(*p) } else { None };
                    let user = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(2) { Some(s.clone()) } else { None };
                    let pass = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(3) { Some(s.clone()) } else { None };
                    let address = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(4) { Some(s.clone()) } else { None };
                    if let (Some(host), Some(port), Some(user), Some(pass), Some(address)) = (host, port, user, pass, address) {
                        amqp10_consumer_args = Some((host, port, user, pass, address));
                    }
                }
                "Amqp091Consumer" => {
                    let host = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() { Some(s.clone()) } else { None };
                    let port = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(p))) = ann.args.get(1) { Some(*p) } else { None };
                    let vhost = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(2) { Some(s.clone()) } else { None };
                    let user = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(3) { Some(s.clone()) } else { None };
                    let pass = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(4) { Some(s.clone()) } else { None };
                    let queue = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(5) { Some(s.clone()) } else { None };
                    if let (Some(host), Some(port), Some(vhost), Some(user), Some(pass), Some(queue)) = (host, port, vhost, user, pass, queue) {
                        amqp091_consumer_args = Some((host, port, vhost, user, pass, queue));
                    }
                }
                "OutboxDispatcher" => {
                    let text = |i: usize| match ann.args.get(i) {
                        Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(v))) => Some(v.clone()),
                        _ => None,
                    };
                    let int = |i: usize| match ann.args.get(i) {
                        Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(v))) => Some(*v),
                        _ => None,
                    };
                    if let (Some(host), Some(port), Some(vhost), Some(user), Some(pass), Some(max_attempts), Some(backoff_ms)) =
                        (text(0), int(1), text(2), text(3), text(4), int(5), int(6))
                    {
                        result.outbox_dispatchers.push(OutboxDispatcherInfo { class_name: class.name.clone(), host, port, vhost, user, pass, max_attempts, backoff_ms });
                    }
                }
                "Http3RestController" => {
                    let port = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(p))) = ann.args.first() { Some(*p) } else { None };
                    let cert_path = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(1) { Some(s.clone()) } else { None };
                    let key_path = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(2) { Some(s.clone()) } else { None };
                    if let (Some(port), Some(cert_path), Some(key_path)) = (port, cert_path, key_path) {
                        http3_rest_controller_args = Some((port, cert_path, key_path));
                    }
                }
                "TinoxUIApp" => {
                    // Both ports are optional (see the registry entry's own
                    // description for the three accepted shapes). The class
                    // is registered as a UI app no matter which shape was
                    // used -- an earlier version only pushed it when BOTH
                    // args parsed as integer literals, so a malformed
                    // argument silently produced a program with no UI at
                    // all rather than an error. A non-integer argument is
                    // now rejected by `validate` instead.
                    let http_port = tinoxui_port_arg(ann.args.first())
                        .unwrap_or(TINOXUI_DEFAULT_HTTP_PORT);
                    let ws_port =
                        tinoxui_port_arg(ann.args.get(1)).unwrap_or(http_port + 1);
                    tinoxui_app_args = Some((http_port, ws_port));
                }
                "Auth" => {
                    if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        class_auth = Some(s.clone());
                    }
                }
                "Transactional" => {
                    class_transactional = Some(transactional_mode(ann));
                }
                "deprecated" => {
                    let msg = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        format!("class '{}' is deprecated: {}", class.name, s)
                    } else {
                        format!("class '{}' is deprecated", class.name)
                    };
                    result.deprecated_warnings.push(msg);
                }
                "annotation" => {
                    result.custom_annotation_names.push(class.name.clone());
                }
                "ApplicationComponent" => di_scope = Some(DiScope::Application),
                "Startup" => di_scope = Some(DiScope::Startup),
                "HttpRequestScoped" => di_scope = Some(DiScope::HttpRequest),
                "Log" => {
                    result.log_classes.insert(class.name.clone());
                }
                "Error" => {
                    if let (Some(tinox_parser::AnnotationArg::Literal(Literal::String(code))), Some(tinox_parser::AnnotationArg::Literal(Literal::Integer(status)))) = (ann.args.first(), ann.args.get(1)) {
                        result.error_maps.push((code.clone(), *status));
                    }
                }
                "ErrorMap" => {
                    if let (Some(tinox_parser::AnnotationArg::Literal(Literal::String(code))), Some(tinox_parser::AnnotationArg::Literal(Literal::Integer(status)))) = (ann.args.first(), ann.args.get(1)) {
                        result.error_maps.push((code.clone(), *status));
                    }
                }
                "Cors" => {
                    if let (Some(tinox_parser::AnnotationArg::Array(origins)), Some(tinox_parser::AnnotationArg::Literal(Literal::Bool(credentials))), Some(tinox_parser::AnnotationArg::Literal(Literal::Integer(max_age)))) = (ann.args.first(), ann.args.get(1), ann.args.get(2)) {
                        for o in origins {
                            if let tinox_parser::AnnotationArg::Literal(Literal::String(o)) = o {
                                result.security_policy.push(format!("cors-origin\t{o}"));
                            }
                        }
                        result.security_policy.push(format!("cors-credentials\t{}", if *credentials { 1 } else { 0 }));
                        result.security_policy.push(format!("cors-maxage\t{max_age}"));
                        let headers = match ann.args.get(3) {
                            Some(tinox_parser::AnnotationArg::Array(h)) => h.iter().filter_map(|a| if let tinox_parser::AnnotationArg::Literal(Literal::String(s)) = a { Some(s.clone()) } else { None }).collect::<Vec<_>>(),
                            _ => vec!["Content-Type".to_string(), "Authorization".to_string(), "X-Request-Id".to_string()],
                        };
                        result.security_policy.push(format!("cors-headers\t{}", headers.join(",")));
                    }
                }
                "Csrf" => {
                    result.security_policy.push("csrf\t1".to_string());
                    if let Some(tinox_parser::AnnotationArg::Array(origins)) = ann.args.first() {
                        for o in origins {
                            if let tinox_parser::AnnotationArg::Literal(Literal::String(o)) = o {
                                result.security_policy.push(format!("csrf-origin\t{o}"));
                            }
                        }
                    }
                }
                "Command" => {
                    let cmd_name = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        s.clone()
                    } else {
                        class.name.clone()
                    };
                    let description = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(1) {
                        s.clone()
                    } else {
                        String::new()
                    };
                    let version = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.get(2) {
                        Some(s.clone())
                    } else {
                        None
                    };

                    let mut options: Vec<CliOptionInfo> = Vec::new();
                    let mut arguments: Vec<CliArgumentInfo> = Vec::new();
                    for field in &class.fields {
                        for fann in &field.annotations {
                            match fann.name.as_str() {
                                "Option" => {
                                    let names_str = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = fann.args.first() { s.clone() } else { String::new() };
                                    let names: Vec<String> = names_str.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                                    let desc = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = fann.args.get(1) { s.clone() } else { String::new() };
                                    let required = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Bool(b))) = fann.args.get(2) { *b } else { false };
                                    options.push(CliOptionInfo {
                                        field_name: field.name.clone(),
                                        names,
                                        description: desc,
                                        required,
                                        field_type: field_type_to_cli_str(&field.field_type),
                                    });
                                }
                                "Argument" => {
                                    let index = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(i))) = fann.args.first() { *i as usize } else { 0 };
                                    let desc = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = fann.args.get(1) { s.clone() } else { String::new() };
                                    let required = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Bool(b))) = fann.args.get(2) { *b } else { false };
                                    arguments.push(CliArgumentInfo {
                                        field_name: field.name.clone(),
                                        index,
                                        description: desc,
                                        required,
                                        field_type: field_type_to_cli_str(&field.field_type),
                                    });
                                }
                                _ => {}
                            }
                        }
                    }

                    result.cli_commands.push(CliCommandInfo {
                        class_name: class.name.clone(),
                        cmd_name,
                        description,
                        version,
                        options,
                        arguments,
                    });
                }
                _ => {}
            }
        }

        if let Some(scope) = di_scope {
            let inject_fields = collect_inject_fields(&class.fields);
            result.di_components.push(DiComponentInfo {
                class_name: class.name.clone(),
                scope,
                inject_fields,
            });
        }

        let cfg_fields = collect_config_fields(&class.name, &class.fields);
        result.config_fields.extend(cfg_fields);

        result.sensitive_fields.extend(collect_log_mask_fields("Sensitive", &class.name, &class.fields));
        result.masked_fields.extend(collect_log_mask_fields("Masked", &class.name, &class.fields));
        result.do_not_serialize_fields.extend(collect_log_mask_fields("DoNotSerialize", &class.name, &class.fields));
        if class.annotations.iter().any(|a| a.name == "JsonSerializable") {
            result.json_serializable_classes.push(class.name.clone());
        }

        let has_entity = class.annotations.iter().any(|a| a.name == "Entity" || a.name == "Table");
        if has_entity {
            let table_name = class.annotations.iter()
                .find(|a| a.name == "Table")
                .and_then(|a| a.args.first())
                .and_then(|arg| if let tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s)) = arg { Some(s.clone()) } else { None })
                .unwrap_or_else(|| class.name.to_lowercase());

            let fields = class.fields.iter().map(|f| entity_field_info(f, &result.name_enums)).collect();

            result.entity_entries.push(EntityInfo {
                class_name: class.name.clone(),
                table_name,
                fields,
            });
        }

        for method in &class.methods {
            let route = self.extract_route_from_method(
                method,
                &class.name,
                class_base_path.as_deref(),
                class_auth.as_deref(),
            );
            if let Some(route) = route {
                result.route_entries.push(route);
            }

            if let Some(ann) = method.annotations.iter().find(|a| a.name == "Cacheable") {
                if let (Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(ttl))), Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(cap)))) = (ann.args.first(), ann.args.get(1)) {
                    result.cached_methods.insert((class.name.clone(), method.name.clone()), (*ttl, *cap));
                }
            }
            let evicts: Vec<String> = method.annotations.iter().filter(|a| a.name == "CacheEvict")
                .flat_map(|a| a.args.iter())
                .filter_map(|a| if let tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(n)) = a { Some(n.clone()) } else { None })
                .collect();
            if !evicts.is_empty() {
                result.evict_methods.insert((class.name.clone(), method.name.clone()), evicts);
            }
            for ann in method.annotations.iter().filter(|a| a.name == "Scheduled") {
                if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(cron))) = ann.args.first() {
                    result.scheduled_jobs.push(ScheduledJobInfo {
                        class_name: class.name.clone(),
                        method_name: method.name.clone(),
                        cron: cron.clone(),
                    });
                }
            }
            let tx_mode = method.annotations.iter().find(|a| a.name == "Transactional")
                .map(transactional_mode)
                .or(class_transactional);
            if let Some(mode) = tx_mode {
                result.transactional_methods.insert((class.name.clone(), method.name.clone()), mode);
            }

            for ann in &method.annotations {
                match ann.name.as_str() {
                    "inline" => {
                        result
                            .inline_methods
                            .insert((class.name.clone(), method.name.clone()));
                    }
                    "deprecated" => {
                        let msg = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                            format!("method '{}.{}' is deprecated: {}", class.name, method.name, s)
                        } else {
                            format!("method '{}.{}' is deprecated", class.name, method.name)
                        };
                        result.deprecated_warnings.push(msg);
                    }
                    "Test" => {
                        let description = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                            s.clone()
                        } else {
                            method.name.clone()
                        };
                        let cases: Vec<&tinox_parser::Annotation> = method.annotations.iter().filter(|a| a.name == "Case").collect();
                        let mut push = |case_index: Option<usize>, case_args: Vec<Literal>| {
                            let description = match case_index {
                                Some(i) => format!("{description} [case {i}]"),
                                None => description.clone(),
                            };
                            result.test_entries.push(TestInfo {
                                class_name: class.name.clone(),
                                method_name: method.name.clone(),
                                description,
                                line: method.span.start.line,
                                column: method.span.start.column,
                                case_index,
                                case_args,
                            });
                        };
                        if cases.is_empty() {
                            push(None, Vec::new());
                        } else {
                            for (i, case) in cases.iter().enumerate() {
                                let literals = case.args.iter().filter_map(|a| match a {
                                    tinox_parser::AnnotationArg::Literal(l) => Some(l.clone()),
                                    _ => None,
                                }).collect();
                                push(Some(i), literals);
                            }
                        }
                    }
                    "BeforeEach" | "AfterEach" => {
                        result.test_hooks.push(TestHookInfo {
                            class_name: class.name.clone(),
                            method_name: method.name.clone(),
                            after: ann.name == "AfterEach",
                        });
                    }
                    "Timed" | "Counted" => {
                        let default_label = format!("{}_{}", class.name, method.name);
                        let label = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                            s.clone()
                        } else {
                            default_label
                        };
                        let kind = if ann.name == "Timed" { MetricKind::Timed } else { MetricKind::Counted };
                        result.metric_entries.push(MetricInfo {
                            kind,
                            metric_name: label,
                            class_name: class.name.clone(),
                            fn_name: method.name.clone(),
                        });
                    }
                    _ => {}
                }
            }
        }

        if let Some(path) = ws_endpoint_path {
            let mut on_open: Option<String> = None;
            let mut on_message: Option<String> = None;
            let mut on_close: Option<String> = None;
            for method in &class.methods {
                for ann in &method.annotations {
                    match ann.name.as_str() {
                        "OnOpen" => on_open = Some(method.name.clone()),
                        "OnMessage" => on_message = Some(method.name.clone()),
                        "OnClose" => on_close = Some(method.name.clone()),
                        _ => {}
                    }
                }
            }
            result.ws_endpoints.push(WsEndpointInfo {
                class_name: class.name.clone(),
                path,
                port: ws_endpoint_port,
                on_open,
                on_message,
                on_close,
            });
        }

        if let Some((host, port, user, pass, address)) = amqp10_consumer_args {
            let mut on_message: Option<String> = None;
            let mut failure: Option<(i64, i64)> = None;
            for method in &class.methods {
                for ann in &method.annotations {
                    if ann.name == "OnMessage" {
                        on_message = Some(method.name.clone());
                        if let Some(policy) = method.annotations.iter().find(|a| a.name == "MessageFailure") {
                            let int = |i: usize| match policy.args.get(i) {
                                Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(n))) => Some(*n),
                                _ => None,
                            };
                            if let (Some(max), Some(backoff)) = (int(0), int(1)) {
                                failure = Some((max, backoff));
                            }
                        }
                    }
                }
            }
            result.amqp10_consumers.push(Amqp10ConsumerInfo {
                class_name: class.name.clone(),
                host,
                port,
                user,
                pass,
                address,
                on_message,
                failure,
            });
        }

        if let Some((host, port, vhost, user, pass, queue)) = amqp091_consumer_args {
            let mut on_message: Option<String> = None;
            let mut failure: Option<(i64, i64, String)> = None;
            for method in &class.methods {
                for ann in &method.annotations {
                    if ann.name == "OnMessage" {
                        on_message = Some(method.name.clone());
                        if let Some(policy) = method.annotations.iter().find(|a| a.name == "MessageFailure") {
                            let int = |i: usize| match policy.args.get(i) {
                                Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(n))) => Some(*n),
                                _ => None,
                            };
                            let dlq = match policy.args.get(2) {
                                Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(q))) => q.clone(),
                                _ => String::new(),
                            };
                            if let (Some(max), Some(backoff)) = (int(0), int(1)) {
                                failure = Some((max, backoff, dlq));
                            }
                        }
                    }
                }
            }
            result.amqp091_consumers.push(Amqp091ConsumerInfo {
                class_name: class.name.clone(),
                host,
                port,
                vhost,
                user,
                pass,
                queue,
                on_message,
                failure,
            });
        }

        if let Some((port, cert_path, key_path)) = http3_rest_controller_args {
            result.http3_rest_controllers.push(Http3RestControllerInfo {
                class_name: class.name.clone(),
                port,
                cert_path,
                key_path,
            });
        }

        if let Some((http_port, ws_port)) = tinoxui_app_args {
            let mut view_methods: Vec<String> = Vec::new();
            let mut route_entries: Vec<(String, String)> = Vec::new();
            for method in &class.methods {
                for ann in &method.annotations {
                    if ann.name == "View" {
                        view_methods.push(method.name.clone());
                    }
                    if ann.name == "Route" {
                        if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(path))) = ann.args.first() {
                            route_entries.push((path.clone(), method.name.clone()));
                        }
                    }
                }
            }
            result.tinoxui_apps.push(TinoxUIAppInfo {
                class_name: class.name.clone(),
                http_port,
                ws_port,
                view_methods,
                route_entries,
            });
        }
    }

    fn process_function_annotations(
        &self,
        f: &Function,
        result: &mut AnnotationProcessingResult,
    ) {
        for ann in &f.annotations {
            match ann.name.as_str() {
                "inline" => {
                    result.inline_functions.insert(f.name.clone());
                }
                "deprecated" => {
                    let msg = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        format!("function '{}' is deprecated: {}", f.name, s)
                    } else {
                        format!("function '{}' is deprecated", f.name)
                    };
                    result.deprecated_warnings.push(msg);
                }
                "Timed" | "Counted" => {
                    let label = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        s.clone()
                    } else {
                        f.name.clone()
                    };
                    let kind = if ann.name == "Timed" { MetricKind::Timed } else { MetricKind::Counted };
                    result.metric_entries.push(MetricInfo {
                        kind,
                        metric_name: label,
                        class_name: String::new(),
                        fn_name: f.name.clone(),
                    });
                }
                _ => {}
            }
        }
    }

    fn process_namespace_annotations(
        &self,
        ns: &Namespace,
        result: &mut AnnotationProcessingResult,
    ) {
        for inner in &ns.decls {
            match &inner.node {
                DeclKind::Class(c) => self.process_class_annotations(c, result),
                DeclKind::Function(f) => self.process_function_annotations(f, result),
                DeclKind::Namespace(nested) => self.process_namespace_annotations(nested, result),
                _ => {}
            }
        }
    }

    fn extract_route_from_method(
        &self,
        method: &Method,
        class_name: &str,
        class_base_path: Option<&str>,
        class_auth: Option<&str>,
    ) -> Option<RouteInfo> {
        let mut http_method: Option<String> = None;
        let mut method_path: Option<String> = None;
        let mut status_code: Option<i64> = None;
        let mut produces: Option<String> = None;
        let mut consumes: Option<String> = None;
        let mut auth: Option<String> = class_auth.map(|s| s.to_string());
        let mut oidc_roles: Vec<String> = Vec::new();
        let mut blocking: Option<(i64, i64)> = None;

        for ann in &method.annotations {
            match ann.name.as_str() {
                "GET" | "POST" | "PUT" | "PATCH" | "DELETE" => {
                    http_method = Some(ann.name.clone());
                    if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        method_path = Some(s.clone());
                    }
                }
                "Path" => {
                    if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        method_path = Some(s.clone());
                    }
                }
                "StatusCode" => {
                    if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(n))) = ann.args.first() {
                        status_code = Some(*n);
                    }
                }
                "Produces" => {
                    produces = ann.args.first().and_then(media_type_arg_to_mime);
                }
                "Consumes" => {
                    consumes = ann.args.first().and_then(media_type_arg_to_mime);
                }
                "Auth" => {
                    if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                        auth = Some(s.clone());
                    }
                }
                "Blocking" => {
                    if let (Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(w))), Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(q)))) = (ann.args.first(), ann.args.get(1)) {
                        blocking = Some((*w, *q));
                    }
                }
                "OIDCRolesAllowed" => {
                    if let Some(tinox_parser::AnnotationArg::Array(items)) = ann.args.first() {
                        oidc_roles = items
                            .iter()
                            .filter_map(|a| match a {
                                tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s)) => Some(s.clone()),
                                _ => None,
                            })
                            .collect();
                    }
                }
                _ => {}
            }
        }

        let m = http_method?;
        let p = method_path.unwrap_or_default();
        let full_path = match class_base_path {
            Some(base) => {
                if p.is_empty() {
                    base.to_string()
                } else if base.ends_with('/') && p.starts_with('/') {
                    format!("{}{}", &base[..base.len() - 1], p)
                } else if base.ends_with('/') || p.starts_with('/') {
                    format!("{}{}", base, p)
                } else {
                    format!("{}/{}", base, p)
                }
            }
            None => p,
        };

        // Data extraction only -- infallible by design (matches this
        // function's existing convention). A parameter with zero or more
        // than one binding annotation simply gets no entry here; the real
        // "every parameter needs exactly one" + type-compatibility +
        // return-type checks live in validate_decl/validate_route_params
        // below, which run as part of the real typecheck error pipeline
        // (check_source_file -> validate_annotations) and produce proper
        // spanned compile errors instead of a confusing codegen-internal
        // failure downstream.
        let params: Vec<RouteParamBinding> = method.params.iter().filter_map(|p| {
            let kind = p.annotations.iter().find_map(|a| match a.name.as_str() {
                "PathParam" => Some(RouteParamKind::PathParam),
                "QueryParam" => Some(RouteParamKind::QueryParam),
                "PostParam" => Some(RouteParamKind::PostParam),
                "MultipartParam" => Some(RouteParamKind::MultipartParam),
                "HttpContext" => Some(RouteParamKind::HttpContext),
                _ => None,
            })?;
            let log_field = p.annotations.iter().find(|a| a.name == "LogField").map(|a| match a.args.first() {
                Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(k))) => k.clone(),
                _ => p.name.clone(),
            });
            Some(RouteParamBinding { kind, name: p.name.clone(), ty: p.param_type.clone(), log_field })
        }).collect();

        Some(RouteInfo {
            method: m,
            path: full_path,
            class_name: class_name.to_string(),
            method_name: method.name.clone(),
            status_code,
            produces,
            consumes,
            auth_type: auth,
            oidc_roles,
            is_static: method.static_,
            params,
            return_type: method.ret_type.clone(),
            blocking,
        })
    }
}

impl Default for AnnotationProcessor {
    fn default() -> Self {
        Self::new()
    }
}

/// Column description of one entity field.
fn entity_field_info(f: &FieldDef, name_enums: &HashSet<String>) -> EntityFieldInfo {
    let col_name = f.annotations.iter()
        .find(|a| a.name == "Column")
        .and_then(|a| a.args.first())
        .and_then(|arg| if let tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s)) = arg { Some(s.clone()) } else { None })
        .unwrap_or_else(|| f.name.clone());
    let enum_name = match &f.field_type {
        Type::Named(n) if name_enums.contains(n) => Some(n.clone()),
        _ => None,
    };
    EntityFieldInfo {
        field_name: f.name.clone(),
        column_name: col_name,
        is_id: f.annotations.iter().any(|a| a.name == "Id"),
        is_generated: f.annotations.iter().any(|a| a.name == "GeneratedValue"),
        not_null: f.annotations.iter().any(|a| a.name == "NotNull"),
        // an enum column is text
        field_llvm_type: if enum_name.is_some() {
            "i8*".to_string()
        } else {
            entity_column_llvm_type(&f.field_type).unwrap_or("i64").to_string()
        },
        nullable: matches!(f.field_type, Type::Nullable(_)),
        enum_name,
    }
}

/// Every class by name, namespaces flattened.
pub fn collect_classes<'a>(decls: &'a [tinox_parser::Decl], out: &mut HashMap<&'a str, &'a Class>) {
    for decl in decls {
        match &decl.node {
            DeclKind::Class(c) => { out.insert(c.name.as_str(), c); }
            DeclKind::Namespace(ns) => collect_classes(&ns.decls, out),
            _ => {}
        }
    }
}

fn is_entity(class: &Class) -> bool {
    class.annotations.iter().any(|a| a.name == "Entity" || a.name == "Table")
}

/// The fields that become columns of `class`'s table (#563): inherited fields of its base classes (nearest base last,
/// i.e. ancestors first) followed by its own, which is also the order of the object's slots.
///
/// The supported slice is a *mapped superclass*: every base class is a plain, non-generic class that is not itself an
/// entity, and no field name is declared twice along the chain. Everything else is an explicit error, so changing a
/// hierarchy can never silently move, rename or drop columns:
/// * entity extending an entity (single-table or joined inheritance) is unsupported;
/// * a generic entity or a generic base class is unsupported (a type parameter has no column type, and `extends`
///   takes a bare class name, so a concrete specialization such as `Base<Int64>` cannot be written);
/// * a field that redeclares an inherited one is ambiguous (override vs. second column) and is rejected.
pub fn entity_class_fields<'a>(class: &'a Class, classes: &HashMap<&str, &'a Class>) -> Result<Vec<&'a FieldDef>, String> {
    if !class.type_params.is_empty() {
        return Err(format!(
            "entity {}: generic entities are unsupported (a type parameter has no column type, and `extends` cannot name a concrete specialization such as Base<Int64>)",
            class.name
        ));
    }
    let mut ancestors: Vec<&'a Class> = Vec::new();
    let mut current = class.extends.as_deref();
    while let Some(name) = current {
        if name == class.name || ancestors.iter().any(|a| a.name == name) {
            return Err(format!("entity {}: inheritance cycle through {name}", class.name));
        }
        let Some(parent) = classes.get(name).copied() else {
            return Err(format!("entity {}: base class {name} is not defined", class.name));
        };
        if is_entity(parent) {
            return Err(format!(
                "entity {} extends entity {name}: inheritance between entities (single-table or joined) is unsupported; move the shared fields into a base class without @Entity/@Table",
                class.name
            ));
        }
        if !parent.type_params.is_empty() {
            return Err(format!("entity {}: base class {name} is generic, which is unsupported for entities", class.name));
        }
        ancestors.push(parent);
        current = parent.extends.as_deref();
    }
    let mut fields: Vec<&'a FieldDef> = Vec::new();
    let mut origin: HashMap<&str, &str> = HashMap::new();
    for owner in ancestors.iter().rev().copied().chain(std::iter::once(class)) {
        for field in &owner.fields {
            if let Some(first) = origin.insert(field.name.as_str(), owner.name.as_str()) {
                return Err(format!(
                    "entity {}: field '{}' is declared in both {first} and {}; redeclaring an inherited field is unsupported",
                    class.name, field.name, owner.name
                ));
            }
            fields.push(field);
        }
    }
    Ok(fields)
}

fn substitute_entity_type(ty: &Type, subst: &HashMap<String, Type>) -> Type {
    match ty {
        Type::Named(n) => subst.get(n).cloned().unwrap_or_else(|| ty.clone()),
        Type::Generic { name, args } => Type::Generic {
            name: name.clone(),
            args: args.iter().map(|a| substitute_entity_type(a, subst)).collect(),
        },
        Type::Array(inner) => Type::Array(Box::new(substitute_entity_type(inner, subst))),
        Type::Ref(inner) => Type::Ref(Box::new(substitute_entity_type(inner, subst))),
        Type::Mutable(inner) => Type::Mutable(Box::new(substitute_entity_type(inner, subst))),
        Type::Nullable(inner) => Type::Nullable(Box::new(substitute_entity_type(inner, subst))),
        Type::Map(k, v) => Type::Map(Box::new(substitute_entity_type(k, subst)), Box::new(substitute_entity_type(v, subst))),
        Type::Tuple(items) => Type::Tuple(items.iter().map(|t| substitute_entity_type(t, subst)).collect()),
        other => other.clone(),
    }
}

/// Readable, injective name part for a scalar or named type argument of `extends Base<...>`.
fn entity_base_arg_name(ty: &Type) -> Option<String> {
    Some(match ty {
        Type::Int8 => "Int8".into(),
        Type::Int16 => "Int16".into(),
        Type::Int32 => "Int32".into(),
        Type::Int64 => "Int64".into(),
        Type::UInt8 => "UInt8".into(),
        Type::UInt16 => "UInt16".into(),
        Type::UInt32 => "UInt32".into(),
        Type::UInt64 => "UInt64".into(),
        Type::Float32 => "Float32".into(),
        Type::Float64 => "Float64".into(),
        Type::Bool => "Bool".into(),
        Type::Char => "Char".into(),
        Type::String => "String".into(),
        Type::Named(n) => n.clone(),
        _ => return None,
    })
}

/// A concrete specialization of a generic mapped superclass (#563): `@Entity class Order extends Base<Int64>`
/// becomes `extends Base__Int64`, where `Base__Int64` is a synthesized, non-generic copy of `Base` whose type
/// parameters are replaced in the field types (field annotations are kept). This runs on the merged program before
/// annotation processing, the type check and the schema generator, so all of them see one concrete field list.
///
/// The supported slice is a generic base class that only declares fields (no methods, no entity annotations) and is
/// specialized with scalar or named types; everything else is an error naming the class, never a silent mapping:
/// type arguments on a non-entity class, an unknown or non-generic base, a wrong number of arguments, a base with
/// methods, an entity base class and a compound type argument. The synthesized copy is shared by all entities that
/// use the same arguments and has no table of its own.
pub fn expand_generic_entity_bases(decls: &mut Vec<tinox_parser::Decl>) -> Result<(), (String, Span, String)> {
    let mut generic: HashMap<String, Class> = HashMap::new();
    fn collect_generic(decls: &[tinox_parser::Decl], out: &mut HashMap<String, Class>) {
        for decl in decls {
            match &decl.node {
                DeclKind::Class(c) if !c.type_params.is_empty() => { out.insert(c.name.clone(), c.clone()); }
                DeclKind::Namespace(ns) => collect_generic(&ns.decls, out),
                _ => {}
            }
        }
    }
    collect_generic(decls, &mut generic);
    let mut created: HashSet<String> = HashSet::new();
    expand_decls(decls, &generic, &mut created)
}

fn expand_decls(
    decls: &mut Vec<tinox_parser::Decl>,
    generic: &HashMap<String, Class>,
    created: &mut HashSet<String>,
) -> Result<(), (String, Span, String)> {
    let mut out: Vec<tinox_parser::Decl> = Vec::with_capacity(decls.len());
    for mut decl in std::mem::take(decls) {
        match &mut decl.node {
            DeclKind::Namespace(ns) => expand_decls(&mut ns.decls, generic, created)?,
            DeclKind::Class(c) if !c.extends_args.is_empty() => {
                let fail = |message: String| (c.name.clone(), c.span, message);
                if !is_entity(c) {
                    return Err(fail(format!("class {}: type arguments after `extends` are only supported for entities (a generic mapped superclass)", c.name)));
                }
                let base_name = c.extends.clone().unwrap_or_default();
                let Some(base) = generic.get(&base_name) else {
                    return Err(fail(format!("entity {}: base class {base_name} is not a generic class, so it takes no type arguments", c.name)));
                };
                if base.type_params.len() != c.extends_args.len() {
                    return Err(fail(format!(
                        "entity {}: base class {base_name} has {} type parameter(s) but {} type argument(s) were given",
                        c.name, base.type_params.len(), c.extends_args.len()
                    )));
                }
                if is_entity(base) {
                    return Err(fail(format!("entity {} extends entity {base_name}: inheritance between entities (single-table or joined) is unsupported", c.name)));
                }
                if !base.methods.is_empty() {
                    return Err(fail(format!("entity {}: generic base class {base_name} declares methods; only a base class with fields alone can be specialized for an entity", c.name)));
                }
                let mut names = Vec::new();
                for arg in &c.extends_args {
                    match entity_base_arg_name(arg) {
                        Some(n) => names.push(n),
                        None => return Err(fail(format!("entity {}: type argument of {base_name} must be a scalar or named type", c.name))),
                    }
                }
                let mangled = format!("{base_name}__{}", names.join("__"));
                if created.insert(mangled.clone()) {
                    let subst: HashMap<String, Type> =
                        base.type_params.iter().cloned().zip(c.extends_args.iter().cloned()).collect();
                    let mut concrete = base.clone();
                    concrete.name = mangled.clone();
                    concrete.type_params = Vec::new();
                    for field in &mut concrete.fields {
                        field.field_type = substitute_entity_type(&field.field_type, &subst);
                    }
                    out.push(tinox_common::Spanned { node: DeclKind::Class(concrete), span: decl.span, id: 0, file: decl.file.clone() });
                }
                c.extends = Some(mangled);
                c.extends_args = Vec::new();
            }
            _ => {}
        }
        out.push(decl);
    }
    *decls = out;
    Ok(())
}

/// The LLVM storage type of an entity column field the ORM can bind and read back, or `None`
/// for a type it cannot (#790). Every driver exchanges values as text, so a column is a string,
/// an integer, a Bool or a Float64; `String?` is the only nullable type, because a null scalar
/// (`Int64?`) has no representation distinct from 0. Enums are decided by the caller.
fn entity_column_llvm_type(ty: &Type) -> Option<&'static str> {
    Some(match ty {
        Type::String => "i8*",
        Type::Nullable(inner) if matches!(**inner, Type::String) => "i8*",
        Type::Bool => "i1",
        Type::Float64 => "double",
        Type::Int8 | Type::Int16 | Type::Int32 | Type::Int64 | Type::UInt8 | Type::UInt16 | Type::UInt32 | Type::UInt64 => "i64",
        _ => return None,
    })
}

/// A field type as written in source, for entity diagnostics.
fn entity_type_name(ty: &Type) -> String {
    match ty {
        Type::Named(n) => n.clone(),
        Type::Generic { name, args } => format!("{name}<{}>", args.iter().map(entity_type_name).collect::<Vec<_>>().join(", ")),
        Type::Array(inner) => format!("List<{}>", entity_type_name(inner)),
        Type::Map(k, v) => format!("Map<{}, {}>", entity_type_name(k), entity_type_name(v)),
        Type::Nullable(inner) => format!("{}?", entity_type_name(inner)),
        other => format!("{other:?}"),
    }
}

/// Entity shapes the ORM and schema generator cannot map, as (class, message) for the compiler to report.
pub fn entity_inheritance_errors(decls: &[tinox_parser::Decl]) -> Vec<(String, String)> {
    let mut classes = HashMap::new();
    collect_classes(decls, &mut classes);
    let mut name_enums = HashSet::new();
    collect_name_enums(decls, &mut name_enums);
    let mut names: Vec<&&str> = classes.keys().collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let class = classes[*name];
            if !is_entity(class) { return None; }
            let fields = match entity_class_fields(class, &classes) {
                Ok(fields) => fields,
                Err(message) => return Some((class.name.clone(), message)),
            };
            // A field the ORM cannot bind used to be bound as its raw 64-bit slot: a Float64 or a
            // String? stored its bit pattern / pointer as a number (Bugs 560, 561).
            fields.iter().find_map(|f| {
                let is_enum = matches!(&f.field_type, Type::Named(n) if name_enums.contains(n));
                (!is_enum && entity_column_llvm_type(&f.field_type).is_none()).then(|| (
                    class.name.clone(),
                    format!(
                        "@Entity field '{}' has type {}, which the ORM cannot store in a column; use String, String?, Bool, Float64, an integer type or a payload-free enum",
                        f.name,
                        entity_type_name(&f.field_type)
                    ),
                ))
            })
        })
        .collect()
}

pub fn process_annotations(
    source: &tinox_parser::SourceFile,
) -> AnnotationProcessingResult {
    let processor = AnnotationProcessor::new();
    processor.process_source(source)
}

/// Collects the enums that got a synthesized `__Enum_<Enum>` helper class (see `ENUM_HELPER_PREFIX`).
fn collect_name_enums(decls: &[tinox_parser::Decl], out: &mut HashSet<String>) {
    for decl in decls {
        match &decl.node {
            DeclKind::Class(c) => {
                if let Some(enum_name) = c.name.strip_prefix(tinox_parser::ENUM_HELPER_PREFIX) {
                    out.insert(enum_name.to_string());
                }
            }
            DeclKind::Namespace(ns) => collect_name_enums(&ns.decls, out),
            _ => {}
        }
    }
}

/// CLI binding of an `@Option`/`@Argument` field; `None` for an unsupported type
/// (rejected by `validate_cli_command`).
fn cli_field_type(ty: &Type) -> Option<&'static str> {
    match ty {
        Type::Bool => Some("Bool"),
        Type::String => Some("String"),
        Type::Int64 => Some("Int64"),
        Type::Int32 => Some("Int32"),
        _ => None,
    }
}

fn field_type_to_cli_str(ty: &Type) -> String {
    cli_field_type(ty).unwrap_or("Unsupported").to_string()
}

/// `@Amqp10Consumer`/`@Amqp091Consumer` classes (#792, Bug 557): the generated receive loop calls
/// the one `@OnMessage` method as `void {Class}_{method}(i64* self, i64* message)`, so it must be
/// an instance method taking exactly the protocol's message class and returning `Nothing`.
/// Anything else used to compile and receive a pointer it misread (a `String` parameter printed
/// the message object's bytes), and a consumer without a handler acknowledged every message
/// without processing it.
fn validate_amqp_consumer(c: &tinox_parser::Class, errors: &mut Vec<Error>) {
    let Some((consumer, message)) = c.annotations.iter().find_map(|a| match a.name.as_str() {
        "Amqp10Consumer" => Some((a, "Amqp10Message")),
        "Amqp091Consumer" => Some((a, "AmqpMessage091")),
        _ => None,
    }) else {
        return;
    };
    let handlers: Vec<_> = c.methods.iter().filter(|m| m.annotations.iter().any(|a| a.name == "OnMessage")).collect();
    match handlers.as_slice() {
        [] => errors.push(Error::new(
            consumer.span,
            format!("@{} class '{}' needs exactly one @OnMessage method `fn(msg: {message}) -> Nothing`", consumer.name, c.name),
        )),
        [m] => {
            let shape_ok = !m.static_
                && m.type_params.is_empty()
                && matches!(m.ret_type, Type::Nothing)
                && matches!(m.params.as_slice(), [p] if matches!(&p.param_type, Type::Named(n) if n == message));
            if !shape_ok {
                errors.push(Error::new(
                    m.span,
                    format!("@OnMessage method '{}.{}' of an @{} must be `fn {}(msg: {message}) -> Nothing`", c.name, m.name, consumer.name, m.name),
                ));
            }
        }
        [_, second, ..] => errors.push(Error::new(
            second.span,
            format!("@{} class '{}' has more than one @OnMessage method", consumer.name, c.name),
        )),
    }
}

/// `@WebsocketEndpoint` classes (#791, Bug 558): the generated connection worker calls
/// `@OnOpen`/`@OnClose` as `void {Class}_{m}(i64* self, i64 conn)` and `@OnMessage` as
/// `void {Class}_{m}(i64* self, i64 conn, i8* text)`. Each callback is optional, but at most one
/// of each kind, and it must be an instance method of exactly that shape. A mismatching handler
/// used to compile and misread its arguments (`fn onMessage(msg: String)` received the
/// connection handle as text).
fn validate_ws_endpoint(c: &tinox_parser::Class, errors: &mut Vec<Error>) {
    if !c.annotations.iter().any(|a| a.name == "WebsocketEndpoint") {
        return;
    }
    let int64 = |t: &Type| matches!(t, Type::Int64);
    for (kind, shape) in [("OnOpen", "(conn: Int64)"), ("OnMessage", "(conn: Int64, msg: String)"), ("OnClose", "(conn: Int64)")] {
        let handlers: Vec<_> = c.methods.iter().filter(|m| m.annotations.iter().any(|a| a.name == kind)).collect();
        if let [_, second, ..] = handlers.as_slice() {
            errors.push(Error::new(second.span, format!("@WebsocketEndpoint class '{}' has more than one @{kind} method", c.name)));
        }
        for m in handlers {
            let params_ok = match (kind, m.params.as_slice()) {
                ("OnMessage", [conn, msg]) => int64(&conn.param_type) && matches!(msg.param_type, Type::String),
                ("OnOpen" | "OnClose", [conn]) => int64(&conn.param_type),
                _ => false,
            };
            if m.static_ || !m.type_params.is_empty() || !matches!(m.ret_type, Type::Nothing) || !params_ok {
                errors.push(Error::new(
                    m.span,
                    format!("@{kind} method '{}.{}' of a @WebsocketEndpoint must be `fn {}{shape} -> Nothing`", c.name, m.name, m.name),
                ));
            }
        }
    }
}

/// `@Command` classes (#793): supported `@Option`/`@Argument` field types and the `run()` entry.
fn validate_cli_command(c: &tinox_parser::Class, errors: &mut Vec<Error>) {
    let Some(command) = c.annotations.iter().find(|a| a.name == "Command") else {
        for field in &c.fields {
            if let Some(a) = field.annotations.iter().find(|a| matches!(a.name.as_str(), "Option" | "Argument")) {
                errors.push(Error::new(a.span, format!("@{} field '{}' needs a @Command class", a.name, field.name)));
            }
        }
        return;
    };
    for field in &c.fields {
        for a in field.annotations.iter().filter(|a| matches!(a.name.as_str(), "Option" | "Argument")) {
            match cli_field_type(&field.field_type) {
                None => errors.push(Error::new(
                    a.span,
                    format!("@{} field '{}' must be Bool, String, Int64 or Int32", a.name, field.name),
                )),
                Some("Bool") if a.name == "Argument" => errors.push(Error::new(
                    a.span,
                    format!("@Argument field '{}' cannot be Bool; use an @Option flag", field.name),
                )),
                Some("Bool") if matches!(a.args.get(2), Some(AnnotationArg::Literal(Literal::Bool(true)))) => errors.push(Error::new(
                    a.span,
                    format!("@Option flag '{}' cannot be required", field.name),
                )),
                _ => {}
            }
            if a.name == "Option" {
                let names = match a.args.first() {
                    Some(AnnotationArg::Literal(Literal::String(s))) => s.split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned).collect::<Vec<_>>(),
                    _ => Vec::new(),
                };
                if names.is_empty() || names.iter().any(|n| !n.starts_with('-') || n == "-" || n == "--" || n.as_bytes().get(1).is_some_and(u8::is_ascii_digit)) {
                    errors.push(Error::new(a.span, format!("@Option on '{}' needs names like \"--name,-n\"", field.name)));
                }
                if names.iter().any(|n| matches!(n.as_str(), "--help" | "-h" | "--version")) {
                    errors.push(Error::new(a.span, format!("@Option on '{}' redefines a built-in flag (--help, -h, --version)", field.name)));
                }
            } else if !matches!(a.args.first(), Some(AnnotationArg::Literal(Literal::Integer(i))) if *i >= 0) {
                errors.push(Error::new(a.span, format!("@Argument on '{}' needs a non-negative position", field.name)));
            }
        }
    }
    let run_ok = c.methods.iter().any(|m| m.name == "run" && !m.static_ && m.params.is_empty() && matches!(m.ret_type, Type::Int64));
    if !run_ok {
        errors.push(Error::new(
            command.span,
            format!("@Command class '{}' needs `fn run() -> Int64` (its result is the exit status)", c.name),
        ));
    }
}

fn field_type_to_llvm(ty: &Type) -> String {
    match ty {
        Type::String => "i8*".to_string(),
        Type::Bool => "i1".to_string(),
        _ => "i64".to_string(),
    }
}

fn collect_config_fields(class_name: &str, fields: &[FieldDef]) -> Vec<ConfigFieldInfo> {
    fields
        .iter()
        .filter_map(|f| {
            let ann = f.annotations.iter().find(|a| a.name == "Config")?;
            let key = if let Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(s))) = ann.args.first() {
                s.clone()
            } else {
                return None;
            };
            Some(ConfigFieldInfo {
                class_name: class_name.to_string(),
                field_name: f.name.clone(),
                config_key: key,
                field_llvm_type: field_type_to_llvm(&f.field_type),
                has_default: f.default.is_some(),
            })
        })
        .collect()
}

/// Resolve the entire static provider graph before backend emission. The result
/// preserves the declared field type for interface dispatch and exposes the
/// concrete provider for code generation, scope checks and bootstrap inspection.
fn resolve_di_providers(source: &tinox_parser::SourceFile, result: &mut AnnotationProcessingResult) -> Vec<Error> {
    fn classes<'a>(decls: &'a [tinox_parser::Decl], out: &mut std::collections::BTreeMap<String, &'a Class>) {
        for decl in decls {
            match &decl.node {
                DeclKind::Class(class) => { out.entry(class.name.clone()).or_insert(class); }
                DeclKind::Namespace(ns) => classes(&ns.decls, out),
                _ => {}
            }
        }
    }
    fn name(annotations: &[tinox_parser::Annotation], annotation: &str) -> Option<String> {
        annotations.iter().find(|a| a.name == annotation).and_then(|a| a.args.first())
            .and_then(|a| if let AnnotationArg::Literal(Literal::String(value)) = a { Some(value.clone()) } else { None })
    }
    let mut all = std::collections::BTreeMap::new();
    classes(&source.decls, &mut all);
    let mut errors = vec![];
    let mut named = HashMap::new();
    for class in all.values() {
        let providers: Vec<_> = class.annotations.iter().filter(|a| a.name == "Provider").collect();
        if !providers.is_empty() && !result.di_components.iter().any(|c| c.class_name == class.name) {
            errors.push(Error::new(class.span, "@Provider requires a component scope annotation"));
        }
        if !providers.is_empty() && (!class.type_params.is_empty() || class.extends.is_some()) {
            errors.push(Error::new(class.span, "@Provider requires a non-generic concrete class without inheritance; implement interfaces directly"));
        }
        for ann in providers.iter() {
            let valid = ann.args.len() == 1 && matches!(&ann.args[0], AnnotationArg::Literal(Literal::String(value)) if !value.trim().is_empty());
            if !valid { errors.push(Error::new(ann.span, "@Provider requires one non-empty string literal")); }
        }
        if providers.len() > 1 { errors.push(Error::new(class.span, "Duplicate @Provider annotation")); }
        for ann in class.annotations.iter().filter(|a| a.name == "OutboxDispatcher") {
            let shape_ok = matches!(ann.args.as_slice(), [
                AnnotationArg::Literal(Literal::String(_)), AnnotationArg::Literal(Literal::Integer(_)),
                AnnotationArg::Literal(Literal::String(_)), AnnotationArg::Literal(Literal::String(_)),
                AnnotationArg::Literal(Literal::String(_)), AnnotationArg::Literal(Literal::Integer(_)),
                AnnotationArg::Literal(Literal::Integer(_)),
            ]);
            if !shape_ok {
                errors.push(Error::new(ann.span, "@OutboxDispatcher(host: String, port: Int, vhost: String, user: String, pass: String, maxAttempts: Int, backoffMs: Int) takes literals"));
                continue;
            }
            if let (AnnotationArg::Literal(Literal::Integer(max)), AnnotationArg::Literal(Literal::Integer(backoff))) = (&ann.args[5], &ann.args[6]) {
                if !(1..=100).contains(max) {
                    errors.push(Error::new(ann.span, format!("@OutboxDispatcher maxAttempts must be 1..=100, found {max}")));
                }
                if !(0..=60000).contains(backoff) {
                    errors.push(Error::new(ann.span, format!("@OutboxDispatcher backoffMs must be 0..=60000, found {backoff}")));
                }
            }
        }
        for method in &class.methods {
            for ann in method.annotations.iter().filter(|a| a.name == "Cacheable") {
                let int = |i: usize| match ann.args.get(i) {
                    Some(AnnotationArg::Literal(Literal::Integer(n))) => Some(*n),
                    _ => None,
                };
                match (int(0), int(1)) {
                    (Some(ttl), Some(cap)) => {
                        if !(1..=2_592_000).contains(&ttl) {
                            errors.push(Error::new(ann.span, format!("@Cacheable ttlSeconds must be 1..=2592000, found {ttl}")));
                        }
                        if !(1..=100_000).contains(&cap) {
                            errors.push(Error::new(ann.span, format!("@Cacheable maxEntries must be 1..=100000, found {cap}")));
                        }
                    }
                    _ => errors.push(Error::new(ann.span, "@Cacheable needs integer literals ttlSeconds and maxEntries")),
                }
                let simple = |t: &Type| matches!(t, Type::String | Type::Int64 | Type::Int32 | Type::Bool);
                if method.annotations.iter().any(|a| a.name == "CacheEvict") {
                    errors.push(Error::new(ann.span, "a method cannot be both @Cacheable and @CacheEvict"));
                }
                if !simple(&method.ret_type) || method.params.iter().any(|p| !simple(&p.param_type)) {
                    errors.push(Error::new(method.span, format!("@Cacheable method '{}.{}': parameters and result must be String, Int64, Int32 or Bool (the cache key and value are text; other types are not converted implicitly)", class.name, method.name)));
                }
            }
            for ann in method.annotations.iter().filter(|a| a.name == "CacheEvict") {
                if ann.args.iter().any(|a| !matches!(a, AnnotationArg::Literal(Literal::String(n)) if n.contains('.'))) {
                    errors.push(Error::new(ann.span, "@CacheEvict takes string literals naming @Cacheable methods as \"Class.method\""));
                }
            }
            for ann in method.annotations.iter().filter(|a| a.name == "MessageFailure") {
                let is_091 = class.annotations.iter().any(|a| a.name == "Amqp091Consumer");
                let is_10 = class.annotations.iter().any(|a| a.name == "Amqp10Consumer");
                let is_handler = method.annotations.iter().any(|a| a.name == "OnMessage");
                if !(is_091 || is_10) || !is_handler {
                    errors.push(Error::new(ann.span, "@MessageFailure belongs on the @OnMessage method of an @Amqp091Consumer or @Amqp10Consumer class"));
                }
                if is_10 && ann.args.len() > 2 {
                    errors.push(Error::new(ann.span, "@MessageFailure on an @Amqp10Consumer takes (maxAttempts, backoffMs) only: a rejected message is dead-lettered by the queue's own x-dead-letter-exchange (publishing to a named queue over a second AMQP 1.0 link is not offered)"));
                }
                let int = |i: usize| match ann.args.get(i) {
                    Some(AnnotationArg::Literal(Literal::Integer(n))) => Some(*n),
                    _ => None,
                };
                match (int(0), int(1)) {
                    (Some(max), Some(backoff)) => {
                        if !(1..=20).contains(&max) {
                            errors.push(Error::new(ann.span, format!("@MessageFailure maxAttempts must be 1..=20, found {max}")));
                        }
                        if !(0..=60000).contains(&backoff) {
                            errors.push(Error::new(ann.span, format!("@MessageFailure backoffMs must be 0..=60000, found {backoff}")));
                        }
                    }
                    _ => errors.push(Error::new(ann.span, "@MessageFailure needs integer literals maxAttempts and backoffMs")),
                }
                if let Some(arg) = ann.args.get(2) {
                    if !matches!(arg, AnnotationArg::Literal(Literal::String(q)) if !q.trim().is_empty()) {
                        errors.push(Error::new(ann.span, "@MessageFailure's dead-letter queue must be a non-empty string literal"));
                    }
                }
            }
            for ann in method.annotations.iter().filter(|a| a.name == "Scheduled") {
                let cron = match ann.args.first() {
                    Some(AnnotationArg::Literal(Literal::String(c))) => c.as_str(),
                    _ => { errors.push(Error::new(ann.span, "@Scheduled requires a cron string literal such as \"*/5 * * * *\"")); continue; }
                };
                if cron.split_whitespace().count() != 5 {
                    errors.push(Error::new(ann.span, format!("@Scheduled(\"{cron}\") needs five fields: minute hour day-of-month month day-of-week")));
                }
                if method.static_ || !method.params.is_empty() || !matches!(method.ret_type, Type::Nothing) {
                    errors.push(Error::new(method.span, format!("@Scheduled method '{}.{}' must be an instance method with no parameters and return Nothing", class.name, method.name)));
                }
                if method.annotations.iter().filter(|a| a.name == "Scheduled").count() > 1 {
                    errors.push(Error::new(ann.span, "@Scheduled may appear once per method"));
                }
            }
        }
        if class.annotations.iter().any(|a| a.name == "Entity" || a.name == "Table") {
            let ids = class.fields.iter().filter(|f| f.annotations.iter().any(|a| a.name == "Id")).count();
            let generated = class.fields.iter().any(|f| f.annotations.iter().any(|a| a.name == "GeneratedValue"));
            if ids > 1 && generated {
                errors.push(Error::new(class.span, format!(
                    "entity '{}': @GeneratedValue cannot be combined with a composite @Id (the caller supplies every key component)", class.name)));
            }
            if ids > 1 && (class.extends.is_some() || !class.type_params.is_empty()) {
                errors.push(Error::new(class.span, format!(
                    "entity '{}': composite @Id is not supported on inherited or generic entities", class.name)));
            }
        }
        if let Some(value) = name(&class.annotations, "Provider") {
            if let Some(previous) = named.insert(value.clone(), class.name.clone()) {
                errors.push(Error::new(class.span, format!("Duplicate provider name '{value}' on '{previous}' and '{}'", class.name)));
            }
        }
        for field in &class.fields {
            if field.annotations.iter().any(|a| a.name == "Inject") && !result.di_components.iter().any(|c| c.class_name == class.name) {
                errors.push(Error::new(class.span, format!(
                    "@Inject on '{}.{}' needs a component scope on '{}' (@ApplicationComponent, @Startup or @HttpRequestScoped): without one the field is never injected and stays null",
                    class.name, field.name, class.name)));
            }
            let qualifiers: Vec<_> = field.annotations.iter().filter(|a| a.name == "Qualifier").collect();
            if !qualifiers.is_empty() && !result.di_components.iter().any(|c| c.class_name == class.name) {
                errors.push(Error::new(class.span, "@Qualifier requires a component scope annotation on its owning class"));
            }
            for ann in qualifiers.iter() {
                if !field.annotations.iter().any(|a| a.name == "Inject") {
                    errors.push(Error::new(ann.span, "@Qualifier requires @Inject on the same field"));
                }
                if ann.args.len() != 1 || !matches!(&ann.args[0], AnnotationArg::Literal(Literal::String(value)) if !value.trim().is_empty()) {
                    errors.push(Error::new(ann.span, "@Qualifier requires one non-empty string literal"));
                }
            }
            if qualifiers.len() > 1 { errors.push(Error::new(class.span, "Duplicate @Qualifier annotation")); }
        }
    }
    let provider_names: HashSet<_> = result.di_components.iter().map(|c| c.class_name.clone()).collect();
    for component in &mut result.di_components {
        let Some(owner) = all.get(&component.class_name) else { continue };
        for field in &owner.fields {
            if field.annotations.iter().any(|a| a.name == "Inject") && !matches!(field.field_type, Type::Named(_)) {
                errors.push(Error::new(owner.span, "@Inject requires a non-generic named class or interface type"));
            }
        }
        for field in &mut component.inject_fields {
            let mut candidates: Vec<_> = provider_names.iter().filter(|candidate| {
                let Some(class) = all.get(candidate.as_str()) else { return false };
                let compatible = class.name == field.field_type || class.implements.contains(&field.field_type);
                compatible && field.qualifier.as_ref().is_none_or(|qualifier| name(&class.annotations, "Provider").as_ref() == Some(qualifier))
            }).cloned().collect();
            candidates.sort();
            match candidates.as_slice() {
                [provider] => field.provider_class = provider.clone(),
                [] => errors.push(Error::new(owner.span, format!("Missing provider for @Inject '{}.{}': type '{}' qualifier {:?} has no component scope annotation/provider matching the selection", component.class_name, field.field_name, field.field_type, field.qualifier))),
                _ => errors.push(Error::new(owner.span, format!("Ambiguous providers for @Inject '{}.{}': {}; select @Qualifier(\"name\")", component.class_name, field.field_name, candidates.join(", ")))),
            }
        }
    }
    fn visit(index: usize, components: &[DiComponentInfo], state: &mut [u8], stack: &mut Vec<String>) -> Option<String> {
        if state[index] == 2 { return None; }
        if state[index] == 1 { stack.push(components[index].class_name.clone()); return Some(stack.join(" -> ")); }
        state[index] = 1;
        stack.push(components[index].class_name.clone());
        for field in &components[index].inject_fields {
            if let Some(target) = components.iter().position(|c| c.class_name == field.provider_class) {
                if let Some(cycle) = visit(target, components, state, stack) { return Some(cycle); }
            }
        }
        stack.pop(); state[index] = 2; None
    }
    let mut state = vec![0; result.di_components.len()];
    for index in 0..result.di_components.len() {
        if let Some(cycle) = visit(index, &result.di_components, &mut state, &mut vec![]) {
            let class = all[&result.di_components[index].class_name];
            errors.push(Error::new(class.span, format!("Cyclic @Inject dependency: {cycle}")));
            break;
        }
    }
    // Singleton ownership cannot be repaired by reinjecting a request object
    // into a process-wide instance: that races across simultaneous requests.
    fn request_path(name: &str, components: &[DiComponentInfo], seen: &mut HashSet<String>) -> Option<String> {
        if !seen.insert(name.into()) { return None; }
        let component = components.iter().find(|c| c.class_name == name)?;
        if component.scope == DiScope::HttpRequest { return Some(name.into()); }
        for field in &component.inject_fields {
            if let Some(path) = request_path(&field.provider_class, components, seen) {
                return Some(format!("{name}.{} -> {path}", field.field_name));
            }
        }
        None
    }
    // Reject declared retaining paths even when fields are assigned manually
    // rather than injected (nullable/container wrappers do not shorten lifetime).
    fn retaining_type(ty: &Type, all: &std::collections::BTreeMap<String, &Class>, request: &HashSet<String>, seen: &mut HashSet<String>) -> Option<String> {
        match ty {
            Type::Named(name) | Type::Generic { name, .. } => {
                if request.contains(name) { return Some(name.clone()); }
                if let Type::Generic { args, .. } = ty {
                    for arg in args {
                        if let Some(path) = retaining_type(arg, all, request, seen) { return Some(format!("{name}<{path}>")); }
                    }
                }
                if !seen.insert(name.clone()) { return None; }
                if let Some(class) = all.get(name) {
                    for field in &class.fields {
                        if let Some(path) = retaining_type(&field.field_type, all, request, seen) {
                            return Some(format!("{name}.{} -> {path}", field.name));
                        }
                    }
                    if let Some(parent) = &class.extends {
                        return retaining_type(&Type::Named(parent.clone()), all, request, seen)
                            .map(|path| format!("{name} extends {path}"));
                    }
                }
                None
            }
            Type::Array(t) | Type::Nullable(t) | Type::Mutable(t) | Type::Ref(t) => retaining_type(t, all, request, seen),
            Type::Map(k, v) => retaining_type(k, all, request, seen).or_else(|| retaining_type(v, all, request, seen)),
            Type::Tuple(items) => items.iter().find_map(|t| retaining_type(t, all, request, seen)),
            Type::Fn { params, ret } => params.iter().chain(std::iter::once(ret.as_ref())).find_map(|t| retaining_type(t, all, request, seen)),
            _ => None,
        }
    }
    let mut request: HashSet<_> = result.di_components.iter().filter(|c| c.scope == DiScope::HttpRequest).map(|c| c.class_name.clone()).collect();
    // An interface capable of holding a request provider is a retaining type too.
    for component in &result.di_components {
        if component.scope == DiScope::HttpRequest {
            request.extend(all[&component.class_name].implements.iter().cloned());
        }
    }
    fn interface_parents(decls: &[tinox_parser::Decl], parents: &mut HashMap<String, Vec<String>>) {
        for decl in decls {
            match &decl.node {
                DeclKind::Interface(interface) => { parents.insert(interface.name.clone(), interface.extends.clone()); }
                DeclKind::Namespace(ns) => interface_parents(&ns.decls, parents),
                _ => {}
            }
        }
    }
    let mut parents = HashMap::new();
    interface_parents(&source.decls, &mut parents);
    loop {
        let before = request.len();
        for name in request.clone() {
            if let Some(inherited) = parents.get(&name) { request.extend(inherited.iter().cloned()); }
        }
        if before == request.len() { break; }
    }
    for component in &result.di_components {
        if matches!(component.scope, DiScope::Application | DiScope::Startup) {
            if let Some(parent) = &all[&component.class_name].extends {
                if let Some(path) = retaining_type(&Type::Named(parent.clone()), &all, &request, &mut HashSet::new()) {
                    errors.push(Error::new(all[&component.class_name].span,
                        format!("Singleton '{}' inherits fields retaining request-scoped state: {path}", component.class_name)));
                }
            }
            for field in &all[&component.class_name].fields {
                // A qualified injection's concrete provider is authoritative;
                // another request implementation of its interface must not
                // reject a safe application provider selected by @Qualifier.
                let selected = component.inject_fields.iter().find(|f| f.field_name == field.name)
                    .map(|f| Type::Named(f.provider_class.clone()));
                let retaining = selected.as_ref().unwrap_or(&field.field_type);
                if let Some(path) = retaining_type(retaining, &all, &request, &mut HashSet::new()) {
                    errors.push(Error::new(field.span, format!("Singleton field '{}.{}' can retain request-scoped state: {path}", component.class_name, field.name)));
                }
            }
            if let Some(path) = request_path(&component.class_name, &result.di_components, &mut HashSet::new()) {
                errors.push(Error::new(all[&component.class_name].span,
                    format!("Singleton cannot capture request-scoped state: {path}; make the request owner @HttpRequestScoped")));
            }
        }
    }
    errors
}

fn collect_inject_fields(fields: &[FieldDef]) -> Vec<DiInjectField> {
    fields
        .iter()
        .filter(|f| f.annotations.iter().any(|a| a.name == "Inject"))
        .filter_map(|f| {
            if let Type::Named(type_name) = &f.field_type {
                Some(DiInjectField {
                    field_name: f.name.clone(),
                    field_type: type_name.clone(),
                    provider_class: type_name.clone(),
                    qualifier: f.annotations.iter().find(|a| a.name == "Qualifier").and_then(|a| a.args.first()).and_then(|a| if let AnnotationArg::Literal(Literal::String(value)) = a { Some(value.clone()) } else { None }),
                })
            } else {
                None
            }
        })
        .collect()
}

fn collect_log_mask_fields(ann_name: &str, class_name: &str, fields: &[FieldDef]) -> Vec<LogMaskFieldInfo> {
    fields
        .iter()
        .filter(|f| f.annotations.iter().any(|a| a.name == ann_name))
        .map(|f| LogMaskFieldInfo {
            class_name: class_name.to_string(),
            field_name: f.name.clone(),
        })
        .collect()
}

fn collect_custom_annotation_classes(decl: &DeclKind, processor: &mut AnnotationProcessor) {
    match decl {
        DeclKind::Class(c) => {
            if c.annotations.iter().any(|a| a.name == "annotation") {
                processor.register_custom_annotation(&c.name);
            }
        }
        DeclKind::Namespace(ns) => {
            for inner in &ns.decls {
                collect_custom_annotation_classes(&inner.node, processor);
            }
        }
        _ => {}
    }
}

fn validate_decl(processor: &AnnotationProcessor, decl: &tinox_parser::Decl, json_serializable: &HashSet<String>, errors: &mut Vec<Error>) {
    let first_error = errors.len();
    match &decl.node {
        DeclKind::Function(f) => {
            errors.extend(processor.validate(&f.annotations, AnnotationTarget::Function));
            for param in &f.params {
                errors.extend(processor.validate(&param.annotations, AnnotationTarget::Param));
            }
        }
        DeclKind::Class(c) => {
            errors.extend(processor.validate(&c.annotations, AnnotationTarget::Class));
            validate_cli_command(c, errors);
            validate_amqp_consumer(c, errors);
            validate_ws_endpoint(c, errors);
            if let Some(service) = c.annotations.iter().find(|a| a.name == "Service") {
                if c.name != "Main" || !c.type_params.is_empty() || c.extends.is_some() {
                    errors.push(Error::new(
                        service.span,
                        "@Service belongs on a non-generic class Main without inheritance",
                    ));
                }
                for arg in &service.args {
                    if !matches!(arg, AnnotationArg::Literal(Literal::Integer(ms)) if *ms > 0 && *ms <= 3600000)
                    {
                        errors.push(Error::new(
                            service.span,
                            "@Service deadlines must be integer milliseconds in 1..=3600000",
                        ));
                    }
                }
            }
            for map in c.annotations.iter().filter(|a| a.name == "ErrorMap") {
                if let (Some(AnnotationArg::Literal(Literal::String(code))), Some(AnnotationArg::Literal(Literal::Integer(status)))) = (map.args.first(), map.args.get(1)) {
                    let valid_code = code.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                        && code.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                    if !valid_code {
                        errors.push(Error::new(map.span, format!("@ErrorMap code '{code}' must be UPPER_SNAKE_CASE")));
                    }
                    if !(400..=599).contains(status) {
                        errors.push(Error::new(map.span, "@ErrorMap status must be an HTTP error status (400-599)"));
                    }
                } else {
                    errors.push(Error::new(map.span, "@ErrorMap expects (\"CODE\", status)"));
                }
            }
            for method in &c.methods {
                // Issue #475: a @Test method reports its result as a Bool.
                if let Some(test) = method.annotations.iter().find(|a| a.name == "Test") {
                    if !matches!(method.ret_type, Type::Bool) {
                        errors.push(Error::new(
                            test.span,
                            format!("@Test method '{}' must return Bool (true = pass), but returns a different type", method.name),
                        ));
                    }
                }
                // #547: fixtures and parameterized cases.
                for hook in method.annotations.iter().filter(|a| matches!(a.name.as_str(), "BeforeEach" | "AfterEach")) {
                    if method.static_ || !method.params.is_empty() || !matches!(method.ret_type, Type::Nothing) {
                        errors.push(Error::new(
                            hook.span,
                            format!("@{} method '{}' must be an instance method (`fn`) without parameters returning Nothing", hook.name, method.name),
                        ));
                    }
                    if method.annotations.iter().any(|a| a.name == "Test") {
                        errors.push(Error::new(hook.span, format!("method '{}' cannot be both @Test and @{}", method.name, hook.name)));
                    }
                }
                let cases: Vec<&tinox_parser::Annotation> = method.annotations.iter().filter(|a| a.name == "Case").collect();
                let is_test = method.annotations.iter().any(|a| a.name == "Test");
                if !cases.is_empty() && !is_test {
                    errors.push(Error::new(cases[0].span, format!("@Case on '{}' requires @Test", method.name)));
                }
                if is_test && cases.is_empty() && !method.params.is_empty() {
                    errors.push(Error::new(method.span, format!("@Test method '{}' has parameters; supply them with @Case(...)", method.name)));
                }
                for case in &cases {
                    if case.args.len() != method.params.len() {
                        errors.push(Error::new(case.span, format!("@Case has {} argument(s) but '{}' takes {} parameter(s)", case.args.len(), method.name, method.params.len())));
                        continue;
                    }
                    for (arg, param) in case.args.iter().zip(&method.params) {
                        let ok = matches!(
                            (arg, &param.param_type),
                            (AnnotationArg::Literal(Literal::Integer(_)), Type::Int64)
                                | (AnnotationArg::Literal(Literal::Float(_)), Type::Float64)
                                | (AnnotationArg::Literal(Literal::String(_)), Type::String)
                                | (AnnotationArg::Literal(Literal::Bool(_)), Type::Bool)
                        );
                        if !ok {
                            errors.push(Error::new(case.span, format!("@Case argument for parameter '{}' must be a literal matching its type (Int64, Float64, String or Bool)", param.name)));
                        }
                    }
                }
                for hook in method.annotations.iter().filter(|a| {
                    matches!(
                        a.name.as_str(),
                        "OnStart" | "OnStop" | "Readiness" | "Liveness"
                    )
                }) {
                    let health = matches!(hook.name.as_str(), "Readiness" | "Liveness");
                    let return_ok = if health {
                        matches!(method.ret_type, Type::Bool)
                    } else {
                        matches!(method.ret_type, Type::Nothing)
                    };
                    if method.static_
                        || method.is_async
                        || !method.type_params.is_empty()
                        || !method.params.is_empty()
                        || !return_ok
                        || !c.type_params.is_empty()
                        || c.extends.is_some()
                        || !c
                            .annotations
                            .iter()
                            .any(|a| matches!(a.name.as_str(), "ApplicationComponent" | "Startup"))
                    {
                        errors.push(Error::new(hook.span, format!("@{} requires a synchronous, non-generic singleton instance method with no parameters returning {} (no class inheritance)", hook.name, if health { "Bool" } else { "Nothing" })));
                    }
                }
            }
            let synchronized_class = c.annotations.iter().any(|a| a.name == "Synchronized");
            let has_synchronized = synchronized_class || c.methods.iter().any(|m| m.annotations.iter().any(|a| a.name == "Synchronized"));
            if has_synchronized && (!c.annotations.iter().any(|a| matches!(a.name.as_str(), "ApplicationComponent" | "Startup"))
                || !c.type_params.is_empty() || c.extends.is_some()) {
                errors.push(Error::new(c.span, "@Synchronized requires a non-generic @ApplicationComponent or @Startup class without inheritance"));
            }
            for m in &c.methods {
                let explicit = m.annotations.iter().any(|a| a.name == "Synchronized");
                if (explicit && m.static_) || ((explicit || synchronized_class) && !m.static_ && !m.type_params.is_empty()) {
                    errors.push(Error::new(m.span, "@Synchronized supports non-generic instance methods only; class-level synchronization excludes static methods"));
                }
            }

            for field in &c.fields {
                errors.extend(processor.validate(&field.annotations, AnnotationTarget::Field));
                errors.extend(crate::dto_validation::validate_field(field));
                if !c.annotations.iter().any(|a|a.name=="JsonSerializable") && field.annotations.iter().any(|a|matches!(a.name.as_str(),"Required"|"Optional"|"Length"|"Range")) {
                    errors.push(Error::new(field.span,"request validation annotations require a @JsonSerializable class"));
                }
            }
            for method in &c.methods {
                errors.extend(processor.validate(&method.annotations, AnnotationTarget::Method));
                for param in &method.params {
                    errors.extend(processor.validate(&param.annotations, AnnotationTarget::Param));
                }
                validate_route_params(method, json_serializable, errors);
                validate_blocking(method, errors);
            }
        }
        DeclKind::Interface(i) => {
            errors.extend(processor.validate(&i.annotations, AnnotationTarget::Interface));
            for method in &i.methods {
                errors.extend(processor.validate(&method.annotations, AnnotationTarget::Method));
                if method.annotations.iter().any(|a| a.name == "Synchronized") {
                    errors.push(Error::new(method.span, "@Synchronized requires a concrete singleton class method"));
                }
                for param in &method.params {
                    errors.extend(processor.validate(&param.annotations, AnnotationTarget::Param));
                }
            }
        }
        DeclKind::Enum(e) => {
            errors.extend(processor.validate(&e.annotations, AnnotationTarget::Enum));
        }
        DeclKind::Trait(t) => {
            errors.extend(processor.validate(&t.annotations, AnnotationTarget::Trait));
            for method in &t.methods {
                errors.extend(processor.validate(&method.annotations, AnnotationTarget::Method));
                if method.annotations.iter().any(|a| a.name == "Synchronized") {
                    errors.push(Error::new(method.span, "@Synchronized requires a concrete singleton class method"));
                }
                for param in &method.params {
                    errors.extend(processor.validate(&param.annotations, AnnotationTarget::Param));
                }
            }
        }
        DeclKind::Namespace(ns) => {
            errors.extend(processor.validate(&ns.annotations, AnnotationTarget::Namespace));
            for inner in &ns.decls {
                validate_decl(processor, inner, json_serializable, errors);
            }
        }
        _ => {}
    }
    for error in &mut errors[first_error..] {
        if error.file.is_none() { error.file = decl.file.as_deref().map(Into::into); }
    }
}

/// Scalar types `@PathParam`/`@QueryParam` can convert a raw path/query
/// string into -- matches the strict runtime parsers
/// (`tinox_parse_int_checked`/etc., runtime.c) added alongside this.
fn is_supported_param_scalar_type(ty: &Type) -> bool {
    matches!(ty, Type::String | Type::Int64 | Type::Int32 | Type::Bool | Type::Float64 | Type::Float32)
}

fn is_json_serializable_class_type(ty: &Type, json_serializable: &HashSet<String>) -> bool {
    matches!(ty, Type::Named(n) if json_serializable.contains(n))
}

fn is_json_serializable_list_type(ty: &Type, json_serializable: &HashSet<String>) -> bool {
    match ty {
        Type::Generic { name, args } if name == "List" || name == "Array" => {
            args.first().is_some_and(|t| is_json_serializable_class_type(t, json_serializable))
        }
        Type::Array(inner) => is_json_serializable_class_type(inner, json_serializable),
        _ => false,
    }
}

fn is_http_context_type(ty: &Type) -> bool {
    matches!(ty, Type::Named(n) if n == "HttpContext")
}

/// Semantic validation for REST parameter-binding annotations, beyond the
/// generic per-annotation target/arity checks `validate_decl`/`validate`
/// already do: cardinality (every parameter needs exactly one of the
/// four), type compatibility per binding kind, and return-type validity.
/// Only runs for methods that actually carry an HTTP-verb annotation
/// (`@GET`/`@POST`/`@PUT`/`@PATCH`/`@DELETE`) -- an ordinary method is
/// never reachable here, so e.g. `@HttpContext` on a plain helper method's
/// parameter is simply never checked by this function (the generic
/// target-mismatch check in `validate` already rejects it regardless,
/// since `@HttpContext`'s `valid_targets` is `[Param]` either way -- this
/// function only adds the REST-specific cardinality/compatibility rules
/// on top).
/// `@Blocking(workers, queue)` (#552): integer literals within the executor limits, on a REST route.
fn validate_blocking(method: &Method, errors: &mut Vec<Error>) {
    let Some(ann) = method.annotations.iter().find(|a| a.name == "Blocking") else { return };
    let has_verb = method.annotations.iter().any(|a| matches!(a.name.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE"));
    if !has_verb {
        errors.push(Error::new(method.span, format!("@Blocking on '{}' has no effect without @GET/@POST/@PUT/@PATCH/@DELETE", method.name)));
        return;
    }
    let int = |i: usize| match ann.args.get(i) {
        Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::Integer(v))) => Some(*v),
        _ => None,
    };
    match (int(0), int(1)) {
        (Some(w), Some(q)) if (1..=256).contains(&w) && (1..=1_000_000).contains(&q) => {}
        (Some(_), Some(_)) => errors.push(Error::new(method.span, format!("@Blocking on '{}': workers must be 1..256 and queue 1..1000000", method.name))),
        _ => errors.push(Error::new(method.span, format!("@Blocking on '{}' takes two integer literals: @Blocking(workers, queue)", method.name))),
    }
}

/// MDC key rules (runtime `mdc_key_valid`): 1..32 bytes of [A-Za-z0-9_.-], not starting with a
/// digit, `.` or `-`, and not one of the reserved log record keys.
fn invalid_log_field_key(k: &str) -> Option<&'static str> {
    const RESERVED: [&str; 7] = ["timestamp", "level", "logger", "message", "request_id", "trace_id", "span_id"];
    if k.is_empty() || k.len() > 32 {
        return Some("must be 1..32 bytes");
    }
    if RESERVED.contains(&k) {
        return Some("is a reserved log record key");
    }
    let first_ok = k.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !first_ok || !k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
        return Some("must consist of [A-Za-z0-9_.-] and start with a letter or '_'");
    }
    None
}

fn validate_route_params(method: &Method, json_serializable: &HashSet<String>, errors: &mut Vec<Error>) {
    let has_verb = method.annotations.iter()
        .any(|a| matches!(a.name.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE"));
    if !has_verb {
        return;
    }

    for param in &method.params {
        let bindings: Vec<&Annotation> = param.annotations.iter()
            .filter(|a| matches!(a.name.as_str(), "PathParam" | "QueryParam" | "PostParam" | "MultipartParam" | "HttpContext"))
            .collect();
        match bindings.len() {
            0 => {
                errors.push(Error::new(param.span, format!(
                    "REST handler parameter '{}' needs exactly one of @PathParam/@QueryParam/@PostParam/@MultipartParam/@HttpContext",
                    param.name
                )));
                continue;
            }
            1 => {}
            _ => {
                errors.push(Error::new(param.span, format!(
                    "REST handler parameter '{}' has more than one binding annotation ({}) -- exactly one is required",
                    param.name,
                    bindings.iter().map(|a| format!("@{}", a.name)).collect::<Vec<_>>().join(", ")
                )));
                continue;
            }
        }
        let binding = bindings[0];
        for lf in param.annotations.iter().filter(|a| a.name == "LogField") {
            if !matches!(binding.name.as_str(), "PathParam" | "QueryParam") {
                errors.push(Error::new(param.span, format!(
                    "@LogField on '{}' needs @PathParam or @QueryParam (found @{}); log other values with Mdc::put",
                    param.name, binding.name
                )));
            }
            let key = match lf.args.first() {
                Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(k))) => Some(k.as_str()),
                Some(_) => {
                    errors.push(Error::new(param.span, format!("@LogField on '{}' takes an optional string key", param.name)));
                    None
                }
                None => Some(param.name.as_str()),
            };
            if let Some(k) = key {
                if let Some(why) = invalid_log_field_key(k) {
                    errors.push(Error::new(param.span, format!("@LogField key '{k}' on '{}' {why}", param.name)));
                }
            }
        }
        match binding.name.as_str() {
            "PathParam" | "QueryParam" => {
                if !is_supported_param_scalar_type(&param.param_type) {
                    errors.push(Error::new(param.span, format!(
                        "@{} on '{}' must be String/Int64/Int32/Bool/Float64/Float32, found {:?}",
                        binding.name, param.name, param.param_type
                    )));
                }
            }
            "PostParam" => {
                if !is_json_serializable_class_type(&param.param_type, json_serializable) {
                    errors.push(Error::new(param.span, format!(
                        "@PostParam on '{}' must be a class marked @JsonSerializable, found {:?}",
                        param.name, param.param_type
                    )));
                }
            }
            "MultipartParam" => {
                if !matches!(&param.param_type, Type::Named(n) if n == "MultipartResult") {
                    errors.push(Error::new(param.span, format!(
                        "@MultipartParam on '{}' must be of type MultipartResult (import tinox.core.bytes), found {:?}",
                        param.name, param.param_type
                    )));
                }
            }
            "HttpContext" => {
                if !is_http_context_type(&param.param_type) {
                    errors.push(Error::new(param.span, format!(
                        "@HttpContext on '{}' must be of type HttpContext, found {:?}",
                        param.name, param.param_type
                    )));
                }
            }
            _ => unreachable!("filtered to the four binding annotation names above"),
        }
    }

    let serializable = |ty: &Type| {
        is_json_serializable_class_type(ty, json_serializable)
            || is_json_serializable_list_type(ty, json_serializable)
            || matches!(ty, Type::String | Type::Int64 | Type::Int32 | Type::Bool)
    };
    let typed_response = matches!(&method.ret_type, Type::Generic { name, .. } if name == "Response");
    if typed_response {
        if !response_body_type(&method.ret_type).is_some_and(serializable) {
            errors.push(Error::new(method.span, format!(
                "REST handler '{}' requires Response<T> with one JSON-serializable body type; use a \
                 @JsonSerializable class, List of such classes, String, Int64, Int32 or Bool",
                method.name
            )));
        }
        for ann in &method.annotations {
            if ann.name == "Produces" && ann.args.first().and_then(media_type_arg_to_mime).as_deref() != Some("application/json") {
                errors.push(Error::new(ann.span, "Response<T> serializes JSON: use @Produces(\"application/json\") or remove @Produces"));
            }
            if ann.name == "StatusCode" {
                let valid = matches!(ann.args.first(), Some(AnnotationArg::Literal(Literal::Integer(n)))
                    if (200..=299).contains(n) && *n != 204 && *n != 205);
                if !valid {
                    errors.push(Error::new(ann.span, "Response<T> @StatusCode must be a body-bearing success status (200-299 except 204/205); use Response<T>::error or ::noContent for other outcomes"));
                }
            }
        }
        if method.params.iter().any(|p| p.annotations.iter().any(|a| a.name == "HttpContext")) {
            errors.push(Error::new(method.span, "Response<T> cannot be combined with @HttpContext; return HttpContext for manual response handling"));
        }
    }
    let return_ok = typed_response || is_http_context_type(&method.ret_type)
        || is_json_serializable_class_type(&method.ret_type, json_serializable)
        || is_json_serializable_list_type(&method.ret_type, json_serializable)
        || matches!(&method.ret_type, Type::String | Type::Int64 | Type::Int32 | Type::Bool);
    if !return_ok {
        errors.push(Error::new(method.span, format!(
            "REST handler '{}' cannot auto-serialize return type {:?} -- use HttpContext for a manually-built \
             response, or a @JsonSerializable class / List<@JsonSerializable class> / String / Int64 / Int32 / Bool",
            method.name, method.ret_type
        )));
    }
}

/// `extra_decls` covers declarations that are visible to `source` but not
/// physically present in `source.decls` -- true for tinox-lsp's
/// `typecheck_with_prelude`, which keeps the main file and its stdlib
/// preludes as separate `SourceFile`s instead of merging them the way the
/// real compiler's `resolve_imports` does before typechecking ever runs.
/// Without this, a custom annotation declared in a prelude (e.g.
/// `@JsonSerializable`, itself declared via `@annotation class
/// JsonSerializable {}` inside `tinox.core.json`'s own
/// `JsonSerializable.tnx`) reads as "unknown annotation" for any file that
/// merely imports it, since the registration passes below never saw it.
/// The real compiler's own call site passes an empty slice here -- its
/// `source.decls` is already fully merged, so there's nothing extra to add.
pub fn validate_annotations(
    source: &tinox_parser::SourceFile,
    extra_decls: &[tinox_parser::Decl],
) -> Vec<Error> {
    let mut processor = AnnotationProcessor::new();

    // First pass: register all @annotation-class definitions so they are valid in the second pass
    for decl in &source.decls {
        collect_custom_annotation_classes(&decl.node, &mut processor);
    }
    for decl in extra_decls {
        collect_custom_annotation_classes(&decl.node, &mut processor);
    }

    // @JsonSerializable class names, needed by validate_route_params for
    // @PostParam/return-type checks -- imports are already merged into
    // source.decls by this point (typecheck runs after resolve_imports),
    // so this also sees classes defined in other files.
    let mut json_serializable: HashSet<String> = HashSet::new();
    collect_json_serializable_classes(&source.decls, &mut json_serializable);
    collect_json_serializable_classes(extra_decls, &mut json_serializable);

    let mut errors = Vec::new();
    for decl in &source.decls {
        validate_decl(&processor, decl, &json_serializable, &mut errors);
    }
    // The compiler's single merged call passes the very same declarations as `extra_decls`
    // again (prelude_decls accumulates them); counting a class twice would trip every
    // "at most one"/"unique" check below, so skip extras the source already declares.
    fn decl_key(d: &tinox_parser::Decl) -> Option<String> {
        match &d.node {
            DeclKind::Class(c) => Some(format!("class {}", c.name)),
            DeclKind::Namespace(ns) => Some(format!("namespace {}", ns.name.join("."))),
            _ => None,
        }
    }
    let known: HashSet<String> = source.decls.iter().filter_map(decl_key).collect();
    let mut merged = source.clone();
    merged.decls.extend(extra_decls.iter().filter(|d| decl_key(d).is_none_or(|k| !known.contains(&k))).cloned());
    let mut result = process_annotations(&merged);
    errors.extend(resolve_di_providers(&merged, &mut result));
    errors.extend(crate::dto_validation::validate_request_graphs(&source.decls,extra_decls));
    errors.extend(crate::json_contract::contract_errors(&source.decls, extra_decls));
    errors.extend(validate_error_declarations(&merged.decls));
    errors.extend(validate_resilience_declarations(&merged.decls));
    errors.extend(validate_security_declarations(&merged.decls));
    for error in &mut errors { error.code = Some("TINOX-ANNOTATION".into()); }
    errors
}

/// `@Cors` / `@Csrf` (#529): one policy per program, well-formed origins, no wildcard with credentials.
fn validate_security_declarations(decls: &[tinox_parser::Decl]) -> Vec<Error> {
    fn origin_ok(o: &str) -> bool {
        let rest = o.strip_prefix("https://").or_else(|| o.strip_prefix("http://"));
        match rest {
            Some(host) => !host.is_empty() && !host.contains('/') && !host.contains('*') && !host.contains(char::is_whitespace),
            None => false,
        }
    }
    fn strings(arg: &AnnotationArg) -> Option<Vec<&str>> {
        match arg {
            AnnotationArg::Array(items) => items
                .iter()
                .map(|i| if let AnnotationArg::Literal(Literal::String(s)) = i { Some(s.as_str()) } else { None })
                .collect(),
            _ => None,
        }
    }
    fn walk<'a>(decls: &'a [tinox_parser::Decl], cors: &mut Vec<&'a Annotation>, csrf: &mut Vec<&'a Annotation>) {
        for d in decls {
            match &d.node {
                DeclKind::Class(c) => {
                    cors.extend(c.annotations.iter().filter(|a| a.name == "Cors"));
                    csrf.extend(c.annotations.iter().filter(|a| a.name == "Csrf"));
                }
                DeclKind::Namespace(ns) => walk(&ns.decls, cors, csrf),
                _ => {}
            }
        }
    }
    let (mut cors, mut csrf) = (Vec::new(), Vec::new());
    walk(decls, &mut cors, &mut csrf);
    let mut errors = Vec::new();
    if cors.len() > 1 {
        errors.push(Error::new(cors[1].span, "only one @Cors policy is allowed per program"));
    }
    if csrf.len() > 1 {
        errors.push(Error::new(csrf[1].span, "only one @Csrf policy is allowed per program"));
    }
    for a in &cors {
        let credentials = matches!(a.args.get(1), Some(AnnotationArg::Literal(Literal::Bool(true))));
        match a.args.first().and_then(strings) {
            Some(origins) if !origins.is_empty() => {
                for o in origins {
                    if o == "*" {
                        if credentials {
                            errors.push(Error::new(a.span, "@Cors: the wildcard origin \"*\" cannot be combined with credentials=true"));
                        }
                    } else if !origin_ok(o) {
                        errors.push(Error::new(a.span, format!("@Cors origin '{o}' must be an exact http(s)://host[:port] origin without path or wildcard")));
                    }
                }
            }
            _ => errors.push(Error::new(a.span, "@Cors expects a non-empty list of origin strings first")),
        }
        if !matches!(a.args.get(1), Some(AnnotationArg::Literal(Literal::Bool(_)))) {
            errors.push(Error::new(a.span, "@Cors: second argument (credentials) must be true or false"));
        }
        if !matches!(a.args.get(2), Some(AnnotationArg::Literal(Literal::Integer(n))) if (0..=86400).contains(n)) {
            errors.push(Error::new(a.span, "@Cors: third argument (maxAgeSeconds) must be an integer in 0..=86400"));
        }
        if let Some(h) = a.args.get(3) {
            match strings(h) {
                Some(names) if names.iter().all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')) => {}
                _ => errors.push(Error::new(a.span, "@Cors: allowed headers must be a list of header-name strings")),
            }
        }
    }
    for a in &csrf {
        if let Some(arg) = a.args.first() {
            match strings(arg) {
                Some(origins) if origins.iter().all(|o| origin_ok(o)) => {}
                _ => errors.push(Error::new(a.span, "@Csrf: trusted origins must be exact http(s)://host[:port] strings")),
            }
        }
    }
    errors
}

/// `@Retry` replays the method, so it must be declared `@Idempotent` explicitly (#527).
fn validate_resilience_declarations(decls: &[tinox_parser::Decl]) -> Vec<Error> {
    fn walk(decls: &[tinox_parser::Decl], errors: &mut Vec<Error>) {
        for d in decls {
            match &d.node {
                DeclKind::Class(c) => {
                    for m in &c.methods {
                        if let Some(r) = m.annotations.iter().find(|a| a.name == "Retry") {
                            if !m.annotations.iter().any(|a| a.name == "Idempotent") {
                                errors.push(Error::new(
                                    r.span,
                                    format!("@Retry on '{}.{}' requires @Idempotent: replaying a method is never implicit", c.name, m.name),
                                ));
                            }
                        }
                    }
                }
                DeclKind::Namespace(ns) => walk(&ns.decls, errors),
                _ => {}
            }
        }
    }
    let mut errors = Vec::new();
    walk(decls, &mut errors);
    errors
}

/// `@Error` classes and `@Throws` lists (checked-exception surface, declaration level).
/// Enforcement of the lists at call sites is a separate, designed-but-not-implemented step
/// (docs/checked-exceptions.md).
fn validate_error_declarations(decls: &[tinox_parser::Decl]) -> Vec<Error> {
    fn classes<'a>(decls: &'a [tinox_parser::Decl], out: &mut Vec<&'a Class>) {
        for d in decls {
            match &d.node {
                DeclKind::Class(c) => out.push(c),
                DeclKind::Namespace(ns) => classes(&ns.decls, out),
                _ => {}
            }
        }
    }
    let mut all = Vec::new();
    classes(decls, &mut all);
    let mut errors = Vec::new();
    let mut error_classes: HashSet<&str> = HashSet::new();
    let mut codes: std::collections::HashMap<String, &str> = std::collections::HashMap::new();
    for c in &all {
        let Some(ann) = c.annotations.iter().find(|a| a.name == "Error") else { continue };
        error_classes.insert(c.name.as_str());
        let code = match ann.args.first() {
            Some(AnnotationArg::Literal(Literal::String(code))) => code.clone(),
            _ => {
                errors.push(Error::new(ann.span, "@Error expects (\"CODE\"[, status])"));
                continue;
            }
        };
        let valid = code.chars().next().is_some_and(|ch| ch.is_ascii_uppercase())
            && code.chars().all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_');
        if !valid {
            errors.push(Error::new(ann.span, format!("@Error code '{code}' must be UPPER_SNAKE_CASE")));
        }
        // A namespaced class can appear twice in the merged list (namespace + flattened copy).
        if let Some(other) = codes.insert(code.clone(), c.name.as_str()).filter(|o| *o != c.name) {
            errors.push(Error::new(ann.span, format!("@Error code '{code}' is already used by class '{other}'")));
        }
        if let Some(status) = ann.args.get(1) {
            if !matches!(status, AnnotationArg::Literal(Literal::Integer(s)) if (400..=599).contains(s)) {
                errors.push(Error::new(ann.span, "@Error status must be an HTTP error status (400-599)"));
            }
        }
        // `message` may be inherited from an @Error parent class.
        let mut has_message = false;
        let mut cur = Some(*c);
        let mut hops = 0;
        while let Some(k) = cur {
            has_message |= k.fields.iter().any(|f| f.name == "message" && matches!(f.field_type, Type::String));
            hops += 1;
            cur = if hops > 64 { None } else { k.extends.as_deref().and_then(|p| all.iter().find(|x| x.name == p).copied()) };
        }
        if !has_message {
            errors.push(Error::new(ann.span, format!("@Error class '{}' must declare `var message: String`", c.name)));
        }
        // A caught error is rebuilt from "CODE: message" alone, so extra fields would silently be lost.
        if let Some(extra) = c.fields.iter().find(|f| f.name != "message") {
            errors.push(Error::new(
                ann.span,
                format!("@Error class '{}' declares field '{}': error classes carry only `message` (it is all that travels with a thrown error)", c.name, extra.name),
            ));
        }
    }
    // A subclass of an error class is an error class too and needs its own code.
    for c in &all {
        if let Some(parent) = c.extends.as_deref() {
            if error_classes.contains(parent) && !error_classes.contains(c.name.as_str()) {
                errors.push(Error::new(
                    c.span,
                    format!("class '{}' extends the @Error class '{}' and must itself be annotated @Error(\"CODE\"[, status])", c.name, parent),
                ));
            }
        }
    }
    for c in &all {
        for m in &c.methods {
            let Some(throws) = m.annotations.iter().find(|a| a.name == "Throws") else { continue };
            let mut seen: HashSet<&str> = HashSet::new();
            for arg in &throws.args {
                match arg {
                    AnnotationArg::TypeRef(name) if error_classes.contains(name.as_str()) => {
                        if !seen.insert(name.as_str()) {
                            errors.push(Error::new(throws.span, format!("@Throws on '{}.{}' lists '{name}' twice", c.name, m.name)));
                        }
                    }
                    AnnotationArg::TypeRef(name) => errors.push(Error::new(
                        throws.span,
                        format!("@Throws on '{}.{}' names '{name}', which is not an @Error class", c.name, m.name),
                    )),
                    _ => errors.push(Error::new(throws.span, "@Throws expects error class names, e.g. @Throws(NotFound, Conflict)")),
                }
            }
        }
    }
    // Interface methods may declare @Throws too (#524): same validation as class methods.
    fn interfaces<'a>(decls: &'a [tinox_parser::Decl], out: &mut Vec<&'a tinox_parser::Interface>) {
        for d in decls {
            match &d.node {
                DeclKind::Interface(i) => out.push(i),
                DeclKind::Namespace(ns) => interfaces(&ns.decls, out),
                _ => {}
            }
        }
    }
    let mut all_interfaces = Vec::new();
    interfaces(decls, &mut all_interfaces);
    for i in &all_interfaces {
        for m in &i.methods {
            let Some(throws) = m.annotations.iter().find(|a| a.name == "Throws") else { continue };
            for arg in &throws.args {
                match arg {
                    AnnotationArg::TypeRef(name) if error_classes.contains(name.as_str()) => {}
                    AnnotationArg::TypeRef(name) => errors.push(Error::new(
                        throws.span,
                        format!("@Throws on '{}.{}' names '{name}', which is not an @Error class", i.name, m.name),
                    )),
                    _ => errors.push(Error::new(throws.span, "@Throws expects error class names, e.g. @Throws(NotFound, Conflict)")),
                }
            }
        }
    }
    errors
}

fn collect_json_serializable_classes(decls: &[tinox_parser::Decl], out: &mut HashSet<String>) {
    for decl in decls {
        match &decl.node {
            DeclKind::Class(c) => {
                if c.annotations.iter().any(|a| a.name == "JsonSerializable") {
                    out.insert(c.name.clone());
                }
            }
            DeclKind::Namespace(ns) => collect_json_serializable_classes(&ns.decls, out),
            _ => {}
        }
    }
}

/// @ForeignKey(table, column): the target must be an entity table whose single @Id column is `column`
/// and has the same type as the field; foreign keys between entities must not form a cycle (including a
/// table referencing itself) so creation order and loading stay finite and explicit.
///
/// Needs the whole program (every entity), so the compiler calls it on the merged declarations; a
/// per-file check could not tell "missing" from "declared in another file". Returns (class, message).
pub fn foreign_key_errors(decls: &[tinox_parser::Decl]) -> Vec<(String, String)> {
    fn collect<'a>(decls: &'a [tinox_parser::Decl], out: &mut std::collections::BTreeMap<String, &'a Class>) {
        for decl in decls {
            match &decl.node {
                DeclKind::Class(class) => { out.entry(class.name.clone()).or_insert(class); }
                DeclKind::Namespace(ns) => collect(&ns.decls, out),
                _ => {}
            }
        }
    }
    let mut all = std::collections::BTreeMap::new();
    collect(decls, &mut all);
    let mut errors: Vec<(String, String)> = Vec::new();
    let is_entity = |c: &Class| c.annotations.iter().any(|a| a.name == "Entity" || a.name == "Table");
    let string_arg = |a: &Annotation, i: usize| match a.args.get(i) {
        Some(AnnotationArg::Literal(Literal::String(v))) => Some(v.clone()),
        _ => None,
    };
    let table_of = |c: &Class| {
        c.annotations.iter().find(|a| a.name == "Table").and_then(|a| string_arg(a, 0)).unwrap_or_else(|| c.name.to_lowercase())
    };
    let column_of = |f: &FieldDef| {
        f.annotations.iter().find(|a| a.name == "Column").and_then(|a| string_arg(a, 0)).unwrap_or_else(|| f.name.clone())
    };
    let tables: HashMap<String, &Class> = all.values().filter(|c| is_entity(c)).map(|c| (table_of(c), *c)).collect();
    let mut edges: HashMap<String, Vec<String>> = HashMap::new();
    for class in all.values().filter(|c| is_entity(c)) {
        for field in &class.fields {
            for ann in field.annotations.iter().filter(|a| a.name == "ForeignKey") {
                let at = format!("{}.{}", class.name, field.name);
                let (Some(table), Some(column)) = (string_arg(ann, 0), string_arg(ann, 1)) else {
                    errors.push((class.name.clone(), format!("{at}: @ForeignKey requires two string literals: table and column")));
                    continue;
                };
                let Some(target) = tables.get(&table) else {
                    errors.push((class.name.clone(), format!("{at}: @ForeignKey references table '{table}', which is not an @Entity table of this program")));
                    continue;
                };
                let ids: Vec<&FieldDef> = target.fields.iter().filter(|f| f.annotations.iter().any(|a| a.name == "Id")).collect();
                let target_key = match ids.as_slice() {
                    [one] if column_of(one) == column => *one,
                    [_] => {
                        errors.push((class.name.clone(), format!("{at}: @ForeignKey must reference the primary key column of '{table}'")));
                        continue;
                    }
                    _ => {
                        errors.push((class.name.clone(), format!("{at}: @ForeignKey needs a target with exactly one @Id; '{table}' has {} (composite keys are not referenceable yet)", ids.len())));
                        continue;
                    }
                };
                if format!("{:?}", target_key.field_type) != format!("{:?}", field.field_type) {
                    errors.push((class.name.clone(), format!("{at}: @ForeignKey type {:?} does not match {}.{} ({:?})", field.field_type, target.name, target_key.name, target_key.field_type)));
                }
                edges.entry(table_of(class)).or_default().push(table);
            }
        }
    }
    // A cycle (also a self reference) is rejected: report each table that can reach itself once.
    let mut reported = HashSet::new();
    for start in edges.keys() {
        let mut stack: Vec<&String> = edges[start].iter().collect();
        let mut seen = HashSet::new();
        while let Some(t) = stack.pop() {
            if t == start {
                if reported.insert(start.clone()) {
                    let class = tables[start];
                    errors.push((class.name.clone(), format!("entity '{}': @ForeignKey references form a cycle through table '{start}'; break it (a self-referencing or mutually dependent schema needs a manual changeSet)", class.name)));
                }
                break;
            }
            if seen.insert(t) {
                if let Some(next) = edges.get(t) { stack.extend(next.iter()); }
            }
        }
    }
    errors.sort();
    errors
}

/// @CacheEvict targets must name an existing @Cacheable method; needs the whole program (like
/// foreign_key_errors). Returns (class, message).
pub fn cache_errors(decls: &[tinox_parser::Decl]) -> Vec<(String, String)> {
    fn collect<'a>(decls: &'a [tinox_parser::Decl], out: &mut Vec<&'a Class>) {
        for decl in decls {
            match &decl.node {
                DeclKind::Class(class) => out.push(class),
                DeclKind::Namespace(ns) => collect(&ns.decls, out),
                _ => {}
            }
        }
    }
    let mut classes = Vec::new();
    collect(decls, &mut classes);
    let cacheable: HashSet<String> = classes.iter()
        .flat_map(|c| c.methods.iter().filter(|m| m.annotations.iter().any(|a| a.name == "Cacheable")).map(move |m| format!("{}.{}", c.name, m.name)))
        .collect();
    let mut errors = Vec::new();
    for class in &classes {
        for method in &class.methods {
            for ann in method.annotations.iter().filter(|a| a.name == "CacheEvict") {
                for arg in &ann.args {
                    if let AnnotationArg::Literal(Literal::String(name)) = arg {
                        if !cacheable.contains(name) {
                            errors.push((class.name.clone(), format!("{}.{}: @CacheEvict(\"{name}\") names no @Cacheable method of this program", class.name, method.name)));
                        }
                    }
                }
            }
        }
    }
    errors.sort();
    errors
}

/// Propagation mode of a validated @Transactional annotation (0 REQUIRED, 1 NESTED,
/// 2 REQUIRES_NEW); an unvalidated argument falls back to REQUIRED only because
/// validate_annotations already rejected it.
fn transactional_mode_value(name: &str) -> Option<i64> {
    match name {
        "REQUIRED" => Some(0),
        "NESTED" => Some(1),
        "REQUIRES_NEW" => Some(2),
        _ => None,
    }
}

fn transactional_mode(ann: &tinox_parser::Annotation) -> i64 {
    match ann.args.first() {
        Some(tinox_parser::AnnotationArg::Literal(tinox_parser::Literal::String(m))) => transactional_mode_value(m).unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinox_lexer::Lexer;
    use tinox_parser::Parser;

    fn parse(src: &str) -> tinox_parser::SourceFile {
        let tokens = Lexer::new(src).tokenize().unwrap();
        Parser::new(tokens).parse().unwrap()
    }

    fn proc(src: &str) -> AnnotationProcessingResult {
        process_annotations(&parse(src))
    }

    fn valid(src: &str) -> Vec<Error> {
        validate_annotations(&parse(src), &[])
    }

    #[test]
    fn error_class_inheritance_rules() {
        let messages = |src: &str| valid(src).into_iter().map(|e| e.message).collect::<Vec<_>>().join(" | ");
        let base = "@Error(\"BASE\")\nclass Base { var message: String }\n";
        assert_eq!(messages(&format!("{base}@Error(\"SUB\")\nclass Sub extends Base {{ }}")), "");
        assert!(messages(&format!("{base}class Sub extends Base {{ }}")).contains("must itself be annotated @Error"));
        assert!(messages("@Error(\"X\")\nclass X { var message: String\nvar extra: Int64 }").contains("carry only `message`"));
    }

    #[test]
    fn cors_and_csrf_policies_are_validated() {
        let messages = |src: &str| valid(src).into_iter().map(|e| e.message).collect::<Vec<_>>().join(" | ");
        assert!(messages("@Cors([\"https://a.example\"], true, 60)\n@Csrf([\"http://localhost:3000\"])\nclass P {}").is_empty());
        assert!(messages("@Cors([\"*\"], true, 60)\nclass P {}").contains("wildcard"));
        assert!(messages("@Cors([\"*\"], false, 60)\nclass P {}").is_empty());
        assert!(messages("@Cors([\"https://a.example/path\"], false, 60)\nclass P {}").contains("exact"));
        assert!(messages("@Cors([\"a.example\"], false, 60)\nclass P {}").contains("exact"));
        assert!(messages("@Cors([], false, 60)\nclass P {}").contains("non-empty"));
        assert!(messages("@Cors([\"https://a.example\"], false, 999999)\nclass P {}").contains("maxAgeSeconds"));
        assert!(messages("@Cors([\"https://a.example\"], false, 60)\nclass P {}\n@Cors([\"https://b.example\"], false, 60)\nclass Q {}").contains("only one"));
        assert!(messages("@Csrf([\"nonsense\"])\nclass P {}").contains("trusted origins"));
        assert_eq!(proc("@Cors([\"https://a.example\"], true, 60)\nclass P {}").security_policy[0], "cors-origin\thttps://a.example");
    }

    #[test]
    fn retry_requires_idempotent_and_valid_arguments() {
        let messages = |src: &str| valid(src).into_iter().map(|e| e.message).collect::<Vec<_>>().join(" | ");
        let ok = "class S { @Retry(3, 10, [\"UNAVAILABLE\"])\n@Idempotent\nfn f() -> Int64 { return 1 } }";
        assert!(messages(ok).is_empty(), "{}", messages(ok));
        assert!(messages("class S { @Retry(3, 10, [\"UNAVAILABLE\"])\nfn f() -> Int64 { return 1 } }").contains("requires @Idempotent"));
        // arguments are checked while parsing
        let bad = |src: &str| {
            let tokens = Lexer::new(src).tokenize().unwrap();
            Parser::new(tokens).parse().err().map(|e| format!("{e:?}")).unwrap_or_default()
        };
        assert!(bad("class S { @Retry(1, 10, [\"X\"])\n@Idempotent\nfn f() -> Int64 { return 1 } }").contains("maxAttempts"));
        assert!(bad("class S { @Retry(3, 10, [])\n@Idempotent\nfn f() -> Int64 { return 1 } }").contains("must not be empty"));
        assert!(bad("class S { @CircuitBreaker(0, 10)\nfn f() -> Int64 { return 1 } }").contains("failureThreshold"));
        assert!(bad("class S<T> { @CircuitBreaker(2, 10)\nfn f() -> Int64 { return 1 } }").contains("generic"));
    }

    #[test]
    fn error_classes_and_throws_lists_are_validated() {
        let ok = "@Error(\"USER_NOT_FOUND\", 404)\nclass NotFound { var message: String }\nclass Svc { @Throws(NotFound)\nfn find() -> Nothing {} }";
        assert!(valid(ok).is_empty(), "{:?}", valid(ok).iter().map(|e| &e.message).collect::<Vec<_>>());
        let messages = |src: &str| valid(src).into_iter().map(|e| e.message).collect::<Vec<_>>().join(" | ");
        assert!(messages("@Error(\"bad\")\nclass E { var message: String }").contains("UPPER_SNAKE_CASE"));
        assert!(messages("@Error(\"E_ONE\", 200)\nclass E { var message: String }").contains("400-599"));
        assert!(messages("@Error(\"E_ONE\")\nclass E { var text: String }").contains("var message: String"));
        assert!(messages("@Error(\"E_ONE\")\nclass A { var message: String }\n@Error(\"E_ONE\")\nclass B { var message: String }").contains("already used"));
        assert!(messages("class Plain { var message: String }\nclass S { @Throws(Plain)\nfn f() -> Nothing {} }").contains("not an @Error class"));
        assert!(messages("@Error(\"E_ONE\")\nclass E { var message: String }\nclass S { @Throws(E, E)\nfn f() -> Nothing {} }").contains("twice"));
        // A status also feeds the HTTP error table.
        assert_eq!(proc("@Error(\"E_ONE\", 409)\nclass E { var message: String }").error_maps, vec![("E_ONE".to_string(), 409)]);
    }

    #[test]
    fn service_hooks_require_explicit_singleton_instance_contracts() {
        for source in [
            "@Service(0) class Main {}",
            "@Service(3600001) class Main {}",
            "@Service class Other {}",
            "class Plain { @OnStart fn start() -> Nothing {} }",
            "@Startup class State { @OnStop fnc stop() -> Nothing {} }",
            "@Startup class State { @Readiness fn ready() -> Int64 { return 1 } }",
            "@Startup class State { @Liveness fn live(value: Bool) -> Bool { return value } }",
        ] {
            assert!(!valid(source).is_empty(), "unexpectedly accepted: {source}");
        }
        assert!(valid("@Service(1000, 2000) class Main {} @Startup class State { @OnStart fn start() -> Nothing {} @OnStop fn stop() -> Nothing {} @Readiness fn ready() -> Bool { return true } @Liveness fn live() -> Bool { return true } }").is_empty());
    }

    #[test]
    fn inject_needs_a_component_scope_on_its_class() {
        let service = "@ApplicationComponent class Svc {} ";
        for scoped in ["@ApplicationComponent", "@Startup", "@HttpRequestScoped"] {
            let source = format!("{service}{scoped} class User {{ @Inject var svc: Svc }}");
            assert!(valid(&source).is_empty(), "rejected: {source}");
        }
        let errors = valid(&format!("{service}class User {{ @Inject var svc: Svc }}"));
        assert!(errors.iter().any(|e| e.message.contains("needs a component scope on 'User'")), "{errors:?}");
    }

    #[test]
    fn synchronized_requires_concrete_singleton_instance_methods() {
        assert!(valid("@ApplicationComponent @Synchronized class Counter { fn read() -> Int64 { return 0 } }").is_empty());
        assert!(valid("@Startup class Counter { @Synchronized fn read() -> Int64 { return 0 } }").is_empty());
        for source in [
            "@Synchronized class Counter {}",
            "@HttpRequestScoped @Synchronized class Counter {}",
            "@ApplicationComponent class Counter { @Synchronized fnc read() -> Int64 { return 0 } }",
            "@ApplicationComponent class Counter { @Synchronized fn read<T>(x: T) -> T { return x } }",
            "@ApplicationComponent @Synchronized class Counter<T> {}",
            "class Base {} @ApplicationComponent @Synchronized class Counter extends Base {}",
        ] {
            assert!(valid(source).iter().any(|error| error.message.contains("@Synchronized")), "{source}");
        }
    }

    #[test]
    fn shared_state_diagnostics_are_narrow_and_cover_captive_request_state() {
        let unsafe_state = proc("@ApplicationComponent class Counter { var value: Int64\nfn read() -> Int64 { return 0 } }");
        assert!(unsafe_state.shared_state_warnings.iter().any(|w| w.contains("mutable shared fields")));
        let guarded = proc("@ApplicationComponent @Synchronized class Counter { private var value: Int64\nfn read() -> Int64 { return 0 } }");
        assert!(guarded.shared_state_warnings.is_empty());
        let exposed = proc("@ApplicationComponent @Synchronized class Counter { var value: Int64 }");
        assert!(exposed.shared_state_warnings.iter().any(|w| w.contains("bypass method locks")));
        let captive = proc("@HttpRequestScoped class Request {} @ApplicationComponent class Middle { @Inject var request: Request } @Startup class Service { @Inject var middle: Middle }");
        assert!(captive.shared_state_warnings.iter().any(|w| w.contains("Service.middle -> Middle.request -> Request")));
    }

    #[test]
    fn request_ownership_rejects_nested_manual_retaining_paths() {
        for field in ["var state: State?", "var state: List<State>", "var state: Map<String, State>", "var state: Holder"] {
            let source = format!("@HttpRequestScoped class State {{}} class Holder {{ var value: State? }} @ApplicationComponent class Owner {{ {field} }}");
            assert!(valid(&source).iter().any(|e| e.message.contains("request-scoped state")), "{source}");
        }
        assert!(valid("interface Store {} @HttpRequestScoped class Request implements Store {} @ApplicationComponent @Provider(\"safe\") class Safe implements Store {} @Startup class Owner { @Inject @Qualifier(\"safe\") var store: Store }").is_empty());
        assert!(valid("interface Store {} @HttpRequestScoped class Request implements Store {} @ApplicationComponent class Owner { var store: Store? }").iter().any(|e| e.message.contains("request-scoped state")));
        for source in [
            "@HttpRequestScoped class State {} class Base { var state: State? } class Holder extends Base {} @ApplicationComponent class Owner { var holder: Holder? }",
            "@HttpRequestScoped class State {} class Base { var state: List<State> } @ApplicationComponent class Owner extends Base {}",
            "interface Parent {} interface Child extends Parent {} @HttpRequestScoped class State implements Child {} @ApplicationComponent class Owner { var value: Parent? }",
        ] {
            assert!(valid(source).iter().any(|e| e.message.contains("request-scoped state")), "{source}");
        }
    }

    #[test]
    fn qualifier_resolution_selects_concrete_provider_and_preserves_interface() {
        let source = "interface Store {} @ApplicationComponent @Provider(\"fast\") class Fast implements Store {} @ApplicationComponent @Provider(\"safe\") class Safe implements Store {} @Startup class App { @Inject @Qualifier(\"safe\") var store: Store }";
        assert!(valid(source).is_empty(), "{:?}", valid(source));
        let result = proc(source);
        let field = &result.di_components[2].inject_fields[0];
        assert_eq!(field.field_type, "Store");
        assert_eq!(field.provider_class, "Safe");
        assert_eq!(field.qualifier.as_deref(), Some("safe"));
    }

    #[test]
    fn provider_graph_errors_are_frontend_diagnostics() {
        for (source, expected) in [
            ("interface Store {} @ApplicationComponent class Fast implements Store {} @ApplicationComponent class Safe implements Store {} @Startup class App { @Inject var store: Store }", "Ambiguous providers"),
            ("interface Store {} @ApplicationComponent @Provider(\"fast\") class Fast implements Store {} @Startup class App { @Inject @Qualifier(\"absent\") var store: Store }", "Missing provider"),
            ("@ApplicationComponent @Provider(\"same\") class A {} @Startup @Provider(\"same\") class B {}", "Duplicate provider name"),
            ("@Provider(\"raw\") class Raw {}", "requires a component scope"),
            ("@Startup class App { @Qualifier(\"raw\") var value: Int64 }", "requires @Inject"),
            ("@Startup class App { @Inject @Qualifier(7) var other: App }", "non-empty string literal"),
            ("@Startup @Provider(\"\") class App {}", "non-empty string literal"),
            ("@Startup class App { @Inject var value: Array<Int64> }", "non-generic named"),
            ("interface Store {} @ApplicationComponent @Provider(\"loop\") class Loop implements Store { @Inject var app: App } @Startup class App { @Inject @Qualifier(\"loop\") var store: Store }", "Cyclic @Inject"),
        ] {
            let errors = valid(source);
            assert!(errors.iter().any(|e| e.message.contains(expected)), "expected {expected}: {errors:?}");
        }
    }

    // --- validate: @LogField (MDC) ---

    #[test]
    fn log_field_rules() {
        let messages = |src: &str| valid(src).into_iter().map(|e| e.message).collect::<Vec<_>>().join(" | ");
        let h = |param: &str| format!("class Ctrl {{ @GET\nfn list({param}) -> HttpContext {{ return HttpContext::new() }} }}");
        // Accepted: default key (the parameter name) and an explicit key.
        assert_eq!(messages(&h("@PathParam @LogField id: Int64")), "");
        assert_eq!(messages(&h("@QueryParam @LogField(\"customer.no\") c: String")), "");
        // Only on a bound path/query value.
        assert!(messages(&h("@PostParam @LogField item: Item")).contains("@LogField on 'item' needs @PathParam or @QueryParam"));
        // Key rules mirror the runtime's Mdc limits.
        assert!(messages(&h("@PathParam @LogField(\"message\") id: Int64")).contains("reserved log record key"));
        assert!(messages(&h("@PathParam @LogField(\"bad key\") id: Int64")).contains("must consist of"));
        assert!(messages(&h("@PathParam @LogField(\"\") id: Int64")).contains("must be 1..32 bytes"));
        assert!(messages(&h("@PathParam @LogField(\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\") id: Int64")).contains("must be 1..32 bytes"));
        assert!(messages(&h("@PathParam @LogField(5) id: Int64")).contains("optional string key"));
    }

    // --- validate: unknown annotation ---

    #[test]
    fn test_validate_unknown_annotation_on_fn() {
        let errors = valid("@unknownThing\nfn f() -> Nothing {}");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("unknown annotation"));
    }

    #[test]
    fn test_validate_known_inline_on_fn_ok() {
        let errors = valid("@inline\nfn f() -> Nothing {}");
        assert!(errors.is_empty(), "errors: {:?}", errors.iter().map(|e| &e.message).collect::<Vec<_>>());
    }

    #[test]
    fn test_validate_inline_on_class_err() {
        let errors = valid("@inline\nclass Foo {}");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("cannot be applied"));
    }

    #[test]
    fn test_validate_get_on_method_ok() {
        let errors = valid("class Ctrl { @GET\nfn list(@HttpContext ctx: HttpContext) -> HttpContext { return ctx } }");
        assert!(errors.is_empty(), "{:?}", errors.iter().map(|e| &e.message).collect::<Vec<_>>());
    }

    // --- validate: REST parameter binding (@PathParam/@QueryParam/@PostParam/@HttpContext) ---

    #[test]
    fn test_route_param_unannotated_err() {
        // No backward compatibility: a bare, unannotated ctx param is a hard error now.
        let errors = valid("class Ctrl { @GET\nfn list(ctx: HttpContext) -> HttpContext { return ctx } }");
        assert!(!errors.is_empty());
        assert!(errors.iter().any(|e| e.message.contains("needs exactly one of")));
    }

    #[test]
    fn test_route_param_multiple_bindings_err() {
        let errors = valid("class Ctrl { @GET\nfn list(@PathParam @QueryParam id: Int64) -> HttpContext { return HttpContext::new() } }");
        assert!(!errors.is_empty());
        assert!(errors.iter().any(|e| e.message.contains("more than one binding annotation")));
    }

    #[test]
    fn test_route_pathparam_wrong_type_err() {
        let errors = valid("class Ctrl { @GET\nfn list(@PathParam id: Ctx) -> HttpContext { return HttpContext::new() } }");
        assert!(!errors.is_empty());
        assert!(errors.iter().any(|e| e.message.contains("must be String/Int64/Int32/Bool/Float64/Float32")));
    }

    #[test]
    fn test_route_postparam_wrong_type_err() {
        // Person isn't @JsonSerializable here, so @PostParam on it is rejected.
        let errors = valid("class Person { var id: Int64 }\nclass Ctrl { @POST\nfn create(@PostParam p: Person) -> Person { return p } }");
        assert!(!errors.is_empty());
        assert!(errors.iter().any(|e| e.message.contains("must be a class marked @JsonSerializable")));
    }

    #[test]
    fn test_route_postparam_json_serializable_ok() {
        // @annotation class JsonSerializable {} stands in for the real one
        // (tinox.core.json's JsonSerializable.tnx) -- this test harness
        // parses the snippet directly with no import resolution, so a
        // custom annotation must be defined in-snippet to be "known"
        // (see test_validate_custom_annotation_usable_after_registration).
        let errors = valid("@annotation\nclass JsonSerializable {}\n@JsonSerializable\nclass Person { var id: Int64 }\nclass Ctrl { @POST\nfn create(@PostParam p: Person) -> Person { return p } }");
        assert!(errors.is_empty(), "{:?}", errors.iter().map(|e| &e.message).collect::<Vec<_>>());
    }

    #[test]
    fn test_route_return_type_not_serializable_err() {
        let errors = valid("class Ctrl { @GET\nfn list() -> Ctx { return Ctx::new() } }");
        assert!(!errors.is_empty());
        assert!(errors.iter().any(|e| e.message.contains("cannot auto-serialize return type")));
    }

    #[test]
    fn typed_response_annotation_contract() {
        for ty in ["String", "Int64", "Int32", "Bool", "Person", "List<Person>"] {
            let src = format!("@annotation class JsonSerializable {{}}\n@JsonSerializable class Person {{ var name: String }}\nclass Ctrl {{ @GET @Produces(\"application/json\") @StatusCode(201) fn get() -> Response<{ty}> {{}} }}");
            assert!(valid(&src).is_empty(), "{ty}: {:?}", valid(&src));
            let routes = proc(&src).route_entries;
            assert!(response_body_type(&routes[0].return_type).is_some());
        }
        for (annotations, params, ty, diagnostic) in [
            ("", "", "Response<Unknown>", "one JSON-serializable body type"),
            ("", "", "Response<Response<String>>", "one JSON-serializable body type"),
            ("@Produces(\"text/plain\")", "", "Response<String>", "serializes JSON"),
            ("@StatusCode(204)", "", "Response<String>", "body-bearing success status"),
            ("@StatusCode(205)", "", "Response<String>", "body-bearing success status"),
            ("@StatusCode(404)", "", "Response<String>", "body-bearing success status"),
            ("", "@HttpContext ctx: HttpContext", "Response<String>", "cannot be combined with @HttpContext"),
        ] {
            let errors = valid(&format!("class Ctrl {{ @GET {annotations} fn get({params}) -> {ty} {{}} }}"));
            assert!(errors.iter().any(|e| e.message.contains(diagnostic)), "{errors:?}");
        }
    }

    #[test]
    fn test_route_return_list_of_json_serializable_ok() {
        let errors = valid("@annotation\nclass JsonSerializable {}\n@JsonSerializable\nclass Person { var id: Int64 }\nclass Ctrl { @GET\nfn list() -> List<Person> { return [] } }");
        assert!(errors.is_empty(), "{:?}", errors.iter().map(|e| &e.message).collect::<Vec<_>>());
    }

    #[test]
    fn test_validate_get_on_function_err() {
        let errors = valid("@GET\nfn list() -> Nothing {}");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("cannot be applied"));
    }

    #[test]
    fn test_validate_path_missing_arg_err() {
        // @Path requires 1 arg
        let errors = valid("class Ctrl { @Path\nfn list() -> Nothing {} }");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("requires at least"));
    }

    #[test]
    fn test_validate_application_component_on_class_ok() {
        let errors = valid("@ApplicationComponent\nclass Svc {}");
        assert!(errors.is_empty());
    }

    #[test]
    fn test_validate_inject_on_field_ok() {
        let errors = valid("@ApplicationComponent class SomeService {} @ApplicationComponent class A { @Inject\nvar svc: SomeService }");
        assert!(errors.is_empty());
    }

    #[test]
    fn test_validate_inject_on_method_err() {
        let errors = valid("class A { @Inject\nfn doThing() -> Nothing {} }");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("cannot be applied"));
    }

    #[test]
    fn test_validate_deprecated_on_fn_ok() {
        let errors = valid("@deprecated\nfn old() -> Nothing {}");
        assert!(errors.is_empty());
    }

    #[test]
    fn test_validate_deprecated_on_class_ok() {
        let errors = valid("@deprecated\nclass OldClass {}");
        assert!(errors.is_empty());
    }

    #[test]
    fn test_validate_test_on_method_ok() {
        let errors = valid("class Suite { @Test(\"should pass\")\nfn myTest() -> Bool { return true } }");
        assert!(errors.is_empty());
    }

    #[test]
    fn test_validate_test_method_must_return_bool() {
        let errors = valid("class Suite { @Test(\"should pass\")\nfn myTest() -> Nothing {} }");
        assert!(errors.iter().any(|e| e.message.contains("must return Bool")), "{:?}", errors);
    }

    #[test]
    fn test_validate_command_on_class_ok() {
        let errors = valid("@Command(\"build\", \"build the project\")\nclass BuildCmd { fn run() -> Int64 { return 0 } }");
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn test_validate_command_needs_run() {
        let errors = valid("@Command(\"build\", \"build the project\")\nclass BuildCmd {}");
        assert!(errors.iter().any(|e| e.message.contains("needs `fn run() -> Int64`")), "{errors:?}");
    }

    #[test]
    fn test_validate_custom_annotation_class_self_valid() {
        // @annotation marks a class as custom annotation — it should be valid on itself
        let errors = valid("@annotation\nclass MyAnn {}");
        assert!(errors.is_empty());
    }

    #[test]
    fn test_validate_custom_annotation_usable_after_registration() {
        // After @annotation class MyAnn, using @MyAnn should not produce "unknown annotation"
        let errors = valid("@annotation\nclass MyAnn {}\n@MyAnn\nfn f() -> Nothing {}");
        assert!(errors.is_empty(), "{:?}", errors.iter().map(|e| &e.message).collect::<Vec<_>>());
    }

    // --- process: routes ---

    #[test]
    fn test_process_get_route() {
        let result = proc(r#"
@Path("/users")
class UserCtrl {
    @GET
    fn list() -> Nothing {}
}
"#);
        assert_eq!(result.route_entries.len(), 1);
        let r = &result.route_entries[0];
        assert_eq!(r.method, "GET");
        assert_eq!(r.path, "/users");
        assert_eq!(r.class_name, "UserCtrl");
        assert_eq!(r.method_name, "list");
    }

    #[test]
    fn test_process_post_route_with_method_path() {
        let result = proc(r#"
@Path("/api")
class Ctrl {
    @POST
    @Path("/items")
    fn create() -> Nothing {}
}
"#);
        assert_eq!(result.route_entries.len(), 1);
        assert_eq!(result.route_entries[0].method, "POST");
        assert_eq!(result.route_entries[0].path, "/api/items");
    }

    #[test]
    fn test_process_status_code() {
        let result = proc(r#"
class Ctrl {
    @POST
    @StatusCode(201)
    fn create() -> Nothing {}
}
"#);
        assert_eq!(result.route_entries[0].status_code, Some(201));
    }

    #[test]
    fn test_process_produces_consumes() {
        let result = proc(r#"
class Ctrl {
    @GET
    @Produces("application/json")
    @Consumes("application/json")
    fn get() -> Nothing {}
}
"#);
        let r = &result.route_entries[0];
        assert_eq!(r.produces.as_deref(), Some("application/json"));
        assert_eq!(r.consumes.as_deref(), Some("application/json"));
    }

    #[test]
    fn test_process_no_routes_when_no_http_annotation() {
        let result = proc("class Svc { fn doWork() -> Nothing {} }");
        assert!(result.route_entries.is_empty());
    }

    #[test]
    fn test_process_multiple_routes() {
        let result = proc(r#"
class Ctrl {
    @GET
    fn list() -> Nothing {}
    @POST
    fn create() -> Nothing {}
    @DELETE
    fn delete() -> Nothing {}
}
"#);
        assert_eq!(result.route_entries.len(), 3);
    }

    // --- process: class-level auth propagates to methods ---

    #[test]
    fn test_process_class_auth_propagates() {
        let result = proc(r#"
@Auth("bearer")
class Ctrl {
    @GET
    fn list() -> Nothing {}
}
"#);
        assert_eq!(result.route_entries[0].auth_type.as_deref(), Some("bearer"));
    }

    #[test]
    fn test_process_method_auth_overrides_class() {
        let result = proc(r#"
@Auth("bearer")
class Ctrl {
    @GET
    @Auth("basic")
    fn list() -> Nothing {}
}
"#);
        assert_eq!(result.route_entries[0].auth_type.as_deref(), Some("basic"));
    }

    // --- process: @OIDCRolesAllowed ---

    #[test]
    fn test_process_oidc_roles_allowed() {
        let result = proc(r#"
class Ctrl {
    @GET
    @OIDCRolesAllowed(["admin", "api-user"])
    fn list() -> Nothing {}
}
"#);
        assert_eq!(result.route_entries[0].oidc_roles, vec!["admin".to_string(), "api-user".to_string()]);
    }

    #[test]
    fn test_process_no_oidc_roles_allowed_is_empty() {
        let result = proc(r#"
class Ctrl {
    @GET
    fn list() -> Nothing {}
}
"#);
        assert!(result.route_entries[0].oidc_roles.is_empty());
    }

    #[test]
    fn test_validate_oidc_roles_allowed_on_class_err() {
        let errors = valid(r#"@OIDCRolesAllowed(["admin"])
class Ctrl {}"#);
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("cannot be applied"));
    }

    // --- process: inline ---

    #[test]
    fn test_process_inline_function() {
        let result = proc("@inline\nfn fast() -> Nothing {}");
        assert!(result.inline_functions.contains("fast"));
    }

    #[test]
    fn test_process_inline_method() {
        let result = proc("class Util { @inline\nfn compute() -> Nothing {} }");
        assert!(result.inline_methods.contains(&("Util".to_string(), "compute".to_string())));
    }

    // --- process: deprecated ---

    #[test]
    fn test_process_deprecated_function_warning() {
        let result = proc("@deprecated\nfn old() -> Nothing {}");
        assert_eq!(result.deprecated_warnings.len(), 1);
        assert!(result.deprecated_warnings[0].contains("old"));
    }

    #[test]
    fn test_process_deprecated_with_message() {
        let result = proc("@deprecated(\"use newFn\")\nfn old() -> Nothing {}");
        assert!(result.deprecated_warnings[0].contains("use newFn"));
    }

    #[test]
    fn test_process_deprecated_class() {
        let result = proc("@deprecated\nclass OldClass {}");
        assert!(result.deprecated_warnings[0].contains("OldClass"));
    }

    #[test]
    fn test_process_deprecated_method() {
        let result = proc("class Svc { @deprecated\nfn oldMethod() -> Nothing {} }");
        assert!(result.deprecated_warnings[0].contains("oldMethod"));
    }

    // --- process: DI components ---

    #[test]
    fn test_process_application_component() {
        let result = proc("@ApplicationComponent\nclass Repo {}");
        assert_eq!(result.di_components.len(), 1);
        assert_eq!(result.di_components[0].scope, DiScope::Application);
        assert_eq!(result.di_components[0].class_name, "Repo");
    }

    #[test]
    fn test_process_startup_component() {
        let result = proc("@Startup\nclass Initializer {}");
        assert_eq!(result.di_components[0].scope, DiScope::Startup);
    }

    #[test]
    fn test_process_http_request_scoped() {
        let result = proc("@HttpRequestScoped\nclass Handler {}");
        assert_eq!(result.di_components[0].scope, DiScope::HttpRequest);
    }

    #[test]
    fn test_process_inject_fields_collected() {
        let result = proc(r#"
@ApplicationComponent
class UserService {
    @Inject
    var repo: UserRepository
}
"#);
        let comp = &result.di_components[0];
        assert_eq!(comp.inject_fields.len(), 1);
        assert_eq!(comp.inject_fields[0].field_name, "repo");
        assert_eq!(comp.inject_fields[0].field_type, "UserRepository");
    }

    // --- process: @Log ---

    #[test]
    fn test_process_log_class() {
        let result = proc("@Log\nclass MyService {}");
        assert!(result.log_classes.contains("MyService"));
    }

    // --- process: @Sensitive / @Masked ---

    #[test]
    fn test_process_sensitive_field() {
        let result = proc(r#"
class User {
    var name: String
    @Sensitive
    var password: String
}
"#);
        assert_eq!(result.sensitive_fields.len(), 1);
        assert_eq!(result.sensitive_fields[0].class_name, "User");
        assert_eq!(result.sensitive_fields[0].field_name, "password");
        assert!(result.masked_fields.is_empty());
    }

    #[test]
    fn test_process_masked_field() {
        let result = proc(r#"
class User {
    var name: String
    @Masked
    var email: String
}
"#);
        assert_eq!(result.masked_fields.len(), 1);
        assert_eq!(result.masked_fields[0].class_name, "User");
        assert_eq!(result.masked_fields[0].field_name, "email");
        assert!(result.sensitive_fields.is_empty());
    }

    #[test]
    fn test_process_sensitive_and_masked_fields() {
        let result = proc(r#"
class Payment {
    var amount: Int64
    @Sensitive
    var cardNumber: String
    @Masked
    var email: String
}
"#);
        assert_eq!(result.sensitive_fields.len(), 1);
        assert_eq!(result.sensitive_fields[0].field_name, "cardNumber");
        assert_eq!(result.masked_fields.len(), 1);
        assert_eq!(result.masked_fields[0].field_name, "email");
    }

    #[test]
    fn test_sensitive_only_on_fields() {
        let errors = valid(r#"
@Sensitive
class Bad {}
"#);
        assert!(!errors.is_empty(), "@Sensitive should not be valid on a class");
    }

    #[test]
    fn test_masked_only_on_fields() {
        let errors = valid(r#"
@Masked
class Bad {}
"#);
        assert!(!errors.is_empty(), "@Masked should not be valid on a class");
    }

    // --- process: @DoNotSerialize ---

    #[test]
    fn test_process_do_not_serialize_field() {
        let result = proc(r#"
class User {
    var name: String
    @DoNotSerialize
    var internalToken: String
}
"#);
        assert_eq!(result.do_not_serialize_fields.len(), 1);
        assert_eq!(result.do_not_serialize_fields[0].class_name, "User");
        assert_eq!(result.do_not_serialize_fields[0].field_name, "internalToken");
        assert!(result.sensitive_fields.is_empty());
        assert!(result.masked_fields.is_empty());
    }

    #[test]
    fn test_process_multiple_do_not_serialize_fields() {
        let result = proc(r#"
class Order {
    var id: Int64
    @DoNotSerialize
    var internalRef: String
    @DoNotSerialize
    var debugInfo: String
}
"#);
        assert_eq!(result.do_not_serialize_fields.len(), 2);
        let names: Vec<&str> = result.do_not_serialize_fields.iter().map(|f| f.field_name.as_str()).collect();
        assert!(names.contains(&"internalRef"));
        assert!(names.contains(&"debugInfo"));
    }

    #[test]
    fn test_do_not_serialize_only_on_fields() {
        let errors = valid(r#"
@DoNotSerialize
class Bad {}
"#);
        assert!(!errors.is_empty(), "@DoNotSerialize should not be valid on a class");
    }

    #[test]
    fn test_do_not_serialize_not_valid_on_method() {
        let errors = valid(r#"
class Foo {
    @DoNotSerialize
    fn bar() -> Nothing {}
}
"#);
        assert!(!errors.is_empty(), "@DoNotSerialize should not be valid on a method");
    }

    #[test]
    fn test_do_not_serialize_combined_with_sensitive() {
        let result = proc(r#"
class Payment {
    var amount: Int64
    @Sensitive
    var cardNumber: String
    @DoNotSerialize
    var internalId: String
}
"#);
        assert_eq!(result.sensitive_fields.len(), 1);
        assert_eq!(result.sensitive_fields[0].field_name, "cardNumber");
        assert_eq!(result.do_not_serialize_fields.len(), 1);
        assert_eq!(result.do_not_serialize_fields[0].field_name, "internalId");
    }

    #[test]
    fn test_do_not_serialize_multiple_classes() {
        let result = proc(r#"
class User {
    var name: String
    @DoNotSerialize
    var sessionToken: String
}
class Product {
    var title: String
    @DoNotSerialize
    var warehouseCode: String
}
"#);
        assert_eq!(result.do_not_serialize_fields.len(), 2);
        let user_fields: Vec<&str> = result.do_not_serialize_fields.iter()
            .filter(|f| f.class_name == "User")
            .map(|f| f.field_name.as_str())
            .collect();
        assert_eq!(user_fields, vec!["sessionToken"]);
        let product_fields: Vec<&str> = result.do_not_serialize_fields.iter()
            .filter(|f| f.class_name == "Product")
            .map(|f| f.field_name.as_str())
            .collect();
        assert_eq!(product_fields, vec!["warehouseCode"]);
    }

    #[test]
    fn test_json_serializable_class_collected() {
        let result = proc(r#"
@annotation
class JsonSerializable {}
@JsonSerializable
class User {
    var id: Int64
    var name: String
}
"#);
        assert!(result.json_serializable_classes.contains(&"User".to_string()));
    }

    #[test]
    fn test_json_serializable_with_do_not_serialize() {
        let result = proc(r#"
@annotation
class JsonSerializable {}
@JsonSerializable
class Product {
    var id: Int64
    var name: String
    @DoNotSerialize
    var internalCode: String
}
"#);
        assert!(result.json_serializable_classes.contains(&"Product".to_string()));
        assert_eq!(result.do_not_serialize_fields.len(), 1);
        assert_eq!(result.do_not_serialize_fields[0].field_name, "internalCode");
    }

    #[test]
    fn test_non_json_serializable_class_not_collected() {
        let result = proc(r#"
class Plain {
    var x: Int64
}
"#);
        assert!(result.json_serializable_classes.is_empty());
    }

    // --- process: @Config ---

    #[test]
    fn test_process_config_field() {
        let result = proc(r#"
class App {
    @Config("server.port")
    var port: Int64
}
"#);
        assert_eq!(result.config_fields.len(), 1);
        assert_eq!(result.config_fields[0].field_name, "port");
        assert_eq!(result.config_fields[0].config_key, "server.port");
    }

    // --- process: @Test ---

    #[test]
    fn test_process_test_entries() {
        let result = proc(r#"
class MyTests {
    @Test("should add correctly")
    fn testAdd() -> Nothing {}
    @Test("should subtract")
    fn testSub() -> Nothing {}
}
"#);
        assert_eq!(result.test_entries.len(), 2);
        assert_eq!(result.test_entries[0].class_name, "MyTests");
        assert_eq!(result.test_entries[0].description, "should add correctly");
        assert_eq!(result.test_entries[1].method_name, "testSub");
    }

    #[test]
    fn test_process_test_uses_method_name_when_no_description() {
        let result = proc("class T { @Test\nfn myTest() -> Nothing {} }");
        assert_eq!(result.test_entries[0].description, "myTest");
    }

    // --- process: @Command / @Option / @Argument ---

    #[test]
    fn test_process_command_basic() {
        let result = proc("@Command(\"build\", \"build the project\")\nclass BuildCmd {}");
        assert_eq!(result.cli_commands.len(), 1);
        let cmd = &result.cli_commands[0];
        assert_eq!(cmd.cmd_name, "build");
        assert_eq!(cmd.description, "build the project");
        assert!(cmd.version.is_none());
    }

    #[test]
    fn test_process_command_with_version() {
        let result = proc("@Command(\"app\", \"desc\", \"1.0.0\")\nclass App {}");
        assert_eq!(result.cli_commands[0].version.as_deref(), Some("1.0.0"));
    }

    #[test]
    fn test_process_command_with_options() {
        let result = proc(r#"
@Command("greet", "greet someone")
class GreetCmd {
    @Option("--name,-n", "recipient name")
    var name: String
}
"#);
        let cmd = &result.cli_commands[0];
        assert_eq!(cmd.options.len(), 1);
        assert_eq!(cmd.options[0].field_name, "name");
        assert!(cmd.options[0].names.contains(&"--name".to_string()));
        assert!(cmd.options[0].names.contains(&"-n".to_string()));
    }

    #[test]
    fn test_process_command_with_required_option() {
        let result = proc(r#"
@Command("run", "run it")
class RunCmd {
    @Option("--file,-f", "file path", true)
    var file: String
}
"#);
        assert!(result.cli_commands[0].options[0].required);
    }

    #[test]
    fn test_process_command_with_argument() {
        let result = proc(r#"
@Command("convert", "convert file")
class ConvertCmd {
    @Argument(0, "input file")
    var input: String
}
"#);
        let cmd = &result.cli_commands[0];
        assert_eq!(cmd.arguments.len(), 1);
        assert_eq!(cmd.arguments[0].index, 0);
        assert_eq!(cmd.arguments[0].field_name, "input");
    }

    // --- process: namespace ---

    #[test]
    fn test_process_annotations_in_namespace() {
        let result = proc(r#"
namespace web {
    class Ctrl {
        @GET
        fn list() -> Nothing {}
    }
}
"#);
        assert_eq!(result.route_entries.len(), 1);
        assert_eq!(result.route_entries[0].method, "GET");
    }

    // --- process: @WebsocketEndpoint / @OnOpen / @OnMessage / @OnClose ---

    #[test]
    fn test_process_ws_endpoint_full() {
        let result = proc(r#"
@WebsocketEndpoint("/echo", 8790)
class EchoEndpoint {
    @OnOpen
    fn onOpen(conn: Int64) -> Nothing {}
    @OnMessage
    fn onMessage(conn: Int64, msg: String) -> Nothing {}
    @OnClose
    fn onClose(conn: Int64) -> Nothing {}
}
"#);
        assert_eq!(result.ws_endpoints.len(), 1);
        let ep = &result.ws_endpoints[0];
        assert_eq!(ep.class_name, "EchoEndpoint");
        assert_eq!(ep.path, "/echo");
        assert_eq!(ep.port, Some(8790));
        assert_eq!(ep.on_open.as_deref(), Some("onOpen"));
        assert_eq!(ep.on_message.as_deref(), Some("onMessage"));
        assert_eq!(ep.on_close.as_deref(), Some("onClose"));
    }

    #[test]
    fn test_process_ws_endpoint_default_port() {
        let result = proc("@WebsocketEndpoint(\"/chat\")\nclass ChatEndpoint { @OnMessage\nfn handle(conn: Int64, msg: String) -> Nothing {} }");
        assert_eq!(result.ws_endpoints[0].port, None);
    }

    #[test]
    fn test_process_ws_endpoint_only_on_message() {
        let result = proc(r#"
@WebsocketEndpoint("/chat")
class ChatEndpoint {
    @OnMessage
    fn handle(conn: Int64, msg: String) -> Nothing {}
}
"#);
        let ep = &result.ws_endpoints[0];
        assert!(ep.on_open.is_none());
        assert_eq!(ep.on_message.as_deref(), Some("handle"));
        assert!(ep.on_close.is_none());
    }

    #[test]
    fn test_process_no_ws_endpoint_without_annotation() {
        let result = proc("class Plain { fn onMessage(conn: Int64, msg: String) -> Nothing {} }");
        assert!(result.ws_endpoints.is_empty());
    }

    #[test]
    fn test_process_http3_rest_controller_full() {
        let result = proc(r#"
@Http3RestController(8843, "cert.pem", "key.pem")
class TaskController {
    @GET
    @Path("/tasks")
    fn listTasks(ctx: HttpContext) -> Nothing {}
}
"#);
        assert_eq!(result.http3_rest_controllers.len(), 1);
        let c = &result.http3_rest_controllers[0];
        assert_eq!(c.class_name, "TaskController");
        assert_eq!(c.port, 8843);
        assert_eq!(c.cert_path, "cert.pem");
        assert_eq!(c.key_path, "key.pem");
        // Method-level @GET/@Path collection is unaffected by the new
        // class annotation -- same route_entries as plain TCP REST.
        assert_eq!(result.route_entries.len(), 1);
        assert_eq!(result.route_entries[0].path, "/tasks");
    }

    #[test]
    fn test_process_no_http3_rest_controller_without_annotation() {
        let result = proc("class Plain { @GET\n@Path(\"/x\")\nfn f(ctx: HttpContext) -> Nothing {} }");
        assert!(result.http3_rest_controllers.is_empty());
    }

    #[test]
    fn test_validate_http3_rest_controller_on_class_ok() {
        let errors = valid("@Http3RestController(8843, \"cert.pem\", \"key.pem\")\nclass C {}");
        assert!(errors.is_empty(), "{:?}", errors.iter().map(|e| &e.message).collect::<Vec<_>>());
    }

    #[test]
    fn test_validate_http3_rest_controller_missing_args_err() {
        let errors = valid("@Http3RestController(8843)\nclass C {}");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("requires at least"));
    }

    #[test]
    fn test_validate_server_endpoint_on_class_ok() {
        let errors = valid("@WebsocketEndpoint(\"/x\")\nclass E {}");
        assert!(errors.is_empty(), "{:?}", errors.iter().map(|e| &e.message).collect::<Vec<_>>());
    }

    #[test]
    fn test_validate_server_endpoint_missing_arg_err() {
        let errors = valid("@WebsocketEndpoint\nclass E {}");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("requires at least"));
    }

    #[test]
    fn test_validate_on_message_on_function_err() {
        let errors = valid("@OnMessage\nfn f() -> Nothing {}");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("cannot be applied"));
    }

    // --- custom annotation ---

    #[test]
    fn test_process_custom_annotation_registered() {
        let result = proc("@annotation\nclass MyAnn {}");
        assert!(result.custom_annotation_names.contains(&"MyAnn".to_string()));
    }

    // --- @Transactional ---

    #[test]
    fn test_process_transactional_on_method() {
        let result = proc(r#"
class Svc {
    @Transactional
    fn transfer() -> Nothing {}
    fn readOnly() -> Nothing {}
}
"#);
        assert!(result.transactional_methods.contains_key(&("Svc".to_string(), "transfer".to_string())));
        assert!(!result.transactional_methods.contains_key(&("Svc".to_string(), "readOnly".to_string())));
    }

    #[test]
    fn test_process_transactional_on_class_applies_to_every_method() {
        let result = proc(r#"
@Transactional
class Svc {
    fn a() -> Nothing {}
    fn b() -> Nothing {}
}
"#);
        assert!(result.transactional_methods.contains_key(&("Svc".to_string(), "a".to_string())));
        assert!(result.transactional_methods.contains_key(&("Svc".to_string(), "b".to_string())));
    }

    #[test]
    fn test_process_transactional_propagation_modes_and_method_override() {
        let result = proc(r#"
@Transactional("NESTED")
class Svc {
    fn a() -> Nothing {}
    @Transactional("REQUIRES_NEW")
    fn b() -> Nothing {}
    @Transactional
    fn c() -> Nothing {}
}
"#);
        let mode = |m: &str| result.transactional_methods[&("Svc".to_string(), m.to_string())];
        assert_eq!(mode("a"), 1);
        assert_eq!(mode("b"), 2);
        assert_eq!(mode("c"), 0);
    }

    #[test]
    fn test_validate_transactional_rejects_unknown_propagation() {
        let errors = valid("class Svc { @Transactional(\"SOMETIMES\")\n fn a() -> Nothing {} }");
        assert!(errors.iter().any(|e| e.message.contains("propagation")), "{errors:?}");
        let errors = valid("class Svc { @Transactional(\"NESTED\")\n fn a() -> Nothing {} }");
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn test_validate_composite_id_rejects_generated_value() {
        let ok = valid("@Entity\n@Table(\"m\")\nclass M { @Id\nvar a: Int64\n@Id\nvar b: Int64 }");
        assert!(ok.is_empty(), "{ok:?}");
        let bad = valid("@Entity\n@Table(\"m\")\nclass M { @Id\n@GeneratedValue\nvar a: Int64\n@Id\nvar b: Int64 }");
        assert!(bad.iter().any(|e| e.message.contains("composite @Id")), "{bad:?}");
    }

    #[test]
    fn test_validate_scheduled_requires_cron_and_plain_method() {
        let ok = valid("class J { @Scheduled(\"*/5 * * * *\")\nfn run() -> Nothing {} }");
        assert!(ok.is_empty(), "{ok:?}");
        let fields = valid("class J { @Scheduled(\"* * * *\")\nfn run() -> Nothing {} }");
        assert!(fields.iter().any(|e| e.message.contains("five fields")), "{fields:?}");
        let args = valid("class J { @Scheduled(\"* * * * *\")\nfn run(x: Int64) -> Nothing {} }");
        assert!(args.iter().any(|e| e.message.contains("no parameters")), "{args:?}");
        let ret = valid("class J { @Scheduled(\"* * * * *\")\nfn run() -> Int64 { return 1 } }");
        assert!(ret.iter().any(|e| e.message.contains("return Nothing")), "{ret:?}");
    }

    #[test]
    fn test_validate_message_failure_policy() {
        let ok = valid("@Amqp091Consumer(\"h\", 5672, \"/\", \"u\", \"p\", \"q\")\nclass C { @OnMessage\n@MessageFailure(3, 100, \"q.dlq\")\nfn m(msg: AmqpMessage091) -> Nothing {} }");
        assert!(ok.is_empty(), "{ok:?}");
        let elsewhere = valid("class C { @MessageFailure(3, 100)\nfn m() -> Nothing {} }");
        assert!(elsewhere.iter().any(|e| e.message.contains("belongs on the @OnMessage")), "{elsewhere:?}");
        let bounds = valid("@Amqp091Consumer(\"h\", 5672, \"/\", \"u\", \"p\", \"q\")\nclass C { @OnMessage\n@MessageFailure(0, 100)\nfn m(msg: AmqpMessage091) -> Nothing {} }");
        assert!(bounds.iter().any(|e| e.message.contains("maxAttempts")), "{bounds:?}");
        let backoff = valid("@Amqp091Consumer(\"h\", 5672, \"/\", \"u\", \"p\", \"q\")\nclass C { @OnMessage\n@MessageFailure(2, 70000)\nfn m(msg: AmqpMessage091) -> Nothing {} }");
        assert!(backoff.iter().any(|e| e.message.contains("backoffMs")), "{backoff:?}");
    }

    #[test]
    fn test_validate_ws_endpoint_callbacks() {
        let header = "@WebsocketEndpoint(\"/ws\", 9001)\nclass E {";
        let ok = valid(&format!("{header} @OnOpen\nfn o(conn: Int64) -> Nothing {{}}\n@OnMessage\nfn m(conn: Int64, msg: String) -> Nothing {{}}\n@OnClose\nfn c(conn: Int64) -> Nothing {{}} }}"));
        assert!(ok.is_empty(), "{ok:?}");
        let message_only = valid(&format!("{header} @OnMessage\nfn m(conn: Int64, msg: String) -> Nothing {{}} }}"));
        assert!(message_only.is_empty(), "{message_only:?}");
        for (kind, wrong) in [
            ("OnMessage", "fn m(msg: String) -> Nothing {}"),
            ("OnMessage", "fn m(conn: Int64, msg: Int64) -> Nothing {}"),
            ("OnMessage", "fn m(conn: Int64, msg: String) -> String { return msg }"),
            ("OnOpen", "fn m() -> Nothing {}"),
            ("OnOpen", "fnc m(conn: Int64) -> Nothing {}"),
            ("OnClose", "fn m(conn: Int32) -> Nothing {}"),
        ] {
            let errors = valid(&format!("{header} @{kind}\n{wrong} }}"));
            assert!(errors.iter().any(|e| e.message.contains(&format!("@{kind} method 'E.m'"))), "{wrong}: {errors:?}");
        }
        let twice = valid(&format!("{header} @OnOpen\nfn a(conn: Int64) -> Nothing {{}}\n@OnOpen\nfn b(conn: Int64) -> Nothing {{}} }}"));
        assert!(twice.iter().any(|e| e.message.contains("more than one @OnOpen")), "{twice:?}");
    }

    #[test]
    fn test_validate_amqp_consumer_callback() {
        let ok10 = valid("@Amqp10Consumer(\"h\", 5672, \"u\", \"p\", \"/q\")\nclass C { @OnMessage\nfn m(msg: Amqp10Message) -> Nothing {} }");
        assert!(ok10.is_empty(), "{ok10:?}");
        for (header, wrong) in [
            ("@Amqp10Consumer(\"h\", 5672, \"u\", \"p\", \"/q\")", "fn m(msg: String) -> Nothing {}"),
            ("@Amqp10Consumer(\"h\", 5672, \"u\", \"p\", \"/q\")", "fn m(msg: AmqpMessage091) -> Nothing {}"),
            ("@Amqp10Consumer(\"h\", 5672, \"u\", \"p\", \"/q\")", "fn m(msg: Amqp10Message) -> Int64 { return 0 }"),
            ("@Amqp10Consumer(\"h\", 5672, \"u\", \"p\", \"/q\")", "fn m(msg: Amqp10Message, n: Int64) -> Nothing {}"),
            ("@Amqp091Consumer(\"h\", 5672, \"/\", \"u\", \"p\", \"q\")", "fnc m(msg: AmqpMessage091) -> Nothing {}"),
            ("@Amqp091Consumer(\"h\", 5672, \"/\", \"u\", \"p\", \"q\")", "fn m() -> Nothing {}"),
        ] {
            let errors = valid(&format!("{header}\nclass C {{ @OnMessage\n{wrong} }}"));
            assert!(errors.iter().any(|e| e.message.contains("@OnMessage method 'C.m'")), "{wrong}: {errors:?}");
        }
        let missing = valid("@Amqp091Consumer(\"h\", 5672, \"/\", \"u\", \"p\", \"q\")\nclass C { fn m(msg: AmqpMessage091) -> Nothing {} }");
        assert!(missing.iter().any(|e| e.message.contains("needs exactly one @OnMessage")), "{missing:?}");
        let twice = valid("@Amqp10Consumer(\"h\", 5672, \"u\", \"p\", \"/q\")\nclass C { @OnMessage\nfn a(msg: Amqp10Message) -> Nothing {}\n@OnMessage\nfn b(msg: Amqp10Message) -> Nothing {} }");
        assert!(twice.iter().any(|e| e.message.contains("more than one @OnMessage")), "{twice:?}");
    }

    #[test]
    fn test_validate_cacheable_and_evict() {
        let ok = valid("class C { @Cacheable(60, 10)\nfn a(x: String, n: Int64) -> Bool { return true } }");
        assert!(ok.is_empty(), "{ok:?}");
        let ttl = valid("class C { @Cacheable(0, 10)\nfn a() -> Int64 { return 1 } }");
        assert!(ttl.iter().any(|e| e.message.contains("ttlSeconds")), "{ttl:?}");
        let cap = valid("class C { @Cacheable(5, 0)\nfn a() -> Int64 { return 1 } }");
        assert!(cap.iter().any(|e| e.message.contains("maxEntries")), "{cap:?}");
        let ty = valid("class C { @Cacheable(5, 5)\nfn a(x: List<Int64>) -> Int64 { return 1 } }");
        assert!(ty.iter().any(|e| e.message.contains("String, Int64, Int32 or Bool")), "{ty:?}");
        let both = valid("class C { @Cacheable(5, 5)\n@CacheEvict(\"C.a\")\nfn a() -> Int64 { return 1 } }");
        assert!(both.iter().any(|e| e.message.contains("both @Cacheable and @CacheEvict")), "{both:?}");
        let name = valid("class C { @CacheEvict(\"nodot\")\nfn a() -> Nothing {} }");
        assert!(name.iter().any(|e| e.message.contains("Class.method")), "{name:?}");
    }

    #[test]
    fn test_cache_errors_names_must_exist() {
        let src = "class C { @Cacheable(5, 5)\nfn a() -> Int64 { return 1 }\n@CacheEvict(\"C.a\", \"C.zzz\")\nfn b() -> Nothing {} }";
        let errors = cache_errors(&parse(src).decls);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].1.contains("C.zzz"), "{errors:?}");
    }

    #[test]
    fn test_validate_outbox_dispatcher_args() {
        let ok = valid("@OutboxDispatcher(\"h\", 5672, \"/\", \"u\", \"p\", 3, 100)\nclass R { }");
        assert!(ok.is_empty(), "{ok:?}");
        let attempts = valid("@OutboxDispatcher(\"h\", 5672, \"/\", \"u\", \"p\", 0, 100)\nclass R { }");
        assert!(attempts.iter().any(|e| e.message.contains("maxAttempts")), "{attempts:?}");
        let backoff = valid("@OutboxDispatcher(\"h\", 5672, \"/\", \"u\", \"p\", 3, 99999)\nclass R { }");
        assert!(backoff.iter().any(|e| e.message.contains("backoffMs")), "{backoff:?}");
        let shape = valid("@OutboxDispatcher(\"h\", \"x\", \"/\", \"u\", \"p\", 3, 100)\nclass R { }");
        assert!(shape.iter().any(|e| e.message.contains("takes literals")), "{shape:?}");
    }

    #[test]
    fn test_validate_multipart_param_type() {
        let ok = valid("class MultipartResult { var ok: Bool }\nclass Ctrl { @POST(\"/u\")\nfn up(@MultipartParam form: MultipartResult) -> String { return \"x\" } }");
        assert!(ok.is_empty(), "{ok:?}");
        let bad = valid("class Ctrl { @POST(\"/u\")\nfn up(@MultipartParam form: String) -> String { return \"x\" } }");
        assert!(bad.iter().any(|e| e.message.contains("must be of type MultipartResult")), "{bad:?}");
    }

    #[test]
    fn test_validate_transactional_on_class_ok() {
        let errors = valid("@Transactional\nclass Svc { fn a() -> Nothing {} }");
        assert!(errors.is_empty());
    }

    #[test]
    fn test_validate_transactional_on_function_err() {
        let errors = valid("@Transactional\nfn f() -> Nothing {}");
        assert!(!errors.is_empty());
        assert!(errors[0].message.contains("cannot be applied"));
    }
}
