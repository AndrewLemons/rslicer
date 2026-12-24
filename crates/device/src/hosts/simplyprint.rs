//! SimplyPrint. The file is parked in the user's account and the job continues on their web page.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Mutex;

use super::{prepare, text_of};
use crate::error::{Error, Result};
use crate::http::{Auth, Body, FileSlice, Form, Http, Request, Response};
use crate::login::{SIMPLYPRINT_CLIENT, Tokens};
use crate::net::encode;
use crate::printer::{Capabilities, DeviceInfo, HostKind, Printer, PrinterConfig, UploadJob, Uploaded};
use crate::secret::{Credentials, SecretKind, SecretStore};
use crate::tls::Tls;
use crate::transfer::Transfer;

const SINGLE_UPLOAD_LIMIT: u64 = 100_000_000;
const CHUNK: u64 = SINGLE_UPLOAD_LIMIT - 1_000_000;

pub struct SimplyPrint {
    http: Http,
    home: String,
    api: String,
    tokens: Mutex<Tokens>,
    /// Where renewed tokens go. The old refresh token stops working, so losing the new one logs the user out.
    store: Option<(Arc<dyn SecretStore>, String)>,
    single_limit: u64,
    chunk: u64,
}

impl SimplyPrint {
    pub fn new(
        config: &PrinterConfig,
        credentials: Credentials,
        store: Option<Arc<dyn SecretStore>>,
    ) -> Result<Self> {
        Ok(Self {
            http: Http::new(Tls::new(&config.trust)?)?,
            home: "https://simplyprint.io".into(),
            api: "https://api.simplyprint.io".into(),
            tokens: Mutex::new(Tokens { access: credentials.api_key, refresh: credentials.refresh_token }),
            store: store.map(|store| (store, config.id.clone())),
            single_limit: SINGLE_UPLOAD_LIMIT,
            chunk: CHUNK,
        })
    }

    /// Sends with the current token; an expired one is renewed once.
    async fn call(&self, build: impl Fn() -> Request) -> Result<Response> {
        let used = self.tokens.lock().await.access.clone();
        if used.is_empty() {
            return Err(Error::Unauthorized("log in to SimplyPrint first".into()));
        }
        let request =
            |token| build().auth(&Auth::Bearer(token)).header("user-agent", "SimplyPrint Orca Plugin");
        let first = request(used.clone());
        let transfer = first.transfer.clone().map(|transfer| (transfer.sent(), transfer));
        let answer = self.http.exchange(first).await?;
        if answer.status != 401 {
            return answer.success();
        }
        let token = {
            let mut tokens = self.tokens.lock().await;
            // Another request may have renewed it meanwhile.
            if tokens.access == used {
                let form = Form::new()
                    .text("grant_type", "refresh_token")
                    .text("client_id", SIMPLYPRINT_CLIENT)
                    .text("refresh_token", tokens.refresh.expose());
                let answer =
                    self.http.send(Request::post(format!("{}/oauth2/Token", self.api), form.body())).await?;
                *tokens = Tokens::parse(&answer.json()?)?;
                if let Some((store, id)) = &self.store {
                    store.set(id, SecretKind::ApiKey, &tokens.access).await?;
                    store.set(id, SecretKind::RefreshToken, &tokens.refresh).await?;
                }
            }
            tokens.access.clone()
        };
        if let Some((sent, transfer)) = transfer {
            transfer.rewind(sent);
        }
        self.http.send(request(token)).await
    }

    /// Orca: SimplyPrint.cpp::do_temp_upload
    async fn finish(&self, name: &str, form: impl Fn() -> Body, transfer: &Transfer) -> Result<Uploaded> {
        let url = format!("{}/api/files/TempUpload", self.home);
        let answer = self.call(|| Request::post(&*url, form()).transfer(transfer)).await?.json()?;
        let id = answer.get("uuid").and_then(Value::as_str);
        let id = id.ok_or_else(|| Error::Malformed("no file id in the answer".into()))?;
        let page =
            format!("{}/panel?import={}&filename={}", self.home, encode(&format!("tmp:{id}")), encode(name));
        Ok(Uploaded { path: name.to_owned(), open_url: Some(page), ..Uploaded::default() })
    }

    async fn upload_chunks(&self, name: &str, file: &FileSlice, transfer: &Transfer) -> Result<Uploaded> {
        let total = file.total();
        let count = total.div_ceil(self.chunk);
        let endpoint = format!("{}/0/files/ChunkReceive", self.api);
        let mut started: Option<(String, String)> = None;
        let outcome = async {
            for index in 0..count {
                let offset = index * self.chunk;
                let rest = match &started {
                    None => format!("filename={}&chunks={count}&totalsize={total}", encode(name)),
                    Some((id, _)) => format!("id={}", encode(id)),
                };
                let url = format!("{endpoint}?i={index}&temp=true&{rest}");
                let part = file.part(offset, self.chunk.min(total - offset));
                let body = || Form::new().file("file", name, part.clone()).body();
                let answer = self.call(|| Request::post(&*url, body()).transfer(transfer)).await?;
                if started.is_none() {
                    let answer = answer.json()?;
                    let id = answer.get("id").and_then(text_of);
                    let delete = answer.get("delete_token").and_then(text_of);
                    let received = id
                        .zip(delete)
                        .ok_or_else(|| Error::Malformed("no upload id in the answer".into()))?;
                    started = Some(received);
                }
            }
            let (id, _) = started.as_ref().ok_or_else(|| Error::InvalidConfig("the file is empty".into()))?;
            self.finish(name, || Form::new().text("chunkId", &**id).body(), transfer).await
        }
        .await;
        if outcome.is_err()
            && let Some((id, delete)) = &started
        {
            // Frees the space in the user's account. The upload's own error matters more than this one's.
            let url = format!("{endpoint}?id={}&temp=true&delete={}", encode(id), encode(delete));
            if let Err(error) = self.call(|| Request::get(&*url)).await {
                tracing::debug!(%error, "could not delete a partial upload");
            }
        }
        outcome
    }
}

