#[cfg(feature = "lan")]
mod lan;
#[cfg(feature = "lan")]
mod peer;
#[cfg(any(feature = "transcribe", feature = "lan", test))]
mod rest;
#[cfg(any(feature = "transcribe", feature = "lan", test))]
mod wav;

#[cfg(any(feature = "transcribe", feature = "lan", test))]
use serde::Deserialize;
#[cfg(any(feature = "transcribe", feature = "lan", test))]
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use voice_core::engine::{BackendPreference, DEFAULT_MODEL_PATH, ENGINE_THREAD_STACK_BYTES};
#[cfg(any(feature = "transcribe", feature = "lan", test))]
use voice_core::{
    cancel::CancelToken,
    provider::SttProvider,
    scheduler::{Limits, Scheduler},
};

const HELP: &str = "voiced [--model PATH] [--backend cpu|auto|gpu] COMMAND\n\
Commands: probe | transcribe FILE.wav | serve --stdio | serve --http 127.0.0.1:14322\n\
CPU-only by default; compile --features vulkan or metal for GPU support.\n\
serve --stdio is a local JSONL worker. Each request is\n\
{\"id\":1,\"file\":\"/path/audio.wav\"}; one response per request.\n\
Limits: 16 KiB request, 128 MiB WAV, 120 seconds audio, 180 seconds inference.\n\
HTTP is loopback-only and requires ARXELL_API_TOKEN (32–128 URL-safe ASCII bytes).\n\
Only the verified curated Parakeet model is accepted. No microphone or desktop access.\n\
Optional --features bundles: verify-bundle DIR, or --bundle DIR before an inference command.\n\
Optional --features lan: serve --lan IP:port --cert FILE --key FILE (TLS only).\n\
Remote routing: --peer https://IP:port --peer-cert FILE --peer-sha256 HEX before\n\
probe/transcribe/serve --stdio/serve --http; requires ARXELL_PEER_TOKEN. No discovery or retries.";

#[derive(Debug, PartialEq)]
enum Command {
    Probe,
    Transcribe(PathBuf),
    VerifyBundle(PathBuf),
    Serve,
    Http(std::net::SocketAddr),
    Lan {
        address: std::net::SocketAddr,
        cert: PathBuf,
        key: PathBuf,
    },
    Help,
}
struct Options {
    model: PathBuf,
    backend: BackendPreference,
    command: Command,
    peer: Option<PeerOptions>,
    bundle: Option<PathBuf>,
}
#[cfg_attr(not(feature = "lan"), allow(dead_code))] // Parsed to refuse unsupported opt-ins explicitly.
struct PeerOptions {
    url: String,
    cert: PathBuf,
    sha256: String,
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut args = args.into_iter();
    let mut model = std::env::var_os("ARXELL_MODEL")
        .map(PathBuf::from)
        .unwrap_or_else(|| DEFAULT_MODEL_PATH.into());
    let mut backend = BackendPreference::CpuOnly;
    let mut peer_url = None;
    let mut peer_cert = None;
    let mut peer_pin = None;
    let mut bundle = None;
    let mut explicit_model = false;
    let command = loop {
        match args.next().as_deref() {
            Some("--model") => { model = args.next().ok_or("--model requires a path")?.into(); explicit_model = true; },
            Some("--bundle") => bundle = Some(args.next().ok_or("--bundle requires a directory")?.into()),
            Some("--peer") => peer_url = Some(args.next().ok_or("--peer requires an HTTPS URL")?),
            Some("--peer-cert") => peer_cert = Some(args.next().ok_or("--peer-cert requires a path")?.into()),
            Some("--peer-sha256") => peer_pin = Some(args.next().ok_or("--peer-sha256 requires an out-of-band fingerprint")?),
            Some("--backend") => {
                backend = match args.next().as_deref() {
                    Some("cpu") => BackendPreference::CpuOnly,
                    Some("auto") => BackendPreference::Auto,
                    Some("gpu") => BackendPreference::GpuOnly,
                    _ => return Err("--backend must be cpu, auto or gpu".into()),
                }
            }
            Some("probe") => break Command::Probe,
            Some("verify-bundle") => break Command::VerifyBundle(args.next().ok_or("verify-bundle requires a directory")?.into()),
            Some("transcribe") => {
                break Command::Transcribe(
                    args.next().ok_or("transcribe requires a WAV path")?.into(),
                );
            }
            Some("serve") => match args.next().as_deref() {
                Some("--stdio") => break Command::Serve,
                Some("--http") => {
                    let address: std::net::SocketAddr = args
                        .next()
                        .ok_or("--http requires a loopback IP:port")?
                        .parse()
                        .map_err(|_| "--http requires a numeric loopback IP:port")?;
                    if !address.ip().is_loopback() {
                        return Err("HTTP may bind only to loopback".into());
                    }
                    break Command::Http(address);
                }
                Some("--lan") => {
                    let address: std::net::SocketAddr = args
                        .next().ok_or("--lan requires an explicit private IP:port")?
                        .parse().map_err(|_| "--lan requires a numeric IP:port")?;
                    #[cfg(feature = "lan")]
                    if !lan::private_address(address.ip()) {
                        return Err("LAN requires an explicit private/loopback address, not a wildcard/public bind".into());
                    }
                    if args.next().as_deref() != Some("--cert") {
                        return Err("--lan requires --cert FILE --key FILE".into());
                    }
                    let cert = args.next().ok_or("--cert requires a path")?.into();
                    if args.next().as_deref() != Some("--key") {
                        return Err("--lan requires --cert FILE --key FILE".into());
                    }
                    let key = args.next().ok_or("--key requires a path")?.into();
                    break Command::Lan { address, cert, key };
                }
                _ => return Err("serve requires --stdio, --http IP:port, or --lan IP:port --cert FILE --key FILE".into()),
            },
            Some("--help" | "-h") | None => break Command::Help,
            _ => return Err("unknown command; use --help".into()),
        }
    };
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    let peer = match (peer_url, peer_cert, peer_pin) {
        (None, None, None) => None,
        (Some(url), Some(cert), Some(sha256)) => Some(PeerOptions { url, cert, sha256 }),
        _ => {
            return Err(
                "remote routing requires --peer, --peer-cert and --peer-sha256 together".into(),
            );
        }
    };
    if peer.is_some() && matches!(command, Command::Lan { .. }) {
        return Err("LAN servers must own local inference; remote routing is allowed only for explicit local clients/gateways".into());
    }
    if bundle.is_some()
        && (explicit_model
            || peer.is_some()
            || matches!(command, Command::Probe | Command::VerifyBundle(_)))
    {
        return Err("--bundle selects local inference only; do not combine it with --model, --peer, probe or verify-bundle".into());
    }
    if matches!(command, Command::VerifyBundle(_)) && (peer.is_some() || explicit_model) {
        return Err("verify-bundle is offline; --peer and --model do not apply".into());
    }
    Ok(Options {
        model,
        backend,
        command,
        peer,
        bundle,
    })
}

