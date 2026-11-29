use std::{env, io, path::PathBuf, process::Command};

const RESOURCES: &str = "../../packaging/windows";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    println!("cargo:rerun-if-changed={RESOURCES}/rustpy.rc");
    println!("cargo:rerun-if-changed={RESOURCES}/rustpy.ico");
    let target = env::var("TARGET").expect("Cargo sets TARGET");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let resource = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let resource = out_dir.join("rustpy.res");
        let mut compiler = msvc_resource_compiler(&target);
        compiler.arg("/FO").arg(&resource).arg("rustpy.rc");
        compile(&mut compiler).expect("compile RustPy icon with rc.exe or llvm-rc");
        resource
    } else {
        let resource = out_dir.join("rustpy-icon.o");
        let arch = target.split('-').next().expect("Rust target architecture");
        let tool = format!("{arch}-w64-mingw32-windres");
        let status = |tool: &str| {
            compile(
                Command::new(tool)
                    .args(["-O", "coff", "-i", "rustpy.rc", "-o"])
                    .arg(&resource),
            )
        };
        status(&tool)
            .or_else(|error| {
                if cfg!(windows) && error.kind() == io::ErrorKind::NotFound {
                    status("windres")
                } else {
                    Err(error)
                }
            })
            .expect("compile RustPy icon with MinGW windres");
        resource
    };
    println!("cargo:rustc-link-arg-bin=rustpy={}", resource.display());
}

#[cfg(windows)]
fn msvc_resource_compiler(target: &str) -> Command {
    find_msvc_tools::find(target, "rc.exe").unwrap_or_else(|| Command::new("rc.exe"))
}

#[cfg(not(windows))]
fn msvc_resource_compiler(_target: &str) -> Command {
    Command::new("llvm-rc")
}

fn compile(command: &mut Command) -> io::Result<()> {
    let status = command.current_dir(RESOURCES).status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "{command:?} exited with {status}"
        )));
    }
    Ok(())
}
