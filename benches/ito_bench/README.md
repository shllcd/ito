# ito_bench

Compares the ito transports against axum, ntex, volo-http, capnp-rpc and tonic on one
identical RPC: `Echo(EchoReq { id: u64, payload: String }) -> EchoResp { ..., ok: bool }`.

```sh
cargo xtask bench
cargo xtask bench --json
cargo xtask bench --duration-ms 10000 --concurrency 64 --payload-bytes 512
cargo xtask bench --only ito-tcp,ito-http-tyx,capnp-rpc,tonic
cargo xtask bench --json --only ito-http-json,axum,ntex,volo-http
```

Flags: `--duration-ms`, `--concurrency`, `--payload-bytes`, `--warmup`, `--only`, `--json`.

`--json` builds the ito harnesses with the `json` codec feature, so the ito HTTP and TCP
benchmarks exchange JSON bodies instead of tyx. The default build benchmarks tyx.

## What is measured

Every harness binds `127.0.0.1:0`, warms up, then drives `--concurrency` worker tasks for
`--duration-ms` and reports achieved requests/second plus p50/p95/p99 latency in microseconds.

| Harness | Protocol | Client transport |
| --- | --- | --- |
| `ito-tcp` | tyx binary framing | one persistent multiplexed `TcpClient` per worker |
| `ito-http-tyx` | tyx over HTTP/1.1 | `HttpClient`, pooled keep-alive connections |
| `ito-tcp-json` | JSON payloads, tyx transport framing | one persistent multiplexed `TcpClient` per worker |
| `ito-http-json` | JSON over HTTP/1.1 | `HttpClient`, pooled keep-alive connections |
| `axum` | JSON over HTTP/1.1 | keep-alive `hyper` client, one per worker |
| `ntex` | JSON over HTTP/1.1 | same keep-alive client as axum |
| `volo-http` | JSON over HTTP/1.1 | same keep-alive client as axum |
| `capnp-rpc` | Cap'n Proto two-party RPC | one persistent connection |
| `tonic` | gRPC over HTTP/2 | one multiplexed channel shared by all workers |

Every harness reuses connections, so no run pays a TCP handshake per call: `HttpClient` parks
its idle HTTP/1.1 connection in a pool and drops any connection the peer has closed.

## Prerequisites

`protoc` and the Cap'n Proto compiler (`capnp`) must be on `PATH`; `benches/bench_schema`
generates the tonic and capnp bindings at build time. `ito_bench` generates its own
bindings from `schema/bench.ito` through `ito_build`.

Schemas live in `benches/bench_schema/schema` (protobuf, Cap'n Proto) and
`benches/ito_bench/schema` (ito IDL) and describe the same message.