#[cfg(any(feature = "transcribe", feature = "lan", test))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    file: PathBuf,
}

#[cfg(any(feature = "transcribe", feature = "lan", test))]
fn serve<P: SttProvider>(
    scheduler: &Scheduler<P>,
    input: impl BufRead,
    mut output: impl Write,
    decode: impl Fn(&std::path::Path) -> Result<Vec<f32>, String>,
) -> Result<(), String> {
    let mut input = input;
    loop {
        let mut line = Vec::new();
        // Terminate on an oversized record: never reinterpret its tail as a request.
        let size = input
            .by_ref()
            .take(16 * 1024 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if size == 0 {
            return Ok(());
        }
        if size > 16 * 1024 {
            return Err("request exceeded 16 KiB; worker stopped".into());
        }
        let response = match serde_json::from_slice::<Request>(&line) {
            Ok(request) => {
                let result = decode(&request.file)
                    .and_then(|pcm| scheduler.transcribe(&pcm, &CancelToken::new()));
                match result {
                    Ok(text) => serde_json::json!({"id":request.id,"text":text}),
                    Err(error) => serde_json::json!({"id":request.id,"error":error}),
                }
            }
            Err(_) => {
                serde_json::json!({"id":null,"error":"invalid request; expected id and file"})
            }
        };
        serde_json::to_writer(&mut output, &response).map_err(|e| e.to_string())?;
        output
            .write_all(b"\n")
            .and_then(|_| output.flush())
            .map_err(|e| e.to_string())?;
    }
}

fn run(options: Options) -> Result<(), String> {
    if options.command == Command::Help {
        println!("{HELP}");
        return Ok(());
    }
    #[cfg(not(feature = "bundles"))]
    if options.bundle.is_some() || matches!(options.command, Command::VerifyBundle(_)) {
        return Err("model bundles require an explicit --features bundles build".into());
    }
    #[cfg(feature = "bundles")]
    {
        if let Command::VerifyBundle(root) = &options.command {
            let verified = voice_core::bundles::VerifiedBundle::open(root)?;
            println!(
                "{}",
                serde_json::json!({"status":"verified","manifest":verified.manifest(),"transcribe_backend_compiled":cfg!(feature = "transcribe"),"model_loaded":false})
            );
            return Ok(());
        }
        if options.bundle.is_some() && !cfg!(feature = "transcribe") {
            return Err(
                "bundle inference needs the transcribe feature; offline verify-bundle does not"
                    .into(),
            );
        }
    }
    #[cfg(not(feature = "lan"))]
    if options.peer.is_some() || matches!(options.command, Command::Lan { .. }) {
        return Err("LAN/remote routing requires an explicit --features lan build".into());
    }
    #[cfg(feature = "lan")]
    if let Some(peer) = &options.peer {
        let token = if matches!(options.command, Command::Http(_)) {
            Some(rest::ApiToken::from_env("ARXELL_API_TOKEN")?)
        } else {
            None
        };
        let remote = peer::PeerProvider::new(
            &peer.url,
            &peer.cert,
            &peer.sha256,
            rest::ApiToken::from_env("ARXELL_PEER_TOKEN")?,
        )?;
        return dispatch(options.command, remote, token);
    }
    #[cfg(not(feature = "transcribe"))]
    {
        let _ = (&options.model, options.backend);
        Err("this build has no inference backend; enable the transcribe feature".into())
    }
    #[cfg(feature = "transcribe")]
    {
        use voice_core::engine::{DEFAULT_MODEL_SHA256, DEFAULT_MODEL_SIZE, Engine};
        if options.command == Command::Probe {
            println!(
                "{}",
                serde_json::to_string(&voice_core::engine::probe_status()?)
                    .map_err(|e| e.to_string())?
            );
            return Ok(());
        }
        // Validate credentials before loading the model or opening a listener.
        let api_token = if matches!(options.command, Command::Http(_) | Command::Lan { .. }) {
            Some(rest::ApiToken::from_env("ARXELL_API_TOKEN")?)
        } else {
            None
        };
        #[cfg(feature = "bundles")]
        let engine = if let Some(root) = &options.bundle {
            Engine::load_bundle(root, options.backend)?
        } else {
            Engine::load_verified(
                &options.model,
                DEFAULT_MODEL_SHA256,
                Some(DEFAULT_MODEL_SIZE),
                options.backend,
            )?
        };
        #[cfg(not(feature = "bundles"))]
        let engine = Engine::load_verified(
            &options.model,
            DEFAULT_MODEL_SHA256,
            Some(DEFAULT_MODEL_SIZE),
            options.backend,
        )?;
        eprintln!(
            "voiced: {} / {}",
            engine.info().backend,
            engine.info().device
        );
        dispatch(options.command, engine, api_token)
    }
}

#[cfg(any(feature = "transcribe", feature = "lan"))]
fn dispatch<P: SttProvider + Send + 'static>(
    command: Command,
    provider: P,
    api_token: Option<rest::ApiToken>,
) -> Result<(), String> {
    let limits = Limits::default();
    let info = provider.info();
    if command == Command::Probe {
        println!(
            "{}",
            serde_json::json!({"provider":info,"capabilities":provider.capabilities()})
        );
        return Ok(());
    }
    let scheduler = Scheduler::new(provider, limits)?;
    match command {
        Command::Transcribe(path) => println!(
            "{}",
            scheduler.transcribe(&wav::read(&path, limits)?, &CancelToken::new())?
        ),
        Command::Serve => serve(
            &scheduler,
            std::io::stdin().lock(),
            std::io::stdout().lock(),
            |path| wav::read(path, limits),
        )?,
        Command::Http(address) => rest::run(
            address,
            api_token.ok_or("API token missing")?,
            scheduler,
            info,
        )?,
        #[cfg(feature = "lan")]
        Command::Lan { address, cert, key } => rest::run_lan(
            address,
            api_token.ok_or("API token missing")?,
            scheduler,
            info,
            lan::server(&cert, &key)?,
        )?,
        #[cfg(not(feature = "lan"))]
        Command::Lan { .. } => return Err("LAN requires --features lan".into()),
        _ => unreachable!(),
    }
    Ok(())
}

