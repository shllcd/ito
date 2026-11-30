fn main() -> Result<(), Box<dyn std::error::Error>> {
    tonic_prost_build::configure().build_server(true).build_client(true).compile_protos(&["schema/bench.proto"], &["schema"])?;

    capnpc::CompilerCommand::new().src_prefix("schema").file("schema/bench.capnp").run()?;

    println!("cargo:rerun-if-changed=schema/bench.proto");
    println!("cargo:rerun-if-changed=schema/bench.capnp");
    Ok(())
}
