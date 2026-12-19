//! End-to-end tests against a local mock HTTP server.
//!
//! Nothing here touches the real network: a tiny HTTP/1.1 server answers
//! Chat Completions and model-list requests so the complete streaming, tool,
//! approval, compaction, retry, session, and CLI paths can be verified.

mod support {
    use std::collections::{HashMap, VecDeque};
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use serde_json::Value;

    #[derive(Clone, Debug)]
    pub struct RecordedRequest {
        pub method: String,
        pub path: String,
        pub headers: HashMap<String, String>,
        pub body: Vec<u8>,
    }

    impl RecordedRequest {
        pub fn json(&self) -> Value {
            serde_json::from_slice(&self.body).expect("request body is JSON")
        }
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .get(&name.to_ascii_lowercase())
                .map(String::as_str)
        }
    }

    #[derive(Clone, Debug)]
    pub struct MockResponse {
        pub status: u16,
        pub content_type: String,
        pub headers: Vec<(String, String)>,
        pub chunks: Vec<Vec<u8>>,
        pub delays_ms: Vec<u64>,
    }

    impl MockResponse {
        pub fn json(status: u16, value: Value) -> Self {
            Self {
                status,
                content_type: "application/json".to_owned(),
                headers: Vec::new(),
                chunks: vec![serde_json::to_vec(&value).unwrap()],
                delays_ms: Vec::new(),
            }
        }

        pub fn sse(frames: &[Value], done: bool) -> Self {
            let mut body = String::new();
            for frame in frames {
                body.push_str("data: ");
                body.push_str(&serde_json::to_string(frame).unwrap());
                body.push_str("\n\n");
            }
            if done {
                body.push_str("data: [DONE]\n\n");
            }
            Self {
                status: 200,
                content_type: "text/event-stream".to_owned(),
                headers: vec![("Cache-Control".to_owned(), "no-cache".to_owned())],
                chunks: vec![body.into_bytes()],
                delays_ms: Vec::new(),
            }
        }

        /// SSE split across several network chunks with delays (for
        /// cancellation and incremental tests).
        pub fn sse_chunks(chunks: Vec<(String, u64)>, done: bool) -> Self {
            let mut all = Vec::new();
            let mut delays = Vec::new();
            for (body, delay) in chunks {
                all.push(body.into_bytes());
                delays.push(delay);
            }
            if done {
                all.push(b"data: [DONE]\n\n".to_vec());
                delays.push(0);
            }
            Self {
                status: 200,
                content_type: "text/event-stream".to_owned(),
                headers: Vec::new(),
                chunks: all,
                delays_ms: delays,
            }
        }

        pub fn header(mut self, name: &str, value: &str) -> Self {
            self.headers.push((name.to_owned(), value.to_owned()));
            self
        }
    }

    pub type Handler = Arc<dyn Fn(&RecordedRequest, usize) -> MockResponse + Send + Sync>;

    pub struct MockServer {
        addr: SocketAddr,
        requests: Arc<Mutex<Vec<RecordedRequest>>>,
        shutdown: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
        _handler: Handler,
    }

    impl MockServer {
        pub fn new(handler: Handler) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
            listener
                .set_nonblocking(true)
                .expect("nonblocking listener");
            let addr = listener.local_addr().unwrap();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let shutdown = Arc::new(AtomicBool::new(false));
            let reqs = Arc::clone(&requests);
            let stop = Arc::clone(&shutdown);
            let handler_clone = Arc::clone(&handler);
            let thread = std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let reqs = Arc::clone(&reqs);
                            let handler = Arc::clone(&handler_clone);
                            std::thread::spawn(move || {
                                let _ = handle_connection(stream, reqs, handler);
                            });
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                addr,
                requests,
                shutdown,
                thread: Some(thread),
                _handler: handler,
            }
        }

        pub fn sequence(responses: Vec<MockResponse>) -> Self {
            let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
            Self::new(Arc::new(move |_request, _index| {
                queue
                    .lock()
                    .ok()
                    .and_then(|mut queue| queue.pop_front())
                    .unwrap_or_else(|| {
                        MockResponse::json(
                            500,
                            serde_json::json!({"error": {"message": "mock server ran out of scripted responses"}}),
                        )
                    })
            }))
        }

        /// Base URL for DeepSeek-style APIs: `http://127.0.0.1:PORT/v1`.
        pub fn v1_base(&self) -> String {
            format!("http://{}/v1", self.addr)
        }

        /// Origin URL: `http://127.0.0.1:PORT`.
        pub fn origin(&self) -> String {
            format!("http://{}", self.addr)
        }

        pub fn requests(&self) -> Vec<RecordedRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Relaxed);
            let _ = TcpStream::connect(self.addr);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    fn handle_connection(
        mut stream: TcpStream,
        requests: Arc<Mutex<Vec<RecordedRequest>>>,
        handler: Handler,
    ) -> std::io::Result<()> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut raw = Vec::new();
        let mut buffer = [0u8; 4096];
        let header_end;
        loop {
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                return Ok(());
            }
            raw.extend_from_slice(&buffer[..read]);
            if let Some(position) = find_header_end(&raw) {
                header_end = position + 4;
                break;
            }
            if raw.len() > 1024 * 1024 {
                return Ok(());
            }
        }
        let head = String::from_utf8_lossy(&raw[..header_end - 4]).into_owned();
        let mut lines = head.lines();
        let request_line = lines.next().unwrap_or("");
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_owned();
        let target = parts.next().unwrap_or("/").to_owned();
        let path = target.split('?').next().unwrap_or("/").to_owned();
        let mut headers = HashMap::new();
        for line in lines {
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
            }
        }
        let content_length: usize = headers
            .get("content-length")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let mut body = raw[header_end..].to_vec();
        while body.len() < content_length {
            let read = stream.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buffer[..read]);
        }
        body.truncate(content_length);
        let request = RecordedRequest {
            method,
            path,
            headers,
            body,
        };
        let index = {
            let mut requests = requests.lock().unwrap();
            requests.push(request.clone());
            requests.len() - 1
        };
        let response = handler(&request, index);
        let total: usize = response.chunks.iter().map(Vec::len).sum();
        let reason = match response.status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            402 => "Payment Required",
            403 => "Forbidden",
            404 => "Not Found",
            429 => "Too Many Requests",
            500 => "Internal Server Error",
            503 => "Service Unavailable",
            _ => "Status",
        };
        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
            response.status, reason, response.content_type, total
        );
        for (name, value) in &response.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.flush()?;
        for (i, chunk) in response.chunks.iter().enumerate() {
            let delay = response.delays_ms.get(i).copied().unwrap_or(0);
            if delay > 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            if stream.write_all(chunk).is_err() {
                break;
            }
            let _ = stream.flush();
        }
        Ok(())
    }

    fn find_header_end(data: &[u8]) -> Option<usize> {
        data.windows(4).position(|window| window == b"\r\n\r\n")
    }

    /// Build a standard SSE chunk object for a Chat Completions delta.
    pub fn delta_chunk(delta: Value, finish_reason: Option<&str>) -> Value {
        serde_json::json!({
            "id": "chatcmpl-mock",
            "object": "chat.completion.chunk",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}]
        })
    }

    pub fn usage_chunk(usage: Value) -> Value {
        serde_json::json!({
            "id": "chatcmpl-mock",
            "object": "chat.completion.chunk",
            "choices": [],
            "usage": usage
        })
    }
}

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aster::agent::{
    auto_approver, deny_approver, spawn_turn, AgentEvent, ApprovalDecision, Approver,
    ToolViewStatus, TurnKind, TurnOutcome, TurnRequest,
};
use aster::api::ChatMessage;
use aster::auth::AuthStore;
use aster::config::{Config, Mode, Paths, SandboxMode};
use aster::provider::{OpenCodePlan, ProviderKind};
use aster::session::{Session, SessionStore};
use aster::tools::ApprovalRequest;
use serde_json::{json, Value};
use support::{delta_chunk, usage_chunk, MockResponse, MockServer};

fn write_key(paths: &Paths, provider: ProviderKind, key: &str) {
    AuthStore::new(&paths.auth_file)
        .set(provider, key)
        .expect("store key");
}

fn test_paths(root: &Path) -> Paths {
    Paths::from_root(root.join("home"))
}

fn test_workspace(root: &Path) -> PathBuf {
    let ws = root.join("workspace");
    fs::create_dir_all(&ws).unwrap();
    fs::canonicalize(ws).unwrap()
}

fn deepseek_config(server: &MockServer) -> Config {
    Config {
        provider: ProviderKind::DeepSeek,
        model: "deepseek-flash".to_owned(),
        deepseek_base_url: server.v1_base(),
        mode: Mode::Build,
        max_retries: 0,
        sandbox: SandboxMode::Off,
        ..Config::default()
    }
}

struct TurnReport {
    session: Session,
    outcome: TurnOutcome,
    error: Option<String>,
    deltas: String,
    tool_events: Vec<(String, String, ToolViewStatus, String)>,
    notices: Vec<String>,
}

