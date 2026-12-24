//! qBittorrent's Web API over HTTP, signing in when it asks for that.

use std::{sync::Mutex, time::Duration};

use reqwest::{
    Method, RequestBuilder, Response, StatusCode,
    header::{COOKIE, SET_COOKIE},
    multipart::{Form, Part},
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::model::QbtLogin;
use crate::api::ApiError;

const TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// It wants a login, or didn't accept the one it got.
    Login(String),
    /// No answer.
    Unreachable(String),
    /// It answered with an error.
    Refused(StatusCode, String),
}

impl From<Failure> for ApiError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Login(message) | Failure::Unreachable(message) => Self::unavailable(message),
            Failure::Refused(StatusCode::NOT_FOUND, _) => {
                Self::not_found("qBittorrent no longer has that torrent")
            }
            Failure::Refused(status, message) => Self::invalid(match message.trim() {
                "" => format!("qBittorrent answered {status}"),
                message => format!("qBittorrent: {message}"),
            }),
        }
    }
}

pub type Fallible<T> = Result<T, Failure>;

pub struct Client {
    http: reqwest::Client,
    pub url: String,
    login: QbtLogin,
    cookie: Mutex<Option<String>>,
    /// Set once the login was turned down. Trying it again would only get
    /// this machine banned.
    rejected: Mutex<Option<String>>,
}

impl Client {
    pub fn new(url: &str, login: QbtLogin) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .connect_timeout(CONNECT_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                // Never send a local request through a proxy.
                .no_proxy()
                .build()
                .expect("an HTTP client with default TLS settings always builds"),
            url: url.trim_end_matches('/').to_string(),
            login,
            cookie: Mutex::default(),
            rejected: Mutex::default(),
        }
    }

    fn has_password(&self) -> bool {
        !self.login.username.is_empty() || !self.login.password.is_empty()
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        let mut request = self
            .http
            .request(method, format!("{}/api/v2/{path}", self.url));
        if !self.login.api_key.is_empty() {
            request = request.bearer_auth(&self.login.api_key);
        }
        if let Some(cookie) = &*self.cookie.lock().expect("cookie poisoned") {
            request = request.header(COOKIE, cookie);
        }
        request
    }

    fn keep_cookie(&self, response: &Response) {
        let cookie = response
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| value.split(';').next())
            .find(|pair| pair.contains("SID"));
        if let Some(cookie) = cookie {
            *self.cookie.lock().expect("cookie poisoned") = Some(cookie.to_string());
        }
    }

    fn unreachable(&self, error: &reqwest::Error) -> Failure {
        let place = self.url.split("://").last().unwrap_or(&self.url);
        Failure::Unreachable(if error.is_timeout() {
            format!("qBittorrent at {place} took too long to answer")
        } else {
            format!("qBittorrent at {place} isn't answering")
        })
    }

    async fn sign_in(&self) -> Fallible<()> {
        if let Some(reason) = self.rejected.lock().expect("login poisoned").clone() {
            return Err(Failure::Login(reason));
        }
        if !self.has_password() {
            return Err(Failure::Login(if self.login.api_key.is_empty() {
                "qBittorrent needs a login".into()
            } else {
                "qBittorrent didn't accept that API key".into()
            }));
        }
        let form = [
            ("username", &self.login.username),
            ("password", &self.login.password),
        ];
        let response = self
            .http
            .post(format!("{}/api/v2/auth/login", self.url))
            .form(&form)
            .send()
            .await
            .map_err(|error| self.unreachable(&error))?;
        self.keep_cookie(&response);
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        // Older versions answer 200 "Fails."; newer ones 401.
        if status.is_success() && body.trim() != "Fails." {
            return Ok(());
        }
        let reason = if status == StatusCode::FORBIDDEN {
            "qBittorrent has blocked this machine after too many wrong logins; try again later"
        } else {
            "qBittorrent didn't accept that name and password"
        };
        *self.rejected.lock().expect("login poisoned") = Some(reason.into());
        Err(Failure::Login(reason.into()))
    }

    /// Send a request, signing in first if qBittorrent wants that. `build` can
    /// run twice.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        build: impl Fn(RequestBuilder) -> RequestBuilder,
    ) -> Fallible<Response> {
        for attempt in 0..2 {
            let response = build(self.request(method.clone(), path))
                .send()
                .await
                .map_err(|error| self.unreachable(&error))?;
            self.keep_cookie(&response);
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            if matches!(status, StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED) {
                if attempt == 0 {
                    self.sign_in().await?;
                    continue;
                }
                return Err(Failure::Login("qBittorrent refused the request".into()));
            }
            let body = response.text().await.unwrap_or_default();
            let body = if body.contains('<') || body.len() > 300 {
                String::new()
            } else {
                body
            };
            return Err(Failure::Refused(status, body));
        }
        unreachable!("the second attempt always returns")
    }

    pub async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Fallible<T> {
        let response = self
            .send(Method::GET, path, |request| request.query(query))
            .await?;
        response.json().await.map_err(|_| {
            Failure::Refused(StatusCode::BAD_GATEWAY, "its reply made no sense".into())
        })
    }

    pub async fn text(&self, path: &str) -> Fallible<String> {
        let response = self.send(Method::GET, path, |request| request).await?;
        response
            .text()
            .await
            .map_err(|error| self.unreachable(&error))
    }

    pub async fn post(&self, path: &str, form: &[(&str, String)]) -> Fallible<String> {
        let response = self
            .send(Method::POST, path, |request| request.form(form))
            .await?;
        Ok(response.text().await.unwrap_or_default())
    }

    /// Add a torrent from its file or its link.
    pub async fn add(
        &self,
        file: Option<&[u8]>,
        link: &str,
        fields: &[(&str, String)],
    ) -> Fallible<Value> {
        let response = self
            .send(Method::POST, "torrents/add", |request| {
                let mut form = Form::new();
                for (key, value) in fields {
                    form = form.text((*key).to_string(), value.clone());
                }
                form = match file {
                    Some(bytes) => form.part(
                        "torrents",
                        Part::bytes(bytes.to_vec()).file_name("upload.torrent"),
                    ),
                    None => form.text("urls", link.to_string()),
                };
                request.multipart(form)
            })
            .await?;
        let body = response.text().await.unwrap_or_default();
        if body.trim() == "Fails." {
            return Err(Failure::Refused(
                StatusCode::CONFLICT,
                "the torrent wasn't accepted; it may already be there".into(),
            ));
        }
        Ok(serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    /// Its version, if this really is qBittorrent and it lets us in.
    pub async fn version(&self) -> Fallible<String> {
        let version = self.text("app/version").await?;
        // AriaTUI itself answers part of this API, but not this one.
        self.text("app/buildInfo").await?;
        Ok(version.trim().trim_start_matches('v').to_string())
    }

    /// Whether qBittorrent's web page is what answers here.
    pub async fn is_qbittorrent(&self) -> bool {
        const PEEK: usize = 64 * 1024;
        let request = self.http.get(&self.url).timeout(Duration::from_secs(2));
        let Ok(mut response) = request.send().await else {
            return false;
        };
        let mut page = Vec::new();
        while let Ok(Some(chunk)) = response.chunk().await {
            page.extend_from_slice(&chunk);
            if page.len() > PEEK {
                break;
            }
        }
        String::from_utf8_lossy(&page).contains("qBittorrent")
    }
}
