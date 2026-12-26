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
    serde::Deserialize,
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

pub(crate) async fn projects(
    State(server): State<Server>,
) -> Result<Json<Vec<ProjectEntry>>, ApiError> {
    let paths = server.listing.projects().await?;
    let entry = |path: String| {
        let file = path.rsplit('/').next().unwrap_or(&path);
        let name = file.rsplit_once('.').map_or(file, |(name, _)| name).to_owned();
        ProjectEntry { path, name }
    };
    Ok(Json(paths.into_iter().map(entry).collect()))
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
) -> Result<Json<ProjectInfo>, ApiError> {
    Ok(Json(project_info(open(&server, query).await?.latest())))
}

pub(crate) async fn scene(
    State(server): State<Server>,
    query: Parameters<SceneQuery>,
) -> Result<Response, ApiError> {
    let SceneQuery { project, sheet } = parameters(query)?;
    let project = server.projects.open(&project).await?;
    let project = project.latest();
    let Some(sheet) = project.sheet(&sheet) else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "there is no such sheet"));
    };
    let Position { instance, revision } = position(project);
    let headers = [
        (header::CONTENT_TYPE.as_str(), "application/octet-stream".to_owned()),
        (INSTANCE_HEADER, instance),
        (REVISION_HEADER, revision.to_string()),
    ];
    Ok((headers, Bytes::from_owner(sheet.scene().clone())).into_response())
}

fn position(project: &LiveProject) -> Position {
    let position = project.position();
    Position { instance: position.instance.to_string(), revision: position.revision }
}

pub(crate) fn project_info(project: &LiveProject) -> ProjectInfo {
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
        position: position(project),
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
