//! Arguments, as the desktop program takes them on its command line and the Android app reads
//! them from a file (`android/README.md`).

use std::path::PathBuf;
use std::time::Duration;

use crate::ui;

pub const USAGE: &str = "\
hermes-desktop [--url URL] [--user NAME] [--token-file PATH] [--dark]
               [--metrics CSV] [--bench N [--bench-sessions ID,ID] [--bench-cache on|off] [--bench-interval-ms MS]]

  --url         Webapp origin, e.g. https://hermes.example.com (http only for 127.0.0.1)
  --user        user name to fill in on the sign-in screen
  --token-file  file holding a Gateway session token; connects without the sign-in screen
  --metrics     append one CSV row per conversation switch
  --bench       open conversations N times, print median / p95 and exit

Messages go to the console this was started from; on Windows they appear after the prompt.";

/// What the arguments ask for.
#[derive(Debug)]
pub enum Cli {
    Run(Box<ui::Options>),
    Help,
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
    let mut opts = ui::Options::default();
    let mut bench_opens = None;
    let mut bench_sessions = Vec::new();
    let mut bench_cache = true;
    let mut bench_interval = Duration::from_millis(300);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| format!("{name} needs a value\n\n{USAGE}"))
        };
        match arg.as_str() {
            "--url" => opts.url = Some(value("--url")?),
            "--user" => opts.user = Some(value("--user")?),
            "--token-file" => opts.token_file = Some(PathBuf::from(value("--token-file")?)),
            "--metrics" => opts.metrics = Some(PathBuf::from(value("--metrics")?)),
            "--dark" => opts.dark = true,
            "--bench" => {
                bench_opens = Some(
                    value("--bench")?
                        .parse::<u32>()
                        .map_err(|_| "--bench needs a count".to_string())?,
                )
            }
            "--bench-sessions" => {
                bench_sessions = value("--bench-sessions")?
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            }
            "--bench-cache" => {
                bench_cache = match value("--bench-cache")?.as_str() {
                    "on" => true,
                    "off" => false,
                    other => return Err(format!("--bench-cache is on or off, not {other}")),
                }
            }
            "--bench-interval-ms" => {
                bench_interval = Duration::from_millis(
                    value("--bench-interval-ms")?
                        .parse()
                        .map_err(|_| "--bench-interval-ms needs a number".to_string())?,
                )
            }
            "-h" | "--help" => return Ok(Cli::Help),
            other => return Err(format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    if let Some(opens) = bench_opens {
        if opts.token_file.is_none() || opts.url.is_none() {
            return Err("--bench needs --url and --token-file".into());
        }
        opts.bench = Some(ui::Bench {
            opens,
            sessions: bench_sessions,
            cache: bench_cache,
            interval: bench_interval,
        });
    }
    Ok(Cli::Run(Box::new(opts)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn bench_needs_a_token_connection() {
        assert!(parse(args(&["--bench", "20"])).is_err());
        let cli = parse(args(&[
            "--url",
            "http://127.0.0.1:9321",
            "--token-file",
            "t",
            "--bench",
            "20",
            "--bench-cache",
            "off",
            "--bench-sessions",
            "a, b",
        ]))
        .unwrap();
        let Cli::Run(opts) = cli else {
            panic!("{cli:?}")
        };
        let bench = opts.bench.unwrap();
        assert_eq!(bench.opens, 20);
        assert!(!bench.cache);
        assert_eq!(bench.sessions, vec!["a", "b"]);
    }

    #[test]
    fn unknown_arguments_are_refused() {
        assert!(parse(args(&["--password", "x"])).is_err());
        assert!(parse(args(&["--bench-cache", "maybe"])).is_err());
    }

    #[test]
    fn help_is_not_an_error() {
        assert!(matches!(parse(args(&["--help"])), Ok(Cli::Help)));
        assert!(matches!(
            parse(args(&["--url", "http://127.0.0.1:9321", "-h"])),
            Ok(Cli::Help)
        ));
    }
}
