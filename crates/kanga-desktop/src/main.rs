//! A trial of the desktop application: the server and the web viewer in one process, with the
//! webview of the operating system.
//!
//! It is there to find out early whether that webview is good enough, above all WebKitGTK on Linux.
//! The page comes from a directory, and any program on the same computer can reach the server, as
//! with `kanga-server`. The application itself is a later step (see `docs/architecture.md`).

use {
    kanga_server::{ServerOptions, serve},
    kanga_storage_disk::DiskStorage,
    std::{
        env,
        error::Error,
        path::{Path, PathBuf},
        process::ExitCode,
        sync::Arc,
    },
    tauri::{Url, WebviewUrl, WebviewWindowBuilder, async_runtime},
    tokio::net::TcpListener,
};

const USAGE: &str = "\
Usage: kanga-desktop WEB DIRECTORY

Shows the KiCad projects in DIRECTORY in a window, and follows changes to their files. Files are
only read. WEB is the web viewer, as `npm run build` makes it in web/dist.
";

/// Starts serving the projects in `directory` to this computer, and returns the address.
fn start_server(web: PathBuf, directory: &Path) -> Result<Url, Box<dyn Error>> {
    // Otherwise the window would just be empty.
    if !web.join("index.html").is_file() {
        return Err(format!("{} does not have the web viewer", web.display()).into());
    }
    let storage =
        DiskStorage::new(directory).map_err(|error| format!("{}: {error}", directory.display()))?;
    // Tauri's protocols for pages of its own have no WebSockets, so this needs a port. Any free one
    // will do.
    let listener = async_runtime::block_on(TcpListener::bind("127.0.0.1:0"))?;
    let address = Url::parse(&format!("http://{}/", listener.local_addr()?))?;
    let options = ServerOptions { web: Some(web), ..ServerOptions::default() };
    async_runtime::spawn(serve(listener, Arc::new(storage), options));
    Ok(address)
}

fn run(web: PathBuf, directory: &Path) -> Result<(), Box<dyn Error>> {
    let address = start_server(web, directory)?;
    let origin = address.origin();
    let app = tauri::Builder::default().build(tauri::generate_context!())?;
    // To Tauri this is a page from elsewhere, which cannot call into the application. It does not
    // have to.
    WebviewWindowBuilder::new(&app, "main", WebviewUrl::External(address))
        .title("kanga-ecad")
        .inner_size(1_200.0, 800.0)
        .on_navigation(move |url| url.origin() == origin)
        .build()?;
    app.run(|_, _| {});
    Ok(())
}

fn main() -> ExitCode {
    let arguments: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    let [web, directory] = &arguments[..] else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(web.clone(), directory) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
