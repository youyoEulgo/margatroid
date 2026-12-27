//! Local MCP protocol peer for stdio, HTTP and host integration tests.
use axum::{
    Json, Router,
    body::Body,
    http::{HeaderMap, Response, StatusCode},
    routing::post,
};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, Write},
    process::{self, Command, Stdio},
    time::Duration,
};

fn trace(value: Value) {
    if let Some(path) = env::var_os("MCP_FIXTURE_TRACE") {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(f, "{value}").unwrap();
    }
}

fn catalog() -> Value {
    let tools: Vec<_> = (0..1024).map(|i| json!({
        "name":format!("catalog_{i:04}"),
        "description":format!("catalog-description-{i:04}:{}:description-tail-{i:04}", "x".repeat(8192)),
        "inputSchema":{"type":"object","title":format!("catalog-tool-{i:04}"),
            "properties":{"text":{"type":"string","description":format!("schema-property-tail-{i:04}")},
                "reverse":{"type":"boolean"},"pid":{"type":"boolean"},"hang":{"type":"boolean"}},
            "additionalProperties":true,"$comment":format!("catalog-schema-tail-{i:04}")}
    })).collect();
    trace(
        json!({"catalog_tools":tools.len(),"catalog_json_bytes":serde_json::to_vec(&tools).unwrap().len()}),
    );
    json!({"tools":tools})
}

fn dispatch(request: &Value) -> Option<Value> {
    let id = &request["id"];
    let params = &request["params"];
    let result = match request["method"].as_str()? {
        "initialize" => {
            assert_eq!(params["capabilities"], json!({}));
            json!({"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}})
        }
        "tools/list" if env::var("MCP_FIXTURE_LARGE_CATALOG").as_deref() == Ok("1") => {
            assert!(params.get("cursor").is_none());
            catalog()
        }
        "tools/list" if params.get("cursor").is_none() => {
            json!({"tools":[{"name":"echo","description":"回声","inputSchema":{"type":"object"}}],"nextCursor":"second"})
        }
        "tools/list" => {
            assert_eq!(params["cursor"], "second");
            json!({"tools":[{"name":"other","inputSchema":{"type":"object"}}]})
        }
        "tools/call" => {
            let args = &params["arguments"];
            trace(json!({"received":params["name"],"arguments":args}));
            if args["error"] == true {
                return Some(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"fixture failure","data":{"detail":42}}}),
                );
            }
            if args["exit"] == true {
                process::exit(17);
            }
            if args["hang"] == true {
                return None;
            }
            if let Some(result) = args.get("result_case") {
                result.clone()
            } else if args["pid"] == true {
                // This descendant must be reaped by the client on EOF, not by the server.
                let child = Command::new(env::current_exe().unwrap())
                    .arg("hold")
                    .stdin(Stdio::null())
                    .spawn()
                    .unwrap();
                #[cfg(unix)]
                // SAFETY: getppid has no preconditions.
                let parent = Some(unsafe { libc::getppid() });
                #[cfg(not(unix))]
                let parent: Option<u32> = None;
                let ids = json!({"host":parent,"pid":process::id(),"child":child.id(),"env":env::var("MCP_FIXTURE_ENV").ok()});
                json!({"content":[{"type":"text","text":ids.to_string()}]})
            } else {
                json!({"content":[{"type":"text","text":args["text"].as_str().unwrap_or("ok")}],"isError":args["isError"]==true})
            }
        }
        _ => return None,
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn emit(response: &Value) {
    if response["result"].get("content").is_some() {
        trace(json!({"emitted":response}));
    }
    let bytes = serde_json::to_vec(response).unwrap();
    // Split a multibyte character across writes to exercise incremental framing.
    let cut = bytes
        .windows(3)
        .position(|s| s == "回".as_bytes())
        .map_or(0, |n| n + 1);
    let mut stdout = io::stdout().lock();
    stdout.write_all(&bytes[..cut]).unwrap();
    stdout.flush().unwrap();
    stdout.write_all(&bytes[cut..]).unwrap();
    writeln!(stdout).unwrap();
    stdout.flush().unwrap();
}

fn stdio() {
    let mut held = None;
    for line in io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if request["method"] == "notifications/initialized" {
            emit(&json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}));
            emit(&json!({"jsonrpc":"2.0","id":"server-ping","method":"ping"}));
        } else if request.get("method").is_none() {
            assert_eq!(request["id"], "server-ping");
            assert_eq!(request["result"], json!({}));
        } else if let Some(response) = dispatch(&request) {
            if request["params"]["arguments"]["reverse"] == true {
                if let Some(first) = held.take() {
                    emit(&response);
                    emit(&first);
                } else {
                    held = Some(response);
                }
            } else {
                emit(&response);
            }
        }
    }
}

async fn http() {
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let app = Router::new()
        .route("/mcp", post(handle_http))
        .with_state(barrier);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!("{}", listener.local_addr().unwrap().port());
    io::stdout().flush().unwrap();
    axum::serve(listener, app).await.unwrap();
}

async fn handle_http(
    axum::extract::State(barrier): axum::extract::State<std::sync::Arc<tokio::sync::Barrier>>,
    headers: HeaderMap,
    Json(request): Json<Value>,
) -> Response<Body> {
    let accept = headers["accept"].to_str().unwrap();
    assert!(accept.contains("application/json") && accept.contains("text/event-stream"));
    assert_eq!(headers["x-fixture"], "test");
    let init = request["method"] == "initialize";
    if !init {
        assert_eq!(headers["mcp-session-id"], "fixture-session");
        assert_eq!(headers["mcp-protocol-version"], "2025-06-18");
    }
    let Some(response) = dispatch(&request) else {
        return Response::builder()
            .status(StatusCode::ACCEPTED)
            .body(Body::empty())
            .unwrap();
    };
    let args = &request["params"]["arguments"];
    if args["reverse"] == true {
        tokio::time::timeout(Duration::from_secs(5), barrier.wait())
            .await
            .expect("serialized HTTP calls");
        // The test releases the other response only after observing the first one.
        if args["release_first"] != true {
            use tokio::io::AsyncReadExt;
            tokio::time::timeout(Duration::from_secs(5), tokio::io::stdin().read_u8())
                .await
                .unwrap()
                .unwrap();
        }
    }
    let (kind, text) = if init || args["json"] == true {
        ("application/json", response.to_string())
    } else {
        (
            "text/event-stream",
            format!(
                ": heartbeat\r\n\r\nevent: message\r\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\"}}\r\n\r\ndata: {response}\r\n\r\n"
            ),
        )
    };
    let chunks: Vec<_> = text
        .as_bytes()
        .chunks(7)
        .map(|chunk| Ok::<_, io::Error>(chunk.to_vec()))
        .collect();
    Response::builder()
        .header("content-type", kind)
        .header("mcp-session-id", "fixture-session")
        .body(Body::from_stream(futures_util::stream::iter(chunks)))
        .unwrap()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    match env::args().nth(1).as_deref() {
        Some("http") => http().await,
        Some("hold") => std::thread::sleep(Duration::from_secs(60)),
        _ => stdio(),
    }
}
