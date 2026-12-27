//! A plugin pane that names a page (ADR-0080), served at `/artifacts/<pane>/` like a web pane's
//! artifact: a request goes to the port wheeld gave the plugin's backend (`WHEEL_PLUGIN_PORT`),
//! which is started when it is not running, or to the package's folder when it has no backend.
use std::sync::Arc;

use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use wheel_proto::ServerMsg;

use crate::backends::Source;
use crate::plugins::PluginPage;
use crate::proxy::Down;
use crate::server::AppState;

/// What wheeld tells a backend about the pane whose page asks: its id, its space, the project the
/// plugin was found from, and the pane's own folder, which a script reads as `data.cwd`.
const PANE: HeaderName = HeaderName::from_static("wheel-pane");
const SPACE: HeaderName = HeaderName::from_static("wheel-space");
const PROJECT: HeaderName = HeaderName::from_static("wheel-project");
const DIR: HeaderName = HeaderName::from_static("wheel-dir");
/// The instance's `WHEEL_PLUGIN_KEY`: anything else on this machine, or a page in any browser, can
/// reach the port too, and a backend tells those apart by it.
const KEY: HeaderName = HeaderName::from_static("wheel-key");

/// The backend instance that last answered a pane's page.
pub(crate) struct Answered {
    /// The package the backend is of.
    key: String,
    /// The instance; 0 when none could answer.
    instance: u64,
}

impl AppState {
    /// Whether `pane` is a plugin pane whose manifest names a page, as the layout says.
    pub(crate) fn shows_plugin_page(&self, pane: &str) -> bool {
        matches!(
            wheel_proto::shown_pane(&self.spaces.lock().unwrap().spaces, pane),
            Some((_, wheel_proto::PaneKind::Plugin { page: Some(_), .. }))
        )
    }

    /// Backend `instance` of package `key` runs: every page another instance answered, or that
    /// was told there was none, loads again.
    pub(crate) fn plugin_pages_up(&self, key: &str, instance: u64) {
        let mut stale = Vec::new();
        for (pane, answered) in self.page_backends.lock().unwrap().iter_mut() {
            if answered.key == key && answered.instance != instance {
                answered.instance = instance;
                stale.push(pane.clone());
            }
        }
        for source in stale {
            tracing::info!(pane = %source, %key, "plugin backend started again; its page reloaded");
            // A mirror's requests arrive under its source's id, and its page is one of its own.
            let shown: Vec<String> = {
                let spaces = self.spaces.lock().unwrap();
                let ids = spaces.spaces.iter().flat_map(crate::spaces::space_panes).map(|(id, _)| id);
                ids.filter(|id| wheel_proto::shown_pane(&spaces.spaces, id).is_some_and(|(s, _)| s == source)).map(str::to_string).collect()
            };
            for pane in shown {
                let _ = self.global.send(ServerMsg::PaneReload { pane });
            }
        }
    }

    fn page_answered(&self, pane: &str, key: String, instance: u64) {
        self.page_backends.lock().unwrap().insert(pane.to_string(), Answered { key, instance });
    }
}

