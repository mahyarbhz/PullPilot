#![cfg_attr(not(test), windows_subsystem = "windows")]

mod autostart;
mod config;
mod gui;
mod paths;
mod runner;
mod runs;
mod theme;
mod tray;
mod util;
mod wsl;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = dispatch(&args);
    if code != 0 {
        std::process::exit(code);
    }
}

fn dispatch(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        None => {
            tray::run();
            0
        }
        Some("--gui") => gui::run(),
        Some("--version") | Some("-V") => {
            println!("PullPilot {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("--help") | Some("-h") => {
            print_help();
            0
        }
        Some("--list") => {
            print_list();
            0
        }
        Some("--print-script") => match args.get(1) {
            Some(id) => print_script(id),
            None => {
                eprintln!("usage: pullpilot --print-script <action-id>");
                1
            }
        },
        Some("--run-action") => match args.get(1) {
            Some(id) => run_action_cli(id),
            None => {
                eprintln!("usage: pullpilot --run-action <action-id>");
                1
            }
        },
        Some("--autostart") => match args.get(1).map(String::as_str) {
            Some("on") => set_autostart(true),
            Some("off") => set_autostart(false),
            _ => {
                println!("{}", if autostart::is_enabled() { "on" } else { "off" });
                0
            }
        },
        Some(other) => {
            eprintln!("unknown argument: {other} (try --help)");
            2
        }
    }
}

fn print_help() {
    println!(
        "PullPilot {}\n\
         \n\
         With no arguments PullPilot starts in the system tray (single instance).\n\
         \n\
         USAGE:\n\
         \x20 pullpilot                    start the tray daemon\n\
         \x20 pullpilot --gui              open the editor window\n\
         \x20 pullpilot --list             list groups and actions with their ids\n\
         \x20 pullpilot --print-script ID  print the generated script and launch line\n\
         \x20 pullpilot --run-action ID    run an action through Windows Terminal\n\
         \x20 pullpilot --autostart [on|off]  show or change the Run-key autostart entry\n\
         \x20 pullpilot --version",
        env!("CARGO_PKG_VERSION")
    );
}

fn find_action(id: &str) -> Option<(config::Settings, config::Group, config::Action)> {
    let c = config::load_or_seed();
    for g in &c.groups {
        for a in &g.actions {
            if a.id == id {
                return Some((c.settings.clone(), g.clone(), a.clone()));
            }
        }
    }
    None
}

fn print_list() {
    let c = config::load_or_seed();
    println!("Config: {}", config::config_path().display());
    for g in &c.groups {
        println!("Group \"{}\"  [{}]", g.name, g.id);
        for a in &g.actions {
            println!(
                "  - \"{}\"  [{}]  {}{}  ({} commands)",
                a.name,
                a.id,
                if a.wsl { "WSL" } else { "local" },
                match (&a.wsl_distro, a.wsl) {
                    (Some(d), true) if !d.trim().is_empty() => format!(":{d}"),
                    _ => String::new(),
                },
                runner::clean_commands(a).len()
            );
        }
    }
}

fn print_script(id: &str) -> i32 {
    let Some((settings, group, action)) = find_action(id) else {
        eprintln!("no action with id '{id}' (see --list)");
        return 1;
    };
    match runner::prepare(&settings, &group, &action) {
        Ok(p) => {
            println!("===== script: {} =====", p.script_path.display());
            print!("{}", p.script);
            let wt = runner::find_wt();
            let program = wt.clone().unwrap_or_else(|| std::path::PathBuf::from("wt.exe"));
            let line = runner::terminal_command_line(&p, &settings, &program);
            if p.wsl_path.is_some() {
                println!("===== script path inside WSL: {} =====", p.wsl_path.clone().unwrap_or_default());
            }
            println!(
                "===== launch ({}) =====",
                if wt.is_some() {
                    "via Windows Terminal"
                } else {
                    "wt.exe not found - run_action would fall back to a console"
                }
            );
            println!("{}", line.join(" "));
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn run_action_cli(id: &str) -> i32 {
    let Some((settings, group, action)) = find_action(id) else {
        eprintln!("no action with id '{id}' (see --list)");
        return 1;
    };
    match runner::run_action(&settings, &group, &action) {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn set_autostart(on: bool) -> i32 {
    match autostart::set_enabled(on) {
        Ok(()) => {
            println!("autostart {}", if autostart::is_enabled() { "on" } else { "off" });
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}
