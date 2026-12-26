use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app_icon.ico");
    println!("cargo:rerun-if-changed=assets/app_icon.rc");

    #[cfg(target_os = "windows")]
    {
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
        let res_path = out_dir.join("app_icon.res");

        // Locate Windows SDK rc.exe
        let rc_exe = find_rc_exe();
        if let Some(rc) = rc_exe {
            let status = Command::new(rc)
                .args([
                    "/nologo",
                    "/fo",
                    res_path.to_str().unwrap(),
                    "assets/app_icon.rc",
                ])
                .status();
            if let Ok(s) = status {
                if s.success() && res_path.exists() {
                    println!("cargo:rustc-link-arg-bin=TOCOperatorConsole={}", res_path.display());
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(out) = Command::new("where").arg("rc.exe").output() {
        if out.status.success() {
            if let Some(first) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(first.trim());
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(&kits) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("x64").join("rc.exe"))
            .filter(|p| p.exists())
            .collect();
        versions.sort();
        return versions.pop();
    }
    None
}
