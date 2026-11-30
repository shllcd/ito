#[expect(
    clippy::allow_attributes_without_reason,
    clippy::unwrap_used,
    clippy::unimplemented,
    reason = "generated capnp bindings emit allow attributes and panicking setters"
)]
pub mod bench_capnp {
    include!(concat!(env!("OUT_DIR"), "/bench_capnp.rs"));
}

#[expect(
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    reason = "generated tonic bindings emit their own allow attributes"
)]
pub mod bench_proto {
    tonic::include_proto!("bench.v1");
}
