//! Local MCP server and installation-specific access control.
mod operations;
mod server;

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::{rngs::OsRng, RngCore as _};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension as _};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

pub const DEFAULT_ADDRESS: &str = "127.0.0.1:53242";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Ошибка хранилища MCP: {0}")]
    Storage(#[from] rusqlite::Error),
    #[error("Ошибка MCP: {0}")]
    Io(#[from] std::io::Error),
    #[error("Укажите IP-адрес и порт, например 127.0.0.1:53242")]
    Address,
    #[error("Не удалось запустить MCP-сервер: {0}")]
    Server(String),
    #[error("Повреждена настройка MCP: {0}")]
    InvalidSetting(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Read,
    Write,
}
impl Permission {
    fn code(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

#[derive(Clone, Debug)]
pub struct KeyInfo {
    pub id: i64,
    pub suffix: String,
    pub permission: Permission,
}
#[derive(Clone, Debug)]
pub struct Settings {
    pub enabled: bool,
    pub address: String,
}

/// The access database is separate from application backups and never contains plaintext keys.
#[derive(Clone)]
pub struct Store {
    path: PathBuf,
}
impl Store {
    pub fn open(path: &Path) -> Result<Self, Error> {
        if !path.exists() {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                opts.mode(0o600);
            }
            match opts.open(path) {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        let store = Self {
            path: path.to_owned(),
        };
        let c = store.connection()?;
        c.execute_batch("CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS keys (id INTEGER PRIMARY KEY, digest BLOB NOT NULL UNIQUE, suffix TEXT NOT NULL, permission TEXT NOT NULL CHECK(permission IN ('read','write')));")?;
        Ok(store)
    }
    fn connection(&self) -> Result<Connection, Error> {
        let c = Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        c.busy_timeout(Duration::from_secs(5))?;
        Ok(c)
    }
    pub fn settings(&self) -> Result<Settings, Error> {
        let c = self.connection()?;
        let get = |key| {
            c.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
                r.get::<_, String>(0)
            })
            .optional()
        };
        let enabled = match get("enabled")?.as_deref() {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => return Err(Error::InvalidSetting("enabled")),
        };
        let address = get("address")?.unwrap_or_else(|| DEFAULT_ADDRESS.into());
        Ok(Settings { enabled, address })
    }
    fn set_settings(&self, enabled: bool, address: &str) -> Result<(), Error> {
        let mut c = self.connection()?;
        let tx = c.transaction()?;
        for (k, v) in [
            ("enabled", if enabled { "true" } else { "false" }),
            ("address", address),
        ] {
            tx.execute("INSERT INTO settings (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![k,v])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn create_key(&self, permission: Permission) -> Result<String, Error> {
        let mut bytes = [0u8; 32];
        OsRng.try_fill_bytes(&mut bytes).map_err(|error| {
            Error::Server(format!("Не удалось создать случайный ключ: {error}"))
        })?;
        let key = format!("sk-finance-ap-{}", URL_SAFE_NO_PAD.encode(bytes));
        let digest = Sha256::digest(key.as_bytes());
        let suffix = &key[key.len() - 6..];
        self.connection()?.execute(
            "INSERT INTO keys(digest,suffix,permission) VALUES (?1,?2,?3)",
            params![digest.as_slice(), suffix, permission.code()],
        )?;
        Ok(key)
    }
    pub fn keys(&self) -> Result<Vec<KeyInfo>, Error> {
        let c = self.connection()?;
        let mut s = c.prepare("SELECT id,suffix,permission FROM keys ORDER BY id")?;
        let values = s
            .query_map([], |r| {
                let p: String = r.get(2)?;
                let permission = match p.as_str() {
                    "read" => Permission::Read,
                    "write" => Permission::Write,
                    _ => return Err(rusqlite::Error::InvalidQuery),
                };
                Ok(KeyInfo {
                    id: r.get(0)?,
                    suffix: r.get(1)?,
                    permission,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(values)
    }
    pub fn revoke(&self, id: i64) -> Result<(), Error> {
        self.connection()?
            .execute("DELETE FROM keys WHERE id=?1", [id])?;
        Ok(())
    }
    fn authorize(&self, token: &str) -> Result<Option<Permission>, Error> {
        if !token.starts_with("sk-finance-ap-") || token.len() != 57 {
            return Ok(None);
        }
        let digest = Sha256::digest(token.as_bytes());
        let c = self.connection()?;
        let mut s = c.prepare("SELECT digest,permission FROM keys")?;
        let mut rows = s.query([])?;
        let mut found = None;
        while let Some(row) = rows.next()? {
            let saved: Vec<u8> = row.get(0)?;
            let p: String = row.get(1)?;
            if saved.len() == 32 && bool::from(saved.as_slice().ct_eq(digest.as_slice())) {
                found = match p.as_str() {
                    "read" => Some(Permission::Read),
                    "write" => Some(Permission::Write),
                    _ => None,
                };
            }
        }
        Ok(found)
    }
}

pub struct Controller {
    store: Store,
    database_path: PathBuf,
    task: Option<(tokio::sync::oneshot::Sender<()>, JoinHandle<()>)>,
    revision: Arc<AtomicU64>,
    pub error: Option<String>,
}
impl Controller {
    pub fn new(store: Store, database_path: PathBuf) -> Self {
        let mut c = Self {
            store,
            database_path,
            task: None,
            revision: Arc::new(AtomicU64::new(0)),
            error: None,
        };
        match c.store.settings() {
            Ok(s) if s.enabled => {
                if let Err(e) = c.start(&s.address) {
                    c.error = Some(e.to_string());
                }
            }
            Err(e) => c.error = Some(e.to_string()),
            _ => {}
        }
        c
    }
    pub fn store(&self) -> &Store {
        &self.store
    }
    pub fn running(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(|(_, task)| !task.is_finished())
    }
    pub fn status_error(&self) -> Option<String> {
        self.error.clone().or_else(|| {
            self.task
                .as_ref()
                .filter(|(_, task)| task.is_finished())
                .map(|_| "MCP-сервер неожиданно остановился".to_owned())
        })
    }
    pub fn revision(&self) -> Arc<AtomicU64> {
        self.revision.clone()
    }
    fn start(&mut self, address: &str) -> Result<(), Error> {
        let addr: SocketAddr = address.parse().map_err(|_| Error::Address)?;
        if addr.port() == 0 {
            return Err(Error::Address);
        }
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        let (stop, rx) = tokio::sync::oneshot::channel();
        let store = self.store.clone();
        let db = self.database_path.clone();
        let revision = self.revision.clone();
        let task = std::thread::Builder::new()
            .name("finance-mcp".into())
            .spawn(move || server::run(listener, Arc::new(store), db, revision, rx))?;
        self.task = Some((stop, task));
        Ok(())
    }
    pub fn configure(&mut self, enabled: bool, address: &str) -> Result<(), Error> {
        let addr: SocketAddr = address.parse().map_err(|_| Error::Address)?;
        if addr.port() == 0 {
            return Err(Error::Address);
        }
        let old = self.store.settings()?;
        if self.running() && enabled && old.address == address {
            return Ok(());
        }
        self.stop();
        if enabled {
            if let Err(e) = self.start(address) {
                if old.enabled {
                    let _ = self.start(&old.address);
                }
                self.error = Some(e.to_string());
                return Err(e);
            }
        }
        if let Err(e) = self.store.set_settings(enabled, address) {
            self.stop();
            if old.enabled {
                let _ = self.start(&old.address);
            }
            return Err(e);
        }
        self.error = None;
        Ok(())
    }
    pub fn stop(&mut self) {
        if let Some((tx, task)) = self.task.take() {
            let _ = tx.send(());
            let _ = task.join();
        }
    }

    /// Resumes the configured server after an aborted database import.
    pub fn resume(&mut self) -> Result<(), Error> {
        let settings = self.store.settings()?;
        if settings.enabled && !self.running() {
            self.stop();
            if let Err(error) = self.start(&settings.address) {
                self.error = Some(error.to_string());
                return Err(error);
            }
        }
        self.error = None;
        Ok(())
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use finance_core::{
        Currency, PaymentCardType, PaymentDocumentDetails, PaymentSystem, TransactionKind,
    };
    use rust_decimal::Decimal;
    use serde_json::{json, Value};
    use std::io::{Read as _, Write as _};

    fn request(address: &str, key: &str, body: Value) -> (String, Value) {
        let payload = body.to_string();
        let mut stream = std::net::TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        write!(stream,"POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {key}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{payload}",payload.len()).unwrap();
        let mut result = String::new();
        stream.read_to_string(&mut result).unwrap();
        let (header, body) = result.split_once("\r\n\r\n").unwrap();
        // hyper may encode the response with chunked transfer encoding.
        let parsed = if header
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
        {
            let (_, rest) = body.split_once("\r\n").unwrap();
            let (json, _) = rest.split_once("\r\n").unwrap();
            serde_json::from_str(json).unwrap()
        } else {
            serde_json::from_str(body).unwrap()
        };
        (header.to_owned(), parsed)
    }
    fn rpc(name: &str, args: Value) -> Value {
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})
    }

    #[test]
    fn keys_are_separate_hashed_and_revocable() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("access.db")).unwrap();
        let key = store.create_key(Permission::Read).unwrap();
        assert!(key.starts_with("sk-finance-ap-"));
        assert_eq!(store.authorize(&key).unwrap(), Some(Permission::Read));
        assert!(!std::fs::read(&store.path)
            .unwrap()
            .windows(key.len())
            .any(|x| x == key.as_bytes()));
        store.revoke(store.keys().unwrap()[0].id).unwrap();
        assert_eq!(store.authorize(&key).unwrap(), None);
    }

    #[test]
    fn mcp_enforces_permissions_and_updates_card_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        let db = finance_db::initialize(&path).unwrap();
        let bank = finance_db::save_bank(&db, None, "Банк", "").unwrap();
        let card = finance_db::save_payment_document(
            &db,
            None,
            &PaymentDocumentDetails {
                name: None,
                bank_id: bank,
                payment_system: PaymentSystem::Visa,
                card_type: PaymentCardType::Debit,
                amount: Decimal::new(1000, 2),
                currency: Some(Currency::Rub),
                due_date: None,
                grace_period_days: None,
                next_payment_amount: None,
                affects_deposit_rate: false,
                min_monthly_spend: None,
                savings_ids: vec![],
            },
        )
        .unwrap();
        let category =
            finance_db::list_categories(&db, TransactionKind::Income, false).unwrap()[0].id;
        let store = Store::open(&dir.path().join("access.db")).unwrap();
        let read = store.create_key(Permission::Read).unwrap();
        let write = store.create_key(Permission::Write).unwrap();
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let address = format!("127.0.0.1:{port}");
        let mut controller = Controller::new(store.clone(), path);
        controller.configure(true, &address).unwrap();
        let args = json!({"kind":"income","date":"2026-01-02","category_id":category,"amount":"1.23","currency":"RUB","payment_document_id":card});
        let (status, _) = request(
            &address,
            "invalid",
            rpc("list_data", json!({"dataset":"banks"})),
        );
        assert!(status.contains("401"));
        let (_, v) = request(&address, &read, rpc("add_transaction", args.clone()));
        assert_eq!(v["result"]["isError"], true);
        assert_eq!(
            finance_db::list_transactions(&db, TransactionKind::Income, None, None, None, None, "")
                .unwrap()
                .len(),
            0
        );
        let (_, v) = request(&address, &write, rpc("add_transaction", args));
        assert_eq!(v["result"]["isError"], false);
        assert_eq!(
            finance_db::list_payment_documents(&db, None, None, None).unwrap()[0].amount,
            Decimal::new(1123, 2)
        );
        let (_, v) = request(
            &address,
            &read,
            rpc("list_data", json!({"dataset":"incomes","limit":1})),
        );
        assert_eq!(
            v["result"]["structuredContent"]["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            v["result"]["structuredContent"]["items"][0]["amount"],
            "1.23"
        );
        let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
        assert!(controller
            .configure(true, &occupied.local_addr().unwrap().to_string())
            .is_err());
        assert!(controller.running());
        assert!(request(
            &address,
            &write,
            rpc("list_data", json!({"dataset":"banks"}))
        )
        .0
        .contains("200"));
        let key_id = store
            .keys()
            .unwrap()
            .into_iter()
            .find(|k| k.permission == Permission::Read)
            .unwrap()
            .id;
        store.revoke(key_id).unwrap();
        let (status, _) = request(
            &address,
            &read,
            rpc("list_data", json!({"dataset":"banks"})),
        );
        assert!(status.contains("401"));
        let backup = dir.path().join("backup.db");
        finance_db::export_database_backup(&db, &backup).unwrap();
        controller.stop();
        assert!(std::net::TcpStream::connect(&address).is_err());
        drop(db);
        finance_db::stage_database_import(&backup, &controller.database_path).unwrap();
        finance_db::restore_pending_database_import(&controller.database_path).unwrap();
        controller.resume().unwrap();
        assert!(request(
            &address,
            &write,
            rpc("list_data", json!({"dataset":"banks"}))
        )
        .0
        .contains("200"));
    }

    #[test]
    fn official_python_client_can_initialize_and_use_tools() {
        let Ok(python_path) = std::env::var("FINANCE_MCP_TEST_PYTHONPATH") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data.db");
        let _db = finance_db::initialize(&path).unwrap();
        let store = Store::open(&dir.path().join("access.db")).unwrap();
        let key = store.create_key(Permission::Read).unwrap();
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let address = format!("127.0.0.1:{port}");
        let mut controller = Controller::new(store, path);
        controller.configure(true, &address).unwrap();
        let code = r#"
import asyncio, os, httpx, ssl, subprocess, tempfile
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client
async def check(url, verify=True):
    async with httpx.AsyncClient(headers={'Authorization':'Bearer '+os.environ['FINANCE_TEST_KEY']}, verify=verify, trust_env=False) as http:
        async with streamable_http_client(url, http_client=http) as (read, write, _):
            async with ClientSession(read, write) as session:
                await session.initialize()
                result = await session.list_tools()
                assert any(t.name == 'list_data' for t in result.tools)
                response = await session.call_tool('list_data', {'dataset':'banks'})
                assert not response.isError and response.structuredContent['items'] == []
async def main():
    address=os.environ['FINANCE_TEST_ADDR']
    await check('http://'+address+'/mcp')
    with tempfile.TemporaryDirectory() as d:
        cert, key = d+'/cert.pem', d+'/key.pem'
        subprocess.run(['openssl','req','-x509','-newkey','rsa:2048','-nodes','-keyout',key,'-out',cert,'-days','1','-subj','/CN=localhost'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        context=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        async def bridge(reader, writer):
            host, port = address.split(':')
            upstream, out = await asyncio.open_connection(host, int(port))
            async def pump(src, dst):
                try:
                    while data := await src.read(65536):
                        dst.write(data)
                        await dst.drain()
                finally:
                    dst.close()
            await asyncio.gather(pump(reader, out), pump(upstream, writer), return_exceptions=True)
        proxy=await asyncio.start_server(bridge, '127.0.0.1', 0, ssl=context)
        async with proxy:
            port=proxy.sockets[0].getsockname()[1]
            await check('https://127.0.0.1:'+str(port)+'/mcp', verify=False)
asyncio.run(main())
"#;
        let status = std::process::Command::new("python3")
            .args(["-c", code])
            .env("PYTHONPATH", python_path)
            .env("FINANCE_TEST_KEY", key)
            .env("FINANCE_TEST_ADDR", address)
            .status()
            .unwrap();
        assert!(status.success());
    }
}
