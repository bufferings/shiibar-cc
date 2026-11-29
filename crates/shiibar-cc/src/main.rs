//! shiibar-cc: CLI for shiibar-ccd (list / subscribe / focus / ...).
//!
//! Spec: docs/DESIGN.md §4.4. Thin by design: argument parsing and wiring
//! the real socket path (or, for `setup`, the real settings.json, PATH and
//! `claude`) into `shiibar-cc`'s library functions, which do the
//! actual work and are what the test suite drives.

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let cmd = args.next();
    let rest: Vec<String> = args.collect();

    let code = match cmd.as_deref() {
        Some("list") => cmd_list(&rest),
        Some("subscribe") => cmd_subscribe(&rest),
        Some("focus") => cmd_focus(&rest),
        Some("focused") => cmd_focused(&rest),
        Some("reconcile") => cmd_reconcile(&rest),
        Some("remove") => cmd_remove(&rest),
        Some("seen") => cmd_seen(&rest),
        Some("resume") => cmd_resume(&rest),
        Some("conversations") => cmd_conversations(&rest),
        Some("doctor") => cmd_doctor(&rest),
        Some("setup") => cmd_setup(&rest),
        _ => {
            print_usage();
            1
        }
    };
    std::process::exit(code);
}

fn print_usage() {
    eprintln!(
        "usage: shiibar-cc <list|subscribe|focus|focused|reconcile|remove|seen|resume|conversations|doctor|setup> ..."
    );
    eprintln!("see docs/DESIGN.md §4.4 for each subcommand's arguments");
}

fn current_dir_or_dot() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn cmd_list(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let report = shiibar_cc::list_cmd::run_list(&shiibar_cc_client::resolve_socket_path(), json);
    if !report.stdout.is_empty() {
        println!("{}", report.stdout);
    }
    if let Some(e) = report.stderr {
        eprintln!("{e}");
    }
    report.exit_code
}

fn cmd_subscribe(args: &[String]) -> i32 {
    if args.iter().any(|a| a != "--json") {
        eprintln!("usage: shiibar-cc subscribe [--json]");
        return 1;
    }
    let json = !args.is_empty();
    let (code, err) = shiibar_cc::subscribe_cmd::run_subscribe(
        &shiibar_cc_client::resolve_socket_path(),
        json,
        shiibar_cc_hook::resolve_controlling_process,
        std::io::stdout(),
    );
    if let Some(e) = err {
        eprintln!("{e}");
    }
    code
}

fn cmd_focus(args: &[String]) -> i32 {
    let Some(selector) = args.first() else {
        eprintln!("usage: shiibar-cc focus <selector>");
        return 1;
    };
    let report = shiibar_cc::focus_cmd::run_focus(
        &shiibar_cc_client::resolve_socket_path(),
        selector,
        current_dir_or_dot(),
    );
    if let Some(m) = report.message {
        eprintln!("{m}");
    }
    report.exit_code
}

fn cmd_focused(_args: &[String]) -> i32 {
    let report = shiibar_cc::focus_cmd::run_focused(&shiibar_cc_client::resolve_socket_path());
    if let Some(t) = &report.target {
        println!("{t}");
    }
    if let Some(m) = &report.message {
        eprintln!("{m}");
    }
    report.exit_code
}

fn cmd_reconcile(_args: &[String]) -> i32 {
    let (code, err) = shiibar_cc::reconcile_cmd::run_reconcile(&shiibar_cc_client::resolve_socket_path());
    if let Some(e) = err {
        eprintln!("{e}");
    }
    code
}

fn cmd_remove(args: &[String]) -> i32 {
    let Some(selector) = args.first() else {
        eprintln!("usage: shiibar-cc remove <selector>");
        return 1;
    };
    let (code, err) = shiibar_cc::remove_cmd::run_remove(
        &shiibar_cc_client::resolve_socket_path(),
        selector,
        current_dir_or_dot(),
    );
    if let Some(e) = err {
        eprintln!("{e}");
    }
    code
}

fn cmd_seen(args: &[String]) -> i32 {
    let Some(selector) = args.first() else {
        eprintln!("usage: shiibar-cc seen <selector>");
        return 1;
    };
    let (code, err) = shiibar_cc::seen_cmd::run_seen(
        &shiibar_cc_client::resolve_socket_path(),
        selector,
        current_dir_or_dot(),
    );
    if let Some(e) = err {
        eprintln!("{e}");
    }
    code
}

