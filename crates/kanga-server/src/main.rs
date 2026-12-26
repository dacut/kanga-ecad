//! `kanga-server`: serves the KiCad projects in a directory.

use {
    kanga_server::{ServerOptions, router},
    kanga_storage_disk::DiskStorage,
    std::{
        env,
        net::{IpAddr, SocketAddr},
        process::ExitCode,
        sync::Arc,
    },
    tokio::net::TcpListener,
};

const USAGE: &str = "\
Usage: kanga-server [--listen ADDRESS:PORT] [--host NAME]... [--https] DIRECTORY

Serves the KiCad projects in DIRECTORY to web viewers. Files are only read.

  --listen ADDRESS:PORT  Where to listen (default: 127.0.0.1:8017). There is no sign-in: anyone who
                         can reach another address can see all projects.
  --host NAME            Another name by which browsers reach the server, such as that of this
                         computer, without a port. Requests for other names are refused, except
                         for localhost and the address to listen on.
  --https                Browsers reach the server with HTTPS, through a proxy. It only has HTTP
                         itself.
";

struct Arguments {
    listen: SocketAddr,
    hosts: Vec<String>,
    https: bool,
    directory: String,
}

/// Reads the arguments, or gives `None` if they ask for help.
fn arguments(mut arguments: impl Iterator<Item = String>) -> Result<Option<Arguments>, String> {
    let mut listen = SocketAddr::from(([127, 0, 0, 1], 8017));
    let (mut hosts, mut https, mut directory) = (Vec::new(), false, None);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match argument.as_str() {
            "-h" | "--help" => return Ok(None),
            "--listen" => {
                let value = value()?;
                listen = value.parse().map_err(|_| format!("not an address and port: {value}"))?;
            }
            "--host" => {
                let value = value()?;
                // An IPv6 address has colons too, but is in brackets.
                if value.contains(':') && !value.ends_with(']') {
                    return Err(format!("not a name without a port: {value}"));
                }
                hosts.push(value);
            }
            "--https" => https = true,
            option if option.starts_with('-') => return Err(format!("unknown option: {option}")),
            _ if directory.is_some() => return Err("only one directory can be served".to_owned()),
            _ => directory = Some(argument),
        }
    }
    let directory = directory.ok_or("no directory given")?;
    Ok(Some(Arguments { listen, hosts, https, directory }))
}

/// An address as it is in the URLs that lead to it.
fn host(address: IpAddr) -> String {
    match address {
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(address) => format!("[{address}]"),
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let line: Result<Vec<String>, _> = env::args_os().skip(1).map(|a| a.into_string()).collect();
    let line = line.map_err(|argument| format!("not Unicode: {}", argument.display()));
    let arguments = match line.and_then(|line| arguments(line.into_iter())) {
        Ok(Some(arguments)) => arguments,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match serve(arguments).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn serve(arguments: Arguments) -> Result<(), String> {
    let Arguments { listen, hosts, https, directory } = arguments;
    let storage = DiskStorage::new(&directory).map_err(|e| format!("{directory}: {e}"))?;
    let root = storage.root().display().to_string();
    let mut options = ServerOptions { https, ..ServerOptions::default() };
    options.hosts.push(host(listen.ip()));
    options.hosts.extend(hosts);

    let failed = |error| format!("cannot listen on {listen}: {error}");
    let listener = TcpListener::bind(listen).await.map_err(failed)?;
    let address = listener.local_addr().map_err(failed)?;
    println!("Serving the projects in {root} on http://{address}");
    axum::serve(listener, router(Arc::new(storage), options)).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Option<Arguments>, String> {
        arguments(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn command_line() {
        let read_all = |line| read(line).unwrap().unwrap();
        let plain = read_all("designs");
        assert_eq!((plain.listen.to_string(), plain.hosts.len()), ("127.0.0.1:8017".into(), 0));
        let all = read_all("--host a --listen [::]:80 designs --host b");
        assert_eq!((all.listen.to_string(), all.directory), ("[::]:80".into(), "designs".into()));
        assert_eq!(all.hosts, ["a", "b"]);
        assert!(!all.https && read_all("--https a").https);
        assert_eq!(read_all("--host [::2] a").hosts, ["[::2]"]);
        assert_eq!(host(all.listen.ip()), "[::]");
        assert_eq!(host(plain.listen.ip()), "127.0.0.1");
        assert!(read("designs --help").unwrap().is_none());
        for bad in ["", "--listen", "--listen x designs", "--port 1 designs", "a b", "--host a:1 b"]
        {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
