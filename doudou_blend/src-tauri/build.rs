use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    // 私有化验记录只随指定的本地安装包交付；普通构建只建表。
    println!("cargo:rerun-if-env-changed=COAL_ASSAY_SEED_SQL");
    let seed = match env::var_os("COAL_ASSAY_SEED_SQL") {
        Some(path) => {
            let path = PathBuf::from(path).canonicalize()?;
            println!("cargo:rerun-if-changed={}", path.display());
            fs::read(path)?
        }
        None => Vec::new(),
    };
    let output = env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("缺少构建输出目录"))?;
    fs::write(PathBuf::from(output).join("assay_seed.sql"), seed)?;
    tauri_build::build();
    Ok(())
}