fn run_turn(request: TurnRequest, approver: Approver, cancel: Arc<AtomicBool>) -> TurnReport {
    let fallback_session = request.session.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = spawn_turn(request, tx, cancel, approver);
    let mut report = TurnReport {
        session: fallback_session,
        outcome: TurnOutcome::Error,
        error: None,
        deltas: String::new(),
        tool_events: Vec::new(),
        notices: Vec::new(),
    };
    let mut finished = false;
    while let Ok(event) = rx.recv() {
        match event {
            AgentEvent::TextDelta(text) => report.deltas.push_str(&text),
            AgentEvent::ToolStarted { name, summary, .. } => {
                report
                    .tool_events
                    .push((name, summary, ToolViewStatus::Ok, "started".to_owned()));
            }
            AgentEvent::ToolFinished {
                name,
                status,
                summary,
                ..
            } => report
                .tool_events
                .push((name, summary, status, "finished".to_owned())),
            AgentEvent::Notice { text, .. } => report.notices.push(text),
            AgentEvent::Finished {
                session,
                outcome,
                error,
            } => {
                if let Some(session) = session {
                    report.session = *session;
                }
                report.outcome = outcome;
                report.error = error;
                finished = true;
                break;
            }
            _ => {}
        }
    }
    assert!(finished, "worker did not send Finished");
    handle.join().expect("worker thread");
    report
}

fn final_text_stream(text: &str, usage: Value) -> MockResponse {
    MockResponse::sse(
        &[
            delta_chunk(json!({"role": "assistant", "content": text}), None),
            delta_chunk(json!({}), Some("stop")),
            usage_chunk(usage),
        ],
        true,
    )
}

// ---------------------------------------------------------------------------
// Agent loop: DeepSeek tool calling and reasoning replay
// ---------------------------------------------------------------------------

#[test]
fn deepseek_streams_tool_call_executes_it_and_replays_reasoning_content() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-deepseek-key-1234567890",
    );
    let server = MockServer::sequence(vec![
        MockResponse::sse(
            &[
                delta_chunk(
                    json!({"role": "assistant", "reasoning_content": "I will create the file."}),
                    None,
                ),
                delta_chunk(
                    json!({"tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "write_file", "arguments": "{\"path\":\"note.txt\","}}]}),
                    None,
                ),
                delta_chunk(
                    json!({"tool_calls": [{"index": 0, "function": {"arguments": "\"content\":\"hello from aster\\n\"}"}}]}),
                    None,
                ),
                delta_chunk(json!({}), Some("tool_calls")),
                usage_chunk(
                    json!({"prompt_tokens": 100, "completion_tokens": 20, "total_tokens": 120, "prompt_cache_hit_tokens": 40, "completion_tokens_details": {"reasoning_tokens": 7}}),
                ),
            ],
            true,
        ),
        final_text_stream(
            "Created `note.txt`.",
            json!({"prompt_tokens": 150, "completion_tokens": 10, "total_tokens": 160}),
        ),
    ]);
    let config = deepseek_config(&server);
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let session_id = session.id.clone();
    let request = TurnRequest {
        config: config.clone(),
        paths: paths.clone(),
        workspace: ws.clone(),
        session,
        kind: TurnKind::Chat,
        input: Some("create note.txt".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));

    assert_eq!(
        report.outcome,
        TurnOutcome::Completed,
        "error: {:?}",
        report.error
    );
    assert!(report.deltas.contains("Created"));
    assert_eq!(report.deltas, "Created `note.txt`.");
    assert_eq!(
        fs::read_to_string(ws.join("note.txt")).unwrap(),
        "hello from aster\n"
    );

    // Session structure: user, assistant(tool call), tool, assistant(final).
    assert_eq!(report.session.messages.len(), 4);
    assert_eq!(
        report.session.messages[1].reasoning_content.as_deref(),
        Some("I will create the file.")
    );
    assert_eq!(report.session.messages[1].tool_calls[0].id, "call_1");
    assert!(report.session.messages[2].is_tool());
    assert!(report.session.messages[2]
        .content
        .as_deref()
        .unwrap()
        .contains("Created note.txt"));
    assert_eq!(
        report.session.messages[3].content.as_deref(),
        Some("Created `note.txt`.")
    );
    assert_eq!(report.session.usage.requests, 2);
    assert_eq!(report.session.usage.usage.input_tokens, 250);
    assert_eq!(report.session.usage.usage.output_tokens, 30);
    assert_eq!(report.session.usage.usage.cached_tokens, 40);
    assert_eq!(report.session.usage.usage.reasoning_tokens, 7);
    assert_eq!(report.session.last_prompt_tokens, 150);
    assert_eq!(report.session.changes.len(), 1);
    assert_eq!(report.session.changes[0].path, "note.txt");
    assert_eq!(report.session.changes[0].kind, "created");
    assert_eq!(report.session.id, session_id);

    // Saved session is loadable and private.
    let store = SessionStore::new(&paths.sessions_dir);
    let loaded = store.load(&session_id).unwrap();
    assert_eq!(loaded.messages.len(), 4);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(store.path_for(&session_id).unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Inspect the two HTTP requests.
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let first = requests[0].json();
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer sk-test-deepseek-key-1234567890")
    );
    assert!(requests[0]
        .header("user-agent")
        .unwrap()
        .starts_with("aster/"));
    assert!(requests[0].header("x-opencode-session").is_none());
    assert_eq!(first["model"], "deepseek-flash");
    assert_eq!(first["stream"], true);
    assert_eq!(first["stream_options"]["include_usage"], true);
    assert_eq!(first["tool_choice"], "auto");
    assert!(first.get("thinking").is_none());
    let tool_names: Vec<&str> = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect();
    assert!(tool_names.contains(&"write_file"));
    assert!(tool_names.contains(&"run_command"));
    assert_eq!(first["messages"][0]["role"], "system");
    assert_eq!(first["messages"][1]["role"], "user");

    let second = requests[1].json();
    let messages = second["messages"].as_array().unwrap();
    // system, user, assistant(tool call), tool
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[2]["role"], "assistant");
    assert_eq!(messages[2]["reasoning_content"], "I will create the file.");
    assert_eq!(messages[2]["tool_calls"][0]["id"], "call_1");
    assert_eq!(
        messages[2]["tool_calls"][0]["function"]["name"],
        "write_file"
    );
    assert_eq!(messages[3]["role"], "tool");
    assert_eq!(messages[3]["tool_call_id"], "call_1");
    assert!(messages[3]["content"]
        .as_str()
        .unwrap()
        .contains("Created note.txt"));
}

#[test]
fn deepseek_replays_empty_reasoning_content_for_assistant_messages_without_reasoning() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(&paths, ProviderKind::DeepSeek, "sk-test-key-1234567890");
    let server = MockServer::sequence(vec![
        final_text_stream(
            "No tools used.",
            json!({"prompt_tokens": 5, "completion_tokens": 3, "total_tokens": 8}),
        ),
        final_text_stream(
            "Second answer.",
            json!({"prompt_tokens": 9, "completion_tokens": 3, "total_tokens": 12}),
        ),
    ]);
    let config = deepseek_config(&server);
    let mut session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    session.add_user("first");
    session.add_assistant(ChatMessage::assistant(
        Some("First answer.".to_owned()),
        None,
        vec![],
    ));
    let request = TurnRequest {
        config,
        paths,
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("second".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed);
    let second = server.requests()[0].json();
    let messages = second["messages"].as_array().unwrap();
    // system, user, assistant (previous), user
    assert_eq!(messages[2]["role"], "assistant");
    assert_eq!(messages[2]["reasoning_content"], "");
}

// ---------------------------------------------------------------------------
// OpenCode gateway: headers, URL normalisation, billing metadata
// ---------------------------------------------------------------------------

