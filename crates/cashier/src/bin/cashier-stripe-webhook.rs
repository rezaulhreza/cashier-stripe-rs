//! Creates the Stripe webhook endpoint for the Cashier webhook route.
//!
//! Install with `cargo install cashier-stripe-rs --features cli`, then run
//! `cashier-stripe-webhook --url https://example.com/stripe/webhook` with
//! `STRIPE_SECRET` set. Run it with `--help` for the options.

use std::process::ExitCode;
use std::sync::Arc;

use cashier::store::MemoryStore;
use cashier::webhook::{DEFAULT_EVENTS, WebhookEndpointOptions, create_endpoint};
use cashier::{Cashier, CashierConfig};

const USAGE: &str = "\
Creates a Stripe webhook endpoint that sends the events Cashier handles.

Usage: cashier-stripe-webhook --url <URL> [OPTIONS]

Options:
  --url <URL>            The URL of your webhook route, for example
                         https://example.com/stripe/webhook
  --events <TYPES>       Comma-separated event types, in place of the defaults
  --api-version <VER>    The Stripe API version of the events, in place of the
                         version this library uses
  --disabled             Disable the endpoint after it is created
  -h, --help             Show this help

Environment:
  STRIPE_SECRET          Your Stripe secret key (required)
";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Help,
    Create {
        url: String,
        events: Option<Vec<String>>,
        api_version: Option<String>,
        disabled: bool,
    },
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut url = None;
    let mut events = None;
    let mut api_version = None;
    let mut disabled = false;

    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => {
                (name.to_owned(), Some(value.to_owned()))
            }
            _ => (arg, None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| args.next())
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match name.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--url" => url = Some(value("--url")?),
            "--events" => {
                let list: Vec<String> = value("--events")?
                    .split(',')
                    .map(str::trim)
                    .filter(|event| !event.is_empty())
                    .map(str::to_owned)
                    .collect();
                if list.is_empty() {
                    return Err("--events needs at least one event type".to_owned());
                }
                events = Some(list);
            }
            "--api-version" => api_version = Some(value("--api-version")?),
            "--disabled" if inline.is_none() => disabled = true,
            other => return Err(format!("unknown argument {other:?}")),
        }
    }

    let url = url.ok_or("--url is required")?;
    Ok(Command::Create {
        url,
        events,
        api_version,
        disabled,
    })
}

fn main() -> ExitCode {
    let command = match parse(std::env::args().skip(1)) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let Command::Create {
        url,
        events,
        api_version,
        disabled,
    } = command
    else {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    };

    let mut options = WebhookEndpointOptions::new(url);
    if let Some(events) = events {
        options = options.events(events);
    }
    if let Some(version) = api_version {
        options = options.api_version(version);
    }
    if disabled {
        options = options.disabled();
    }

    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: &WebhookEndpointOptions) -> Result<(), Box<dyn std::error::Error>> {
    let config = CashierConfig::from_env()?;
    let cashier = Arc::new(Cashier::new(config, MemoryStore::default())?);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let endpoint = runtime.block_on(Cashier::scope(cashier, create_endpoint(options)))?;

    println!(
        "Created the Stripe webhook endpoint {} for {}.",
        endpoint.id, endpoint.url
    );
    let default = endpoint.enabled_events.len() >= DEFAULT_EVENTS.len()
        && DEFAULT_EVENTS
            .iter()
            .all(|event| endpoint.enabled_events.iter().any(|e| e == event));
    if !default {
        println!("Events: {}", endpoint.enabled_events.join(", "));
    }
    if endpoint.disabled {
        println!("The endpoint is disabled. Enable it in the Stripe dashboard when you are ready.");
    }
    if let Some(secret) = endpoint.secret {
        println!("Set this signing secret as STRIPE_WEBHOOK_SECRET: {secret}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|&arg| arg.to_owned()).collect()
    }

    #[test]
    fn url_is_required() {
        assert_eq!(parse(args(&[])), Err("--url is required".to_owned()));
    }

    #[test]
    fn url_alone_uses_the_defaults() {
        assert_eq!(
            parse(args(&["--url", "https://example.com/hook"])),
            Ok(Command::Create {
                url: "https://example.com/hook".to_owned(),
                events: None,
                api_version: None,
                disabled: false,
            })
        );
    }

    #[test]
    fn every_option_is_read_in_both_forms() {
        assert_eq!(
            parse(args(&[
                "--url=https://example.com/hook",
                "--events",
                "invoice.paid, customer.updated",
                "--api-version=2025-01-27.acacia",
                "--disabled",
            ])),
            Ok(Command::Create {
                url: "https://example.com/hook".to_owned(),
                events: Some(vec![
                    "invoice.paid".to_owned(),
                    "customer.updated".to_owned()
                ]),
                api_version: Some("2025-01-27.acacia".to_owned()),
                disabled: true,
            })
        );
    }

    #[test]
    fn help_wins_over_other_arguments() {
        assert_eq!(parse(args(&["--url", "x", "--help"])), Ok(Command::Help));
    }

    #[test]
    fn missing_values_and_unknown_arguments_are_errors() {
        assert_eq!(
            parse(args(&["--url"])),
            Err("--url needs a value".to_owned())
        );
        assert_eq!(
            parse(args(&["--url="])),
            Err("--url needs a value".to_owned())
        );
        assert_eq!(
            parse(args(&["--url", "x", "--events", ","])),
            Err("--events needs at least one event type".to_owned())
        );
        assert_eq!(
            parse(args(&["--url", "x", "--verbose"])),
            Err("unknown argument \"--verbose\"".to_owned())
        );
        assert_eq!(
            parse(args(&["--url", "x", "--disabled=yes"])),
            Err("unknown argument \"--disabled\"".to_owned())
        );
    }
}
