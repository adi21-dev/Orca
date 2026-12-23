fn main() -> anyhow::Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let manifest = arguments.next();
    anyhow::ensure!(
        manifest.is_some() && arguments.next().is_none(),
        "usage: benchmark-final <manifest.json>"
    );
    println!(
        "{}",
        orca_lib::benchmark_final_cpu(std::path::Path::new(&manifest.unwrap_or_default()))?
    );
    Ok(())
}
