//! A server for viewers of electronic designs.
//!
//! [`serve`] answers the requests that [`kanga_protocol`] describes, for the projects in a
//! [`Storage`]. When files of an open project change, its viewers get the changes.
//!
//! Projects are opened when somebody first asks for them and closed when nobody has for a while.
//!
//! # Security
//!
//! There is no way to sign in yet: whoever can reach the server can see all projects in the
//! storage. It only answers requests for the names in [`ServerOptions::hosts`], and WebSockets only
//! from its own pages. Without that, any web page that its user visits could read the projects.
//!
//! Projects can come from strangers. [`Limits`] keep them from using too much memory. Viewers
//! cannot either: what is sent to many is shared, and connections that do not accept it are closed.
//!
//! Nothing is compressed, since that would take work and memory for each of them. The proxy that a
//! server needs for HTTPS can do so, also for scenes, which are `application/octet-stream`.
//!
//! There is no limit on the time that it takes to load a project. Usually, that only depends on its
//! size, but strangers can make projects that take much longer, and others have to wait for them
//! ([`Limits::loading_projects`]).

mod api;
mod connection;
mod error;
mod listing;
mod live_socket;
mod load;
mod open;

use {
    crate::{connection::serve_connections, listing::Listing, open::Projects},
    axum::{
        Router,
        http::{HeaderName, HeaderValue, header},
        middleware,
        routing::{any, get},
    },
    kanga_kicad_project::DesignLimits,
    kanga_storage::Storage,
    std::{path::PathBuf, sync::Arc, time::Duration},
    tokio::{net::TcpListener, sync::Semaphore},
    tower_http::{services::ServeDir, set_header::SetResponseHeaderLayer},
};

/// How a server works.
#[derive(Clone, Debug)]
pub struct ServerOptions {
    /// The names or addresses, without ports, by which browsers can reach the server. IPv6 addresses
    /// are in brackets.
    pub hosts: Vec<String>,

    /// Whether browsers reach the server with HTTPS, through a proxy, as it only has HTTP itself.
    /// Only pages from there can then follow projects, and only those with HTTP otherwise.
    pub https: bool,

    /// How often to look for changes to the files of open projects. A change is shown once the
    /// files stay the same for as long, so that they are not read while a program is still writing
    /// them.
    pub poll_interval: Duration,

    /// How long to keep a project open that nobody looks at.
    pub idle_time: Duration,

    /// How much projects can use.
    pub limits: Limits,

    /// The directory with the web viewer, as `npm run build` in `web` makes it. Without it, the
    /// server only answers requests for data.
    pub web: Option<PathBuf>,
}

/// What the web viewer's page can do. It only needs what is on this server, so if a name in a
/// design ever got into the page as code, it would not run.
const CONTENT_POLICY: &str = "default-src 'none'; connect-src 'self'; img-src 'self'; \
    script-src 'self'; style-src 'self'; base-uri 'none'; form-action 'none'; \
    frame-ancestors 'self'";

/// How much projects can use.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The most bytes in the files of a project.
    pub project_bytes: usize,

    /// The most files of a project.
    pub project_files: usize,

    /// The largest design.
    pub design: DesignLimits,

    /// The most bytes of memory that drawing a project can take, roughly. This is only needed while
    /// it is loaded.
    pub drawing_bytes: u64,

    /// The most bytes in the description of a project, which has the names of all sheets and what
    /// is wrong with the project.
    pub info_bytes: usize,

    /// The most projects that are open at the same time.
    pub open_projects: usize,

    /// The most projects that are loaded at the same time.
    pub loading_projects: usize,

    /// The most connections at the same time. More have to wait.
    pub connections: usize,

    /// The most viewers that can follow projects at the same time. Each needs one connection, and
    /// another now and then.
    pub viewers: usize,
}

/// For a server that only the computer it runs on can reach.
impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            hosts: ["localhost", "127.0.0.1", "[::1]"].map(str::to_owned).into(),
            https: false,
            poll_interval: Duration::from_millis(500),
            idle_time: Duration::from_secs(60),
            limits: Limits::default(),
            web: None,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            project_bytes: 256 << 20,
            project_files: 10_000,
            design: DesignLimits { bytes: 512 << 20, sheets: 2_000, depth: 100, memory: 1 << 30 },
            drawing_bytes: 1 << 30,
            info_bytes: 16 << 20,
            open_projects: 64,
            loading_projects: 2,
            connections: 2_000,
            viewers: 1_000,
        }
    }
}

/// What all requests share.
#[derive(Clone)]
struct Server {
    listing: Listing,
    projects: Projects,
    hosts: Arc<[String]>,
    https: bool,

    /// One for each viewer that can still connect.
    viewers: Arc<Semaphore>,
}

/// Serves the projects in `storage` to all who connect, for as long as this is polled.
///
/// A connection is closed when
///
/// - the headers of the next request do not arrive within 30 seconds,
/// - nothing was sent on it either way for five minutes, or
/// - the other side accepts less than 64 KiB in a minute although there is more.
pub async fn serve(listener: TcpListener, storage: Arc<dyn Storage>, options: ServerOptions) {
    let connections = options.limits.connections;
    serve_connections(listener, connections, router(storage, options)).await;
}

/// What [`serve`] answers requests with. It has to run in a Tokio runtime with a clock. This does
/// not see connections, so whoever uses it without [`serve`] has to limit those, and how long they
/// last.
pub fn router(storage: Arc<dyn Storage>, options: ServerOptions) -> Router {
    let hosts = options.hosts.clone().into();
    let web = options.web.clone();
    let viewers = Arc::new(Semaphore::new(options.limits.viewers));
    let https = options.https;
    let listing = Listing::new(storage.clone());
    let projects = Projects::new(storage, options);
    let server = Server { listing, projects, hosts, https, viewers };
    let same_origin = HeaderName::from_static("cross-origin-resource-policy");
    let header =
        |name, value| SetResponseHeaderLayer::overriding(name, HeaderValue::from_static(value));
    let router = Router::new()
        .route("/api/session", get(api::session))
        .route("/api/projects", get(api::projects))
        .route("/api/project", get(api::project))
        .route("/api/scene", get(api::scene))
        .route("/api/live", get(live_socket::live))
        .route("/api/{*path}", any(api::not_found))
        .method_not_allowed_fallback(api::method_not_allowed);
    let router = match web {
        Some(web) => router.fallback_service(ServeDir::new(web).fallback(get(api::not_found))),
        None => router.fallback(api::not_found),
    };
    router
        .layer(middleware::from_fn_with_state(server.clone(), api::check_host))
        // The next request may get another answer.
        .layer(header(header::CACHE_CONTROL, "no-store"))
        .layer(header(header::X_CONTENT_TYPE_OPTIONS, "nosniff"))
        .layer(header(header::CONTENT_SECURITY_POLICY, CONTENT_POLICY))
        .layer(header(same_origin, "same-origin"))
        .with_state(server)
}
