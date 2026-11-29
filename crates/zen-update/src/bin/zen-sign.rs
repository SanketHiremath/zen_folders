//! Update signing tool.
//!   zen-sign keygen [--force]   → ~/.config/zen/update-signing.key + packaging/update-public-key.txt
//!   zen-sign sign <file>        → <file>.sig
//!   zen-sign verify <file>      → checks <file>.sig and <file>.sha256 against the embedded key file
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn key_path() -> PathBuf {
    std::env::var_os("ZEN_SIGNING_KEY").map(PathBuf::from).unwrap_or_else(|| {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".config/zen/update-signing.key")
    })
}

fn public_path() -> PathBuf {
    std::env::var_os("ZEN_PUBLIC_KEY_FILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("packaging/update-public-key.txt"))
}

fn run(args: &[String]) -> Result<String, String> {
    match args {
        [cmd, rest @ ..] if cmd == "keygen" => {
            let force = rest.iter().any(|a| a == "--force");
            let kp = key_path();
            if kp.exists() && !force {
                return Err(format!("{} already exists (use --force to replace it — existing installs will reject updates signed with a new key)", kp.display()));
            }
            let (sk, pk) = zen_update::keygen().map_err(|e| e.to_string())?;
            if let Some(d) = kp.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            std::fs::write(&kp, format!("{sk}\n")).map_err(|e| e.to_string())?;
            std::fs::set_permissions(&kp, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
            std::fs::write(public_path(), format!("{pk}\n")).map_err(|e| e.to_string())?;
            Ok(format!("private key: {} (keep it secret, back it up)\npublic key:  {}", kp.display(), public_path().display()))
        }
        [cmd, file] if cmd == "sign" => {
            let sk = std::fs::read_to_string(key_path()).map_err(|e| format!("can't read signing key: {e}"))?;
            let sig = zen_update::sign_file(Path::new(file), &sk).map_err(|e| e.to_string())?;
            let out = format!("{file}.sig");
            std::fs::write(&out, format!("{sig}\n")).map_err(|e| e.to_string())?;
            Ok(out)
        }
        [cmd, file] if cmd == "verify" => {
            let pk = std::fs::read_to_string(public_path()).map_err(|e| e.to_string())?;
            let key = zen_update::public_key_from_text(&pk).ok_or("no valid public key")?;
            let sha = std::fs::read_to_string(format!("{file}.sha256")).map_err(|e| e.to_string())?;
            let sig = std::fs::read_to_string(format!("{file}.sig")).map_err(|e| e.to_string())?;
            zen_update::verify(Path::new(file), &sha, &sig, &key).map_err(|e| e.to_string())?;
            Ok("OK: checksum and signature verify".into())
        }
        _ => Err("usage: zen-sign keygen [--force] | sign <file> | verify <file>".into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("zen-sign: {e}");
            ExitCode::FAILURE
        }
    }
}