fn main() {
    let result = parse(std::env::args().skip(1)).and_then(|options| {
        std::thread::Builder::new()
            .name("voiced".into())
            .stack_size(ENGINE_THREAD_STACK_BYTES)
            .spawn(move || run(options))
            .map_err(|e| e.to_string())?
            .join()
            .map_err(|_| "inference worker failed; restart required".to_string())?
    });
    if let Err(error) = result {
        eprintln!("voiced: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voice_core::{
        engine::{EngineInfo, StreamHooks, StreamOutcome, StreamPreset},
        provider::Capabilities,
    };
    struct Fake;
    impl SttProvider for Fake {
        fn capabilities(&self) -> Capabilities {
            Capabilities {
                batch: true,
                streaming: false,
                cancellation: true,
                sample_rate_hz: 16000,
                channels: 1,
            }
        }
        fn info(&self) -> EngineInfo {
            EngineInfo {
                backend: "fixture".into(),
                device: "test".into(),
            }
        }
        fn transcribe(&mut self, _: &[f32], _: &CancelToken) -> Result<String, String> {
            Ok("fixture transcript".into())
        }
        fn stream(
            &mut self,
            _: &mut dyn StreamHooks,
            _: StreamPreset,
            _: &CancelToken,
        ) -> Result<StreamOutcome, String> {
            Err("unsupported".into())
        }
    }
    #[test]
    fn command_contract() {
        let parse = |args: &[&str]| super::parse(args.iter().map(|s| s.to_string()));
        assert_eq!(
            parse(&["serve", "--stdio"]).unwrap().command,
            Command::Serve
        );
        assert_eq!(
            parse(&["transcribe", "test.wav"]).unwrap().backend,
            BackendPreference::CpuOnly
        );
        assert_eq!(
            parse(&["serve", "--http", "[::1]:14322"]).unwrap().command,
            Command::Http("[::1]:14322".parse().unwrap())
        );
        assert!(matches!(
            parse(&[
                "serve",
                "--lan",
                "127.0.0.1:14322",
                "--cert",
                "public.pem",
                "--key",
                "private.pem"
            ])
            .unwrap()
            .command,
            Command::Lan { .. }
        ));
        assert!(parse(&["--peer", "https://127.0.0.1:14322", "probe"]).is_err());
        assert!(parse(&["--peer-cert", "public.pem", "probe"]).is_err());
        assert!(
            parse(&[
                "--peer",
                "https://127.0.0.1:14322",
                "--peer-cert",
                "public.pem",
                "--peer-sha256",
                &"0".repeat(64),
                "serve",
                "--lan",
                "127.0.0.1:14322",
                "--cert",
                "public.pem",
                "--key",
                "private.pem"
            ])
            .is_err()
        );
        #[cfg(not(feature = "lan"))]
        {
            let options = parse(&[
                "--peer",
                "https://127.0.0.1:14322",
                "--peer-cert",
                "absent.pem",
                "--peer-sha256",
                &"0".repeat(64),
                "probe",
            ])
            .unwrap();
            assert!(run(options).unwrap_err().contains("features lan"));
        }
        for args in [
            vec!["serve"],
            vec!["serve", "--lan"],
            vec!["probe", "extra"],
            vec!["--backend", "unknown"],
            vec!["transcribe"],
            vec!["serve", "--http", "0.0.0.0:14322"],
            vec!["serve", "--http", "192.0.2.1:14322"],
            vec!["serve", "--http", "localhost:14322"],
            vec!["verify-bundle"],
            vec!["--bundle"],
            vec![
                "--bundle",
                "pack",
                "--model",
                "model.gguf",
                "transcribe",
                "file.wav",
            ],
            vec!["--bundle", "pack", "probe"],
            vec!["--bundle", "pack", "verify-bundle", "pack"],
            vec![
                "--bundle",
                "pack",
                "--peer",
                "https://127.0.0.1:1",
                "--peer-cert",
                "cert.pem",
                "--peer-sha256",
                &"0".repeat(64),
                "transcribe",
                "file.wav",
            ],
        ] {
            assert!(parse(&args).is_err());
        }
        assert_eq!(
            parse(&["verify-bundle", "pack"]).unwrap().command,
            Command::VerifyBundle("pack".into())
        );
        assert_eq!(
            parse(&["--bundle", "pack", "transcribe", "file.wav"])
                .unwrap()
                .bundle,
            Some("pack".into())
        );
        #[cfg(not(feature = "bundles"))]
        assert!(
            run(parse(&["verify-bundle", "absent"]).unwrap())
                .unwrap_err()
                .contains("features bundles")
        );
    }
    #[test]
    fn stdio_contract_and_failures() {
        let scheduler = Scheduler::new(Fake, Limits::default()).unwrap();
        let mut output = Vec::new();
        let input =
            b"not json\n{\"id\":1,\"file\":\"test.wav\"}\n{\"id\":2,\"file\":\"missing.wav\"}\n";
        serve(&scheduler, &input[..], &mut output, |path| {
            if path == std::path::Path::new("test.wav") {
                Ok(vec![0.0; 256])
            } else {
                Err("missing fixture".into())
            }
        })
        .unwrap();
        let responses: Vec<serde_json::Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(responses.len(), 3);
        assert!(responses[0]["error"].is_string());
        assert_eq!(responses[1]["text"], "fixture transcript");
        assert_eq!(responses[2]["id"], 2);
        let oversized = vec![b'x'; 16 * 1024 + 1];
        assert!(
            serve(&scheduler, &oversized[..], Vec::new(), |_| panic!(
                "must not decode"
            ))
            .is_err()
        );
    }
}