#[async_trait]
impl Printer for SimplyPrint {
    fn kind(&self) -> HostKind {
        HostKind::SimplyPrint
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities { accepts_3mf: true, ..Capabilities::default() }
    }

    async fn test(&self) -> Result<DeviceInfo> {
        let url = format!("{}/oauth2/TokenInfo", self.api);
        self.call(|| Request::get(&*url).header("accept", "application/json")).await?;
        Ok(DeviceInfo { name: "SimplyPrint".into(), ..DeviceInfo::default() })
    }

    async fn upload(&self, job: &UploadJob, transfer: &Transfer) -> Result<Uploaded> {
        let file = prepare(job, transfer).await?;
        let name = job.file_name();
        if file.total() > self.single_limit {
            return self.upload_chunks(name, &file, transfer).await;
        }
        self.finish(name, || Form::new().file("file", name, file.clone()).body(), transfer).await
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::mock::{HttpMock, Reply, file_field, gcode_file};
    use crate::secret::MemorySecretStore;

    async fn service(
        respond: impl Fn(&crate::mock::Seen) -> Reply + Send + Sync + 'static,
    ) -> (HttpMock, SimplyPrint, Arc<MemorySecretStore>) {
        let http = HttpMock::start(Arc::new(respond)).await;
        let store = Arc::new(MemorySecretStore::default());
        let config = PrinterConfig { id: "p".into(), ..Default::default() };
        let credentials =
            Credentials { api_key: "old".into(), refresh_token: "r1".into(), ..Default::default() };
        let mut printer = SimplyPrint::new(&config, credentials, Some(store.clone())).unwrap();
        (printer.home, printer.api) = (http.url(), http.url());
        (printer.single_limit, printer.chunk) = (10, 8);
        (http, printer, store)
    }

    #[tokio::test]
    async fn an_expired_token_is_renewed_once_and_stored() {
        let (http, printer, store) = service(|request| match request.target.as_str() {
            "/oauth2/Token" => Reply::json(json!({"access_token": "new", "refresh_token": "r2"})),
            _ if request.header("authorization") == Some("Bearer new") => Reply::json(json!({"uuid": "U"})),
            _ => Reply::status(401, "expired"),
        })
        .await;
        let file = gcode_file(b"G1\n");
        let job =
            UploadJob { file: file.path().into(), remote_name: "a b.gcode".into(), ..Default::default() };
        let transfer = Transfer::new();
        let uploaded = printer.upload(&job, &transfer).await.unwrap();
        assert_eq!(
            uploaded.open_url.unwrap(),
            format!("{}/panel?import=tmp%3AU&filename=a%20b.gcode", http.url())
        );
        assert_eq!(transfer.progress().borrow().sent, 3, "the repeated body is not counted twice");
        assert_eq!(store.get("p", SecretKind::RefreshToken).await.unwrap().unwrap().expose(), "r2");
        let last = http.requests().pop().unwrap();
        assert_eq!(last.target, "/api/files/TempUpload");
        assert_eq!(last.header("user-agent"), Some("SimplyPrint Orca Plugin"));
        assert_eq!(last.form(), [("file", "a b.gcode", "G1\n")].map(file_field));
    }

    #[tokio::test]
    async fn large_files_go_in_chunks_and_are_cleaned_up_on_failure() {
        let (http, printer, _) = service(|request| {
            if request.target.starts_with("/0/files/ChunkReceive?i=0") {
                Reply::json(json!({"id": 7, "delete_token": "D"}))
            } else if request.target.contains("delete=") {
                Reply::text("")
            } else {
                Reply::status(500, "full")
            }
        })
        .await;
        let file = gcode_file(b"0123456789ab");
        let job = UploadJob { file: file.path().into(), remote_name: "a.gcode".into(), ..Default::default() };
        assert!(matches!(printer.upload(&job, &Transfer::new()).await, Err(Error::Http { status: 500, .. })));
        let targets: Vec<_> = http.requests().into_iter().map(|request| request.target).collect();
        assert_eq!(
            targets,
            [
                "/0/files/ChunkReceive?i=0&temp=true&filename=a.gcode&chunks=2&totalsize=12",
                "/0/files/ChunkReceive?i=1&temp=true&id=7",
                "/0/files/ChunkReceive?id=7&temp=true&delete=D",
            ]
        );
    }
}
