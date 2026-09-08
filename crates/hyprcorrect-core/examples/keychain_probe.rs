//! Test/diagnostic helper. Prints presence/equality only, never credentials.
use hyprcorrect_core::{Config, llm, secrets};
use std::io::Read;

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.as_slice() == ["configured-status"] {
        for llm in Config::load()?.providers.llms {
            let present = secrets::get(&llm::key_name(&llm.backend))?.is_some();
            println!(
                "{}",
                serde_json::json!({"backend": llm.backend, "present": present})
            );
        }
        return Ok(());
    }
    if args.len() != 2
        || !args[1].starts_with("test.")
        || args[1].len() > 80
        || !args[1]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
    {
        return Err("expected OPERATION test.ACCOUNT".into());
    }
    let name = &args[1];
    let mut expected = String::new();
    std::io::stdin().take(4097).read_to_string(&mut expected)?;
    if expected.len() > 4096 {
        return Err("test input too large".into());
    }
    match args[0].as_str() {
        "set" => secrets::set(name, &expected)?,
        "verify" => {
            if secrets::get(name)?.as_deref() != Some(expected.as_str()) {
                return Err("credential did not match across processes".into());
            }
        }
        "absent" => {
            if secrets::get(name)?.is_some() {
                return Err("deleted credential reappeared".into());
            }
        }
        "delete" => secrets::delete(name)?,
        #[cfg(target_os = "linux")]
        "legacy-set" | "legacy-delete" => {
            let credential =
                keyring::keyutils::KeyutilsCredential::new_with_target(None, "hyprcorrect", name)?;
            let entry = keyring::Entry::new_with_credential(Box::new(credential));
            if args[0] == "legacy-set" {
                entry.set_password(&expected)?;
            } else {
                match entry.delete_credential() {
                    Ok(()) | Err(keyring::Error::NoEntry) => (),
                    Err(error) => return Err(error.into()),
                }
            }
        }
        _ => return Err("unknown test operation".into()),
    }
    println!("PASS");
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("keychain probe: {error}");
        std::process::exit(1);
    }
}
