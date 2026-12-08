# mini-proxy

A lightweight, asynchronous **reverse proxy** written in Rust. It forwards incoming HTTP requests to an upstream target, enforces a per-IP **sliding-window rate limiter**, and logs request latency — all in a single, dependency-light binary.

> Built as a focused systems-programming exercise in async Rust: `tokio` for the runtime, `hyper` for the server, and `reqwest` for upstream forwarding.

---

## Features

- **Reverse proxy forwarding** — Accepts HTTP/1 requests and forwards method, path/query, and body to the configured upstream (`https://httpbin.org`), then relays the upstream status code and response body back to the client.
- **In-memory per-IP sliding-window rate limiter** — Tracks request timestamps per client IP and limits each client to **10 requests per 10-second window**. Expired timestamps are pruned on every check, so the window slides naturally. Exceeding the limit returns **`429 Too Many Requests`**.
- **Latency logging** — Every request is timed with `Instant`, and a structured line is printed to stdout, e.g.:
  ```
  [200 OK/FWD] ip=127.0.0.1 path=/get latency=312.4ms
  [429 BLOCKED] ip=127.0.0.1 latency=1.2µs
  [502 ERR] ip=127.0.0.1 err=... latency=500.1ms
  ```
- **Graceful upstream failure handling** — If the upstream is unreachable, the proxy responds with **`502 Bad Gateway`** instead of crashing.
- **Concurrent connections** — Each accepted TCP connection is spawned on its own Tokio task, so clients are served independently.

---

## Architecture

```
            ┌──────────────────────────────────────────────────────┐
            │                     mini-proxy                       │
            │                                                      │
 Client ───▶│  TcpListener (127.0.0.1:8080)                        │
            │      │                                               │
            │      ▼                                               │
            │  tokio::spawn (per connection)                       │
            │      │                                               │
            │      ▼                                               │
            │  hyper http1::serve_connection ──▶ service_fn        │
            │                                      │               │
            │                        ┌─────────────┴─────────────┐ │
            │                        ▼                           ▼ │
            │              RateLimiter::allow(ip)        forward    │
            │              (sliding window)              request    │
            │                │        │                     │       │
            │             allowed    denied                 ▼       │
            │                │        │               reqwest GET    │
            │                │        └──▶ 429         upstream      │
            │                └──────────────▶ 200/…         │       │
            │                                               ▼       │
            │                                        https://httpbin │
            └──────────────────────────────────────────────────────┘
                                   │
                                   ▼
                              Response to client
```

### Request lifecycle

1. `TcpListener::accept()` yields a stream and the peer address.
2. A new Tokio task is spawned per connection; `hyper`'s `http1` server wraps it with a `service_fn`.
3. `handle_request` records a start `Instant` and asks the `RateLimiter` whether the peer IP is allowed.
4. If **denied**, a `429` is returned immediately.
5. If **allowed**, the path + query is rebuilt, the request body is collected, and the request is forwarded upstream via `reqwest`.
6. The upstream status and body are relayed back; total latency is logged.

### Rate limiter design

The limiter is a shared, thread-safe map:

```rust
clients: Arc<Mutex<HashMap<IpAddr, Vec<Instant>>>>
```

For each `allow(ip)` call it:

1. Drops timestamps older than the window (`retain`).
2. Rejects if the remaining count is at/over `MAX_REQUESTS` (10).
3. Otherwise records the current timestamp and allows the request.

This is a true **sliding window** (unlike fixed windows, it does not reset abruptly at bucket boundaries). State is in-memory and per-process — restarting the proxy clears all counters.

---

## Tech Stack

| Layer            | Crate / Tool     | Purpose                                             |
| ---------------- | ---------------- | --------------------------------------------------- |
| Async runtime    | `tokio`          | Multi-threaded runtime, TCP listener, task spawning |
| HTTP server      | `hyper` + `hyper-util` | HTTP/1 connection handling and service plumbing |
| Body utilities   | `http-body-util` | Collecting and materializing request/response bodies |
| Upstream client  | `reqwest`        | Forwards requests (rustls TLS, no OpenSSL dependency) |
| Buffers          | `bytes`          | Zero-copy byte buffers                              |
| Language         | Rust 2021        | Memory-safe, high-performance systems language      |

---

## Getting Started

### Prerequisites

- Rust toolchain (stable) — install via [rustup](https://rustup.rs/).

### Run

```bash
cargo run
```

The proxy starts on **`http://127.0.0.1:8080`** and forwards to **`https://httpbin.org`**:

```
Mini Reverse Proxy jalan di http://127.0.0.1:8080 -> https://httpbin.org
```

> The upstream target and rate-limit policy are compile-time constants in `src/main.rs`
> (`TARGET_BASE`, `MAX_REQUESTS`, `WINDOW_SECS`).

---

## Usage

Any path you request is appended to the upstream base URL. For example, `GET /get` becomes `https://httpbin.org/get`.

### 1. Successful request (`200 OK`)

```bash
curl -i http://127.0.0.1:8080/get
```

Expected: `HTTP/1.1 200 OK` and httpbin's JSON echo. The proxy logs:

```
[200 OK/FWD] ip=127.0.0.1 path=/get latency=...
```

### 2. Trigger the rate limiter (`429 Too Many Requests`)

The limit is **10 requests / 10 seconds per IP**. Fire 15 requests in a burst:

```bash
for i in $(seq 1 15); do
  curl -s -o /dev/null -w "%{http_code}\n" http://127.0.0.1:8080/get
done
```

The first 10 return `200`; the remaining requests return `429`. You can also do a single verbose call to see the response body:

```bash
curl -i http://127.0.0.1:8080/get
# after the limit is hit:
# HTTP/1.1 429 Too Many Requests
# Rate limit exceeded
```

Wait ~10 seconds for the sliding window to drain, then requests succeed again.

---

## Project Structure

```
mini-proxy/
├── Cargo.toml      # dependencies & metadata
└── src/
    └── main.rs     # server bootstrap, rate limiter, forwarding logic
```

---

## License

No license specified. Add one if you intend to distribute this project.