#[test]
fn opencode_request_uses_session_header_and_billing_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::OpenCode,
        "oc_sk_test_1234567890abcdef",
    );
    let server = MockServer::sequence(vec![MockResponse::sse(
        &[
            delta_chunk(
                json!({"role": "assistant", "reasoning": "Let me think."}),
                None,
            ),
            delta_chunk(json!({"content": "Hi from OpenCode."}), None),
            delta_chunk(json!({}), Some("stop")),
            usage_chunk(json!({
                "prompt_tokens": 1200,
                "completion_tokens": 300,
                "total_tokens": 1500,
                "cost": 0.00412,
                "opencode": {"billing_source": "go", "list_cost": 0.00412, "allowance": 0.00412, "tokens": {"input": 1200, "output": 300}}
            })),
        ],
        true,
    )]);
    let config = Config {
        provider: ProviderKind::OpenCode,
        opencode_plan: OpenCodePlan::Go,
        model: "glm-5.3".to_owned(),
        opencode_base_url: format!("{}/inference/go", server.origin()),
        thinking: aster::config::ThinkingMode::On, // must be ignored for OpenCode
        effort: aster::config::Effort::Auto,
        mode: Mode::Build,
        max_retries: 0,
        sandbox: SandboxMode::Off,
        ..Config::default()
    };
    let mut session = Session::new(&ws, ProviderKind::OpenCode, OpenCodePlan::Go, "glm-5.3");
    // Prior DeepSeek-style reasoning must never be replayed to OpenCode.
    session.add_user("earlier");
    session.add_assistant(ChatMessage::assistant(
        Some("earlier answer".to_owned()),
        Some("old reasoning".to_owned()),
        vec![],
    ));
    let session_id = session.id.clone();
    let request = TurnRequest {
        config,
        paths: paths.clone(),
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("hello".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
    assert_eq!(report.deltas, "Hi from OpenCode.");
    assert_eq!(report.session.usage.usage.cost_usd, Some(0.00412));
    assert_eq!(
        report.session.usage.usage.billing_source.as_deref(),
        Some("go")
    );
    assert_eq!(report.session.usage.usage.allowance_usd, Some(0.00412));

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/inference/go/openai/v1/chat/completions");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer oc_sk_test_1234567890abcdef")
    );
    assert_eq!(
        requests[0].header("x-opencode-session"),
        Some(session_id.as_str())
    );
    let body = requests[0].json();
    assert_eq!(body["model"], "glm-5.3");
    assert!(body.get("thinking").is_none());
    assert!(body.get("reasoning_effort").is_none());
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[2]["role"], "assistant");
    assert!(messages[2].get("reasoning_content").is_none());

    // Model list endpoint derived from the same base URL.
    let models_server = MockServer::sequence(vec![MockResponse::json(
        200,
        json!({"object": "list", "data": [
            {"id": "glm-5.3", "name": "GLM-5.3", "type": "chat", "limit": {"context": 1_000_000}, "api": {"chat-completions": {}}, "go": {"zdr": true}},
            {"id": "jev-1.14", "type": "decision"}
        ]}),
    )]);
    let config2 = Config {
        opencode_base_url: format!("{}/inference/go", models_server.origin()),
        ..Config::default()
    };
    let endpoint = aster::provider::resolve_endpoint(
        ProviderKind::OpenCode,
        OpenCodePlan::Go,
        &config2.opencode_base_url,
    )
    .unwrap();
    let key = aster::auth::ApiKey::new("oc_sk_test_1234567890abcdef").unwrap();
    let cancel = AtomicBool::new(false);
    let models = aster::api::fetch_models(&endpoint, Some(&key), &session_id, &cancel).unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "glm-5.3");
    assert_eq!(models[0].context, Some(1_000_000));
    let recorded = models_server.requests();
    assert_eq!(recorded[0].method, "GET");
    assert_eq!(recorded[0].path, "/inference/go/v1/models");
    assert_eq!(
        recorded[0].header("x-opencode-session"),
        Some(session_id.as_str())
    );
}

// ---------------------------------------------------------------------------
// Retries, errors, incomplete streams
// ---------------------------------------------------------------------------

#[test]
fn retries_rate_limit_and_server_errors_before_output_then_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-retry-key-1234567890",
    );
    let server = MockServer::sequence(vec![
        MockResponse::json(429, json!({"error": {"message": "slow down"}}))
            .header("Retry-After", "0"),
        MockResponse::json(503, json!({"error": {"message": "overloaded"}})),
        final_text_stream(
            "Recovered.",
            json!({"prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12}),
        ),
    ]);
    let mut config = deepseek_config(&server);
    config.max_retries = 2;
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let request = TurnRequest {
        config,
        paths,
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("hello".to_owned()),
    };
    let started = std::time::Instant::now();
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
    assert_eq!(report.deltas, "Recovered.");
    assert_eq!(server.requests().len(), 3);
    assert_eq!(
        report
            .notices
            .iter()
            .filter(|notice| notice.contains("Retrying in"))
            .count(),
        2
    );
    assert!(started.elapsed() < Duration::from_secs(8));
    // Retries are recorded as a single usage entry (only the successful call).
    assert_eq!(report.session.usage.requests, 1);
}

#[test]
fn http_errors_are_actionable_and_redact_api_keys() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    let secret = "sk-test-super-secret-key-abcdef";
    write_key(&paths, ProviderKind::DeepSeek, secret);
    let server = MockServer::sequence(vec![MockResponse::json(
        401,
        json!({"error": {"message": format!("Incorrect API key provided: {secret}")}}),
    )]);
    let mut config = deepseek_config(&server);
    config.max_retries = 2; // 401 must not be retried
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let session_id = session.id.clone();
    let request = TurnRequest {
        config,
        paths: paths.clone(),
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("hello".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Error);
    let error = report.error.unwrap();
    assert!(error.contains("Authentication failed (401)"), "{error}");
    assert!(error.contains("aster auth status"), "{error}");
    assert!(
        !error.contains(secret),
        "API key leaked into error: {error}"
    );
    assert!(error.contains("[REDACTED]"), "{error}");
    assert_eq!(server.requests().len(), 1);
    // The user message is preserved but no partial assistant message is stored.
    assert_eq!(report.session.messages.len(), 1);
    assert!(report.session.messages[0].is_user());
    let _ = session_id;
}

#[test]
fn incomplete_stream_is_an_error_and_does_not_persist_partial_output() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-incomplete-key-123456",
    );
    let server = MockServer::sequence(vec![MockResponse::sse(
        &[delta_chunk(json!({"content": "partial answer"}), None)],
        false, // no finish_reason and no [DONE]
    )]);
    let config = deepseek_config(&server);
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let request = TurnRequest {
        config,
        paths,
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("hello".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Error);
    assert!(report.error.unwrap().contains("Stream ended unexpectedly"));
    assert_eq!(report.session.messages.len(), 1);
    assert!(report.session.messages[0].is_user());
}

#[test]
fn truncated_tool_call_response_is_never_executed() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-length-key-1234567890",
    );
    let server = MockServer::sequence(vec![MockResponse::sse(
        &[
            delta_chunk(
                json!({"tool_calls": [{"index": 0, "id": "call_cut", "type": "function", "function": {"name": "write_file", "arguments": "{\"path\":\"cut.txt\",\"content\":\"partial\"}"}}]}),
                None,
            ),
            delta_chunk(json!({}), Some("length")),
        ],
        true,
    )]);
    let config = deepseek_config(&server);
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let request = TurnRequest {
        config,
        paths,
        workspace: ws.clone(),
        session,
        kind: TurnKind::Chat,
        input: Some("write a file".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Error);
    assert!(report.error.unwrap().contains("output limit"));
    assert!(
        !ws.join("cut.txt").exists(),
        "truncated tool call must not run"
    );
    assert_eq!(report.session.messages.len(), 1);
}

// ---------------------------------------------------------------------------
// Approvals, read-only mode, and session-scoped approvals
// ---------------------------------------------------------------------------

#[test]
fn denied_tool_call_returns_to_model_and_does_not_touch_files() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-deny-key-1234567890",
    );
    let server = MockServer::sequence(vec![
        MockResponse::sse(
            &[
                delta_chunk(
                    json!({"tool_calls": [{"index": 0, "id": "call_denied", "type": "function", "function": {"name": "write_file", "arguments": "{\"path\":\"forbidden.txt\",\"content\":\"nope\"}"}}]}),
                    None,
                ),
                delta_chunk(json!({}), Some("tool_calls")),
            ],
            true,
        ),
        final_text_stream(
            "Understood — I won't write it.",
            json!({"prompt_tokens": 20, "completion_tokens": 8, "total_tokens": 28}),
        ),
    ]);
    let mut config = deepseek_config(&server);
    config.mode = Mode::Ask;
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let request = TurnRequest {
        config,
        paths,
        workspace: ws.clone(),
        session,
        kind: TurnKind::Chat,
        input: Some("write forbidden.txt".to_owned()),
    };
    let report = run_turn(request, deny_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
    assert!(!ws.join("forbidden.txt").exists());
    let requests = server.requests();
    let second = requests[1].json();
    let messages = second["messages"].as_array().unwrap();
    let tool_message = messages
        .iter()
        .find(|message| message["role"] == "tool")
        .unwrap();
    assert!(tool_message["content"].as_str().unwrap().contains("denied"));
    let finished: Vec<_> = report
        .tool_events
        .iter()
        .filter(|event| event.3 == "finished")
        .collect();
    assert!(finished
        .iter()
        .any(|event| event.2 == ToolViewStatus::Denied));
}

#[test]
fn allow_session_is_remembered_for_later_calls_of_the_same_tool() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-session-key-12345678",
    );
    let server = MockServer::sequence(vec![
        MockResponse::sse(
            &[
                delta_chunk(
                    json!({"tool_calls": [
                        {"index": 0, "id": "call_a", "type": "function", "function": {"name": "run_command", "arguments": "{\"command\":\"echo first\"}"}},
                        {"index": 1, "id": "call_b", "type": "function", "function": {"name": "run_command", "arguments": "{\"command\":\"echo second\"}"}}
                    ]}),
                    None,
                ),
                delta_chunk(json!({}), Some("tool_calls")),
            ],
            true,
        ),
        final_text_stream(
            "Both commands ran.",
            json!({"prompt_tokens": 30, "completion_tokens": 5, "total_tokens": 35}),
        ),
    ]);
    let mut config = deepseek_config(&server);
    config.mode = Mode::Ask;
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let request = TurnRequest {
        config,
        paths,
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("run two commands".to_owned()),
    };
    let seen: Arc<Mutex<Vec<ApprovalRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen);
    let approver: Approver = Arc::new(move |request| {
        seen_clone.lock().unwrap().push(request);
        ApprovalDecision::AllowSession
    });
    let report = run_turn(request, approver, Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
    let requests = seen.lock().unwrap();
    assert_eq!(
        requests.len(),
        1,
        "second run_command in the same session should be auto-approved"
    );
    assert_eq!(requests[0].tool.name(), "run_command");
    assert!(requests[0].detail.contains("echo first"));
    let second = server.requests()[1].json();
    let messages = second["messages"].as_array().unwrap();
    let tool_contents: Vec<&str> = messages
        .iter()
        .filter(|message| message["role"] == "tool")
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert_eq!(tool_contents.len(), 2);
    assert!(tool_contents[0].contains("stdout:\nfirst"));
    assert!(tool_contents[1].contains("stdout:\nsecond"));
}

