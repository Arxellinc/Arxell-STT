//! Profile-scoped ownership, independent of D-Bus/compositor availability.
//! The persistent lock file is never unlinked: doing so could split ownership
//! between two different inodes. A crash releases the OS lock automatically.
use crate::activation::Command;
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const LIMIT: u64 = 2_048;
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    port: u16,
    token: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    token: String,
    command: Command,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Response {
    error: Option<String>,
}

pub struct Owner {
    _lock: File,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub enum Claim {
    Primary(Owner),
    Forwarded,
}

impl Owner {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }
    pub fn claim(
        directory: &Path,
        command: Command,
        dispatch: impl Fn(Command) -> Result<(), String> + Send + 'static,
    ) -> Result<Claim, String> {
        std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
            // Parent directory is the OS-resolved application config directory.
        }
        let path = directory.join("instance.lock");
        let endpoint_path = directory.join("instance.endpoint.json");
        if std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Err("Instance lock must be a regular file, not a link or device.".into());
        }
        let lock = options
            .open(&path)
            .map_err(|e| format!("Instance lock: {e}"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                forward(&endpoint_path, command)?;
                return Ok(Claim::Forwarded);
            }
            Err(e) => return Err(format!("Could not establish profile ownership: {e}")),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            lock.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
            .map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let endpoint = Endpoint {
            port: listener.local_addr().map_err(|e| e.to_string())?.port(),
            token: crate::ui::new_api_token()?,
        };
        // Keep discovery separate from the locked file: Windows file locks can
        // deny reads by another process, whereas Unix locks are advisory.
        if std::fs::symlink_metadata(&endpoint_path).is_ok_and(|m| !m.is_file()) {
            return Err("Instance endpoint must be a regular file.".into());
        }
        let mut metadata_options = OpenOptions::new();
        metadata_options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            metadata_options.mode(0o600);
        }
        let mut metadata = metadata_options
            .open(&endpoint_path)
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata
                .set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        serde_json::to_writer(&mut metadata, &endpoint).map_err(|e| e.to_string())?;
        metadata.sync_all().map_err(|e| e.to_string())?;
        drop(metadata);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let thread = std::thread::Builder::new()
            .name("activation-ipc".into())
            .spawn(move || {
                while !worker_stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut socket, _)) => {
                            // macOS/BSD inherits O_NONBLOCK from the listener; switch back to
                            // blocking mode so read/write timeouts apply reliably.
                            let _ = socket.set_nonblocking(false);
                            let result = serve(&mut socket, &endpoint.token, &dispatch);
                            let _ = write_message(
                                &mut socket,
                                &Response {
                                    error: result.err(),
                                },
                            );
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(30))
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Claim::Primary(Self {
            _lock: lock,
            stop,
            thread: Some(thread),
        }))
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn write_message(socket: &mut TcpStream, value: &impl serde::Serialize) -> Result<(), String> {
    socket
        .set_write_timeout(Some(TIMEOUT))
        .map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut *socket, value).map_err(|e| e.to_string())?;
    socket.write_all(b"\n").map_err(|e| e.to_string())
}

fn read_message<T: serde::de::DeserializeOwned>(socket: &mut TcpStream) -> Result<T, String> {
    socket
        .set_read_timeout(Some(TIMEOUT))
        .map_err(|e| e.to_string())?;
    // Absolute budget as well as per-read timeout: a slow local peer must not
    // keep the sole activation worker occupied indefinitely.
    let deadline = std::time::Instant::now() + TIMEOUT;
    let mut bytes = Vec::new();
    for _ in 0..LIMIT {
        socket
            .set_read_timeout(Some(
                deadline
                    .checked_duration_since(std::time::Instant::now())
                    .filter(|d| !d.is_zero())
                    .ok_or("Activation request timed out")?,
            ))
            .map_err(|e| e.to_string())?;
        let mut byte = [0];
        socket.read_exact(&mut byte).map_err(|e| e.to_string())?;
        if byte[0] == b'\n' {
            return serde_json::from_slice(&bytes).map_err(|e| e.to_string());
        }
        bytes.push(byte[0]);
    }
    Err("Activation message too large".into())
}

fn serve(
    socket: &mut TcpStream,
    token: &str,
    dispatch: &impl Fn(Command) -> Result<(), String>,
) -> Result<(), String> {
    let request: Request = read_message(socket)?;
    let mut mismatch = request.token.len() ^ token.len();
    for (a, b) in request.token.bytes().zip(token.bytes()) {
        mismatch |= (a ^ b) as usize;
    }
    if mismatch != 0 {
        return Err("Activation authentication failed".into());
    }
    dispatch(request.command)
}