/// Answer `req`, authorized, for `path` under the page of plugin pane `pane`.
pub(crate) async fn serve(state: &Arc<AppState>, pane: &str, path: &str, via: &str, cookie: &str, page: Result<PluginPage, String>, mut req: axum::extract::Request) -> Response {
    let page = match page {
        Ok(page) => page,
        Err(why) => return refused(pane, via, StatusCode::NOT_FOUND, &why),
    };
    // `.wheel/` is wheeld's: a name it does not serve is not the plugin's to answer.
    if path == ".wheel" || path.starts_with(".wheel/") {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    if path.is_empty() {
        // The page's relative addresses resolve against its own path. Clients open that path; this is for a browser.
        let query = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
        let page = crate::plugins::page_path(&page.page);
        let Ok(location) = HeaderValue::from_str(&format!("/artifacts/{pane}/{page}{query}")) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        return (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, location), (header::CACHE_CONTROL, HeaderValue::from_static("no-store"))]).into_response();
    }
    if let Some(folder) = page.folder() {
        if !matches!(*req.method(), Method::GET | Method::HEAD) {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let Some(file) = crate::web::resolve(folder, "", path) else {
            return refused(pane, via, StatusCode::NOT_FOUND, &format!("{} has no file {path}", folder.display()));
        };
        if let Some(redirect) = crate::web::to_folder(via, req.uri(), folder, "", path) {
            return redirect;
        }
        let headers = req.headers().clone();
        let mut response = crate::web::serve_file(via, &file, &headers, req).await;
        crate::web::honour_opt_out(&mut response, &file);
        return response;
    }

    let plugin = &page.host.plugin;
    if page.external {
        return refused(pane, via, StatusCode::BAD_GATEWAY, &format!("plugin {plugin} is an [[external_backend]], which wheeld does not start and gives no port, so it can serve no page"));
    }
    if page.package.dir().is_none() {
        return refused(pane, via, StatusCode::NOT_FOUND, &format!("plugin {plugin} is compiled into wheeld and has no folder to serve a page from"));
    }
    let key = page.package.key();
    let source = Source::Package(Box::new(page.package.clone()));
    let started = async {
        let backend = state.backends.ensure(state, &source, &page.host.cwd).await?;
        if backend.pages().is_some() || backend.is_external() {
            return Ok(backend);
        }
        // It runs since before its manifest named a page.
        state.backends.restart(state, &source, &page.host.cwd).await?;
        state.backends.ensure(state, &source, &page.host.cwd).await
    };
    let backend = match started.await {
        Ok(backend) => backend,
        Err(why) => {
            state.page_answered(pane, key, 0);
            return refused(pane, via, StatusCode::BAD_GATEWAY, &format!("the backend of plugin {plugin} is not running: {why}"));
        }
    };
    state.page_answered(pane, key, backend.id());
    let Some((port, secret)) = backend.pages() else {
        return refused(pane, via, StatusCode::BAD_GATEWAY, &format!("wheeld connected to the backend of plugin {plugin} (`[backend] connect`) and did not start it, so it has no WHEEL_PLUGIN_PORT to serve a page on"));
    };
    for (name, value) in [(PANE, pane), (SPACE, &page.host.space), (PROJECT, &page.host.cwd), (DIR, &page.host.dir), (KEY, &secret)] {
        // `remove` takes every copy the page sent out.
        req.headers_mut().remove(&name);
        if let Ok(value) = HeaderValue::from_str(&wheel_proto::percent_encode(value)) {
            req.headers_mut().insert(name, value);
        }
    }
    let query = req.uri().query().map(str::to_string);
    match crate::proxy::forward_port(port, &format!("/artifacts/{pane}"), query, via, cookie, None, None, req).await {
        Ok(mut response) => {
            // A client keeps a file that names no rule and shows it again after the page reloads.
            response.headers_mut().entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-cache"));
            // A backend that sends a policy of its own keeps it; that is how its page opts out.
            crate::web::add_content_policy(&mut response);
            response
        }
        Err(Down::Refused(e)) => refused(pane, via, StatusCode::BAD_GATEWAY, &format!("the backend of plugin {plugin} runs but nothing listens on 127.0.0.1:{port}, its WHEEL_PLUGIN_PORT: {e}")),
        Err(Down::NoAnswer(e)) => refused(pane, via, StatusCode::BAD_GATEWAY, &format!("the backend of plugin {plugin} did not answer on 127.0.0.1:{port}: {e}")),
    }
}

/// A page that says why there is none, in Wheel's own style.
fn refused(pane: &str, via: &str, status: StatusCode, why: &str) -> Response {
    tracing::warn!(via, status = status.as_u16(), %why, "plugin page refused");
    let why = why.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let body = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><link rel=stylesheet href=\"/artifacts/{pane}/.wheel/wheel.css\"><title>Page unavailable</title><body><main style=\"padding:16px\"><p>{why}</p></main>"
    );
    (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], body).into_response()
}
