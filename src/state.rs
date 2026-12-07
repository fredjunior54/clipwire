use ring::digest::{digest, SHA256};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::env;
use std::fs::{self, DirBuilder};
use std::io::{self, Write};
use std::net::SocketAddr;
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
#[serde(rename_all = "lowercase")]
pub enum Role {
    Server,
    Client,
}

#[derive(Deserialize, Serialize)]
pub struct DesktopSettings {
    pub role: Option<Role>,
    pub listen: std::net::SocketAddr,
    #[serde(default)]
    pub client_host: String,
    #[serde(default = "default_port")]
    pub client_port: u16,
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

#[derive(Deserialize, Serialize)]
struct LegacySettings {
    role: Role,
    listen: std::net::SocketAddr,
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
        let path = self.0.join("settings.json");
        match fs::read(&path) {
            Ok(bytes) => {
                return serde_json::from_slice(&bytes)
                    .map(Some)
                    .map_err(|e| format!("Invalid {}: {e}", path.display()))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("Cannot read {}: {e}", path.display())),
        }
        let Some(legacy) = load::<LegacySettings>(&self.0.join("desktop-settings"))? else {
            return Ok(None);
        };
        let pairing = self.pairing()?;
        let (host, port) = pairing
            .as_ref()
            .and_then(|pairing| pairing.address.rsplit_once(':'))
            .unwrap_or(("", ""));
        let settings = DesktopSettings {
            role: Some(legacy.role),
            listen: legacy.listen,
            client_host: host.trim_matches(['[', ']']).into(),
            client_port: port.parse().unwrap_or(DEFAULT_PORT),
        };
        self.save_desktop_settings(&settings)?;
        Ok(Some(settings))
    }

    pub fn save_desktop_settings(&self, settings: &DesktopSettings) -> Result<(), String> {
        let mut bytes = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        staged_bytes(&self.0, &bytes)?
            .persist(self.0.join("settings.json"))
            .map(|_| ())
            .map_err(|e| format!("Save desktop settings: {e}"))
    }

    pub fn reset(
        &self,
        role: Role,
        mut settings: DesktopSettings,
    ) -> Result<DesktopSettings, String> {
        match role {
            Role::Server => {
                let clients = self.0.join("paired-clients");
                if let Err(error) = fs::remove_dir_all(&clients) {
                    if error.kind() != io::ErrorKind::NotFound {
                        return Err(format!("Remove paired clients: {error}"));
                    }
                }
                remove_file(&self.0.join("server-identity"))
                    .map_err(|e| format!("Remove server identity: {e}"))?;
                settings.listen = SocketAddr::from(([0, 0, 0, 0], DEFAULT_PORT));
            }
            Role::Client => {
                self.forget_server()?;
                settings.client_host.clear();
                settings.client_port = DEFAULT_PORT;
            }
        }
        settings.role = None;
        self.save_desktop_settings(&settings)?;
        remove_file(&self.0.join("desktop-settings"))
            .map_err(|e| format!("Remove legacy settings: {e}"))?;
        Ok(settings)
    }

    pub fn pairing(&self) -> Result<Option<Pairing>, String> {
        load(&self.0.join("paired-server"))
    }

    pub fn forget_server(&self) -> Result<(), String> {
        remove_file(&self.0.join("paired-server")).map_err(|e| format!("Remove saved pairing: {e}"))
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

fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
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
    staged_bytes(directory, &bytes)
}

fn staged_bytes(directory: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile, String> {
    let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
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
    fn migrates_only_plain_preferences_from_the_legacy_settings() {
        let directory = tempfile::tempdir().unwrap();
        let state = State::at(directory.path().to_owned()).unwrap();
        let legacy = LegacySettings {
            role: Role::Client,
            listen: "127.0.0.1:8484".parse().unwrap(),
        };
        fs::write(
            directory.path().join("desktop-settings"),
            bincode::serialize(&legacy).unwrap(),
        )
        .unwrap();
        let pairing = Pairing {
            address: "[::1]:9000".into(),
            certificate: vec![3],
            token: [4; 32],
        };
        state.save_pairing(&pairing).unwrap();
        let paired_path = directory.path().join("paired-server");
        let original_pairing = fs::read(&paired_path).unwrap();

        let settings = state.desktop_settings().unwrap().unwrap();
        assert!(matches!(settings.role, Some(Role::Client)));
        assert_eq!(settings.listen, legacy.listen);
        assert_eq!(settings.client_host, "::1");
        assert_eq!(settings.client_port, 9000);
        let json: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.path().join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"role": "client", "listen": "127.0.0.1:8484", "client_host": "::1", "client_port": 9000})
        );
        assert_eq!(fs::read(&paired_path).unwrap(), original_pairing);
    }

    #[test]
    fn reset_clears_only_the_selected_role_and_restores_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let state = State::at(directory.path().to_owned()).unwrap();
        let server_path = directory.path().join("server-identity");
        let original_identity = state.identity().unwrap().certificate;
        let listen = "127.0.0.1:9000".parse().unwrap();
        let token = [2; 32];
        state.allow(&token, Some("127.0.0.1")).unwrap();
        let pairing = Pairing {
            address: "example.test:9001".into(),
            certificate: vec![3],
            token: [4; 32],
        };
        state.save_pairing(&pairing).unwrap();
        let settings = DesktopSettings {
            role: Some(Role::Client),
            listen,
            client_host: "example.test".into(),
            client_port: 9001,
        };
        let _lock = state.instance_lock().unwrap();
        fs::write(directory.path().join("unrelated"), "keep").unwrap();

        let after_client_reset = state.reset(Role::Client, settings).unwrap();
        assert!(after_client_reset.role.is_none());
        assert_eq!(after_client_reset.listen, listen);
        assert_eq!(after_client_reset.client_host, "");
        assert_eq!(after_client_reset.client_port, DEFAULT_PORT);
        assert!(state.pairing().unwrap().is_none());
        assert!(state.allows(&token));
        assert_eq!(state.identity().unwrap().certificate, original_identity);

        state.save_pairing(&pairing).unwrap();
        let settings = DesktopSettings {
            role: Some(Role::Server),
            listen,
            client_host: "example.test".into(),
            client_port: 9001,
        };
        state.reset(Role::Server, settings).unwrap();
        let after_restart = state.desktop_settings().unwrap().unwrap();
        assert!(after_restart.role.is_none());
        assert_eq!(
            after_restart.listen,
            SocketAddr::from(([0, 0, 0, 0], DEFAULT_PORT))
        );
        assert_eq!(after_restart.client_host, "example.test");
        assert_eq!(after_restart.client_port, 9001);
        assert!(!state.allows(&token));
        assert!(!server_path.exists());
        assert_eq!(state.pairing().unwrap().unwrap().token, pairing.token);
        assert!(directory.path().join("instance.lock").exists());
        assert!(directory.path().join("unrelated").exists());
    }

    #[test]
    fn desktop_preferences_and_local_pairing_are_independent() {
        let directory = tempfile::tempdir().unwrap();
        let state = State::at(directory.path().to_owned()).unwrap();
        let listen = "127.0.0.1:8484".parse().unwrap();
        state
            .save_desktop_settings(&DesktopSettings {
                role: Some(Role::Client),
                listen,
                client_host: "my-server".into(),
                client_port: 9000,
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
        assert!(matches!(settings.role, Some(Role::Client)));
        assert_eq!(settings.listen, listen);
    }
}
