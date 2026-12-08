use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

const MAX_REQUESTS: usize = 10;
const WINDOW_SECS: u64 = 10;
const TARGET_BASE: &str = "https://httpbin.org";

#[derive(Clone)]
struct RateLimiter {
    clients: Arc<Mutex<HashMap<IpAddr, Vec<Instant>>>>,
}

impl RateLimiter {
    fn new() -> Self {
        Self {
            clients: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn allow(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let window = Duration::from_secs(WINDOW_SECS);

        let mut map = self.clients.lock().unwrap();
        let timestamps = map.entry(ip).or_default();

        timestamps.retain(|&t| now.duration_since(t) < window);

        if timestamps.len() >= MAX_REQUESTS {
            false
        } else {
            timestamps.push(now);
            true
        }
    }
}

async fn handle_request(
    req: Request<hyper::body::Incoming>,
    remote_ip: IpAddr,
    limiter: RateLimiter,
    http_client: reqwest::Client,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let start = Instant::now();

    if !limiter.allow(remote_ip) {
        let elapsed = start.elapsed();
        println!("[429 BLOCKED] ip={remote_ip} latency={elapsed:?}");
        let mut resp = Response::new(Full::from(Bytes::from("Rate limit exceeded\n")));
        *resp.status_mut() = StatusCode::TOO_MANY_REQUESTS;
        return Ok(resp);
    }

    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/")
        .to_owned();

    let target_url = format!("{TARGET_BASE}{path_and_query}");
    let method = req.method().clone();
    let upstream_res = http_client
        .request(method, &target_url)
        .body(req
        .into_body()
        .collect()
        .await
        .map(|b| b.to_bytes())
        .unwrap_or_default())
        .send()
        .await;

    let elapsed = start.elapsed();

    match upstream_res {
        Ok(res) => {
            let status =
                StatusCode::from_u16(res.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
            let bytes = res.bytes().await.unwrap_or_default();
            println!(
                "[{} OK/FWD] ip={remote_ip} path={path_and_query} latency={elapsed:?}",
                status.as_u16()
            );
            let mut response = Response::new(Full::from(bytes));
            *response.status_mut() = status;
            Ok(response)
        }
        Err(err) => {
            println!("[502 ERR] ip={remote_ip} err={err} latency={elapsed:?}");
            let mut response = Response::new(Full::from(Bytes::from("Upstream error\n")));
            *response.status_mut() = StatusCode::BAD_GATEWAY;
            Ok(response)
        }
    }
}

#[tokio::main]
async fn main() {
    let addr = SocketAddr::from(([127, 0, 0, 1], 8080));
    let listener = TcpListener::bind(addr)
        .await
        .expect("Gagal bind port 8080");
    let limiter = RateLimiter::new();
    let http_client = reqwest::Client::new();

    println!("Mini Reverse Proxy jalan di http://{addr} -> {TARGET_BASE}");

    loop {
        let (stream, remote_addr) = match listener.accept().await {
            Ok(conn) => conn,
            Err(e) => {
                eprintln!("Accept error: {e}");
                continue;
            }
        };

        let io = TokioIo::new(stream);
        let limiter = limiter.clone();
        let client = http_client.clone();
        let ip = remote_addr.ip();

        tokio::spawn(async move {
            let service = service_fn(move |req| {
                handle_request(req, ip, limiter.clone(), client.clone())
            });

            if let Err(err) = http1::Builder::new().serve_connection(io, service).await {
                eprintln!("Connection error: {err}");
            }
        });
    }
}