#[test]
fn readonly_mode_does_not_offer_mutating_tools() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-readonly-key-12345678",
    );
    let server = MockServer::sequence(vec![final_text_stream(
        "This project is empty.",
        json!({"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}),
    )]);
    let mut config = deepseek_config(&server);
    config.mode = Mode::Plan;
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let request = TurnRequest {
        config,
        paths,
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("explain the project".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed);
    let body = server.requests()[0].json();
    let names: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "read_file",
            "list_dir",
            "find_files",
            "search_text",
            "update_plan"
        ]
    );
    assert!(body["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("read-only"));
}

// ---------------------------------------------------------------------------
// Context compaction
// ---------------------------------------------------------------------------

#[test]
fn large_context_triggers_summary_request_and_injects_compaction_summary() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-compact-key-1234567890",
    );
    let server = MockServer::new(Arc::new(|request, _index| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        if body["stream"] == false {
            MockResponse::json(
                200,
                json!({
                    "choices": [{"message": {"role": "assistant", "content": "SUMMARY: goals, files, tests passed, next step."}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 50, "completion_tokens": 12, "total_tokens": 62}
                }),
            )
        } else {
            final_text_stream(
                "Answer after compaction.",
                json!({"prompt_tokens": 80, "completion_tokens": 6, "total_tokens": 86}),
            )
        }
    }));
    let mut config = deepseek_config(&server);
    config.context_tokens = 8_000; // minimum; threshold = 6000 estimated tokens
    let mut session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    for turn in 1..=4 {
        session.add_user(&format!("inspect file {turn}"));
        session.add_assistant(ChatMessage::assistant(
            None,
            Some("checking".to_owned()),
            vec![aster::api::ToolCall {
                id: format!("call_{turn}"),
                name: "read_file".to_owned(),
                arguments: format!("{{\"path\":\"file{turn}.rs\"}}"),
            }],
        ));
        session
            .messages
            .push(ChatMessage::tool(format!("call_{turn}"), "z".repeat(6_000)));
        session.add_assistant(ChatMessage::assistant(
            Some(format!("observed file {turn}")),
            Some("done".to_owned()),
            vec![],
        ));
    }
    let before_messages = session.messages.len();
    assert!(session.estimated_tokens() > 6_000);
    let request = TurnRequest {
        config,
        paths: paths.clone(),
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("final question".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
    assert_eq!(report.deltas, "Answer after compaction.");
    assert!(report
        .session
        .summary
        .as_deref()
        .unwrap()
        .contains("SUMMARY: goals"));
    assert!(report.session.messages.len() < before_messages);
    report.session.validate().unwrap();
    assert!(report
        .notices
        .iter()
        .any(|notice| notice.contains("Compacted") || notice.contains("compacted")));

    let requests = server.requests();
    assert_eq!(
        requests.len(),
        2,
        "one summary request and one streaming answer"
    );
    let summary_request = requests[0].json();
    assert_eq!(summary_request["stream"], false);
    assert_eq!(summary_request["thinking"]["type"], "disabled");
    assert!(
        summary_request.get("tools").is_none()
            || summary_request["tools"].as_array().unwrap().is_empty()
    );
    assert_eq!(summary_request["messages"][0]["role"], "system");
    assert_eq!(summary_request["messages"][1]["role"], "user");
    assert!(summary_request["messages"][1]["content"]
        .as_str()
        .unwrap()
        .contains("USER:"));

    let stream_request = requests[1].json();
    assert_eq!(stream_request["stream"], true);
    let wire = stream_request["messages"].as_array().unwrap();
    assert_eq!(wire[0]["role"], "system");
    assert_eq!(wire[1]["role"], "system");
    assert!(wire[1]["content"]
        .as_str()
        .unwrap()
        .contains("SUMMARY: goals"));
    assert_eq!(wire.last().unwrap()["content"], "final question");

    // Persisted session reloads with the summary intact.
    let loaded = SessionStore::new(&paths.sessions_dir)
        .load(&report.session.id)
        .unwrap();
    assert!(loaded.summary.unwrap().contains("SUMMARY: goals"));
}

// ---------------------------------------------------------------------------
// Cancellation
// ---------------------------------------------------------------------------

#[test]
fn cancellation_during_streaming_returns_cancelled_and_keeps_history_valid() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-cancel-key-1234567890",
    );
    let chunk = |text: &str| {
        format!(
            "data: {}\n\n",
            serde_json::to_string(&delta_chunk(json!({"content": text}), None)).unwrap()
        )
    };
    let done_frame = format!(
        "data: {}\n\n",
        serde_json::to_string(&delta_chunk(json!({}), Some("stop"))).unwrap()
    );
    let _ = done_frame;
    let server = MockServer::sequence(vec![MockResponse::sse_chunks(
        vec![
            (chunk("slow "), 0),
            (chunk("stream "), 250),
            (chunk("never finished"), 5000),
        ],
        false,
    )]);
    let config = deepseek_config(&server);
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let request = TurnRequest {
        config,
        paths,
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("stream slowly".to_owned()),
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_clone = Arc::clone(&cancel);
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(350));
        cancel_clone.store(true, Ordering::SeqCst);
    });
    let report = run_turn(request, auto_approver(), cancel);
    canceller.join().unwrap();
    assert_eq!(report.outcome, TurnOutcome::Cancelled, "{:?}", report.error);
    // Only the user message survives; partial assistant text is not persisted.
    assert_eq!(report.session.messages.len(), 1);
    assert!(report.session.messages[0].is_user());
    report.session.validate().unwrap();
}

// ---------------------------------------------------------------------------
// CLI end-to-end
// ---------------------------------------------------------------------------

struct CliFixture {
    dir: tempfile::TempDir,
    home: PathBuf,
    aster_home: PathBuf,
    workspace: PathBuf,
}

impl CliFixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let aster_home = dir.path().join("aster-home");
        let workspace = dir.path().join("project");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&aster_home).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        Self {
            dir,
            home,
            aster_home,
            workspace,
        }
    }

    fn config_text(provider: &str, model: &str, base_url: &str) -> String {
        format!(
            "provider = \"{provider}\"\nmodel = \"{model}\"\nmode = \"build\"\nsandbox = \"off\"\nmax_retries = 0\ndisplayed = \"\"\ndeepseek_base_url = \"{base_url}\"\n"
        )
        .replace("displayed = \"\"\n", "")
    }

    fn write_config(&self, text: &str) {
        fs::write(self.aster_home.join("config.toml"), text).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_aster"));
        command
            .args(args)
            .current_dir(&self.workspace)
            .env("HOME", &self.home)
            .env("ASTER_HOME", &self.aster_home)
            .env("NO_COLOR", "1")
            .env_remove("DEEPSEEK_API_KEY")
            .env_remove("OPENCODE_API_KEY")
            .env_remove("ASTER_PROVIDER")
            .env_remove("ASTER_MODEL")
            .env("TERM", "dumb");
        command
    }

    fn run_cli(&self, args: &[&str], stdin_data: Option<&str>) -> std::process::Output {
        let mut command = self.command(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin_data.is_some() {
            command.stdin(Stdio::piped());
        } else {
            command.stdin(Stdio::null());
        }
        let mut child = command.spawn().expect("spawn aster");
        if let Some(data) = stdin_data {
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(data.as_bytes())
                .unwrap();
        }
        child.wait_with_output().expect("wait for aster")
    }
}

