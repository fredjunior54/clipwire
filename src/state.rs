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

pub const DEFAULT_PORT: u16 = 8484;

#[derive(Clone, Copy, Deserialize, Serialize)]
pub enum Role {
    Server,
    Client,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct DesktopSettings {
    pub role: Role,
    pub listen: std::net::SocketAddr,
}

#[derive(Clone)]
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

    pub fn instance_lock(&self) -> io::Result<fs::File> {
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.0.join("instance.lock"))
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

    pub fn desktop_settings(&self) -> Result<Option<DesktopSettings>, String> {
        load(&self.0.join("desktop-settings"))
    }

    pub fn save_desktop_settings(&self, settings: DesktopSettings) -> Result<(), String> {
        staged(&self.0, &settings)?
            .persist(self.0.join("desktop-settings"))
            .map(|_| ())
            .map_err(|e| format!("Save desktop settings: {e}"))
    }

    pub fn pairing(&self) -> Result<Option<Pairing>, String> {
        load(&self.0.join("paired-server"))
    }

    pub fn forget_server(&self) -> Result<(), String> {
        match fs::remove_file(self.0.join("paired-server")) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Remove saved pairing: {e}")),
        }
    }

    pub fn save_pairing(&self, pairing: &Pairing) -> Result<(), String> {
        staged(&self.0, pairing)?
            .persist(self.0.join("paired-server"))
            .map(|_| ())
            .map_err(|e| format!("Cannot save the paired server: {e}"))
    }

    pub fn allow(&self, token: &Token, label: Option<&str>) -> Result<(), String> {
        let directory = self.0.join("paired-clients");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .map_err(|e| e.to_string())?;
        staged(&directory, &label)?
            .persist(directory.join(token_id(token)))
            .map(|_| ())
            .map_err(|e| format!("Cannot save the paired client: {e}"))
    }

    pub fn paired_clients(&self) -> Result<Vec<(String, Option<String>)>, String> {
        let entries = match fs::read_dir(self.0.join("paired-clients")) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(format!("List paired clients: {e}")),
        };
        let mut clients = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let id = entry.file_name().to_string_lossy().into_owned();
            if valid_id(&id) && entry.file_type().map_err(|e| e.to_string())?.is_file() {
                let bytes = fs::read(entry.path()).map_err(|e| e.to_string())?;
                // Older builds create empty authorization files.
                let label = if bytes.is_empty() {
                    None
                } else {
                    bincode::deserialize(&bytes)
                        .map_err(|e| format!("Read paired client {id}: {e}"))?
                };
                clients.push((id, label));
            }
        }
        clients.sort_unstable();
        Ok(clients)
    }

    pub fn revoke_client(&self, id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err("Invalid paired client ID.".into());
        }
        fs::remove_file(self.0.join("paired-clients").join(id))
            .map_err(|e| format!("Remove paired client: {e}"))
    }

    pub fn allows(&self, token: &Token) -> bool {
        self.0
            .join("paired-clients")
            .join(token_id(token))
            .is_file()
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

pub(crate) fn token_id(token: &Token) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revoke_one_client_and_keep_legacy_authorizations_and_server_identity() {
        let directory = tempfile::tempdir().unwrap();
        let state = State::at(directory.path().to_owned()).unwrap();
        let certificate = state.identity().unwrap().certificate;
        let first = [1; 32];
        let second = [2; 32];
        state.allow(&first, Some("100.64.0.20")).unwrap();
        fs::write(
            directory
                .path()
                .join("paired-clients")
                .join(token_id(&second)),
            [],
        )
        .unwrap();
        let clients = state.paired_clients().unwrap();
        assert!(clients.contains(&(token_id(&first), Some("100.64.0.20".into()))));
        assert!(clients.contains(&(token_id(&second), None)));
        assert!(state.revoke_client("../server-identity").is_err());
        state.revoke_client(&token_id(&first)).unwrap();
        assert!(!state.allows(&first));
        assert!(state.allows(&second));
        assert_eq!(state.identity().unwrap().certificate, certificate);
    }

    #[test]
    fn desktop_preferences_and_local_pairing_are_independent() {
        let directory = tempfile::tempdir().unwrap();
        let state = State::at(directory.path().to_owned()).unwrap();
        let listen = "127.0.0.1:8484".parse().unwrap();
        state
            .save_desktop_settings(DesktopSettings {
                role: Role::Client,
                listen,
            })
            .unwrap();
        let pair = Pairing {
            address: listen.to_string(),
            certificate: vec![3],
            token: [4; 32],
        };
        state.save_pairing(&pair).unwrap();
        assert_eq!(state.pairing().unwrap().unwrap().token, pair.token);
        state.forget_server().unwrap();
        state.forget_server().unwrap();
        assert!(state.pairing().unwrap().is_none());
        let settings = state.desktop_settings().unwrap().unwrap();
        assert!(matches!(settings.role, Role::Client));
        assert_eq!(settings.listen, listen);
    }
}