fn forward(path: &Path, command: Command) -> Result<(), String> {
    // The winner may still be publishing its endpoint. Retry only discovery;
    // NEVER retry a sent command, since a lost reply could duplicate a toggle.
    let mut endpoint = None;
    for _ in 0..20 {
        let mut bytes = Vec::new();
        if let Ok(file) = File::open(path) {
            file.take(LIMIT)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
        }
        if let Ok(value) = serde_json::from_slice::<Endpoint>(&bytes) {
            endpoint = Some(value);
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let endpoint =
        endpoint.ok_or("Another instance owns this profile but is not ready; retry shortly.")?;
    let mut socket = TcpStream::connect_timeout(
        &SocketAddrV4::new(Ipv4Addr::LOCALHOST, endpoint.port).into(),
        TIMEOUT,
    )
    .map_err(|e| format!("Profile is already owned; activation unavailable: {e}"))?;
    write_message(
        &mut socket,
        &Request {
            token: endpoint.token,
            command,
        },
    )?;
    let response: Response = read_message(&mut socket)
        .map_err(|e| format!("Activation result uncertain; command was not retried: {e}"))?;
    match response.error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

pub fn plugin(command: Command) -> tauri::plugin::TauriPlugin<tauri::Wry> {
    use tauri::Manager;
    tauri::plugin::Builder::new("profile-owner")
        .setup(move |app, _| {
            let directory = app.path().app_config_dir()?;
            let handle = app.clone();
            match Owner::claim(&directory, command, move |command| {
                crate::activation::dispatch(&handle, command)
            })? {
                Claim::Primary(owner) => {
                    app.manage(owner);
                }
                Claim::Forwarded => {
                    app.cleanup_before_exit();
                    std::process::exit(0);
                }
            }
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_ownership_forwards_once_and_releases_after_drop() {
        let directory =
            std::env::temp_dir().join(format!("arxell-instance-{}", getrandom::u64().unwrap()));
        let (tx, rx) = std::sync::mpsc::channel();
        let owner = match Owner::claim(&directory, Command::Show, move |c| {
            tx.send(c).unwrap();
            Ok(())
        })
        .unwrap()
        {
            Claim::Primary(owner) => owner,
            _ => panic!("expected primary"),
        };
        assert!(matches!(
            Owner::claim(&directory, Command::Toggle, |_| panic!(
                "secondary must not dispatch locally"
            ))
            .unwrap(),
            Claim::Forwarded
        ));
        assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), Command::Toggle);
        assert!(rx.try_recv().is_err());
        drop(owner);
        assert!(matches!(
            Owner::claim(&directory, Command::Show, |_| Ok(())).unwrap(),
            Claim::Primary(_)
        ));
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn unauthenticated_requests_never_dispatch() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut socket = TcpStream::connect(address).unwrap();
            write_message(
                &mut socket,
                &Request {
                    token: "wrong".into(),
                    command: Command::Toggle,
                },
            )
            .unwrap();
        });
        let (mut socket, _) = listener.accept().unwrap();
        assert!(
            serve(&mut socket, "expected", &|_| panic!("must not dispatch"))
                .unwrap_err()
                .contains("authentication")
        );
        client.join().unwrap();
    }

    #[test]
    fn subprocess_owner() {
        let Some(directory) = std::env::var_os("ARXELL_INSTANCE_TEST_CHILD") else {
            return;
        };
        let directory = std::path::PathBuf::from(directory);
        let (tx, rx) = std::sync::mpsc::channel();
        let owner = Owner::claim(&directory, Command::Show, move |command| {
            tx.send(command).map_err(|e| e.to_string())
        })
        .unwrap();
        assert!(matches!(owner, Claim::Primary(_)));
        std::fs::write(directory.join("ready"), b"ready").unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            Command::Cancel
        );
        drop(owner);
    }

    #[test]
    fn ownership_excludes_a_second_process_not_just_a_second_thread() {
        let directory = std::env::temp_dir().join(format!(
            "arxell-instance-process-{}",
            getrandom::u64().unwrap()
        ));
        std::fs::create_dir(&directory).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "instance::tests::subprocess_owner",
                "--nocapture",
            ])
            .env("ARXELL_INSTANCE_TEST_CHILD", &directory)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        while !directory.join("ready").exists() {
            if std::time::Instant::now() >= deadline || child.try_wait().unwrap().is_some() {
                let _ = child.kill();
                let _ = child.wait();
                panic!("Isolated owner did not start");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let result = Owner::claim(&directory, Command::Cancel, |_| {
            panic!("secondary must not own profile")
        });
        if !matches!(result, Ok(Claim::Forwarded)) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("command was not forwarded");
        }
        assert!(child.wait().unwrap().success());
        assert!(matches!(
            Owner::claim(&directory, Command::Show, |_| Ok(())).unwrap(),
            Claim::Primary(_)
        ));
        std::fs::remove_dir_all(directory).unwrap();
    }
}
