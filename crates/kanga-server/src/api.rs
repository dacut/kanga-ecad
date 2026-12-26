//! Ordinary requests.

use {
    crate::{Server, error::ApiError, open::OpenProject},
    axum::{
        Json,
        body::Bytes,
        extract::{Query, Request, State, rejection::QueryRejection},
        http::{HeaderMap, StatusCode, header},
        middleware::Next,
        response::{IntoResponse, Response},
    },
    kanga_live::LiveProject,
    kanga_protocol::{
        INSTANCE_HEADER, PROTOCOL_VERSION, Permission, Position, ProjectEntry, ProjectInfo,
        REVISION_HEADER, SessionInfo, SheetInfo,
    },
    serde::{Deserialize, Serialize},
    std::io,
};

#[derive(Debug, Deserialize)]
pub(crate) struct ProjectQuery {
    project: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SceneQuery {
    project: String,
    sheet: String,
}

/// The parameters of a request.
pub(crate) type Parameters<T> = Result<Query<T>, QueryRejection>;

pub(crate) fn parameters<T>(query: Parameters<T>) -> Result<T, ApiError> {
    query
        .map(|Query(parameters)| parameters)
        .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, error.body_text()))
}

/// Refuses requests for names that are not the server's.
///
/// A web page can have a name that at first leads to the page's own server and then to this one
/// (DNS rebinding). Browsers then let the page read what this server sends.
pub(crate) async fn check_host(
    State(server): State<Server>,
    request: Request,
    next: Next,
) -> Response {
    let host = host(request.headers()).map(without_port);
    if host.is_some_and(|host| server.hosts.iter().any(|name| name.eq_ignore_ascii_case(host))) {
        next.run(request).await
    } else {
        let message = "this server does not go by that name";
        ApiError::new(StatusCode::MISDIRECTED_REQUEST, message).into_response()
    }
}

/// The name in a request, with the port if there is one.
pub(crate) fn host(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::HOST)?.to_str().ok()
}

fn without_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        // The colon can also be in an IPv6 address, which is in brackets.
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}

pub(crate) async fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "there is nothing here")
}

pub(crate) async fn method_not_allowed() -> ApiError {
    ApiError::new(StatusCode::METHOD_NOT_ALLOWED, "this can only be read")
}

pub(crate) async fn session() -> Json<SessionInfo> {
    let permissions = vec![Permission::View];
    Json(SessionInfo { protocol_version: PROTOCOL_VERSION, permissions })
}

pub(crate) async fn projects(State(server): State<Server>) -> Result<Response, ApiError> {
    Ok(json_response(server.listing.projects().await?))
}

/// A list of [`ProjectEntry`] as JSON, for the projects with these paths.
pub(crate) fn project_entries(paths: Vec<String>) -> Bytes {
    let entry = |path: String| {
        let file = path.rsplit('/').next().unwrap_or(&path);
        let name = file.rsplit_once('.').map_or(file, |(name, _)| name).to_owned();
        ProjectEntry { path, name }
    };
    json(&paths.into_iter().map(entry).collect::<Vec<_>>())
}

/// What is sent to many is only turned into JSON once. Those who are slow to accept it then do not
/// each take memory for all of it.
pub(crate) fn json(value: &impl Serialize) -> Bytes {
    serde_json::to_vec(value).expect("what the protocol has is valid JSON").into()
}

fn json_response(json: Bytes) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], json).into_response()
}

pub(crate) async fn open(
    server: &Server,
    query: Parameters<ProjectQuery>,
) -> Result<OpenProject, ApiError> {
    server.projects.open(&parameters(query)?.project).await
}

pub(crate) async fn project(
    State(server): State<Server>,
    query: Parameters<ProjectQuery>,
) -> Result<Response, ApiError> {
    Ok(json_response(open(&server, query).await?.latest().info.clone()))
}

pub(crate) async fn scene(
    State(server): State<Server>,
    query: Parameters<SceneQuery>,
) -> Result<Response, ApiError> {
    let SceneQuery { project, sheet } = parameters(query)?;
    let project = &server.projects.open(&project).await?.latest().live;
    let Some(sheet) = project.sheet(&sheet) else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "there is no such sheet"));
    };
    let Position { instance, revision } = position(project.position());
    let headers = [
        (header::CONTENT_TYPE.as_str(), "application/octet-stream".to_owned()),
        (INSTANCE_HEADER, instance),
        (REVISION_HEADER, revision.to_string()),
    ];
    Ok((headers, Bytes::from_owner(sheet.scene().clone())).into_response())
}

pub(crate) fn position(position: kanga_live::Position) -> Position {
    Position { instance: position.instance.to_string(), revision: position.revision }
}

/// The [`ProjectInfo`] of a project as JSON, unless that is longer than `max_bytes`.
pub(crate) fn project_info(project: &LiveProject, max_bytes: usize) -> Result<Bytes, ApiError> {
    let too_long = || {
        let message =
            format!("the names of the sheets and the problems take more than {max_bytes} bytes");
        ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, message)
    };
    // First without what JSON adds, so that there is no copy of texts that are too long.
    let of_sheet = |info: &kanga_live::SheetInfo| {
        let parent = info.parent.as_ref().map_or(0, String::len);
        [&info.id, &info.name, &info.page, &info.file].map(String::len).iter().sum::<usize>()
            + parent
    };
    let sheets = project.sheets().iter().map(|sheet| of_sheet(sheet.info())).sum::<usize>();
    let bytes = sheets + project.problems().iter().map(String::len).sum::<usize>();
    if bytes > max_bytes {
        return Err(too_long());
    }

    // Escaping can make them several times as long.
    let mut json = Limited { bytes: Vec::with_capacity(bytes), max_bytes };
    serde_json::to_writer(&mut json, &info_of(project)).map_err(|_| too_long())?;
    Ok(json.bytes.into())
}

/// Fails to write more than so many bytes.
struct Limited {
    bytes: Vec<u8>,
    max_bytes: usize,
}

impl io::Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.max_bytes - self.bytes.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn info_of(project: &LiveProject) -> ProjectInfo {
    let sheets = project.sheets().iter().map(|sheet| {
        let info = sheet.info().clone();
        SheetInfo {
            id: info.id,
            name: info.name,
            page: info.page,
            file: info.file,
            parent: info.parent,
            size: info.size_mm,
        }
    });
    ProjectInfo {
        position: position(project.position()),
        name: project.name().to_owned(),
        error: project.error().map(str::to_owned),
        problems: project.problems().to_vec(),
        sheets: sheets.collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports() {
        for (host, name) in [
            ("localhost", "localhost"),
            ("localhost:80", "localhost"),
            ("[::1]", "[::1]"),
            ("[::1]:8080", "[::1]"),
            ("example.com:x", "example.com:x"),
        ] {
            assert_eq!(without_port(host), name);
        }
    }
}
