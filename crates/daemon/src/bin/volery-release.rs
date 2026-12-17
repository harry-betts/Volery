//! `volery-release`: sign and verify release checksums with an offline,
//! post-quantum release key (composite Ed25519 + ML-DSA-65, the same scheme
//! as everything else in Volery; DESIGN.md §5.6).
//!
//!   volery-release keygen <secret-key-file>          new key; prints the public key
//!   volery-release sign <secret-key-file> <SHA256SUMS>   writes SHA256SUMS.sig
//!   volery-release verify <public-key-hex> <SHA256SUMS>  checks SHA256SUMS.sig
//!   volery-release public <secret-key-file>          prints the public key
//!   volery-release fingerprint <public-key-hex>      prints its short fingerprint
//!   volery-release verify-app <public-key-hex> <version> <target> <file> <signature-hex>
//!                                                    checks a desktop app's update signature
//!   volery-release sign-app <secret-key-file> <version> <target> <file>
//!                                                    prints a desktop update's signature
//!
//! Keep the secret key file offline (e.g. on a hardware-encrypted USB stick).
//! The signature covers the checksum file, which covers every binary.

use std::{fs, path::Path, process::exit};

use volery_crypto::sig::{Signature, SigningKey, VerifyingKey};
use zeroize::Zeroizing;

use volery_core::release::PURPOSE;

fn die(msg: impl std::fmt::Display) -> ! {
    eprintln!("error: {msg}");
    exit(1)
}

fn sig_path(sums: &str) -> String {
    format!("{sums}.sig")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", path] => {
            if Path::new(path).exists() {
                die(format!("{path} exists; refusing to overwrite a release key"));
            }
            if let Some(dir) = Path::new(path).parent().filter(|d| !d.as_os_str().is_empty() && !d.is_dir()) {
                die(format!("the folder {} doesn't exist; create it first (mkdir -p {})", dir.display(), dir.display()));
            }
            let k = SigningKey::generate().unwrap_or_else(|e| die(e));
            write_secret(path, &hex::encode(k.seed()));
            println!("{}", hex::encode(k.verifying_key().as_bytes()));
            eprintln!("Secret key written to {path}. Keep it offline. The line above is the public key.");
            eprintln!("Fingerprint: {}", volery_core::release::fingerprint(k.verifying_key().as_bytes()));
        }
        ["public", key] => println!("{}", hex::encode(signing_key(key).verifying_key().as_bytes())),
        ["fingerprint", pk] => println!("{}", volery_core::release::fingerprint(&hex::decode(pk.trim()).unwrap_or_else(|e| die(e)))),
        ["sign", key, sums] => {
            let seed = Zeroizing::new(hex::decode(fs::read_to_string(key).unwrap_or_else(|e| die(e)).trim()).unwrap_or_else(|e| die(e)));
            let seed: &[u8; 64] = seed.as_slice().try_into().unwrap_or_else(|_| die("bad secret key file"));
            let k = SigningKey::from_seed(seed);
            let msg = fs::read(sums).unwrap_or_else(|e| die(e));
            let s = k.sign(PURPOSE, &msg).unwrap_or_else(|e| die(e));
            fs::write(sig_path(sums), hex::encode(s.as_bytes())).unwrap_or_else(|e| die(e));
            eprintln!("Signed {sums} -> {}", sig_path(sums));
        }
        ["sign-app", key, version, target, file] => {
            let seed = Zeroizing::new(hex::decode(fs::read_to_string(key).unwrap_or_else(|e| die(e)).trim()).unwrap_or_else(|e| die(e)));
            let seed: &[u8; 64] = seed.as_slice().try_into().unwrap_or_else(|_| die("bad secret key file"));
            let file = fs::read(file).unwrap_or_else(|e| die(e));
            let s = volery_crypto::app_update::sign(&SigningKey::from_seed(seed), version, target, &file).unwrap_or_else(|e| die(e));
            println!("{}", hex::encode(s.as_bytes()));
        }
        ["verify-app", pk, version, target, file, sig] => {
            let vk = VerifyingKey::from_bytes(&hex::decode(pk.trim()).unwrap_or_else(|e| die(e))).unwrap_or_else(|e| die(e));
            let s = Signature::from_bytes(&hex::decode(sig.trim()).unwrap_or_else(|e| die(e))).unwrap_or_else(|e| die(e));
            let data = fs::read(file).unwrap_or_else(|e| die(e));
            match volery_crypto::app_update::verify(&vk, version, target, &data, &s) {
                Ok(()) => println!("OK: {file} is Volery {version} for {target}, signed with the app update key (Ed25519 + ML-DSA-65)."),
                Err(_) => die("signature does NOT verify"),
            }
        }
        ["verify", pk, sums] => {
            let vk = VerifyingKey::from_bytes(&hex::decode(pk).unwrap_or_else(|e| die(e))).unwrap_or_else(|e| die(e));
            let msg = fs::read(sums).unwrap_or_else(|e| die(e));
            let s = fs::read_to_string(sig_path(sums)).unwrap_or_else(|e| die(format!("{}: {e}", sig_path(sums))));
            let s = Signature::from_bytes(&hex::decode(s.trim()).unwrap_or_else(|e| die(e))).unwrap_or_else(|e| die(e));
            match vk.verify(PURPOSE, &msg, &s) {
                Ok(()) => println!("OK: {sums} is signed by this release key (Ed25519 + ML-DSA-65)."),
                Err(_) => die("signature does NOT verify"),
            }
        }
        _ => {
            eprintln!("usage:\n  volery-release keygen <secret-key-file>\n  volery-release sign <secret-key-file> <SHA256SUMS>\n  volery-release verify <public-key-hex> <SHA256SUMS>\n  volery-release public <secret-key-file>\n  volery-release fingerprint <public-key-hex>\n  volery-release verify-app <public-key-hex> <version> <target> <file> <signature-hex>\n  volery-release sign-app <secret-key-file> <version> <target> <file>");
            exit(2);
        }
    }
}

fn signing_key(path: &str) -> SigningKey {
    let seed = Zeroizing::new(hex::decode(fs::read_to_string(path).unwrap_or_else(|e| die(e)).trim()).unwrap_or_else(|e| die(e)));
    let seed: &[u8; 64] = seed.as_slice().try_into().unwrap_or_else(|_| die("bad secret key file"));
    SigningKey::from_seed(seed)
}

fn write_secret(path: &str, text: &str) {
    #[cfg(unix)]
    {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path).unwrap_or_else(|e| die(e));
        f.write_all(text.as_bytes()).unwrap_or_else(|e| die(e));
    }
    #[cfg(not(unix))]
    fs::write(path, text).unwrap_or_else(|e| die(e));
}