fn cmd_resume(args: &[String]) -> i32 {
    let parsed = match shiibar_cc::resume_cmd::parse_resume_args(args) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let report = shiibar_cc::resume_cmd::run_resume(
        &shiibar_cc_client::resolve_socket_path(),
        &parsed.cwd,
        &parsed.session_id,
        parsed.terminal,
        parsed.fork,
    );
    if let Some(m) = report.message {
        eprintln!("{m}");
    }
    report.exit_code
}

fn cmd_conversations(args: &[String]) -> i32 {
    let usage = || {
        eprintln!(
            "usage: shiibar-cc conversations <index|search|show|star|unstar|archive|unarchive|starred|archived> ..."
        );
        eprintln!("  conversations index [--json]");
        eprintln!("  conversations search [<query>] [--json]");
        eprintln!("  conversations show <session-id> [--json]");
        eprintln!("  conversations star <session-id> [--top|--bottom|--before <session-id>]");
        eprintln!("  conversations unstar <session-id>");
        eprintln!("  conversations archive <session-id>");
        eprintln!("  conversations unarchive <session-id>");
        eprintln!("  conversations starred [--json]");
        eprintln!("  conversations archived [--json]");
        1
    };
    let Some(verb) = args.first() else {
        return usage();
    };
    let rest = &args[1..];
    if verb == "star" {
        return match shiibar_cc::conversations_cmd::parse_star_args(rest) {
            Ok(star) => shiibar_cc::conversations_cmd::run_mark(
                &shiibar_cc_client::resolve_socket_path(),
                &shiibar_cc::conversations_cmd::MarkCommand::Star(star),
                &mut std::io::stderr(),
            ),
            Err(message) => {
                eprintln!("{message}");
                1
            }
        };
    }
    let json = rest.iter().any(|a| a == "--json");
    let positional: Vec<&String> = rest.iter().filter(|a| a.as_str() != "--json").collect();

    let socket = shiibar_cc_client::resolve_socket_path();
    let mut out = std::io::stdout();
    let mut err = std::io::stderr();
    match verb.as_str() {
        "index" if positional.is_empty() => {
            shiibar_cc::conversations_cmd::run_index(&socket, json, &mut out, &mut err)
        }
        "search" if positional.len() <= 1 => shiibar_cc::conversations_cmd::run_search(
            &socket,
            positional.first().map(|s| s.as_str()),
            json,
            &mut out,
            &mut err,
        ),
        "show" if positional.len() == 1 => {
            shiibar_cc::conversations_cmd::run_show(&socket, positional[0], json, &mut out, &mut err)
        }
        "unstar" | "archive" | "unarchive" if rest.len() == 1 && !rest[0].starts_with("--") => {
            use shiibar_cc::conversations_cmd::MarkCommand;
            let id = rest[0].clone();
            let command = match verb.as_str() {
                "unstar" => MarkCommand::Unstar(id),
                "archive" => MarkCommand::Archive(id),
                _ => MarkCommand::Unarchive(id),
            };
            shiibar_cc::conversations_cmd::run_mark(&socket, &command, &mut err)
        }
        "starred" | "archived" if positional.is_empty() => {
            use shiibar_cc::conversations_cmd::MarkList;
            let list = if verb == "starred" { MarkList::Starred } else { MarkList::Archived };
            shiibar_cc::conversations_cmd::run_list_marks(&socket, list, json, &mut out, &mut err)
        }
        _ => usage(),
    }
}

fn cmd_doctor(args: &[String]) -> i32 {
    let json = args.iter().any(|a| a == "--json");
    let socket = shiibar_cc_client::resolve_socket_path();
    if json {
        let checks = shiibar_cc::doctor_cmd::run_doctor_checks(&socket);
        println!("{}", shiibar_cc::doctor_cmd::checks_to_json(&checks));
        shiibar_cc::doctor_cmd::exit_code_for(&checks)
    } else {
        let report = shiibar_cc::doctor_cmd::run_doctor(&socket);
        for line in &report.lines {
            println!("{line}");
        }
        report.exit_code
    }
}

fn cmd_setup(args: &[String]) -> i32 {
    let marketplace = match shiibar_cc::setup_cmd::parse_setup_args(args, &current_dir_or_dot()) {
        Ok(marketplace) => marketplace,
        Err(message) => {
            eprintln!("{message}");
            return 1;
        }
    };
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        eprintln!("shiibar-cc setup: HOME is not set");
        return 1;
    };
    let settings = home.join(".claude").join("settings.json");
    let claude =
        shiibar_cc::setup_cmd::resolve_claude(std::env::var_os("PATH").as_deref(), Some(&home));
    shiibar_cc::setup_cmd::run_setup(
        &settings,
        &marketplace,
        claude.as_deref(),
        &mut shiibar_cc::setup_cmd::ProcessRunner,
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    )
}
