use ring::digest::{digest, SHA256};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::env;
use std::fs::{self, DirBuilder};
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

pub type Token = [u8; 32];

#[derive(Serialize, Deserialize)]
pub struct Identity {
    pub certificate: Vec<u8>,
    pub key: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
pub struct Pairing {
    pub address: String,
    pub certificate: Vec<u8>,
    pub token: Token,
}

pub struct State(PathBuf);

impl State {
    pub fn open() -> Result<Self, String> {
        let root = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .ok_or("Set XDG_CONFIG_HOME or HOME to store Clipwire settings.")?;
        Self::at(root.join("clipwire")).map_err(|e| format!("Cannot open Clipwire settings: {e}"))
    }

    pub fn at(path: PathBuf) -> io::Result<Self> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)?;
        Ok(Self(path))
    }

    pub fn identity(&self) -> Result<Identity, String> {
        let path = self.0.join("server-identity");
        if let Some(identity) = load(&path)? {
            return Ok(identity);
        }
        let generated = rcgen::generate_simple_self_signed(vec!["clipwire.invalid".into()])
            .map_err(|e| e.to_string())?;
        let identity = Identity {
            certificate: generated.cert.der().to_vec(),
            key: generated.signing_key.serialize_der(),
        };
        let file = staged(&self.0, &identity)?;
        match file.persist_noclobber(&path) {
            Ok(_) => Ok(identity),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                load(&path)?.ok_or_else(|| "Server identity disappeared; restart Clipwire.".into())
            }
            Err(e) => Err(format!("Cannot save the server identity: {e}")),
        }
    }

    pub fn pairing(&self) -> Result<Pairing, String> {
        load(&self.0.join("paired-server"))?
            .ok_or_else(|| "No paired server. Run `clipwire pair <server>` first.".into())
    }

    pub fn save_pairing(&self, pairing: &Pairing) -> Result<(), String> {
        staged(&self.0, pairing)?
            .persist(self.0.join("paired-server"))
            .map(|_| ())
            .map_err(|e| format!("Cannot save the paired server: {e}"))
    }

    pub fn allow(&self, token: &Token) -> Result<(), String> {
        let directory = self.0.join("paired-clients");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .map_err(|e| e.to_string())?;
        staged(&directory, &())?
            .persist(directory.join(token_id(token)))
            .map(|_| ())
            .map_err(|e| format!("Cannot save the paired client: {e}"))
    }

    pub fn allows(&self, token: &Token) -> bool {
        self.0
            .join("paired-clients")
            .join(token_id(token))
            .is_file()
    }
}

fn token_id(token: &Token) -> String {
    digest(&SHA256, token)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn load<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    match fs::read(path) {
        Ok(bytes) => bincode::deserialize(&bytes)
            .map(Some)
            .map_err(|e| format!("Invalid {}: {e}", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot read {}: {e}", path.display())),
    }
}

fn staged<T: Serialize>(directory: &Path, value: &T) -> Result<tempfile::NamedTempFile, String> {
    let bytes = bincode::serialize(value).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    Ok(file)
}