fn stdout_of(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_of(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn cli_help_version_auth_and_config_lifecycle() {
    let fx = CliFixture::new();
    let help = fx.run_cli(&["--help"], None);
    assert!(help.status.success());
    let help_text = stdout_of(&help);
    assert!(help_text.contains("DeepSeek"));
    assert!(help_text.contains("OpenCode"));
    assert!(help_text.contains("Examples"));
    let version = fx.run_cli(&["--version"], None);
    assert!(version.status.success());
    assert!(stdout_of(&version).contains(env!("CARGO_PKG_VERSION")));

    // Auth set from piped stdin stores the key privately and never echoes it.
    let secret = "sk-cli-secret-key-1234567890";
    let set = fx.run_cli(&["auth", "set", "deepseek"], Some(&format!("{secret}\n")));
    assert!(set.status.success(), "stderr: {}", stderr_of(&set));
    assert!(!stdout_of(&set).contains(secret));
    assert!(!stderr_of(&set).contains(secret));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let auth_path = fx.aster_home.join("auth.toml");
        assert_eq!(
            fs::metadata(&auth_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // World-readable permissions are tightened when read.
        fs::set_permissions(&auth_path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    let status = fx.run_cli(&["auth", "status"], None);
    assert!(status.status.success());
    let status_text = stdout_of(&status);
    assert!(status_text.contains("present"), "{status_text}");
    assert!(!status_text.contains(secret));
    assert!(fx.aster_home.join("auth.toml").exists());

    // Config init, set, show, path.
    let init = fx.run_cli(&["config", "init"], None);
    assert!(init.status.success());
    let show = fx.run_cli(&["config", "show"], None);
    assert!(show.status.success());
    assert!(stdout_of(&show).contains("provider = \"opencode\""));
    let set = fx.run_cli(&["config", "set", "provider", "deepseek"], None);
    assert!(set.status.success(), "stderr: {}", stderr_of(&set));
    let set = fx.run_cli(&["config", "set", "model", "deepseek-v4-pro"], None);
    assert!(set.status.success());
    let show = fx.run_cli(&["config", "show"], None);
    let show_text = stdout_of(&show);
    assert!(show_text.contains("provider = \"deepseek\""));
    assert!(show_text.contains("model = \"deepseek-v4-pro\""));
    assert!(!show_text.contains(secret));
    let bad = fx.run_cli(&["config", "set", "max_steps", "lots"], None);
    assert!(!bad.status.success());
    let path = fx.run_cli(&["config", "path"], None);
    assert!(path.status.success());
    assert!(stdout_of(&path).contains("config.toml"));

    // Auth clear removes the stored key; auth status then reports missing.
    let clear = fx.run_cli(&["auth", "clear", "deepseek"], None);
    assert!(clear.status.success());
    let status = fx.run_cli(&["auth", "status"], None);
    assert!(stdout_of(&status).contains("missing"));
    let _ = &fx.dir;
}

#[test]
fn cli_run_auto_executes_tool_loop_and_persists_session() {
    let fx = CliFixture::new();
    let server = MockServer::sequence(vec![
        MockResponse::sse(
            &[
                delta_chunk(
                    json!({"tool_calls": [{"index": 0, "id": "call_cli", "type": "function", "function": {"name": "write_file", "arguments": "{\"path\":\"greeting.txt\",\"content\":\"hello cli\\n\"}"}}]}),
                    None,
                ),
                delta_chunk(json!({}), Some("tool_calls")),
                usage_chunk(
                    json!({"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}),
                ),
            ],
            true,
        ),
        final_text_stream(
            "Created greeting.txt.",
            json!({"prompt_tokens": 21, "completion_tokens": 5, "total_tokens": 26}),
        ),
    ]);
    fx.write_config(&CliFixture::config_text(
        "deepseek",
        "deepseek-flash",
        &server.v1_base(),
    ));
    let auth = fx.run_cli(
        &["auth", "set", "deepseek"],
        Some("sk-cli-run-key-1234567890\n"),
    );
    assert!(auth.status.success());

    let output = fx.run_cli(&["run", "--auto", "create greeting.txt"], None);
    assert!(output.status.success(), "stderr: {}", stderr_of(&output));
    assert_eq!(stdout_of(&output), "Created greeting.txt.\n");
    let err = stderr_of(&output);
    assert!(err.contains("write_file"), "stderr: {err}");
    assert_eq!(
        fs::read_to_string(fx.workspace.join("greeting.txt")).unwrap(),
        "hello cli\n"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let first = requests[0].json();
    assert_eq!(first["messages"][1]["content"], "create greeting.txt");

    // Sessions list / show / remove.
    let sessions_dir = fx.aster_home.join("sessions");
    let session_files: Vec<PathBuf> = fs::read_dir(&sessions_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect();
    assert_eq!(session_files.len(), 1);
    let list = fx.run_cli(&["sessions"], None);
    assert!(list.status.success(), "stderr: {}", stderr_of(&list));
    let list_text = stdout_of(&list);
    assert!(list_text.contains("create greeting.txt"), "{list_text}");
    assert!(list_text.contains("deepseek-flash"));
    let show = fx.run_cli(&["sessions", "show", "latest"], None);
    assert!(show.status.success(), "stderr: {}", stderr_of(&show));
    assert!(stdout_of(&show).contains("Created greeting.txt."));
    let remove = fx.run_cli(&["sessions", "remove", "latest"], None);
    assert!(!remove.status.success(), "remove requires an explicit id");
    let stem = session_files[0]
        .file_stem()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let remove = fx.run_cli(&["sessions", "remove", stem.as_str()], None);
    assert!(remove.status.success(), "stderr: {}", stderr_of(&remove));
    assert!(!session_files[0].exists());
}

#[test]
fn cli_run_readonly_json_mode_is_script_friendly() {
    let fx = CliFixture::new();
    let server = MockServer::sequence(vec![final_text_stream(
        "Read-only answer.",
        json!({"prompt_tokens": 13, "completion_tokens": 4, "total_tokens": 17, "cost": 0.0012, "opencode": {"billing_source": "go"}}),
    )]);
    // OpenCode with a Go base URL under the mock origin.
    let config = format!(
        "provider = \"opencode\"\nmodel = \"glm-5.3\"\nopencode_plan = \"go\"\nmode = \"ask\"\nsandbox = \"off\"\nmax_retries = 0\nopencode_base_url = \"{}/inference/go\"\n",
        server.origin()
    );
    fx.write_config(&config);
    let auth = fx.run_cli(
        &["auth", "set", "opencode"],
        Some("oc_sk_cli_key_1234567890\n"),
    );
    assert!(auth.status.success());

    let output = fx.run_cli(
        &["run", "--read-only", "--json", "explain this project"],
        None,
    );
    assert!(output.status.success(), "stderr: {}", stderr_of(&output));
    let value: Value = serde_json::from_str(&stdout_of(&output)).expect("stdout is JSON");
    assert_eq!(value["status"], "completed");
    assert_eq!(value["text"], "Read-only answer.");
    assert_eq!(value["provider"], "opencode");
    assert_eq!(value["opencode_plan"], "go");
    assert_eq!(value["model"], "glm-5.3");
    assert_eq!(value["usage"]["cost_usd"], 0.0012);
    assert_eq!(value["usage"]["billing_source"], "go");
    assert!(value["session_id"].as_str().unwrap().starts_with("ses_"));
    assert!(value["error"].is_null());

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/inference/go/openai/v1/chat/completions");
    assert_eq!(
        requests[0].header("x-opencode-session"),
        value["session_id"].as_str()
    );
    let body = requests[0].json();
    let names: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect();
    assert!(!names.contains(&"write_file"));
    assert!(!names.contains(&"run_command"));
    assert!(body["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("read-only"));
}

#[test]
fn cli_run_denies_mutations_without_auto_when_not_interactive() {
    let fx = CliFixture::new();
    let server = MockServer::sequence(vec![
        MockResponse::sse(
            &[
                delta_chunk(
                    json!({"tool_calls": [{"index": 0, "id": "call_noauto", "type": "function", "function": {"name": "write_file", "arguments": "{\"path\":\"blocked.txt\",\"content\":\"should not exist\"}"}}]}),
                    None,
                ),
                delta_chunk(json!({}), Some("tool_calls")),
            ],
            true,
        ),
        final_text_stream(
            "The write was denied because approval is unavailable.",
            json!({"prompt_tokens": 20, "completion_tokens": 8, "total_tokens": 28}),
        ),
    ]);
    let config = CliFixture::config_text("deepseek", "deepseek-flash", &server.v1_base())
        .replace("mode = \"build\"", "mode = \"ask\"");
    fx.write_config(&config);
    let auth = fx.run_cli(
        &["auth", "set", "deepseek"],
        Some("sk-cli-ask-key-1234567890\n"),
    );
    assert!(auth.status.success());

    let output = fx.run_cli(&["run", "write blocked.txt"], None);
    assert!(output.status.success(), "stderr: {}", stderr_of(&output));
    assert!(stdout_of(&output).contains("write was denied"));
    assert!(
        !fx.workspace.join("blocked.txt").exists(),
        "write must not happen without approval"
    );
    let err = stderr_of(&output);
    assert!(
        err.contains("--auto"),
        "stderr should explain how to opt in: {err}"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let body = requests[1].json();
    let tool_message = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .unwrap();
    assert!(tool_message["content"].as_str().unwrap().contains("denied"));
}

#[test]
fn cli_run_reports_missing_key_clearly() {
    let fx = CliFixture::new();
    let output = fx.run_cli(&["run", "--provider", "deepseek", "hello"], None);
    assert!(!output.status.success());
    let err = stderr_of(&output);
    assert!(err.contains("No API key configured for deepseek"), "{err}");
    assert!(err.contains("aster auth set deepseek"), "{err}");
}

#[test]
fn cli_doctor_and_models_refresh_against_mock_provider() {
    let fx = CliFixture::new();
    let server = MockServer::new(Arc::new(|request, _index| match request.path.as_str() {
        "/v1/models" => MockResponse::json(
            200,
            json!({"object": "list", "data": [
                {"id": "deepseek-flash", "object": "model", "owned_by": "deepseek", "capabilities": {"reasoning": {"supported": true, "toggle": true, "effort": ["low", "high", "max"]}}},
                {"id": "deepseek-v4-pro", "object": "model", "owned_by": "deepseek"},
                {"id": "deepseek-v4.1-flash-free", "object": "model", "owned_by": "opencode", "name": "DeepSeek Free", "limit": {"context": 200_000}, "capabilities": {"reasoning": {"supported": true, "toggle": true, "effort": ["low", "high", "max"]}}, "cost": {"text": {"input": {"price": 0}, "output": {"price": 0}}}}
            ]}),
        ),
        _ => MockResponse::json(404, json!({"error": {"message": "not found"}})),
    }));
    fx.write_config(&CliFixture::config_text(
        "deepseek",
        "deepseek-flash",
        &server.v1_base(),
    ));
    let auth = fx.run_cli(
        &["auth", "set", "deepseek"],
        Some("sk-cli-doctor-key-12345678\n"),
    );
    assert!(auth.status.success());

    let doctor = fx.run_cli(&["doctor"], None);
    assert!(
        doctor.status.success(),
        "stdout: {}\nstderr: {}",
        stdout_of(&doctor),
        stderr_of(&doctor)
    );
    let doctor_text = stdout_of(&doctor);
    assert!(doctor_text.contains("DeepSeek"));
    assert!(doctor_text.contains("present"));
    assert!(doctor_text.contains("profile     normal"));
    assert!(doctor_text.contains("effective think: auto"));
    assert!(doctor_text.contains("approval-only") || doctor_text.contains("off"));
    assert!(!doctor_text.contains("sk-cli-doctor-key-12345678"));
    assert!(doctor_text.contains("configuration looks healthy"));

    let online = fx.run_cli(&["doctor", "--online"], None);
    assert!(
        online.status.success(),
        "stdout: {}\nstderr: {}",
        stdout_of(&online),
        stderr_of(&online)
    );
    assert!(stdout_of(&online).contains("reachable"));
    assert_eq!(server.requests()[0].path, "/v1/models");
    assert_eq!(
        server.requests()[0].header("authorization"),
        Some("Bearer sk-cli-doctor-key-12345678")
    );

    let models = fx.run_cli(&["models", "--refresh"], None);
    assert!(models.status.success(), "stderr: {}", stderr_of(&models));
    let models_text = stdout_of(&models);
    assert!(models_text.contains("Live catalogue"));
    assert!(models_text.contains("deepseek-v4-pro"));
    assert!(models_text.contains("glm-5.3")); // bundled presets still listed
    assert!(
        models_text.contains("think: auto/off/low/high/max"),
        "{models_text}"
    );
    assert!(models_text.contains("OpenCode Free"), "{models_text}");
    assert!(
        models_text.contains("deepseek-v4.1-flash-free"),
        "{models_text}"
    );
    assert!(
        models_text.contains("think auto/off/low/high/max"),
        "{models_text}"
    );
    assert!(models_text.contains(" · free"), "{models_text}");
    assert!(models_text.contains("Jev 1.13 Free"), "{models_text}");

    // Profile setting via CLI persists and is reported by doctor.
    let set_profile = fx.run_cli(&["config", "set", "profile", "economy"], None);
    assert!(
        set_profile.status.success(),
        "stderr: {}",
        stderr_of(&set_profile)
    );
    assert!(stdout_of(&set_profile).contains("Saved profile = economy"));
    let saved_config = std::fs::read_to_string(fx.aster_home.join("config.toml")).unwrap();
    assert!(
        saved_config.contains("profile = \"economy\""),
        "{saved_config}"
    );
    let doctor_economy = fx.run_cli(&["doctor"], None);
    let doctor_economy_text = stdout_of(&doctor_economy);
    assert!(
        doctor_economy_text.contains("profile     economy"),
        "{doctor_economy_text}"
    );
    assert!(
        doctor_economy_text.contains("effective think: off"),
        "{doctor_economy_text}"
    );
    assert!(
        doctor_economy_text.contains("effective budget 500K tokens"),
        "{doctor_economy_text}"
    );
}

#[test]
fn cli_run_resume_continues_the_same_session_with_history() {
    let fx = CliFixture::new();
    let server = MockServer::new(Arc::new(|request, _index| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let last_user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "user")
            .and_then(|message| message["content"].as_str())
            .unwrap_or("")
            .to_owned();
        if last_user == "first question" {
            final_text_stream(
                "First answer.",
                json!({"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}),
            )
        } else {
            final_text_stream(
                "Second answer.",
                json!({"prompt_tokens": 20, "completion_tokens": 4, "total_tokens": 24}),
            )
        }
    }));
    fx.write_config(&CliFixture::config_text(
        "deepseek",
        "deepseek-flash",
        &server.v1_base(),
    ));
    let auth = fx.run_cli(
        &["auth", "set", "deepseek"],
        Some("sk-cli-resume-key-1234567890\n"),
    );
    assert!(auth.status.success());

    let first = fx.run_cli(&["run", "--auto", "first question"], None);
    assert!(first.status.success(), "stderr: {}", stderr_of(&first));
    assert_eq!(stdout_of(&first), "First answer.\n");
    let second = fx.run_cli(
        &["run", "--auto", "--resume", "latest", "second question"],
        None,
    );
    assert!(second.status.success(), "stderr: {}", stderr_of(&second));
    assert_eq!(stdout_of(&second), "Second answer.\n");

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let resumed = requests[1].json();
    let messages = resumed["messages"].as_array().unwrap();
    // system, user(first), assistant(first answer), user(second)
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[1]["content"], "first question");
    assert_eq!(messages[2]["content"], "First answer.");
    assert_eq!(messages[3]["content"], "second question");

    // Both runs share one persisted session file.
    let session_files: Vec<_> = fs::read_dir(fx.aster_home.join("sessions"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect();
    assert_eq!(
        session_files.len(),
        1,
        "resume must update the existing session"
    );
    let listed = fx.run_cli(&["sessions"], None);
    let text = stdout_of(&listed);
    assert!(text.contains("first question"), "{text}");
    assert!(text.contains(" 4 "), "{text}");
}

#[test]
fn cli_config_set_warns_about_a_malformed_existing_file() {
    let fx = CliFixture::new();
    fs::write(fx.aster_home.join("config.toml"), "provider = [broken").unwrap();
    let output = fx.run_cli(&["config", "set", "provider", "deepseek"], None);
    assert!(output.status.success(), "stderr: {}", stderr_of(&output));
    let err = stderr_of(&output);
    assert!(err.contains("could not parse"), "stderr: {err}");
    let show = fx.run_cli(&["config", "show"], None);
    assert!(stdout_of(&show).contains("provider = \"deepseek\""));
}

#[cfg(unix)]
#[test]
#[allow(clippy::zombie_processes)]
fn cli_run_sigint_cancels_child_commands_and_exits_promptly() {
    use std::time::Instant;

    let fx = CliFixture::new();
    let marker = format!("aster-orphan-probe-{}", std::process::id());
    let command = format!("sleep 30 # {marker}");
    let args = json!({"command": command}).to_string();
    let server = MockServer::sequence(vec![
        MockResponse::sse(
            &[
                delta_chunk(
                    json!({"tool_calls": [{"index": 0, "id": "call_sleep", "type": "function", "function": {"name": "run_command", "arguments": args}}]}),
                    None,
                ),
                delta_chunk(json!({}), Some("tool_calls")),
                usage_chunk(
                    json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}),
                ),
            ],
            true,
        ),
        final_text_stream(
            "should not be reached",
            json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}),
        ),
    ]);
    fx.write_config(&CliFixture::config_text(
        "deepseek",
        "deepseek-flash",
        &server.v1_base(),
    ));
    let auth = fx.run_cli(
        &["auth", "set", "deepseek"],
        Some("sk-cli-signal-key-1234567890\n"),
    );
    assert!(auth.status.success());

    let started = Instant::now();
    let mut child = fx
        .command(&["run", "--auto", "run a long command"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn aster run");
    // Give the agent time to start the tool command.
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(
        server.requests().len(),
        1,
        "tool request should have been sent"
    );
    // SAFETY: sending SIGINT to our own child process.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGINT);
    }
    let mut status = None;
    while started.elapsed() < Duration::from_secs(6) {
        if let Some(exit) = child.try_wait().unwrap() {
            status = Some(exit);
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("aster run should exit promptly after SIGINT");
    }
    let status = status.unwrap();
    assert_eq!(
        status.code(),
        Some(130),
        "expected graceful cancellation exit code 130"
    );
    assert_eq!(
        server.requests().len(),
        1,
        "cancelled turn must not call the model again"
    );
    // The sandboxed shell child must have been killed with the process group.
    std::thread::sleep(Duration::from_millis(150));
    if let Ok(output) = Command::new("pgrep").args(["-f", &marker]).output() {
        if output.status.code().is_some() && output.status.success() {
            let survivors = String::from_utf8_lossy(&output.stdout);
            assert!(
                survivors.trim().is_empty(),
                "child command survived cancellation: {survivors}"
            );
        }
    }
}

#[test]
fn build_mode_executes_mutations_without_asking_for_approval() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-build-key-1234567890",
    );
    let server = MockServer::sequence(vec![
        MockResponse::sse(
            &[
                delta_chunk(
                    json!({"tool_calls": [{"index": 0, "id": "call_build", "type": "function", "function": {"name": "write_file", "arguments": "{\"path\":\"built.txt\",\"content\":\"autonomous\\n\"}"}}]}),
                    None,
                ),
                delta_chunk(json!({}), Some("tool_calls")),
            ],
            true,
        ),
        final_text_stream(
            "Built without prompting.",
            json!({"prompt_tokens": 30, "completion_tokens": 5, "total_tokens": 35}),
        ),
    ]);
    let config = deepseek_config(&server); // Mode::Build
    assert_eq!(config.mode, Mode::Build);
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let request = TurnRequest {
        config,
        paths,
        workspace: ws.clone(),
        session,
        kind: TurnKind::Chat,
        input: Some("write built.txt".to_owned()),
    };
    let asked = Arc::new(Mutex::new(Vec::<ApprovalRequest>::new()));
    let asked_clone = Arc::clone(&asked);
    let approver: Approver = Arc::new(move |request| {
        asked_clone.lock().unwrap().push(request);
        ApprovalDecision::Deny
    });
    let report = run_turn(request, approver, Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
    assert!(
        asked.lock().unwrap().is_empty(),
        "BUILD must not ask for approval"
    );
    assert_eq!(
        fs::read_to_string(ws.join("built.txt")).unwrap(),
        "autonomous\n"
    );
    assert_eq!(report.session.last_prompt_tokens, 30);
}

#[test]
fn plan_mode_blocks_mutating_tool_calls_even_if_the_model_hallucinates_them() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-plan-key-1234567890",
    );
    let server = MockServer::sequence(vec![
        MockResponse::sse(
            &[
                delta_chunk(
                    json!({"tool_calls": [{"index": 0, "id": "call_plan", "type": "function", "function": {"name": "write_file", "arguments": "{\"path\":\"plan-evil.txt\",\"content\":\"should never exist\"}"}}]}),
                    None,
                ),
                delta_chunk(json!({}), Some("tool_calls")),
            ],
            true,
        ),
        final_text_stream(
            "I cannot edit in plan mode.",
            json!({"prompt_tokens": 25, "completion_tokens": 6, "total_tokens": 31}),
        ),
    ]);
    let mut config = deepseek_config(&server);
    config.mode = Mode::Plan;
    let session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    let request = TurnRequest {
        config,
        paths,
        workspace: ws.clone(),
        session,
        kind: TurnKind::Chat,
        input: Some("plan the change".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
    assert!(
        !ws.join("plan-evil.txt").exists(),
        "PLAN must never execute mutations"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    let first = requests[0].json();
    let offered: Vec<&str> = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect();
    assert!(!offered.contains(&"write_file"));
    assert!(!offered.contains(&"run_command"));
    let second = requests[1].json();
    let tool_message = second["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .unwrap();
    assert!(tool_message["content"]
        .as_str()
        .unwrap()
        .contains("disabled in PLAN"));
}

#[test]
fn cli_build_default_executes_mutation_without_auto_flag() {
    let fx = CliFixture::new();
    let server = MockServer::sequence(vec![
        MockResponse::sse(
            &[
                delta_chunk(
                    json!({"tool_calls": [{"index": 0, "id": "call_default", "type": "function", "function": {"name": "write_file", "arguments": "{\"path\":\"default-build.txt\",\"content\":\"ok\\n\"}"}}]}),
                    None,
                ),
                delta_chunk(json!({}), Some("tool_calls")),
            ],
            true,
        ),
        final_text_stream(
            "Default BUILD wrote the file.",
            json!({"prompt_tokens": 20, "completion_tokens": 6, "total_tokens": 26}),
        ),
    ]);
    fx.write_config(&CliFixture::config_text(
        "deepseek",
        "deepseek-flash",
        &server.v1_base(),
    ));
    let auth = fx.run_cli(
        &["auth", "set", "deepseek"],
        Some("sk-cli-build-key-1234567890\n"),
    );
    assert!(auth.status.success());
    let output = fx.run_cli(&["run", "create default-build.txt"], None);
    assert!(output.status.success(), "stderr: {}", stderr_of(&output));
    assert_eq!(stdout_of(&output), "Default BUILD wrote the file.\n");
    assert_eq!(
        fs::read_to_string(fx.workspace.join("default-build.txt")).unwrap(),
        "ok\n"
    );
    let err = stderr_of(&output);
    assert!(
        !err.contains("approval"),
        "BUILD should not mention approvals: {err}"
    );
}

#[test]
fn cli_plan_alias_and_explicit_ask_flag_work() {
    let fx = CliFixture::new();
    let server = MockServer::sequence(vec![final_text_stream(
        "Planned only.",
        json!({"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7}),
    )]);
    fx.write_config(&CliFixture::config_text(
        "deepseek",
        "deepseek-flash",
        &server.v1_base(),
    ));
    let auth = fx.run_cli(
        &["auth", "set", "deepseek"],
        Some("sk-cli-plan-key-1234567890\n"),
    );
    assert!(auth.status.success());
    let output = fx.run_cli(&["run", "--plan", "plan only"], None);
    assert!(output.status.success(), "stderr: {}", stderr_of(&output));
    let body = server.requests()[0].json();
    let names: Vec<&str> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["function"]["name"].as_str().unwrap())
        .collect();
    assert!(!names.contains(&"write_file"));
    assert!(body["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("plan — read-only"));
}

#[test]
fn cli_sessions_fork_branches_history_into_a_new_session_file() {
    use aster::session::SessionStore;
    let fx = CliFixture::new();
    let server = MockServer::new(Arc::new(|request, _index| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let last_user = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["role"] == "user")
            .and_then(|message| message["content"].as_str())
            .unwrap_or("")
            .to_owned();
        if last_user == "first question" {
            final_text_stream(
                "First answer.",
                json!({"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}),
            )
        } else {
            final_text_stream(
                "Fork answer.",
                json!({"prompt_tokens": 20, "completion_tokens": 4, "total_tokens": 24}),
            )
        }
    }));
    fx.write_config(&CliFixture::config_text(
        "deepseek",
        "deepseek-flash",
        &server.v1_base(),
    ));
    let auth = fx.run_cli(
        &["auth", "set", "deepseek"],
        Some("sk-cli-fork-key-1234567890\n"),
    );
    assert!(auth.status.success());
    let first = fx.run_cli(&["run", "first question"], None);
    assert!(first.status.success(), "stderr: {}", stderr_of(&first));

    let fork = fx.run_cli(&["sessions", "fork", "latest", "--title", "Branch B"], None);
    assert!(fork.status.success(), "stderr: {}", stderr_of(&fork));
    let fork_text = stdout_of(&fork);
    assert!(fork_text.contains("Forked"), "{fork_text}");
    let store = SessionStore::new(fx.aster_home.join("sessions"));
    let sessions = store.list().unwrap();
    assert_eq!(sessions.len(), 2);
    let branch = sessions
        .iter()
        .find(|s| s.title == "Branch B")
        .expect("forked session listed");
    assert_ne!(
        branch.id,
        sessions
            .iter()
            .find(|s| s.title == "first question")
            .unwrap()
            .id
    );
    let forked = store.load(&branch.id).unwrap();
    assert_eq!(forked.messages.len(), 2);
    assert!(forked.parent_id.is_some());

    let resumed = fx.run_cli(&["run", "--resume", &branch.id, "second question"], None);
    assert!(resumed.status.success(), "stderr: {}", stderr_of(&resumed));
    assert_eq!(stdout_of(&resumed), "Fork answer.\n");
    let requests = server.requests();
    let last = requests.last().unwrap().json();
    let contents: Vec<&str> = last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|message| message["content"].as_str())
        .collect();
    assert!(contents.contains(&"first question"));
    assert!(contents.contains(&"First answer."));
    assert!(contents.contains(&"second question"));
}

#[test]
fn automatic_1m_context_compacts_at_950k_and_continues_the_same_turn() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-auto-1m-key-1234567890",
    );
    let server = MockServer::new(Arc::new(|request, _index| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        if body["stream"] == false {
            MockResponse::json(
                200,
                json!({
                    "choices": [{"message": {"role": "assistant", "content": "SUMMARY: big log inspected; final question pending."}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 500, "completion_tokens": 20, "total_tokens": 520}
                }),
            )
        } else {
            final_text_stream(
                "Continued after 1M compaction.",
                json!({"prompt_tokens": 80, "completion_tokens": 6, "total_tokens": 86}),
            )
        }
    }));
    let config = deepseek_config(&server);
    assert_eq!(config.context_tokens, 0);
    assert_eq!(config.context_window(), 1_000_000);
    assert_eq!(config.context_budget(), 1_000_000);
    assert_eq!(config.compaction_threshold(), 950_000);

    let mut session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    session.add_user("inspect the huge log");
    session.add_assistant(ChatMessage::assistant(
        None,
        Some("reading".to_owned()),
        vec![aster::api::ToolCall {
            id: "call_big".to_owned(),
            name: "read_file".to_owned(),
            arguments: "{\"path\":\"huge.log\"}".to_owned(),
        }],
    ));
    session
        .messages
        .push(ChatMessage::tool("call_big", "z".repeat(4_200_000)));
    session.add_assistant(ChatMessage::assistant(
        Some("done".to_owned()),
        Some("ok".to_owned()),
        vec![],
    ));
    session.add_user("small follow up");
    session.add_assistant(ChatMessage::assistant(
        Some("noted".to_owned()),
        None,
        vec![],
    ));
    assert!(
        session.estimated_tokens() > config.compaction_threshold(),
        "fixture must exceed the 950k auto-compaction trigger"
    );
    let before_messages = session.messages.len();
    let request = TurnRequest {
        config,
        paths: paths.clone(),
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("final question".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
    assert_eq!(report.deltas, "Continued after 1M compaction.");
    assert!(report
        .session
        .summary
        .as_deref()
        .unwrap()
        .contains("SUMMARY: big log inspected"));
    assert!(report.session.messages.len() < before_messages);
    report.session.validate().unwrap();
    assert!(
        report
            .notices
            .iter()
            .any(|notice| notice.contains("Context is getting large")),
        "notices: {:?}",
        report.notices
    );
    assert!(
        report
            .notices
            .iter()
            .any(|notice| notice.contains("Context compacted")),
        "notices: {:?}",
        report.notices
    );

    let requests = server.requests();
    assert_eq!(
        requests.len(),
        2,
        "summary request followed by the original streaming request"
    );
    assert_eq!(requests[0].json()["stream"], false);
    let stream_request = requests[1].json();
    assert_eq!(stream_request["stream"], true);
    let wire = stream_request["messages"].as_array().unwrap();
    assert_eq!(wire[0]["role"], "system");
    assert_eq!(wire[1]["role"], "system");
    assert!(wire[1]["content"]
        .as_str()
        .unwrap()
        .contains("SUMMARY: big log inspected"));
    assert_eq!(wire.last().unwrap()["content"], "final question");
}

#[test]
fn failed_compaction_summary_trims_and_continues_the_same_turn() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-fallback-key-1234567890",
    );
    let server = MockServer::new(Arc::new(|request, _index| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        if body["stream"] == false {
            MockResponse::json(
                400,
                json!({"error": {"message": "summary endpoint rejected the transcript"}}),
            )
        } else {
            final_text_stream(
                "Recovered after trimming.",
                json!({"prompt_tokens": 60, "completion_tokens": 5, "total_tokens": 65}),
            )
        }
    }));
    let mut config = deepseek_config(&server);
    config.context_tokens = 8_000;
    let mut session = Session::new(
        &ws,
        ProviderKind::DeepSeek,
        OpenCodePlan::Go,
        "deepseek-flash",
    );
    for turn in 1..=4 {
        session.add_user(&format!("inspect file {turn}"));
        session.add_assistant(ChatMessage::assistant(
            None,
            Some("checking".to_owned()),
            vec![aster::api::ToolCall {
                id: format!("call_{turn}"),
                name: "read_file".to_owned(),
                arguments: format!("{{\"path\":\"file{turn}.rs\"}}"),
            }],
        ));
        session
            .messages
            .push(ChatMessage::tool(format!("call_{turn}"), "z".repeat(6_000)));
        session.add_assistant(ChatMessage::assistant(
            Some(format!("observed file {turn}")),
            Some("done".to_owned()),
            vec![],
        ));
    }
    let before_messages = session.messages.len();
    let request = TurnRequest {
        config,
        paths: paths.clone(),
        workspace: ws,
        session,
        kind: TurnKind::Chat,
        input: Some("final question".to_owned()),
    };
    let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
    assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
    assert_eq!(report.deltas, "Recovered after trimming.");
    assert!(report.session.summary.is_none());
    assert!(report.session.messages.iter().any(|message| {
        message
            .content
            .as_deref()
            .is_some_and(|text| text.contains("earlier tool output omitted"))
    }));
    assert!(
        report.session.estimated_tokens() < 8_000,
        "trimmed session should be back under the budget: {} messages, {} tokens (before {before_messages})",
        report.session.messages.len(),
        report.session.estimated_tokens()
    );
    report.session.validate().unwrap();
    assert!(
        report
            .notices
            .iter()
            .any(|notice| notice.contains("Could not summarise the conversation")),
        "notices: {:?}",
        report.notices
    );

    let requests = server.requests();
    assert_eq!(
        requests.len(),
        2,
        "failed summary request then streaming answer"
    );
    let stream_request = requests[1].json();
    let wire = stream_request["messages"].as_array().unwrap();
    assert!(!wire.iter().any(|message| {
        message["content"]
            .as_str()
            .is_some_and(|text| text.starts_with("Summary of earlier conversation"))
    }));
    assert_eq!(wire.last().unwrap()["content"], "final question");
}

#[test]
fn token_profiles_change_outgoing_reasoning_and_keep_normal_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::OpenCode,
        "oc_sk_test_profile_key_1234567890",
    );
    let server = MockServer::new(Arc::new(|request, _index| {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let reply = match body["reasoning_effort"].as_str() {
            Some("low") => "reply low",
            Some("max") => "reply max",
            Some(other) => panic!("unexpected reasoning_effort {other}"),
            None => "reply normal",
        };
        final_text_stream(
            reply,
            json!({"prompt_tokens": 20, "completion_tokens": 3, "total_tokens": 23}),
        )
    }));

    for (profile, expected_reply, expect_reasoning) in [
        (aster::config::TokenProfile::Normal, "reply normal", None),
        (
            aster::config::TokenProfile::Economy,
            "reply low",
            Some("low"),
        ),
        (
            aster::config::TokenProfile::Quality,
            "reply max",
            Some("max"),
        ),
    ] {
        let config = Config {
            provider: ProviderKind::OpenCode,
            opencode_plan: OpenCodePlan::Go,
            model: "glm-5.3".to_owned(),
            opencode_base_url: format!("{}/inference/go", server.origin()),
            profile,
            mode: Mode::Build,
            max_retries: 0,
            sandbox: SandboxMode::Off,
            ..Config::default()
        };
        let session = Session::new(&ws, ProviderKind::OpenCode, OpenCodePlan::Go, "glm-5.3");
        let request = TurnRequest {
            config,
            paths: paths.clone(),
            workspace: ws.clone(),
            session,
            kind: TurnKind::Chat,
            input: Some(format!("profile {}", profile.as_str())),
        };
        let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
        assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
        assert_eq!(report.deltas, expected_reply);
        let requests = server.requests();
        let body = requests.last().unwrap().json();
        assert!(body.get("thinking").is_none());
        assert_eq!(
            body.get("reasoning_effort").and_then(Value::as_str),
            expect_reasoning,
            "profile {} body: {body}",
            profile.as_str()
        );
    }
}

#[test]
fn deepseek_profile_and_explicit_think_strength_shape_requests() {
    let dir = tempfile::tempdir().unwrap();
    let paths = test_paths(dir.path());
    let ws = test_workspace(dir.path());
    write_key(
        &paths,
        ProviderKind::DeepSeek,
        "sk-test-think-key-1234567890",
    );
    let server = MockServer::new(Arc::new(|_request, _index| {
        final_text_stream(
            "ok",
            json!({"prompt_tokens": 20, "completion_tokens": 2, "total_tokens": 22}),
        )
    }));
    let run = |label: &str, profile: aster::config::TokenProfile, think: Option<&str>| {
        let mut config = deepseek_config(&server);
        config.model = "deepseek-flash".to_owned();
        config.profile = profile;
        if let Some(level) = think {
            config
                .set_think(level)
                .unwrap_or_else(|error| panic!("set_think({level}) failed: {error}"));
        }
        let session = Session::new(
            &ws,
            ProviderKind::DeepSeek,
            OpenCodePlan::Go,
            "deepseek-flash",
        );
        let request = TurnRequest {
            config,
            paths: paths.clone(),
            workspace: ws.clone(),
            session,
            kind: TurnKind::Chat,
            input: Some(format!("question {label}")),
        };
        let report = run_turn(request, auto_approver(), Arc::new(AtomicBool::new(false)));
        assert_eq!(report.outcome, TurnOutcome::Completed, "{:?}", report.error);
        server.requests().last().unwrap().json()
    };

    let normal = run("normal", aster::config::TokenProfile::Normal, None);
    assert!(normal.get("thinking").is_none());
    assert!(normal.get("reasoning_effort").is_none());

    let economy = run("economy", aster::config::TokenProfile::Economy, None);
    assert_eq!(economy["thinking"]["type"], "disabled");
    assert!(economy.get("reasoning_effort").is_none());

    let quality = run("quality", aster::config::TokenProfile::Quality, None);
    assert_eq!(quality["thinking"]["type"], "enabled");
    assert_eq!(quality["reasoning_effort"], "max");

    // Explicit think overrides the profile's automatic reasoning choice.
    let explicit = run(
        "economy-explicit",
        aster::config::TokenProfile::Economy,
        Some("high"),
    );
    assert_eq!(explicit["thinking"]["type"], "enabled");
    assert_eq!(explicit["reasoning_effort"], "high");

    let medium = run(
        "aliases",
        aster::config::TokenProfile::Normal,
        Some("medium"),
    );
    assert_eq!(medium["thinking"]["type"], "enabled");
    assert_eq!(medium["reasoning_effort"], "high");

    let off = run(
        "explicit-off",
        aster::config::TokenProfile::Quality,
        Some("off"),
    );
    assert_eq!(off["thinking"]["type"], "disabled");
    assert!(off.get("reasoning_effort").is_none());
}
