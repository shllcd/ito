fn main() -> Result<(), Box<dyn std::error::Error>> {
    ito_build::Generator::new("schema/bench.ito").generate()?;
    println!("cargo:rerun-if-changed=schema/bench.ito");
    Ok(())
}
