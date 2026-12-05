use crate::{operations, Store};
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::{body::Incoming, service::service_fn, Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use std::{
    convert::Infallible,
    net::TcpListener,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

type Body = Full<Bytes>;
fn response(status: StatusCode, body: impl Into<Bytes>) -> Response<Body> {
    let mut r = Response::new(Full::new(body.into()));
    *r.status_mut() = status;
    r.headers_mut().insert(
        hyper::header::CONTENT_TYPE,
        hyper::header::HeaderValue::from_static("application/json"),
    );
    r.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-store"),
    );
    r
}
fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
async fn handle(
    req: Request<Incoming>,
    store: Arc<Store>,
    path: PathBuf,
    revision: Arc<AtomicU64>,
) -> Result<Response<Body>, Infallible> {
    if req.uri().path() != "/mcp" {
        return Ok(response(StatusCode::NOT_FOUND, "{}"));
    }
    if req.headers().contains_key(hyper::header::ORIGIN) {
        return Ok(response(StatusCode::FORBIDDEN, "{}"));
    }
    let token = req
        .headers()
        .get(hyper::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let permission = match token.map(|t| store.authorize(t)) {
        Some(Ok(Some(p))) => p,
        Some(Err(error)) => {
            tracing::error!("Не удалось проверить доступ MCP: {error}");
            return Ok(response(StatusCode::SERVICE_UNAVAILABLE, "{}"));
        }
        _ => {
            let mut denied = response(StatusCode::UNAUTHORIZED, "{}");
            denied.headers_mut().insert(
                hyper::header::WWW_AUTHENTICATE,
                hyper::header::HeaderValue::from_static("Bearer"),
            );
            return Ok(denied);
        }
    };
    if req.method() != Method::POST {
        return Ok(response(StatusCode::METHOD_NOT_ALLOWED, "{}"));
    }
    if !req
        .headers()
        .get(hyper::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.split(';').next() == Some("application/json"))
    {
        return Ok(response(StatusCode::UNSUPPORTED_MEDIA_TYPE, "{}"));
    }
    let body = match tokio::time::timeout(
        Duration::from_secs(10),
        Limited::new(req.into_body(), 1024 * 1024).collect(),
    )
    .await
    {
        Ok(Ok(b)) => b.to_bytes(),
        _ => return Ok(response(StatusCode::BAD_REQUEST, "{}")),
    };
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(m) => m,
        Err(_) => {
            return Ok(response(
                StatusCode::BAD_REQUEST,
                rpc_error(Value::Null, -32700, "Parse error").to_string(),
            ))
        }
    };
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || msg.get("method").and_then(Value::as_str).is_none()
    {
        return Ok(response(
            StatusCode::BAD_REQUEST,
            rpc_error(id, -32600, "Invalid Request").to_string(),
        ));
    }
    if msg.get("id").is_none() {
        return Ok(response(StatusCode::ACCEPTED, Bytes::new()));
    }
    let method = msg["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => Ok(
            json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"FinanceApp","version":env!("CARGO_PKG_VERSION")},"instructions":"Денежные суммы передаются строками, даты — YYYY-MM-DD. Доступ на запись позволяет только добавление."}),
        ),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools":operations::tools()})),
        "tools/call" => {
            let params = &msg["params"];
            match params.get("name").and_then(Value::as_str) {
                Some(name) => {
                    let args = params
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    match operations::call(&path, permission, name, &args) {
                        Ok(value) => {
                            if name != "list_data" && name != "analyze" {
                                revision.fetch_add(1, Ordering::Release);
                            }
                            Ok(
                                json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":false}),
                            )
                        }
                        Err(e) => Ok(json!({"content":[{"type":"text","text":e}],"isError":true})),
                    }
                }
                None => Err((-32602, "Invalid params")),
            }
        }
        _ => Err((-32601, "Method not found")),
    };
    let result = match result {
        Ok(v) => json!({"jsonrpc":"2.0","id":id,"result":v}),
        Err((code, msg)) => rpc_error(id, code, msg),
    };
    Ok(response(StatusCode::OK, result.to_string()))
}

pub fn run(
    listener: TcpListener,
    store: Arc<Store>,
    path: PathBuf,
    revision: Arc<AtomicU64>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("MCP runtime: {e}");
            return;
        }
    };
    runtime.block_on(async move {
  let listener=match tokio::net::TcpListener::from_std(listener) {Ok(l)=>l,Err(e)=>{tracing::error!("MCP listener: {e}");return}};
  let mut tasks=tokio::task::JoinSet::new();
  loop { tokio::select! {
   _=&mut stop => break,
   Some(_) = tasks.join_next(), if !tasks.is_empty() => {},
   connection=listener.accept(), if tasks.len()<64 => match connection { Ok((stream,_))=>{let s=store.clone(); let p=path.clone(); let rev=revision.clone(); tasks.spawn(async move { let service=service_fn(move |r|handle(r,s.clone(),p.clone(),rev.clone())); let _=tokio::time::timeout(Duration::from_secs(30),hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream),service)).await; });}, Err(e)=>{tracing::warn!("MCP accept: {e}"); break;} },
  }}
  tasks.abort_all(); while tasks.join_next().await.is_some() {}
 });
}
