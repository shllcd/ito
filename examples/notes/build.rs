fn main() -> Result<(), Box<dyn std::error::Error>> {
    ito_build::Generator::new("schema/notes.ito").input("schema/health.ito").generate()?;
    Ok(())
}
