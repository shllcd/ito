# Benchmarks

`ito_bench` compares the ito transports against axum, ntex, volo-http, capnp-rpc and tonic
on one identical RPC:

```text
Echo(EchoReq { id: u64, payload: String }) -> EchoResp { id: u64, payload: String, ok: bool }
```

Every harness uses the same request and response shape, reuses connections, and measures
achieved requests per second plus p50/p95/p99 latency in microseconds.

## How to run

```sh
cargo xtask bench
cargo xtask bench --duration-ms 10000 --concurrency 64 --payload-bytes 512
cargo xtask bench --only ito-tcp,ito-http-tyx,capnp-rpc,tonic
```

| Flag | Default | Meaning |
| --- | --- | --- |
| `--duration-ms` | `3000` | Measured phase per harness, in milliseconds |
| `--concurrency` | `16` | Concurrent worker tasks |
| `--payload-bytes` | `64` | Size of the echoed payload string |
| `--warmup` | `200` | Requests issued before the measured phase |
| `--only` | all | Comma-separated harness names |

`protoc` and the Cap'n Proto compiler (`capnp`) must be on `PATH`. The tonic and Cap'n Proto
bindings are generated at build time from `benches/bench_schema`; the ito bindings are
generated from `benches/ito_bench/schema/bench.ito` through `ito_build`.

## Harnesses

| Harness | Protocol | Client transport |
| --- | --- | --- |
| `ito-tcp` | tyx binary framing | Persistent multiplexed `TcpClient`, one per worker |
| `ito-http-tyx` | tyx over HTTP/1.1 | `HttpClient` with pooled keep-alive connections |
| `axum` | JSON over HTTP/1.1 | Keep-alive `hyper` client, one per worker |
| `ntex` | JSON over HTTP/1.1 | Keep-alive `hyper` client, one per worker |
| `volo-http` | JSON over HTTP/1.1 | Keep-alive `hyper` client, one per worker |
| `capnp-rpc` | Cap'n Proto two-party RPC | One persistent connection |
| `tonic` | gRPC over HTTP/2 | One multiplexed channel shared by all workers |

Each harness binds `127.0.0.1:0`, warms up, then drives the configured number of workers for
the configured duration. No run pays a TCP handshake per request, and every run below
completed with zero errors.

## Environment

| Component | Value |
| --- | --- |
| CPU | Apple M3, 8 cores |
| OS | macOS 26.6.2 |
| Rust | 1.100.0 |
| Profile | `release` (`opt-level = 3`, thin LTO) |
| Network | Loopback (`127.0.0.1`) |

Numbers are from a single run on one machine. Treat them as indicative comparisons between
harnesses, not as absolute throughput guarantees.

## Results: 64-byte payload

`duration=5000ms`, `concurrency=32`, `payload=64B`, `warmup=200`.

| Harness | Req/s | Requests | p50 (µs) | p95 (µs) | p99 (µs) | Req/s vs. axum |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `axum` | 206,709.5 | 1,033,741 | 152 | 222 | 256 | 1.00× |
| `ito-tcp` | 206,486.4 | 1,038,935 | 151 | 222 | 262 | 1.00× |
| `ntex` | 203,638.4 | 1,018,396 | 144 | 269 | 463 | 0.99× |
| `volo-http` | 199,716.6 | 998,754 | 157 | 233 | 277 | 0.97× |
| `ito-http-tyx` | 187,769.0 | 939,015 | 166 | 249 | 296 | 0.91× |
| `capnp-rpc` | 140,311.9 | 702,370 | 226 | 249 | 279 | 0.68× |
| `tonic` | 55,759.3 | 278,832 | 562 | 831 | 962 | 0.27× |

At a 64-byte payload, `ito-tcp` matches the fastest JSON-over-HTTP/1.1 harness, and
`ito-http-tyx` lands between the JSON stack and capnp-rpc.

## Results: 512-byte payload

`duration=5000ms`, `concurrency=32`, `payload=512B`, `warmup=200`.

| Harness | Req/s | Requests | p50 (µs) | p95 (µs) | p99 (µs) | Req/s vs. axum |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `ntex` | 203,074.9 | 1,015,559 | 145 | 269 | 447 | 1.03× |
| `volo-http` | 198,109.6 | 990,754 | 158 | 233 | 274 | 1.01× |
| `axum` | 196,550.2 | 982,966 | 159 | 237 | 283 | 1.00× |
| `ito-tcp` | 189,878.7 | 953,743 | 164 | 243 | 290 | 0.97× |
| `ito-http-tyx` | 163,309.0 | 816,682 | 178 | 318 | 581 | 0.83× |
| `capnp-rpc` | 136,362.7 | 682,329 | 229 | 250 | 276 | 0.69× |
| `tonic` | 51,600.5 | 258,039 | 610 | 897 | 1,034 | 0.26× |

Increasing the payload from 64 to 512 bytes costs `ito-tcp` about 8% throughput and
`ito-http-tyx` about 13%, while the JSON-over-HTTP/1.1 harnesses stay roughly flat.

## What the numbers do and do not show

| Included | Not included |
| --- | --- |
| Same request/response shape across all harnesses | Multi-machine or WAN conditions |
| Persistent, reused connections | TLS or authentication overhead |
| Warmup before measurement | Cold-start and connection-establishment cost |
| Throughput and tail latency percentiles | Memory use, CPU time per request, or binary size |
| One representative payload size pair | Streaming or large-payload behaviour |
